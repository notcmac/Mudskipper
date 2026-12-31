//! The Settings page. Ctrl+F, Ctrl+K or / go to the search; Esc clears it.
//!
//! 2026-12-23, laid out as another port does it, easier to skim: the explanation on the
//! right, everything far up, no title and a small search box
//! over the video memory. One topic is open at a time ([`Tab`]), its settings one
//! compact line each under headings (`catalog::heading`), and what the one under the
//! mouse or the keys does stands on the right in full ([`about`]). (Until then: groups
//! that opened and closed down one page, each setting with its text under it.)
//!
//! 2026-12-25, reworked to be easy for new players with every setting still there to change:
//! the places stand down the left ([`nav`]), and the page opens on Quick
//! setup ([`start`]): the presets, a card each across the top, and under them the few settings
//! that matter most in one list. My profiles is
//! a place of its own (`profiles::page`), and each topic one of its own, roomy, with what
//! a setting does on the right. "Show all settings" adds the expert ones.
//!
//! Every card and engine has its own rows ([`catalog::entries`]): none
//! that means nothing there.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::{HWND, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_RIGHT, DT_SINGLELINE, DT_WORDBREAK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_OEM_2, VK_RETURN, VK_RIGHT, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetDlgItem, SendMessageW};

use super::canvas::Face;
use super::kit::{self, AMBER, BUTTON_H, Button, CHOICE_H, DIM, FAINT, FIELD, Hit, INK, Icon, LINE, NIGHT, ORANGE, PAGE_MS, ROSE, ROSE_BRIGHT, Rect, SUBTEXT, SWITCH_H, SWITCH_W, TEAL, Tone, Ui, centred, mix, with_alpha};
use super::profiles::{self, Action, own};
use super::super::choices::{Choices, Maker, share_rate_ms};
use super::super::cmac::experimental;
use super::super::{BUSY, CacheHealth, fmt_num};
use super::{EDIT_SIZE, EDITS, Own, Page, SEARCH, State, Tab, What, advanced, again, controls, dlss_files, drop_down, edit_hint, help_text, hub, kit_tables, lang, passes, play_menu, set_text, switch_of, switch_page, usable, with};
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
        // (Pages of their own: [`start`], `profiles::page`.)
        Tab::Start | Tab::Profiles => &[],
        Tab::Upscaling => &[Group::Upscaling],
        Tab::Quality => &[Group::Quality],
        Tab::Display => &[Group::Display],
        Tab::Controller => &[Group::Controller],
        Tab::Game => &[Group::Game],
        Tab::Launcher => &[Group::Launcher],
        // ("Adaptive Engine" and "Tune my card" first on the tab, 2026-12-23.)
        Tab::Advanced => &[Group::Adaptive, Group::Advanced, Group::Experimental],

    }
}

/// The name a search finds a group's settings under: that of the tab that shows them, where it
/// shows no other group's. (2026-12-26: "Graphics" was "Quality" there.)
fn found_under(group: Group) -> &'static str {
    Tab::ALL.into_iter().find(|&tab| groups_of(tab) == [group]).map_or(group.name(), Tab::name)
}

/// What the page shows. (2026-12-24: a preset hid its settings, Custom and Advanced showed them;
/// since 2026-12-25 every setting can be changed whatever is picked.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum View {
    /// The settings a game's own menu has, on a few tabs.
    Main,
    /// Every setting there is.
    All,
}

/// The page's view now.
pub(super) fn view_now() -> View {
    if LOOK.with_borrow(|l| l.advanced) { View::All } else { View::Main }
}

/// The tabs a view has, in their order.
fn tabs_of(view: View) -> &'static [Tab] {
    match view {
        View::Main => &Tab::ALL[..Tab::ALL.len() - 1],
        View::All => &Tab::ALL,
    }
}

/// The tab `tab` opens in `view`: itself where the view has it, else the view's first.
fn tab_in(view: View, tab: Tab) -> Tab {
    let tabs = tabs_of(view);
    if tabs.contains(&tab) { tab } else { tabs[0] }
}

/// Whether the view shows the setting `e`: in the main one the settings that are no graphics
/// settings, and those a game's own graphics menu has.
pub(super) fn shows(view: View, e: &Entry) -> bool {
    match view {
        View::Main => catalog::NOT_GRAPHICS.contains(&e.group) || catalog::custom_place(e.id).is_some(),
        View::All => true,
    }
}

/// The settings the view `view` shows for `c` ([`shows`]), each under the group whose tab it
/// stands on there.
fn entries_in(view: View, c: &Choices) -> Vec<Entry> {
    catalog::entries(c, true)
        .into_iter()
        .filter(|e| shows(view, e))
        .map(|mut e| {
            if view == View::Main
                && let Some(((section, _), _)) = catalog::custom_place(e.id)
            {
                e.group = catalog::custom_group(section);
            }
            e
        })
        .collect()
}

/// What `id` rests at: in a preset or a saved profile (`rest`, `profiles::rest`) at its own, else
/// at this PC's default (`d`).
fn rest_at(id: Id, d: &Choices, rest: Option<&Choices>) -> usize {
    match rest {
        Some(p) if matches!(id, Id::Row(_) | Id::Key(_) | Id::Ini(_) | Id::Mine(Mine::BeerRr)) => catalog::options(id, p).1,
        _ => catalog::default_of(id, d),
    }
}

/// The page with every setting shown or not, as the pictures show it.
#[cfg(test)]
pub(super) fn advanced_as(on: bool) {
    LOOK.with_borrow_mut(|l| l.advanced = on);
}

/// The launcher's folder with F1's files as a player has them, every row of the title's written
/// out, for the search's timing.
#[cfg(test)]
pub(super) fn f1_files_for_test() -> tempfile::TempDir {
    use super::super::cmac::experimental::{ALL, PICTURE, PLAYER};
    let home = tempfile::tempdir().expect("a folder");
    let title = home.path().join("cmac").join("data").join("T");
    std::fs::create_dir_all(&title).expect("the title's folder");
    let rows = ALL.iter().chain(PICTURE).chain(PLAYER).map(|f| format!("{} = {}\r\n", f.key, f.values[0]));
    std::fs::write(title.join("settings.ini"), format!("[picture]\r\n{}", rows.collect::<String>())).expect("F1's file");
    std::fs::write(title.join("menu_style.ini"), "vsync = 1\r\nachievement_popup = 1\r\n").expect("the menu's file");
    home
}

/// What each part of a paint of the page costs with the choices `c` (ms, the mean of a few),
/// printed: what the page works out before it draws a line, and what a search adds.
#[cfg(test)]
pub(super) fn search_parts(c: &Choices) {
    const TIMES: u32 = 20;
    let time = |name: &str, what: &mut dyn FnMut()| {
        let began = std::time::Instant::now();
        (0..TIMES).for_each(|_| what());
        eprintln!("  {name}: {:.3} ms", began.elapsed().as_secs_f64() * 1000.0 / f64::from(TIMES));
    };
    let (d, own) = (catalog::defaults(c), catalog::own_defaults(c));
    let rest = profiles::rest(c, &own);
    let every = entries_in(View::All, c);
    eprintln!("  {} settings", every.len());
    time("the settings listed", &mut || drop(entries_in(View::All, c)));
    time("the defaults", &mut || drop(catalog::defaults(c)));
    time("the preset in use", &mut || drop(profiles::rest(c, &catalog::own_defaults(c))));
    time("what is changed", &mut || drop(every.iter().map(|e| changed(e.id, c, &d, rest.as_ref())).collect::<Vec<_>>()));
    time("the words of every setting", &mut || drop(every.iter().map(|e| catalog::haystack(e, c)).collect::<Vec<_>>()));
    time("the places", &mut || drop(places_found("shadow")));
    // (The dearest settings of the two loops, to see whether it is one or all of them.)
    let mut each: Vec<(f64, String)> = every
        .iter()
        .map(|e| {
            let began = std::time::Instant::now();
            for _ in 0..TIMES {
                changed(e.id, c, &d, rest.as_ref());
                catalog::haystack(e, c);
            }
            (began.elapsed().as_secs_f64() * 1000.0 / f64::from(TIMES), format!("{:?}", e.id))
        })
        .collect();
    each.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (ms, id) in each.iter().take(8) {
        eprintln!("    {id}: {ms:.3} ms");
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

/// The tabs' change's key: 0.0 as another opens, 1.0 once it is in place.
pub(super) fn tab_key() -> u64 {
    kit::key("settings.tab", 0)
}

/// The settings' scroll view, and the explanation's.
pub(super) const ROWS: &str = "settings.rows";
const ABOUT: &str = "settings.about";

/// What the page holds besides the choices: the search, the "changed"
/// filter and the setting explained (per thread: the tests draw on threads of
/// their own).
#[derive(Default)]
struct Look {
    query: String,
    changed_only: bool,
    /// The setting last under the mouse or the keys: it stays explained until
    /// another is.
    at: Option<Id>,
    /// Every output size is shown under Output resolution (2026-12-23: all of
    /// them stood there always, which hid the rest of the tab's settings).
    sizes: bool,
    /// Every setting there is shown ([`View::All`]).
    advanced: bool,
}

thread_local! {
    static LOOK: RefCell<Look> = RefCell::new(Look::default());
    static KNOWN: RefCell<Option<Known>> = const { RefCell::new(None) };
}

/// What the page works out of the choices before it draws a line, kept from one paint to the next
/// (2026-12-30: worked out at each, it was half of a paint's time, and a letter typed into the
/// search asks for up to ten of them), and what it was worked out of.
struct Known {
    choices: Choices,
    language: usize,
    /// F1's files (`cmac::f1_turn`), the profiles, whether something is done just now.
    f1: (u64, u64, bool),
    profiles: profiles::Stood,
    enabled: bool,
    /// How far the page had come in: less now, and it was opened again since.
    came: f32,
    at: std::time::Instant,
    ids: Vec<Id>,
    /// For each setting whether it was changed ([`changed`]), and the words a search looks
    /// through (`catalog::haystack`; none before the first search).
    differs: Vec<bool>,
    words: Rc<[String]>,
}

/// It is worked out again after this whatever stands: what is installed on the PC has a say too.
const KNOWN_FOR: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether each setting of `every` was changed, and with `searched` the words of each.
fn known(every: &[Entry], c: &Choices, enabled: bool, came: f32, searched: bool) -> (Vec<bool>, Rc<[String]>) {
    use mudskipper_core::i18n;
    let f1 = super::super::cmac::f1_turn();
    KNOWN.with_borrow_mut(|kept| {
        kept.take_if(|k| {
            !(k.choices == *c
                && (k.language, k.f1, k.enabled) == (i18n::index(), f1, enabled)
                && came >= k.came
                && k.at.elapsed() <= KNOWN_FOR
                && k.profiles.stands()
                && k.ids.iter().eq(every.iter().map(|e| &e.id)))
        });
        let k = kept.get_or_insert_with(|| {
            // (Changed from the preset or profile in use, where one is.)
            let (d, rest) = (catalog::defaults(c), profiles::rest(c, &catalog::own_defaults(c)));
            Known {
                choices: c.clone(),
                language: i18n::index(),
                f1,
                profiles: profiles::Stood::now(),
                enabled,
                came,
                at: std::time::Instant::now(),
                ids: every.iter().map(|e| e.id).collect(),
                differs: every.iter().map(|e| changed(e.id, c, &d, rest.as_ref())).collect(),
                words: Rc::default(),
            }
        });
        k.came = came;
        if searched && k.words.is_empty() {
            k.words = every.iter().map(|e| catalog::haystack(e, c)).collect();
        }
        // (The launcher's own behaviours are no part of the choices.)
        let differs = every.iter().zip(&k.differs).map(|(e, &was)| match e.id {
            Id::Mine(m) if outside(m) => catalog::mine_on(m) != 0,
            _ => was,
        });
        (differs.collect(), k.words.clone())
    })
}

/// The search's text as typed (`EN_CHANGE` of [`SEARCH`]).
pub(super) fn typed(text: &str) {
    let text = text.trim().to_owned();
    let changed = LOOK.with_borrow_mut(|l| std::mem::replace(&mut l.query, text.clone()) != text);
    if changed {
        kit::scroll_to(ROWS, 0);
    }
}

/// The whole of a place to be seen: the search emptied and the filter off.
pub(super) fn whole(window: HWND) {
    let searched = LOOK.with_borrow_mut(|l| {
        l.changed_only = false;
        !l.query.is_empty()
    });
    if searched {
        set_text(window, SEARCH, "");
        typed("");
    }
}

/// The page's own actions, which change only what it shows: done here,
/// `true`; else `false` (the action is the profiles').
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
        Action::Shape(n) => {
            output_sizes::show(n);
            true
        }
        _ => false,
    })
}

/// The keys the page takes before the rest of the window: Ctrl+F, Ctrl+K
/// or / (from anywhere but a text box) go to the search; Enter in it gives
/// the keys back (without starting the game), and Esc clears it.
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
        // (The Quick setup's own way from row to row: [`quick_key`].)
        if settings && !focused && !hub::modal() && !play_menu::is_open() {
            let to = quick_key(controls::focused(), key, kit_tables().regions());
            if let Some(to) = to {
                controls::focus(to);
                again(window);
                return true;
            }
        }
        if key == VK_ESCAPE && settings {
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
        Mine::Adaptive | Mine::TuneNow | Mine::LibrarySize | Mine::LibraryReset | Mine::TuneReset | Mine::Engine => {}
    }
    Ok(())
}

/// Every setting of `group` the page shows (all there are where `None`) back to what it rests at
/// ([`rest_at`]): the preset's or profile's in use, else this PC's default. "All" keeps the
/// game's place, the saves choice and what else the Extra settings hold. The picture's effects
/// stay the player's (2026-12-31), but in a saved profile, which carries them.
pub(super) fn reset(c: &mut Choices, group: Option<Group>) -> anyhow::Result<()> {
    let cmac = true;
    let mut d = catalog::defaults(c);
    let rest = profiles::rest(c, &catalog::own_defaults(c));
    let apart = profiles::effects_apart(c);
    let stays = |e: &Entry| apart && catalog::is_effect(e.id);
    let mut all = match group {
        Some(_) => entries_in(view_now(), c),
        None => catalog::entries(c, cmac),
    };
    all.retain(|e| !stays(e));
    if group.is_none() {
        *c = d.clone();
    }
    // (A graphics preset of the sets the upscaler too, as it is put back below: a group's Reset
    // leaves the upscaler of the preset or profile in use as it stood, 2026-12-26. Where another
    // graphics preset was picked, which moved it, it goes back with that one.)
    let upscaler = Id::Row(What::Fsr);
    let beside = group.is_some_and(|g| rest.is_some() && !all.iter().any(|e| e.id == upscaler && e.group == g));
    let graphics = Id::Row(What::MediumGraphics);
    let moved = changed(graphics, c, &d, rest.as_ref());
    let stood = beside.then(|| if moved { rest_at(upscaler, &d, rest.as_ref()) } else { catalog::options(upscaler, c).1 });
    let resets = |id: Id| all.iter().any(|e| e.id == id && group.is_none_or(|g| e.group == g));
    // (Best picture has levels, frame generation and Reflex of its own over its graphics preset,
    // which takes them off as it is put back: those of the other groups stay as they stood,
    // 2026-12-30; as they were before another graphics preset was picked, where one was.)
    let hold = |c: &Choices| {
        let name = |key: &str| format!("{}{key}", experimental::PREFIX);
        let levels = experimental::ALL.iter().filter(|f| !resets(Id::Ini(f.key))).map(|f| name(f.key));
        let levels: Vec<_> = levels.map(|key| (profiles::extra(c, &key).unwrap_or("").to_owned(), key)).collect();
        (levels, c.framegen, c.framegen_times, c.reflex)
    };
    let mut held = (group.is_some() && rest.is_some() && resets(graphics)).then(|| hold(c));
    if resets(Id::Mine(Mine::BeerRr)) {
        super::super::more_better::beer(c, false);
    }
    if resets(graphics) {
        super::super::more_better::leave(c);
        if moved {
            held = held.map(|_| hold(c));
        }
    }
    for e in all.iter().filter(|e| group.is_none_or(|g| e.group == g)) {
        match e.id {
            Id::Mine(m) if outside(m) => set_mine(m, 0)?,
            // (Its rows go to their own defaults, which are what it sets: 2026-12-23.)
            Id::Mine(Mine::BeerRr) => {}
            id if catalog::has_value(id) => {
                catalog::set(id, rest_at(id, &d, rest.as_ref()), c);
                // (What a row rests at goes by the four group rows, which stand first in `entries`, 2026-12-22.)
                d.extra.clone_from(&c.extra);
            }
            _ => {}
        }
    }
    if let Some(n) = stood {
        catalog::set(upscaler, n, c);
        d.extra.clone_from(&c.extra);
    }
    if let Some((levels, framegen, times, reflex)) = held {
        for (value, key) in levels {
            profiles::set(c, &key, &value);
        }
        (c.framegen, c.framegen_times, c.reflex) = (framegen, times, reflex);
        d.extra.clone_from(&c.extra);
    }
    // (The preset or profile in use whole, with what no row of the page shows: at Reset all, and
    // once nothing is changed from it any more, as a row put back is written out where the preset
    // leaves it unsaid.)
    if group.is_none() || (rest.is_some() && !catalog::entries(c, cmac).iter().any(|e| !stays(e) && changed(e.id, c, &d, rest.as_ref()))) {
        profiles::put_back(c);
    }
    Ok(())
}

/// Where the search goes besides the settings: the other pages, the console, and the
/// profiles' New, Import and Export. Each with its name, its picture and what a press on
/// it is.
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

/// Whether `id` differs from what it rests at ([`rest_at`]).
fn changed(id: Id, c: &Choices, d: &Choices, rest: Option<&Choices>) -> bool {
    match id {
        Id::Mine(m) if outside(m) => catalog::mine_on(m) != 0,
        _ if catalog::has_value(id) => catalog::options(id, c).1 != rest_at(id, d, rest),
        _ => false,
    }
}

/// How far under the top bar the page begins, how far over the window's edge it ends, and the room
/// between its columns.
const TOP: i32 = 16;
const FOOT: i32 = 14;
const GAP: i32 = 26;
/// The places' column, and the explanation's: the least and the most of it, a third of what the
/// page is wider than at the window's own size being added. Where the page is narrower than
/// `WIDE` the explanation is a strip under the settings instead.
const NAV_W: i32 = 200;
const SIDE_W: [i32; 2] = [290, 460];
const WIDE: i32 = 1080;
const STRIP_H: i32 = 128;
/// A setting's one line.
const ROW_H: i32 = 46;

/// The page (the module's text says how it is laid out): the places down its left, and beside
/// them the one that is open. A search and the "changed" filter look through every setting there
/// is, whatever is open.
pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let [x, y, w, h] = [area[0] + kit::PAGE_PAD, area[1] + TOP, area[2] - 2 * kit::PAGE_PAD, area[3] - TOP - FOOT];
    let (list_x, list_w) = (x + NAV_W + GAP, w - NAV_W - GAP);
    let came = ui.anim(tab_key(), 1.0, PAGE_MS);
    let drop = ((1.0 - came) * 10.0).round() as i32;

    let c = &s.choices;
    let cmac = true;
    let enabled = !BUSY.load(Ordering::Acquire);
    let view_as = view_now();
    let tab = tab_in(view_as, s.tab);
    let quick_was = QUICK_SEEN.take();
    let (query, only, was) = LOOK.with_borrow(|l| (l.query.clone(), l.changed_only, l.at));
    let terms = catalog::terms(&query);
    let every = entries_in(View::All, c);
    let (differs, words) = known(&every, c, enabled, came, !terms.is_empty());
    // (An effect of the picture is no change of a preset, 2026-12-31: only its own row says it.)
    let apart = every.iter().zip(&differs).any(|(e, &d)| d && catalog::is_effect(e.id)) && profiles::effects_apart(c);
    let counts = |e: &Entry, differs: bool| differs && !(apart && catalog::is_effect(e.id));
    let n_changed = every.iter().zip(&differs).filter(|&(e, &d)| counts(e, d)).count();
    let changed_only = only && n_changed > 0;
    let filtering = changed_only || !terms.is_empty();
    let main = view_as == View::Main && !filtering;

    nav(ui, s, [x, y, NAV_W, h], (view_as, (!filtering).then_some(tab)), &query, (n_changed, changed_only), enabled);

    // Quick setup and My profiles: the whole width for them.
    if !filtering && groups_of(tab).is_empty() {
        let view = [list_x - 12, area[1] + 4, list_w + 28, area[3] - 4];
        if tab == Tab::Start {
            start(ui, s, [list_x, area[1] + QUICK_TOP, list_w, area[3] - QUICK_TOP], drop, &quick_was, enabled);
        } else {
            let top = ui.scroll_begin(ROWS, view);
            let tall = profiles::page(ui, c, [list_x, top + TOP - 4 + drop, list_w], enabled);
            ui.scroll_end(TOP - 4 + drop + tall);
        }
        ui.sheet(view, NIGHT, 1.0 - came);
        return;
    }

    let (all, differs) = if main {
        let all = entries_in(View::Main, c);
        let differs = all.iter().map(|e| every.iter().zip(&differs).any(|(o, &d)| d && o.id == e.id)).collect();
        (all, differs)
    } else {
        (every, differs)
    };
    // (With words to look for `all` is every setting, in the order of `words`.)
    let shown = |n: usize| (!changed_only || counts(&all[n], differs[n])) && (terms.is_empty() || catalog::matches(&words[n], &terms));

    // The settings, and what the one under the mouse or the keys does: beside them, or under
    // them where the page is narrow.
    let wide = w >= WIDE;
    let side_w = (SIDE_W[0] + (w - (super::WIDTH - 2 * kit::PAGE_PAD)) / 3).clamp(SIDE_W[0], SIDE_W[1]);
    let left_w = if wide { list_w - side_w - GAP } else { list_w };
    let x = list_x;
    let view = [x - 12, y - 6, left_w + 28, if wide { h + 6 + FOOT } else { h - STRIP_H - 6 }];    let top = ui.scroll_begin(ROWS, view);
    let mut at = top + drop;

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
    // The main view's settings in their own order and under their own headings.
    let place = |e: &Entry| -> (u8, usize, &'static str) {
        match catalog::custom_place(e.id) {
            Some(((section, at), name)) if main => (section, at, name),
            _ => {
                let (at, name) = catalog::heading(e);
                (at, 0, name)
            }
        }
    };
    let lists: Vec<(Group, Vec<(usize, &Entry)>)> = groups
        .iter()
        .map(|&group| {
            let mut found: Vec<(usize, &Entry)> = all.iter().enumerate().filter(|(n, e)| e.group == group && shown(*n)).collect();
            // (Those under one heading together, else in their order.)
            found.sort_by_key(|(_, e)| (place(e).0, place(e).1));
            (group, found)
        })
        .collect();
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
        let n_group = all.iter().zip(&differs).filter(|&(e, &d)| e.group == group && counts(e, d)).count();
        let mut under = None;
        for (n, e) in found {
            // (Found by a search or the filter: under their tab's name.)
            let (place, _, name) = if filtering { (0, 0, found_under(group)) } else { place(e) };
            if under != Some(place) {
                let back = under.is_none().then_some((group, n_group));
                at += heading(ui, [x, at, left_w], t(name), back, enabled);
                if group == Group::Experimental && !filtering && under.is_none() {
                    at += ui.notice([x, at + 2, left_w], Tone::Warn, "", t("launcher.rows.untested")) + 10;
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

    let keyed = controls::focused().and_then(|hit| ui.region(hit)).and_then(|([kx, ky, kw, kh], _)| lines.iter().find(|(_, at)| kit::inside(*at, kx + kw / 2, ky + kh / 2)));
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

    // What it does.
    let [side_x, mut side_y, side_w, mut side_h] = if wide { [x + left_w + GAP, y, side_w, h] } else { [x, y + h - STRIP_H, list_w, STRIP_H] };
    if wide {
        // (The video memory only once the settings ask for more than there is.)
        if card_mb(s).is_some_and(|card| !super::super::memory::plan(c, card, 0).fits) {
            memory_bar(ui, s, [side_x + 12, side_y, side_w - 24]);
            side_y += MEMORY_H + 10;
            side_h -= MEMORY_H + 10;
        }
        let words = t("launcher.settings.sub");
        let words_h = ui.c.text_height(words, side_w - 8, 12, 400);
        ui.c.text(words, [side_x + 4, y + h - words_h, side_w - 8, words_h], 12, 400, DIM, DT_WORDBREAK);
        side_h -= words_h + 10;
    }
    about(ui, s, now.and_then(|id| all.iter().find(|e| e.id == id)), cmac, filtering, [side_x, side_y, side_w, side_h]);
}

/// The picture beside a place's name.
fn icon_of(tab: Tab) -> Icon {
    match tab {
        Tab::Start => Icon::Bolt,
        Tab::Profiles => Icon::Person,
        Tab::Quality => Icon::Picture,
        Tab::Upscaling => Icon::Gauge,
        Tab::Display => Icon::Screen,
        Tab::Game => Icon::Play,
        Tab::Controller => Icon::Game,
        Tab::Launcher => Icon::Pc,
        Tab::Advanced => Icon::Repair,
    }
}

/// The places down the page's left (2026-12-25): the search over them, Quick setup and My
/// profiles, a line, then the topics; none is lit while a search or the filter looks through them
/// all. At the foot the switch to every setting there is, and once something is changed how much
/// it is (a press shows only that) and the way back for all of it.
fn nav(ui: &mut Ui, s: &State, [x, y, w, h]: Rect, (view, open): (View, Option<Tab>), query: &str, (n_changed, only): (usize, bool), enabled: bool) {
    const H: i32 = 38;
    search_box(ui, s, [x, y, w, 36], query);
    let mut at = y + 36 + 14;
    for &tab in tabs_of(view) {
        let place = [x, at, w, H];
        let is_open = open == Some(tab);
        let hover = ui.hit(place, Own::SubTab(tab));
        let lit = ui.anim(kit::key("settings.nav", tab as u64), if is_open { 1.0 } else { 0.0 }, PAGE_MS);
        ui.c.round_argb(place, 9, with_alpha(0xffffff, 0.06 * hover * (1.0 - lit)));
        ui.c.round_argb(place, 9, with_alpha(ROSE, 0.17 * lit));
        ui.c.round_argb([x, at + 10, 3, H - 20], 1, with_alpha(ROSE_BRIGHT, lit));
        let ink = mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover.max(lit)) & 0x00ff_ffff;
        ui.icon(icon_of(tab), [x + 12, at, 20, H], 15, mix(0xff00_0000 | DIM, 0xff00_0000 | ROSE, lit) & 0x00ff_ffff);
        ui.c.text(t(tab.name()), [x + 44, at, w - 74, H], 14, 600, ink, LINE);
        // (How many there are.)
        if tab == Tab::Profiles && profiles::saved_count() > 0 {
            ui.c.text(&profiles::saved_count().to_string(), [x + w - 34, at, 24, H], 12, 600, DIM, LINE | DT_RIGHT);
        }
        at += H + 2;
        if tab == Tab::Profiles {
            ui.hairline(x + 8, at + 6, w - 16);
            at += 14;
        }
    }

    let mut foot = y + h;
    if n_changed > 0 {
        let reset = Button::quiet(t("look.foot.reset_all")).icon(Icon::Refresh).enabled(enabled);
        ui.button([x, foot - 34, w, 34], &reset, own(Action::ResetAll));
        let label = tf("look.sheet.several", &[&n_changed]);
        ui.button([x, foot - 34 - 38, w, 34], &Button::secondary(&label).active(only), own(Action::Changed));
        foot -= 34 + 38 + 8;
    }
    let every = [x, foot - H, w, H];
    ui.hairline(x + 8, every[1] - 6, w - 16);
    let hover = ui.hit([x, every[1], w - SWITCH_W - 12, H], own(Action::Advanced));
    let words = t("launcher.settings.advanced");
    ui.c.text(words, [x + 12, every[1], w - SWITCH_W - 26, H], 13, 600, mix(0xff00_0000 | SUBTEXT, 0xff00_0000 | INK, hover) & 0x00ff_ffff, LINE);
    ui.switch([x + w - SWITCH_W - 4, every[1] + (H - SWITCH_H) / 2, SWITCH_W, SWITCH_H], view == View::All, true, own(Action::Advanced));
}

/// The settings everyone has a use for, whatever the PC, in the order the Quick setup has them
/// (2026-12-28; one the card has not is left out).
pub(super) const QUICK: [Id; 12] = [
    Id::Row(What::Output),
    Id::Row(What::Borderless),
    Id::Row(What::Cap),
    Id::Row(What::Fsr),
    Id::Row(What::FramegenLevel),
    Id::Key("CMAC_VSYNC"),
    Id::Row(What::RayTracing),
    Id::Key("CMAC_TEXTURE_DETAIL"),
    Id::Ini("directional_shadow_quality"),
    Id::Key("CMAC_MOTION_BLUR"),
    Id::Key("CMAC_DEPTH_OF_FIELD"),
    Id::Row(What::PerfOverlay),
];
/// How far under the page's top the Quick setup begins: as close as it looks right, so that its
/// twelve rows fit the window at its own size.
const QUICK_TOP: i32 = 6;
/// A quick setting's row; how wide the list is at the most (at the window's own size it is as wide
/// as the presets over it); a choice between arrows, and the most that choices side by side take.
pub(super) const QUICK_H: i32 = 40;
pub(super) const QUICK_W: i32 = 980;
pub(super) const QUICK_STEP_W: i32 = 220;
pub(super) const QUICK_SIDE_W: i32 = 440;

/// A quick setting as last drawn, for the keys: what its control's parts are, from the left, and
/// which of them is the value it has, where its values stand side by side.
#[derive(Clone)]
struct QuickLine {
    id: Id,
    hits: Vec<Hit>,
    chosen: Option<usize>,
}

/// The quick settings as last drawn (none while another place is open), how far they were scrolled,
/// how much of them showed and how high they are with what stands under them: the memory's bar, and
/// its button where it has one; and the buttons over them (`profiles::tools`).
#[derive(Default)]
struct QuickSeen {
    lines: Vec<QuickLine>,
    offset: i32,
    room: i32,
    tall: i32,
    trim: Option<Hit>,
    tools: Vec<Hit>,
}

impl QuickSeen {
    /// The rows of `among` that can be changed now, from the top. (One that can not has no parts.)
    fn free(&self, among: std::ops::Range<usize>) -> impl DoubleEndedIterator<Item = usize> {
        among.filter(|&n| !self.lines[n].hits.is_empty())
    }

    /// Where the keys stand as they come to the row `n`, which the list scrolls to.
    fn to_row(&self, n: usize) -> Option<Hit> {
        let top = n as i32 * QUICK_H;
        if top < self.offset {
            kit::scroll_to(ROWS, top);
        } else if top + QUICK_H > self.offset + self.room {
            kit::scroll_to(ROWS, top + QUICK_H - self.room);
        }
        let line = &self.lines[n];
        line.chosen.or(line.hits.len().checked_sub(1)).map(|at| line.hits[at])
    }

    /// Where the keys go from `at`, a button of `was` that its press took away: from the memory's
    /// to the last row, from one over the list to another there, else to the first row.
    fn in_place_of(&self, at: Hit, was: &QuickSeen) -> Option<Hit> {
        let rows = 0..self.lines.len();
        if was.trim == Some(at) && self.trim != Some(at) {
            self.free(rows).next_back().and_then(|n| self.to_row(n))
        } else if was.tools.contains(&at) && !self.tools.contains(&at) {
            self.tools.first().copied().or_else(|| self.free(rows).next().and_then(|n| self.to_row(n)))
        } else {
            None
        }
    }
}

thread_local! {
    static QUICK_SEEN: RefCell<QuickSeen> = RefCell::new(QuickSeen::default());
}

/// Where the arrow `key` goes on the Quick setup from `from` (the keyboard, and a controller,
/// whose buttons come as keys), `regions` being what is there to press: up and down from row to
/// row, none left out, whatever stands nearest; left and right along a row's control. The list
/// scrolls to the row, and past the last one to the memory's bar where that is there. `None` where
/// the window's own way does: on every other place, too.
pub(super) fn quick_key(from: Option<Hit>, key: u16, regions: &[kit::Region]) -> Option<Hit> {
    let from = from?;
    QUICK_SEEN.with_borrow(|seen| {
        // (My profiles has a `Pick` for each profile too.)
        if seen.lines.is_empty() {
            return None;
        }
        let to_row = |n: usize| seen.to_row(n);
        let rows = seen.lines.len();
        if Some(from) == seen.trim && key == VK_UP {
            return seen.free(0..rows).next_back().and_then(to_row);
        }
        let end = seen.tall - seen.room;
        let to_end = || {
            if seen.trim.is_none() && seen.offset >= end {
                return None;
            }
            if seen.offset < end {
                kit::scroll_to(ROWS, end);
            }
            // (No button, no place to stand on: the bar comes into sight, the keys stay.)
            seen.trim.or(Some(from))
        };
        let found = seen.lines.iter().enumerate().find_map(|(n, line)| line.hits.iter().position(|&hit| hit == from).map(|at| (n, at)));
        let Some((n, at)) = found else {
            // From the presets to what can be done with them, then to the first row.
            let action = |hit: Hit| if let Hit::Own(Own::Hub(hub::Action::Profile(a))) = hit { Some(a) } else { None };
            let tool = |hit: Hit| matches!(action(hit), Some(Action::Undo | Action::Use(_) | Action::Create | Action::Save));
            if key != VK_DOWN || !(tool(from) || matches!(action(from), Some(Action::Pick(_)))) {
                return None;
            }
            let tools = regions.iter().filter(|r| !tool(from) && tool(r.hit)).min_by_key(|r| r.at[0]);
            return tools.map(|r| r.hit).or_else(|| seen.free(0..rows).next().and_then(to_row));
        };
        let line = &seen.lines[n];
        match key {
            VK_UP => seen.free(0..n).next_back().and_then(to_row),
            VK_DOWN => seen.free(n + 1..rows).next().map_or_else(to_end, to_row),
            VK_RIGHT => line.hits.get(at + 1).copied().or(Some(from)),
            VK_LEFT if at > 0 => Some(line.hits[at - 1]),
            // (Out of the list on the left: the places.)
            VK_LEFT => Some(Hit::Own(Own::SubTab(Tab::Start))),
            _ => None,
        }
    })
}

/// What a quick setting between two arrows says for each of its values `labels`, and how wide it is
/// then. What stands in brackets after the names goes where the widest is wider than `most`: for
/// all of them or for none, so that no two values of a row read differently.
pub(super) fn quick_words<'v>(ui: &Ui, labels: &[&'v str], most: i32) -> (Vec<&'v str>, i32) {
    // (The two arrows, and the room round the text: `Ui::stepper`.)
    let wide = |all: &[&str]| all.iter().map(|v| ui.c.text_width(v, 13, 600)).max().unwrap_or(0) + 2 * (CHOICE_H - 6) + 18;
    let whole = wide(labels);
    if whole <= most {
        return (labels.to_vec(), whole);
    }
    let short: Vec<&str> = labels.iter().map(|v| v.split(['(', '\u{ff08}']).next().unwrap_or(v).trim_end()).collect();
    let w = wide(&short);
    (short, w)
}

/// The quick settings (2026-12-28): one list from top to bottom, a row each, its name on the left and
/// its control on the right: a switch, else its values side by side where they fit, else one
/// between two arrows, each as wide as it needs. The same settings as on their own pages. `was`
/// is the list as last drawn, `mine` those of [`QUICK`] there are. Returns its height.
fn quick(ui: &mut Ui, s: &State, [x, y, w]: [i32; 3], mine: &[Id], was: &[QuickLine], enabled: bool) -> i32 {
    const IN: i32 = 16;
    let c = &s.choices;
    let tall = mine.len() as i32 * QUICK_H;
    ui.c.round_argb([x, y, w, tall], kit::RADIUS, kit::CARD_ARGB);
    ui.c.stroke_round_argb([x, y, w, tall], kit::RADIUS, 1.0, kit::CARD_EDGE_ARGB);
    let mut lines = Vec::with_capacity(mine.len());
    for (n, &id) in mine.iter().enumerate() {
        let cy = y + n as i32 * QUICK_H;
        if n > 0 && ui.visible(cy, 1) {
            ui.hairline(x + IN, cy, w - 2 * IN);
        }
        let on = can_change(s, id, enabled);
        let (all, chosen) = catalog::options(id, c);
        let labels: Vec<&str> = all.iter().map(String::as_str).collect();
        let name = catalog::label(id);
        let room = w - 2 * IN - ui.c.text_width(name, 14, 600) - 16;
        let pick = |n: usize| match id {
            Id::Row(what) if is_switch(id) => Hit::Own(Own::Toggle(what)),
            Id::Row(what) => Hit::Own(Own::Pick(what, n as u8)),
            _ => Hit::Own(own(Action::Choose(id, n as u16))),
        };
        let beside = ui.segmented_w(&labels);
        let place = |cw: i32, ch: i32| [x + w - IN - cw, cy + (QUICK_H - ch) / 2, cw, ch];
        let taken;
        let mut line = QuickLine { id, hits: Vec::new(), chosen: None };
        if labels == [t("launcher.value.off"), t("launcher.value.on")] {
            taken = SWITCH_W;
            line.hits = vec![pick(1 - chosen.min(1))];
            ui.switch(place(SWITCH_W, SWITCH_H), chosen == 1, on, line.hits[0]);
        } else if beside <= room.min(QUICK_SIDE_W) {
            taken = beside;
            let at = place(beside, CHOICE_H);
            line.hits = (0..labels.len()).map(pick).collect();
            line.chosen = Some(chosen);
            ui.segmented(at, &labels, chosen, on && labels.len() > 1, pick);
            // (The value it has is no place to click, but one the keys can stand on.)
            if on && controls::focused() == Some(pick(chosen)) && ui.visible(at[1], at[3]) {
                ui.hit_round(ui.segments(at, &labels)[chosen], pick(chosen));
            }
        } else {
            let count = all.len().max(1);
            let (back, fwd) = match id {
                Id::Row(what) => (Hit::Own(Own::Step(what, true)), Hit::Own(Own::Step(what, false))),
                _ => (pick((chosen + count - 1) % count), pick((chosen + 1) % count)),
            };
            let most = room.clamp(QUICK_STEP_W, QUICK_SIDE_W);
            let (said, wide) = quick_words(ui, &labels, most);
            taken = wide.clamp(QUICK_STEP_W, most);
            let at = place(taken, CHOICE_H);
            line.hits = vec![back, fwd];
            ui.stepper(at, said.get(chosen).copied().unwrap_or_default(), on, back, fwd);
            if on && ui.visible(at[1], at[3]) {
                ui.hit([at[0] + CHOICE_H, at[1], at[2] - 2 * CHOICE_H, at[3]], fwd);
            }
        }
        if ui.visible(cy, QUICK_H) {
            ui.c.text(name, [x + IN, cy, w - 2 * IN - taken - 8, QUICK_H], 14, 600, if on { INK } else { FAINT }, LINE);
        }
        if !on || labels.len() < 2 {
            line.hits.clear();
        } else if line.chosen.is_none()
            && let Some(before) = was.iter().find(|l| l.id == id && l.hits != line.hits)
            && let Some(at) = before.hits.iter().position(|&hit| controls::focused() == Some(hit))
            && let Some(&now) = line.hits.get(at)
        {
            // (What a press does changes with the value: the keys stay on the part pressed.)
            controls::focus(now);
        }
        lines.push(line);
    }
    QUICK_SEEN.with_borrow_mut(|seen| seen.lines = lines);
    tall
}

/// The Quick setup (2026-12-25): the five presets across the top, and under them the settings
/// everyone uses in one list ([`quick`], 2026-12-28), in the page's middle. Every setting stands on
/// its own page too. Between the two only what there is to do: a changed preset put back or its
/// changes kept, and Undo; at the list's end the video memory where the settings ask for more than
/// there is. Where not all of it fits the list alone scrolls, by the wheel anywhere on the page, and
/// opens with whole rows. `drop` is how far it has still to come up as it opens.
fn start(ui: &mut Ui, s: &State, [x, y, w, h]: Rect, drop: i32, was: &QuickSeen, enabled: bool) {
    let c = &s.choices;
    let head = 4 + profiles::cards(ui, c, [x, y + drop, w], enabled);
    let title = t("launcher.settings.quick");
    ui.c.text(title, [x, y + head + drop, w, profiles::TOOLS_H], 17, 700, INK, LINE);
    let title_w = ui.c.text_width(title, 17, 700) + 18;
    let tools = profiles::tools(ui, c, [x + title_w, y + head + drop, w - title_w], enabled);

    let above = head + profiles::TOOLS_H + 3;
    let there = entries_in(View::All, c);
    let mine: Vec<Id> = QUICK.into_iter().filter(|id| there.iter().any(|e| e.id == *id)).collect();
    let mut room = h - above;
    if room < mine.len() as i32 * QUICK_H {
        // (No row cut in two.)
        room = (room / QUICK_H).max(1) * QUICK_H;
    }
    let view = [x - 12, y + above, w + 28, room];
    ui.wheel_too([x - 12, y, w + 28, h], ROWS);
    let top = ui.scroll_begin(ROWS, view);
    let lw = w.min(QUICK_W);
    let lx = x + (w - lw) / 2;
    let mut tall = quick(ui, s, [lx, top + drop, lw], &mine, &was.lines, enabled);
    let mut trim = None;
    if let Some(card) = card_mb(s).filter(|&card| !super::super::memory::plan(c, card, 0).fits) {
        memory_bar(ui, s, [lx + 12, top + drop + tall + 14, lw - 24]);
        tall += 14 + MEMORY_H + 8;
        trim = super::super::memory::trim(c, card).map(|_| Hit::Own(own(Action::Trim)));
    }
    let to = QUICK_SEEN.with_borrow_mut(|seen| {
        (seen.offset, seen.room, seen.tall, seen.trim, seen.tools) = (view[1] - top, room, tall, trim, tools);
        controls::focused().and_then(|at| seen.in_place_of(at, was))
    });
    ui.scroll_end(tall);
    if let Some(to) = to {
        controls::focus(to);
        // (The place it stands on is there from the next paint on.)
        ui.keep_moving();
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
    let hint_w = if lit { 0 } else { ui.c.text_width(hint, 11, 600) + 12 };
    let inner = [at[0] + 38, at[1] + (at[3] - 20) / 2, at[2] - 38 - hint_w - 14, 20];
    let (shown, ink) = if lit { (query, INK) } else { (edit_hint(SEARCH), FAINT) };
    ui.c.text(shown, inner, EDIT_SIZE, 400, ink, DT_SINGLELINE);
    if !lit {
        let key = [at[0] + at[2] - hint_w - 8, at[1] + 9, hint_w, at[3] - 18];
        ui.c.stroke_round_argb(key, 5, 1.0, 0x2cffffff);
        ui.c.text(hint, key, 11, 600, DIM, LINE | windows_sys::Win32::Graphics::Gdi::DT_CENTER);
    }
    ui.hit(at, Own::Field(SEARCH));
    let mut edits = s.edits.get();
    edits[3] = Some(inner);
    s.edits.set(edits);
}

/// The page as the pictures show it: the search, the "changed" filter and
/// the setting explained.
#[cfg(test)]
pub(super) fn look_as(query: &str, changed_only: bool, at: Option<Id>) {
    LOOK.with_borrow_mut(|l| *l = Look { query: query.to_owned(), changed_only, at, sizes: at == Some(Id::Row(What::Output)), advanced: l.advanced });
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

/// The video memory bar, from the launcher's own budget ([`super::super::memory::plan`]:
/// what Windows gives a game, what the game needs at these choices, and the texture
/// budget that keeps it at 85%). Approximate, and it says so: the figures are rounded
/// from play logs, and other programs are not counted. Approximate; other programs are
/// not counted.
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
    let parts = [
        (t("launcher.ready.game"), game, with_alpha(0xb9a6d6, 0.9)),
        ("RT", rays, with_alpha(ORANGE, 1.0)),
        (t("launcher.rows.vram_frames"), generated, with_alpha(ROSE, 1.0)),
        (t("look.tab.textures"), textures, with_alpha(TEAL, 0.9)),
    ];
    ui.card([x - 12, y, w + 24, MEMORY_H]);
    let title = t("launcher.row.video_memory");
    ui.c.text(title, [x, y + 7, w / 2, 20], 13, 600, INK, LINE);
    let figure = tf("launcher.rows.vram_of", &[&gb(total), &gb(p.usable_mb)]);
    ui.c.text(&figure, [x + w / 2, y + 7, w / 2, 20], 12, 600, if p.fits { SUBTEXT } else { AMBER }, LINE | DT_RIGHT);
    let bar = [x, y + 30, w, 6];
    ui.c.round_argb(bar, 3, 0x16ffffff);
    let scale = p.usable_mb.max(total).max(1) as f64;
    // "Last run": the card memory the last run held at most, from its play log
    // (`session::peak`), as a pill by the title and a tick on the bar. Read after the
    // game ends, never during.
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
        // "Trim to fit": the fewest steps down that fit (`memory::trim`), undoable from
        // the preset bar.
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
    let row_h = ROW_H;
    let kind = catalog::kind(id);
    let what = if let Id::Row(what) = id { Some(what) } else { None };
    let sized = what == Some(What::Output) && cmac;
    let sizes = (sized && LOOK.with_borrow(|l| l.sizes)).then(|| output_sizes::Panel::of(ui, c, w - 24));
    let below = if kind == Kind::Overrides { 38 + 10 } else { sizes.as_ref().map_or(0, |p| p.h) };
    let total = row_h + below;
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
        Id::Mine(Mine::TuneNow) => Button::secondary(t("launcher.tune.go")),
        Id::Mine(Mine::LibraryReset) => Button::secondary(t("launcher.library.reset.button")),
        Id::Mine(Mine::TuneReset) => Button::secondary(t("launcher.tune.reset.button")),
        _ => Button::secondary(t("launcher.setup.extras.shortcut_button")),
    };
    let control_w = match kind {
        _ if switch => SWITCH_W,
        Kind::Step if side_by_side => ui.segmented_w(&labels).max(96),
        Kind::Step if drop_down::drops(id) => drop_down::control_w(ui, id, &all),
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
    ui.c.round_argb([x - 8, y + 10, 3, row_h - 20], 1, with_alpha(ROSE, chosen_now));

    let ctl = [x + w - 8 - control_w, y, control_w, row_h];
    if differs {
        ui.dot(x + 5, y + row_h / 2, Tone::Accent, false);
        // One way back, beside its control.
        const BACK: i32 = 28;
        let at = [ctl[0] - BACK - 8, y + (row_h - BACK) / 2, BACK, BACK];
        let hover = if on { ui.hit(at, own(Action::Reset(id))) } else { 0.0 };
        ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.05 + 0.12 * hover));
        ui.icon(Icon::Refresh, at, 12, if on { mix(0xff00_0000 | ROSE, 0xff00_0000 | INK, hover) & 0x00ff_ffff } else { FAINT });
    }
    let pick = |n: usize| match what {
        Some(what) => Hit::Own(Own::Pick(what, n as u8)),
        None => Hit::Own(own(Action::Choose(id, n as u16))),
    };
    // (The way back's place is kept: a name is not cut anew as it is changed.)
    let name = catalog::label(id);
    let room = ctl[0] - 44 - x - 16;
    let (name_y, name_h) = (y, row_h);
    let name_w = ui.c.text_width(name, 14, 600).min(if sized { room - 26 } else { room });
    if sized {
        // Its name opens every size there is under it.
        let at = [x + 8, y + 6, name_w + 38, row_h - 12];
        let hover = ui.hit(at, own(Action::Sizes));
        ui.c.round_argb(at, 8, with_alpha(0xffffff, 0.05 + 0.08 * hover));
        ui.icon(if sizes.is_some() { Icon::Up } else { Icon::Down }, [x + 20 + name_w, name_y, 20, name_h], 10, mix(0xff00_0000 | DIM, 0xff00_0000 | INK, hover) & 0x00ff_ffff);
    }
    ui.c.text(name, [x + 16, name_y, name_w + 2, name_h], 14, 600, if on || sized { INK } else { FAINT }, LINE);
    match (what, kind) {
        (Some(what), _) if switch => ui.switch(centred(ctl, SWITCH_W, SWITCH_H), is_on(id, c), on, Own::Toggle(what)),
        (None, _) if switch => ui.switch(centred(ctl, SWITCH_W, SWITCH_H), chosen == 1, on, own(Action::Choose(id, u16::from(chosen == 0)))),
        (_, Kind::Step) => {
            let place = centred(ctl, control_w, CHOICE_H);
            let count = all.len().max(1);
            if side_by_side {
                ui.segmented(place, &labels, chosen, on && labels.len() > 1, pick);
            } else if drop_down::drops(id) {
                drop_down::control(ui, place, id, &all, chosen, on);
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
                ui.c.text(note, [ctl[0], y, control_w - 122, row_h], 13, 400, if on { DIM } else { FAINT }, LINE | DT_RIGHT);
            }
            field(ui, s, 2, [ctl[0] + control_w - 110, y + (row_h - 36) / 2, 110, 36], on, view);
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
        (_, Kind::Overrides) => field(ui, s, 1, [x + 8, y + row_h - 2, w - 16, 38], true, view),
        _ => {}
    }
    if let Some(sizes) = &sizes {
        sizes.draw(ui, c, [x + 16, y + row_h + 4, w - 24], on);
    }
    ui.hairline(x + 16, y + total - 1, w - 24);
    total
}

/// What the setting `of` does, in full, in the card at `[x, y, w, h]`: its
/// name, its value now, its help, what that value does, and what else there is
/// to know of it; found by a search or the filter, where it stands too. It scrolls where it is longer than the
/// card.
fn about(ui: &mut Ui, s: &State, of: Option<&Entry>, cmac: bool, found: bool, [x, y, w, h]: Rect) {
    ui.card([x, y, w, h]);
    let Some(e) = of else { return };
    let (c, id) = (&s.choices, e.id);
    let what = if let Id::Row(what) = id { Some(what) } else { None };

    let mut parts: Vec<(String, i32, i32, u32, i32)> = Vec::new();
    let tab = Tab::ALL.into_iter().find(|&tab| groups_of(tab).contains(&e.group)).map_or("", |tab| t(tab.name()));
    let under = t(catalog::heading(e).1);
    if found {
        parts.push((if tab == under { tab.to_owned() } else { format!("{tab}  \u{b7}  {under}") }, 12, 600, DIM, 6));
    }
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
    // (In the low strip under the settings the name and the value share a line, and the help
    // follows at once.)
    let strip = h < 160;
    let cost = catalog::cost(id);
    if strip {
        let name = catalog::label(id);
        parts.push((if value.is_empty() { name.to_owned() } else { format!("{name}: {}", value.lines().next().unwrap_or("")) }, 15, 700, INK, 5));
    } else {
        parts.push((catalog::label(id).to_owned(), 18, 700, INK, 4));
        parts.push((value, 14, 600, ROSE, if cost.is_some() { 4 } else { 12 }));
        parts.push((cost.map_or("", t).to_owned(), 13, 600, TEAL, 12));
    }
    let mut help = what.map_or_else(|| catalog::help(id).to_owned(), |what| help_text(what, cmac));
    // What the next start passes, with the launch overrides
    // (2026-12-07, plan UI-11: it stood under Play's help).
    if what == Some(What::Overrides) {
        let passed = passes(c);
        if !passed.is_empty() {
            help = format!("{help}\n\n{passed}");
        }
    }
    parts.push((help, if strip { 13 } else { 14 }, 400, SUBTEXT, if strip { 6 } else { 12 }));
    if strip {
        parts.push((cost.map_or("", t).to_owned(), 13, 600, TEAL, 8));
    }
    if let Some(why) = catalog::why(id, c) {
        parts.push((why, 13, 600, mix(0xff00_0000 | ROSE, 0xff00_0000 | SUBTEXT, 0.35) & 0x00ff_ffff, 14));
    }
    // (Its own name and what it shares with the game's menu are for who has every setting shown.)
    let plain = view_now() == View::Main;
    let known = [t("launcher.meta.advanced"), t("launcher.meta.in_game_sync")];
    for (name, value, ink) in what.map(|what| more(s, what, cmac)).unwrap_or_default().into_iter().filter(|(name, ..)| !(plain && known.contains(name))) {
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
        assert!(!p.contains(&What::PerfOverlay) && graphics(&nvidia).contains(&What::PerfOverlay));
        assert!(!p.contains(&What::Shaders) && !p.contains(&What::Prepare) && !p.contains(&What::Fast));
        assert!(!rows(Tab::Advanced, &other).contains(&What::DlssFiles));
        for c in [&nvidia, &amd, &other] {
            // (The opening's two switches went with it, 2026-12-28.)
            assert!(rows(Tab::Launcher, c).is_empty());
        }
    }

    /// The Quick setup's settings are there on every card, each a choice of two or more with its
    /// value among them (2026-12-28); a press of a value is that setting's own.
    #[test]
    fn the_quick_settings_are_everyones() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            let there = entries_in(View::All, &c);
            for id in QUICK {
                assert!(there.iter().any(|e| e.id == id), "{maker:?}: {id:?} is not there");
                let (all, chosen) = catalog::options(id, &c);
                assert!(all.len() >= 2 && chosen < all.len(), "{maker:?}: {id:?} has {} values, {chosen} chosen", all.len());
            }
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

    /// 2026-12-25: every setting can be changed, Potato in use or not. The main view holds a game's own graphics menu (the
    /// screen, the upscaler, frame generation, ray tracing, quality and distances) and every
    /// setting that is no graphics setting; "Show all" every setting there is; and neither goes
    /// by the preset in use.
    #[test]
    fn every_setting_can_be_reached_whatever_the_preset() {
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            let c = Choices { maker, ..Choices::default() };
            let all = catalog::entries(&c, true);
            let ids = |view: View| all.iter().filter(|e| shows(view, e)).map(|e| e.id).collect::<Vec<_>>();
            let (main, every) = (ids(View::Main), ids(View::All));
            assert_eq!(every.len(), all.len());
            for e in all.iter().filter(|e| catalog::NOT_GRAPHICS.contains(&e.group)) {
                assert!(main.contains(&e.id), "{maker:?} {:?}", e.id);
            }
            let latency = if maker == Maker::NvidiaRtx { What::Reflex } else { What::AntiLag };
            for id in [
                Id::Row(What::Output),
                Id::Row(What::Cap),
                Id::Row(What::Fsr),
                Id::Row(What::FsrVersion),
                Id::Row(What::FramegenLevel),
                Id::Row(What::RayTracing),
                Id::Row(What::Draw),
                Id::Row(What::Sharpen),
                Id::Row(What::Console),
                Id::Row(latency),
                Id::Key("CMAC_TEXTURE_DETAIL"),
                Id::Key("CMAC_CROWD_DENSITY"),
                Id::Key("CMAC_VSYNC"),
                Id::Ini("directional_shadow_quality"),
            ] {
                assert!(main.contains(&id), "{maker:?}: {id:?}");
            }
            // The expert ones with every setting alone.
            // (The Adaptive Engine on a Radeon card alone.)
            for group in [Group::Adaptive, Group::Advanced, Group::Experimental] {
                let there = group != Group::Adaptive || maker == Maker::Amd;
                assert_eq!(all.iter().any(|e| e.group == group && !main.contains(&e.id)), there, "{maker:?} {group:?}");
            }
            // Each main setting stands under the group whose tab holds its section.
            for e in entries_in(View::Main, &c) {
                if let Some(((section, _), _)) = catalog::custom_place(e.id) {
                    assert_eq!(e.group, catalog::custom_group(section), "{maker:?} {:?}", e.id);
                }
                assert!(tabs_of(View::Main).iter().any(|&tab| groups_of(tab).contains(&e.group)), "{maker:?} {:?}: on no tab", e.id);
            }
        }
        // What a search finds stands under the name its tab has in the list.
        for tab in Tab::ALL {
            if let [group] = groups_of(tab) {
                assert_eq!(t(found_under(*group)), t(tab.name()), "{group:?}");
            }
        }
        assert_eq!(found_under(Group::Experimental), Group::Experimental.name());
        // Each of the main ones is a setting there is, and each section has one name.
        let every: Vec<Id> = [Maker::NvidiaRtx, Maker::Amd].into_iter().flat_map(|maker| catalog::entries(&Choices { maker, ..Choices::default() }, true)).map(|e| e.id).collect();
        let mut names = std::collections::HashMap::new();
        for e in catalog::entries(&Choices { maker: Maker::NvidiaRtx, ..Choices::default() }, true) {
            if let Some(((section, _), name)) = catalog::custom_place(e.id) {
                assert_eq!(*names.entry(section).or_insert(name), name, "{section}");
                assert!(!t(name).is_empty() && t(name) != name, "{name}: no text");
            }
            if let Some(cost) = catalog::cost(e.id) {
                assert!(t(cost) != cost, "{cost}: no text");
            }
        }
        for (id, ..) in catalog::custom_menu() {
            assert!(every.contains(id), "{id:?}: no such setting");
        }
        assert_eq!(tabs_of(View::Main), &[Tab::Start, Tab::Profiles, Tab::Quality, Tab::Upscaling, Tab::Display, Tab::Game, Tab::Controller, Tab::Launcher]);
        assert_eq!((tab_in(View::Main, Tab::Upscaling), tab_in(View::Main, Tab::Advanced), tab_in(View::All, Tab::Advanced)), (Tab::Upscaling, Tab::Start, Tab::Advanced));
        // The button that shows every setting, and a preset picked beside it changes no view.
        LOOK.with_borrow_mut(|l| *l = Look::default());
        for index in [Some(profiles::CUSTOM), Some(profiles::POTATO), Some(profiles::HIGH), None] {
            profiles::use_for_test(index, None);
            assert_eq!(view_now(), View::Main);
            assert!(page_act(Action::Advanced));
            assert_eq!(view_now(), View::All);
            assert!(page_act(Action::Advanced));
        }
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

    /// Reset all puts back the defaults while keeping the game's place and what
    /// else Extra holds.
    #[test]
    fn reset_puts_back_the_defaults() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        // (The search's places, 2026-12-22: every one is found by its own
        // name, the Settings page is not among them, and nothing typed or
        // nothing like it finds none.)
        for (name, _, hit) in places() {
            assert!(hit != Hit::Own(Own::Nav(Page::Settings)) && places_found(name).iter().any(|found| found.2 == hit), "{name}");
        }
        assert!(places_found("").is_empty() && places_found("  ").is_empty() && places_found("qqqq zzzz").is_empty());
        assert!(places().len() >= 10 && places_found("a").len() <= 6);
        assert!(!page_act(Action::Create), "the profiles' own");
        typed("  vsync ");
        assert_eq!(LOOK.with_borrow(|l| l.query.clone()), "vsync");
        typed("");

        let mut c = Choices { maker: Maker::NvidiaRtx, exe: "x.exe".into(), extra: "MUD_KEEP=1".into(), ..Choices::default() };
        let d = catalog::defaults(&c);
        catalog::set(Id::Row(What::Borderless), 0, &mut c);
        catalog::set(Id::Key("CMAC_VSYNC"), 1, &mut c);
        catalog::set(Id::Ini("water_reflection_quality"), 1, &mut c);
        assert!(changed(Id::Row(What::Borderless), &c, &d, None) && changed(Id::Key("CMAC_VSYNC"), &c, &d, None));
        let mut quality = c.clone();
        reset(&mut quality, Some(Group::Display)).unwrap();
        assert!(!changed(Id::Row(What::Borderless), &quality, &d, None) && !changed(Id::Key("CMAC_VSYNC"), &quality, &d, None));
        assert!(changed(Id::Ini("water_reflection_quality"), &quality, &d, None), "another group's stays");
        // (2026-12-24: a group's Reset puts back only what the page shows under it: an
        // Experimental level, shown with every setting alone, stays.)
        profiles::use_for_test(Some(profiles::CUSTOM), None);
        assert_eq!(view_now(), View::Main);
        reset(&mut quality, Some(Group::Experimental)).unwrap();
        assert!(changed(Id::Ini("water_reflection_quality"), &quality, &d, None), "not shown: kept");
        // (The launcher's own behaviours are files of the PC: not reset
        // here, Launcher's group is left alone.)
        LOOK.with_borrow_mut(|l| l.advanced = true);
        reset(&mut quality, Some(Group::Experimental)).unwrap();
        assert!(!changed(Id::Ini("water_reflection_quality"), &quality, &d, None));
        // Ray Reconstruction turned off by its one click comes back with its group, and
        // the click shows no change then (2026-12-23).
        let mut rays = Choices { exe: "x.exe".into(), ..Choices::default().for_maker(Maker::NvidiaRtx) };
        let d = catalog::defaults(&rays);
        let once = Id::Mine(Mine::BeerRr);
        assert!(!changed(once, &rays, &d, None));
        catalog::set(once, 0, &mut rays);
        assert!(changed(once, &rays, &d, None));
        reset(&mut rays, Some(Group::Quality)).unwrap();
        assert!(!changed(once, &rays, &d, None) && rays.before_beer.is_empty(), "{}", rays.extra);
        assert_eq!(quality.exe, "x.exe");
        assert!(quality.extra.contains("MUD_KEEP=1") && !quality.extra.contains("ini.water_reflection_quality"), "{}", quality.extra);
        LOOK.with_borrow_mut(|l| l.advanced = false);
        profiles::use_for_test(None, None);
    }

    /// 2026-12-25: in a preset every setting rests at the preset's own: none is changed as it is
    /// picked, each changed one is said to be, and Reset (one group's, or all) puts back the
    /// preset's, never this PC's defaults over it. The same with a saved profile in use.
    #[test]
    fn a_presets_settings_rest_at_the_presets_own() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            for n in 0..=profiles::CUSTOM {
                let mut c = catalog::own_defaults(&Choices { maker, ..Choices::default() });
                (c.exe, c.extra) = ("x.exe".into(), format!("{}; MUD_KEEP=1", c.extra));
                profiles::preset(&mut c, if n == profiles::CUSTOM { profiles::HIGH } else { n });
                let saved = c.clone();
                if n == profiles::CUSTOM {
                    c.draw = 1;
                    let saved = c.clone();
                    profiles::use_for_test(None, Some((&saved, "Mine")));
                } else {
                    profiles::use_for_test(Some(n), None);
                }
                let saved = if n == profiles::CUSTOM { c.clone() } else { saved };
                let d = catalog::defaults(&c);
                let rest = profiles::rest(&c, &catalog::own_defaults(&c));
                assert!(rest.is_some(), "{maker:?} {n}");
                let is_changed = |id: Id, c: &Choices| changed(id, c, &d, rest.as_ref());
                let main = entries_in(View::Main, &c);
                let at_first: Vec<Id> = catalog::entries(&c, true).iter().map(|e| e.id).filter(|&id| is_changed(id, &c)).collect();
                // (A saved profile keeps neither Ray Reconstruction nor the rays' own quality: they are
                // this PC's with it, as they were.)
                let at_first: Vec<Id> = at_first.into_iter().filter(|id| n < profiles::CUSTOM || !matches!(id, Id::Mine(Mine::BeerRr) | Id::Ini("ray_reconstruction") | Id::Key("CMAC_RT_QUALITY"))).collect();
                assert!(at_first.is_empty(), "{maker:?} {n}: {at_first:?} changed as it is picked");
                // One of each tab changed: said, and back with its group.
                for id in [Id::Row(What::Fsr), Id::Row(What::RayTracing), Id::Row(What::Borderless), Id::Key("CMAC_CROWD_DENSITY"), Id::Ini("directional_shadow_quality")] {
                    let (count, at) = (catalog::options(id, &c).0.len(), catalog::options(id, &c).1);
                    let mut mine = c.clone();
                    catalog::set(id, (at + 1) % count, &mut mine);
                    assert!(is_changed(id, &mine), "{maker:?} {n}: {id:?}");
                    let group = main.iter().find(|e| e.id == id).unwrap().group;
                    reset(&mut mine, Some(group)).unwrap();
                    assert_eq!(catalog::options(id, &mine).1, at, "{maker:?} {n}: {id:?} back");
                    let still: Vec<Id> = catalog::entries(&mine, true).iter().map(|e| e.id).filter(|&id| is_changed(id, &mine)).collect();
                    assert!(!profiles::in_use_now(&mine).1, "{maker:?} {n}: {id:?}: the preset again, but for {still:?}: {} was {}", mine.extra, c.extra);
                }
                // All of it back at once: the preset, the game's place and what else Extra holds.
                let mut mine = c.clone();
                (mine.fsr, mine.draw, mine.ray_tracing, mine.borderless) = (0, 3, !c.ray_tracing, !c.borderless);
                assert!(profiles::in_use_now(&mine).1);
                reset(&mut mine, None).unwrap();
                assert!(!profiles::in_use_now(&mine).1, "{maker:?} {n}");
                assert_eq!((mine.fsr, mine.draw, mine.ray_tracing), (saved.fsr, saved.draw, saved.ray_tracing), "{maker:?} {n}");
                assert!(mine.exe == "x.exe" && mine.extra.contains("MUD_KEEP=1"), "{}", mine.extra);
            }
        }
        // Custom: the settings rest at this PC's defaults.
        profiles::use_for_test(Some(profiles::CUSTOM), None);
        let c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(profiles::rest(&c, &catalog::own_defaults(&c)).is_none());
        profiles::use_for_test(None, None);
    }

    /// 2026-12-31: the picture's effects stay as the player has them at a group's Reset and at Reset
    /// all, in every preset and in Custom, and hold up neither; a saved profile in use takes back
    /// those it carries.
    #[test]
    fn a_reset_leaves_the_effects_to_the_player() {
        // (Every setting shown: the dark edges stand only there.)
        LOOK.with_borrow_mut(|l| *l = Look { advanced: true, ..Look::default() });
        let effects = ["CMAC_MOTION_BLUR", "CMAC_DEPTH_OF_FIELD", "CMAC_HEAT_HAZE", "CMAC_AIM_VIGNETTE", "CMAC_DARK_EDGES"].map(Id::Key);
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            for n in 0..=profiles::CUSTOM {
                let mut c = catalog::own_defaults(&Choices { maker, ..Choices::default() });
                profiles::preset(&mut c, n.min(profiles::ULTRA));
                let d = catalog::defaults(&c);
                let rest = catalog::own_defaults(&c);
                let off = |c: &Choices| effects.iter().filter(|&&id| catalog::options(id, c).1 == 0).count();
                assert!(effects.iter().all(|&id| catalog::is_effect(id) && !changed(id, &c, &d, Some(&rest))), "{maker:?} {n}");
                let mut mine = c.clone();
                for id in effects {
                    catalog::set(id, 0, &mut mine);
                    assert!(changed(id, &mine, &d, Some(&rest)), "{maker:?} {n}: {id:?}, its own row says it");
                }
                mine.draw = 3;
                for group in [Some(Group::Quality), None] {
                    let what = format!("{maker:?} {n} {group:?}");
                    profiles::use_for_test(Some(n), None);
                    let mut now = mine.clone();
                    reset(&mut now, group).unwrap();
                    assert_eq!(off(&now), effects.len(), "{what}");
                    assert_ne!(now.draw, 3, "{what}");
                    if n < profiles::CUSTOM {
                        assert_eq!((now.draw, profiles::in_use_now(&now).1), (c.draw, false), "{what}: the preset again");
                    }
                    // The same with a saved profile of the settings before.
                    profiles::use_for_test(None, Some((&c, "Mine")));
                    let mut now = mine.clone();
                    reset(&mut now, group).unwrap();
                    assert_eq!((off(&now), now.draw, profiles::in_use_now(&now).1), (0, c.draw, false), "{what}: saved");
                }
            }
        }
        profiles::use_for_test(None, None);
        LOOK.with_borrow_mut(|l| *l = Look::default());
    }

    /// 2026-12-30: Best picture's levels stand over a graphics preset that takes them off as it is
    /// picked. A Reset of that row's group puts the row back and leaves the levels of the other
    /// groups, the player's own there too, whether another graphics preset was picked or none.
    #[test]
    fn a_groups_reset_leaves_best_pictures_other_levels() {
        LOOK.with_borrow_mut(|l| *l = Look::default());
        profiles::use_for_test(Some(profiles::ULTRA), None);
        let (row, own) = (Id::Row(What::MediumGraphics), Id::Ini("terrain_quality"));
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            let mut c = catalog::own_defaults(&Choices { maker, ..Choices::default() });
            profiles::preset(&mut c, profiles::ULTRA);
            let (names, at) = catalog::options(row, &c);
            for other in 0..names.len() {
                for mine in [false, true] {
                    let what = format!("{maker:?} {} own={mine}", names[other]);
                    let mut now = c.clone();
                    if mine {
                        catalog::set(own, 0, &mut now);
                    }
                    if other != at {
                        catalog::set(row, other, &mut now);
                    }
                    reset(&mut now, Some(Group::Quality)).unwrap();
                    let (d, rest) = (catalog::defaults(&now), profiles::rest(&now, &catalog::own_defaults(&now)));
                    let still: Vec<Id> = catalog::entries(&now, true).iter().map(|e| e.id).filter(|&id| changed(id, &now, &d, rest.as_ref())).collect();
                    assert_eq!(still, if mine { vec![own] } else { vec![] }, "{what}");
                    assert_eq!(profiles::in_use_now(&now).1, mine, "{what}");
                }
            }
        }
        profiles::use_for_test(None, None);
    }

    /// What the page keeps between its paints ([`known`]) is what it would work out anew: what a
    /// search finds, for every word of every setting, pieces and pairs of them, and what is said
    /// to be changed. After the choices, F1's file, the profile in use, a saved one or the
    /// language changed too.
    #[test]
    fn a_search_finds_the_same_over_what_the_page_keeps() {
        let home = f1_files_for_test();
        super::super::super::cmac::F1_FOR_TEST.set(Some(home.path().to_owned()));
        let anew = |c: &Choices, every: &[Entry]| -> (Vec<bool>, Vec<String>) {
            let (d, rest) = (catalog::defaults(c), profiles::rest(c, &catalog::own_defaults(c)));
            (every.iter().map(|e| changed(e.id, c, &d, rest.as_ref())).collect(), every.iter().map(|e| catalog::haystack(e, c)).collect())
        };
        // As the page asks for it, twice: worked out, then kept.
        let check = |c: &Choices, what: &str| {
            let every = entries_in(View::All, c);
            let (differs, words) = anew(c, &every);
            for time in ["worked out", "kept"] {
                let (kept_differs, kept_words) = known(&every, c, true, 1.0, true);
                assert!(kept_differs == differs, "{what}: {time}: what is changed");
                assert!(*kept_words == words[..], "{what}: {time}: the words");
            }
            differs.iter().filter(|&&d| d).count()
        };
        let mut searches = 0;
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            profiles::use_for_test(None, None);
            let c = Choices::default().for_maker(maker);
            check(&c, "the defaults");
            // Every word there is, its first letters, and it with the next one.
            let every = entries_in(View::All, &c);
            let old: Vec<String> = every.iter().map(|e| catalog::haystack(e, &c)).collect();
            let kept = known(&every, &c, true, 1.0, true).1;
            let all: Vec<&str> = old.iter().flat_map(|w| w.split_whitespace()).collect();
            let mut queries: std::collections::BTreeSet<String> = all.iter().map(|w| (*w).to_owned()).collect();
            queries.extend(all.iter().flat_map(|w| [1, 2, 3].map(|n| w.chars().take(n).collect::<String>())));
            queries.extend(all.windows(2).map(|w| w.join(" ")));
            queries.extend(["zzqq", "SHADOW", "  fps   cap "].map(str::to_owned));
            for query in &queries {
                let terms = catalog::terms(query);
                let found = |words: &[String]| -> Vec<usize> { (0..every.len()).filter(|&n| catalog::matches(&words[n], &terms)).collect() };
                assert_eq!(found(&kept), found(&old), "{maker:?}: {query:?}");
            }
            searches += queries.len();
            // The choices changed, one after the other.
            let mut c = c;
            let was = check(&c, "before");
            catalog::set(Id::Key("CMAC_MOTION_BLUR"), 1, &mut c);
            c.borderless = !c.borderless;
            assert_ne!(check(&c, "two rows changed"), was, "{maker:?}");
            // A preset in use, then a saved profile, then another of the same name.
            profiles::use_for_test(Some(profiles::HIGH), None);
            check(&c, "a preset in use");
            profiles::use_for_test(None, Some((&c, "Mine")));
            check(&c, "a saved profile in use");
            let other = Choices { draw: 3, fsr: 0, ..c.clone() };
            profiles::use_for_test(None, Some((&other, "Mine")));
            check(&c, "the profile saved over");
            profiles::use_for_test(None, None);
            // F1's file changed in the game.
            let file = home.path().join("cmac").join("data").join("T").join("settings.ini");
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::write(&file, text.replace("water_quality = low", "water_quality = ultra").replace("gamma = ", "gamma = 9")).unwrap();
            check(&c, "F1's file changed");
            std::fs::write(&file, text).unwrap();
            check(&c, "and back");
            // Another language, the page opened again, a long time: nothing kept is taken.
            for n in 0..3 {
                KNOWN.with_borrow_mut(|k| {
                    let k = k.as_mut().unwrap();
                    (k.differs, k.words) = (vec![true; k.ids.len()], vec![String::new(); k.ids.len()].into());
                    match n {
                        0 => k.language += 1,
                        1 => k.came = 2.0,
                        _ => k.at -= KNOWN_FOR * 2,
                    }
                });
                check(&c, "kept from before");
            }
        }
        assert!(searches > 3000, "{searches} searches");
        super::super::super::cmac::F1_FOR_TEST.set(None);
        KNOWN.set(None);
    }
}