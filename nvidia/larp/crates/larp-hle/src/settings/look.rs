//! The settings menu's new look, as Darner's F1 menu draws it: the whole
//! picture in a plum gradient, the tabs along the top, the rows of the tab
//! on the left and what the row picked does on the right. The rows, their
//! values and what changing them does are the menu's (`super::menu`); this
//! file says which tab and section a row is in and how it all looks.
//!
//! Painted on the processor with GDI (Bahnschrift and Verdana) into a
//! picture the size of the output only when something changes, and blended
//! over the game by each pixel's alpha (`larp_gpu::overlay`): the
//! background 20% see-through, the text and the controls solid. The layout
//! is that of a 1920 x 1080 reference, scaled and kept in a 16:9 area in
//! the middle. M switches to the classic panel; if the picture cannot be
//! painted the classic panel is shown instead.

use std::sync::Arc;

use larp_game::settings::{Page, When};

use crate::title_cheats::{self, CHEAT_VEHICLES, Cheat};

use crate::modules::gameinput::mouse;

use super::State;
// The view, painter and canvas moved to the shared menu crate on 2026-12-07
// (plan UI-1), so Mudskipper's menu can draw the same picture.
use mudskipper_menu::paint::paint;
use mudskipper_menu::rows;
use mudskipper_menu::view::{Control, Line, View, Words};
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

/// Where the cursor is in the new look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked (an index into the tab's rows).
    row: Vec<usize>,
    /// Asking whether to reset the tab's options to their defaults.
    ask_reset: bool,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
    /// The Cheats tab's hour and vehicle picked.
    hour: u8,
    vehicle: u8,
}

/// The Cheats tab's rows (`Item::Cheat`), Mudskipper's Cheats tab's order.
const CHEAT_ROWS: [Cheat; 10] = [
    Cheat::GodMode(false),
    Cheat::Heal,
    Cheat::AddCash,
    Cheat::ClearWanted,
    Cheat::WantedUp,
    Cheat::WantedDown,
    Cheat::RepairVehicle,
    Cheat::NextWeather,
    Cheat::SetHour(0),
    Cheat::SpawnVehicle(0),
];

/// The Cheats tab's sections: title and rows (indices into [`CHEAT_ROWS`]).
const CHEAT_SECTIONS: [(&str, &[usize]); 4] = [
    ("look.section.player", &[0, 1, 2]),
    ("look.section.wanted", &[3, 4, 5]),
    ("look.section.world", &[6, 7, 8]),
    ("look.section.spawn", &[9]),
];

/// Mudskipper's Tools buttons on larp (2026-12-07, the user's word:
/// Mudskipper's F1 menu items ported into larp's menu, one menu on both
/// engines): the row's key, as Mudskipper's (`menu.tool.<key>.*` words, shared
/// by both engines' catalog), in Mudskipper's Tools tab's order.
const TOOL_ROWS: [&str; 4] = ["counters", "vram", "recording", "pipelines"];

/// The Tools tab's sections from Mudskipper's (indices into [`TOOL_ROWS`]),
/// before the tab's own rows.
const TOOL_SECTIONS: [(&str, &[usize]); 3] =
    [("menu.section.telemetry", &[0, 1]), ("menu.section.recording", &[2]), ("menu.section.caches", &[3])];

/// A Tools row's button: what pressing it does now.
fn tool_button(i: usize) -> &'static str {
    match TOOL_ROWS[i] {
        "recording" if larp_gpu::overlay::record::recording() => t("menu.tool.recording.stop"),
        "recording" => t("menu.tool.recording.start"),
        key => larp_core::i18n::text(match key {
            "counters" => "menu.tool.counters.button",
            "vram" => "menu.tool.vram.button",
            _ => "menu.tool.pipelines.button",
        }),
    }
}

/// Presses a Tools row's button: what it wrote, as the foot's note ("... —
/// written to log."), or none for the recording, whose corner mark shows it.
fn press_tool(i: usize) -> Option<String> {
    let label = t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned();
    let done = match TOOL_ROWS[i] {
        "recording" => {
            larp_gpu::overlay::record::toggle();
            return None;
        }
        "counters" => larp_gpu::menutools::log_counters(),
        "vram" => larp_gpu::menutools::log_video_memory(),
        _ => larp_gpu::menutools::save_pipelines(),
    };
    done.then(|| larp_core::i18n::format("menu.tool.written", &[&label]))
}

/// A cheat row's cheat with the value picked.
fn cheat_of(s: &State, i: usize) -> Cheat {
    match CHEAT_ROWS[i] {
        Cheat::SetHour(_) => Cheat::SetHour(s.menu.look.hour),
        Cheat::SpawnVehicle(_) => Cheat::SpawnVehicle(s.menu.look.vehicle),
        Cheat::GodMode(_) => Cheat::GodMode(crate::title_cheats::god_mode()),
        c => c,
    }
}

/// A row of a tab: an option (an index into the state's) or the menu's style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
    Style,
    Console,
    See,
    /// The size of the new look's text.
    Text,
    /// NVIDIA's shader heap.
    Heap,
    /// One of `super::extra::STARTS`.
    Start(usize),
    /// Writes every F10 setting to a shareable `.ini` (`super::share`).
    Export,
    /// Reads such a file, chosen in a dialog, and applies it.
    Import,
    /// Starts the game again (two presses).
    Restart,
    /// A cheat of the Cheats tab (an index into [`CHEAT_ROWS`]).
    Cheat(usize),
    /// A button of the Tools tab, Mudskipper's (an index into [`TOOL_ROWS`];
    /// 2026-12-07).
    Tool(usize),
    /// A figure of the Performance tab: its section and its row there
    /// (`super::perftab`). Only shown, never changed.
    Stat(usize, usize),
    /// Keyboard driving (takes effect after a restart).
    KeyboardDriving,
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

struct Tab {
    name: &'static str,
    sections: Vec<Section>,
    /// The Performance tab's figures, read with the tabs; empty for the others.
    stats: Vec<larp_gpu::overlay::perfpage::Section>,
}

// The places of the rows (larp's LAYOUT, UNTESTED_TABS and untested_tab) moved
// to the shared menu crate's row table on 2026-12-07 (plan UI-3), so both
// engines' menus place their rows by one table: `mudskipper_menu::rows`.

/// The tabs of the rows whose effect is not known yet.
const UNTESTED_TABS: [rows::Tab; 4] = [rows::Tab::Quality, rows::Tab::Shadows, rows::Tab::Textures, rows::Tab::Water];

/// The tabs with the options there are, every option in one of them, and
/// the Performance tab last.
fn tabs(s: &State) -> Vec<Tab> {
    let mut tabs = other_tabs(s);
    // Its figures are read only while it is the tab shown (the tab picked
    // is kept within the tabs, so a tab past the others is this one).
    let shown = s.menu.look.tab >= tabs.len();
    let stats = super::perftab::read(shown);
    let sections = super::perftab::counts(&stats)
        .into_iter()
        .enumerate()
        .map(|(i, n)| Section { title: stats[i].title, items: (0..n).map(|r| Item::Stat(i, r)).collect() })
        .collect();
    tabs.push(Tab { name: super::perftab::NAME, sections, stats });
    tabs
}

/// Whether the new look shows its Performance tab (the last tab).
pub(super) fn on_performance(s: &State) -> bool {
    !menu::classic(s) && !s.opts.is_empty() && s.menu.look.tab >= other_tabs(s).len()
}

/// The tabs of options and cheats, every option in one of them.
fn other_tabs(s: &State) -> Vec<Tab> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    let mut tabs: Vec<Tab> = rows::LAYOUT
        .iter()
        .map(|(tab, sections)| Tab {
            name: tab.key(),
            stats: Vec::new(),
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .filter_map(|&k| {
                            if k == "*style" {
                                return Some(Item::Style);
                            }
                            if k == "*see" {
                                return Some(Item::See);
                            }
                            if k == "*text" {
                                return Some(Item::Text);
                            }
                            if k == "*heap" {
                                return Some(Item::Heap);
                            }
                            if k == "*restart" {
                                return Some(Item::Restart);
                            }
                            if k == "*export" {
                                return Some(Item::Export);
                            }
                            if k == "*import" {
                                return Some(Item::Import);
                            }
                            if k == "*keyboard_driving" {
                                return Some(Item::KeyboardDriving);
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start);
                            }
                            if k == "*console" {
                                return Some(Item::Console);
                            }
                            let o = find(k).filter(|&o| s.opts[o].def.page == Page::Picture)?;
                            placed[o] = true;
                            Some(Item::Opt(o))
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // Tested options this layout does not name: under "Other" in the first tab.
    let other: Vec<Item> = (0..s.opts.len())
        .filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture)
        .map(Item::Opt)
        .collect();
    tabs[0].sections.push(Section { title: rows::OTHER, items: other });
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if opt.def.page == Page::Untested {
            let at = UNTESTED_TABS.iter().position(|&t| t == rows::untested_tab(opt.def.key)).unwrap_or(0);
            untested[at].push(Item::Opt(o));
        }
    }
    for (tab, items) in UNTESTED_TABS.iter().zip(untested) {
        tabs.push(Tab { name: tab.key(), sections: vec![Section { title: rows::UNTESTED, items }], stats: Vec::new() });
    }
    // Mudskipper's Cheats tab, last; LARP_CHEATS=0 hides it (2026-12-07,
    // plan UI-7, as MUD_CHEATS does there).
    if super::extra::cheats_tab() {
        tabs.push(Tab {
            name: rows::Tab::Cheats.key(),
            stats: Vec::new(),
            sections: CHEAT_SECTIONS
                .iter()
                .map(|(title, rows)| Section { title, items: rows.iter().map(|&i| Item::Cheat(i)).collect() })
                .collect(),
        });
    }
    // Mudskipper's Tools buttons first in the Tools tab, before its own rows
    // (2026-12-07, the user's word: Mudskipper's menu items in larp's menu).
    let tools: Vec<Section> = TOOL_SECTIONS
        .iter()
        .map(|(title, rows)| Section { title, items: rows.iter().map(|&i| Item::Tool(i)).collect() })
        .collect();
    match tabs.iter_mut().find(|t| t.name == rows::Tab::Tools.key()) {
        Some(tab) => {
            let own = std::mem::take(&mut tab.sections);
            tab.sections = tools.into_iter().chain(own).collect();
        }
        None => tabs.push(Tab { name: rows::Tab::Tools.key(), stats: Vec::new(), sections: tools }),
    }
    for t in &mut tabs {
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs.retain(|t| !t.sections.is_empty());
    // In the shared table's order (2026-12-07, plan UI-3): Display, Controls,
    // Upscaling, Frames, the untested tabs, Memory, HUD, Cheats (stable).
    tabs.sort_by_key(|t| rows::Tab::of_key(t.name).map_or(usize::MAX, |t| t as usize));
    tabs
}

fn rows(tab: &Tab) -> Vec<Item> {
    tab.sections.iter().flat_map(|s| s.items.iter().copied()).collect()
}

fn t(key: &str) -> &str {
    larp_core::i18n::text(key)
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        Item::Opt(o) if s.opts[o].env.is_none() => Some((s.opts[o].def.choices.len() + 1, menu::index(s.opts[o].wanted))),
        Item::Style => Some((2, usize::from(menu::classic(s)))),
        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if !super::extra::fixed(i) => Some((super::extra::STARTS[i].values.len(), super::extra::current(s, i))),
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::Console if !menu::console_fixed() => Some((2, usize::from(menu::series_s(s)))),
        Item::Cheat(i) => match CHEAT_ROWS[i] {
            Cheat::GodMode(_) => Some((2, usize::from(title_cheats::god_mode()))),
            Cheat::SetHour(_) => Some((24, usize::from(s.menu.look.hour))),
            Cheat::SpawnVehicle(_) => Some((CHEAT_VEHICLES.len(), usize::from(s.menu.look.vehicle))),
            _ => None,
        },
        Item::KeyboardDriving => Some((2, usize::from(mouse::keyboard_driving_wanted()))),
        _ => None,
    }
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            if menu::index(s.opts[o].wanted) != to {
                menu::change(s, o, menu::pick(to));
            }
        }
        Item::Style => {
            if (to == 1) != menu::classic(s) {
                menu::switch_style(s);
            }
        }
        Item::Text => menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0)),
        Item::Heap => {
            let mb = super::extra::HEAPS[to];
            let now = super::extra::asked().or(super::extra::heap().flatten());
            if Some(mb) != now && !super::extra::set_heap(mb) {
                s.menu.note = Some(t("look.heap.refused").to_owned());
            }
        }
        Item::Start(i) => {
            if super::extra::current(s, i) != to {
                super::extra::set(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::Console => {
            if (to == 1) != menu::series_s(s) {
                menu::switch_console(s);
            }
        }
        Item::Restart | Item::Export | Item::Import | Item::Stat(..) | Item::Tool(_) => {}
        Item::KeyboardDriving => menu::set_keyboard_driving(s, to != 0),
        Item::Cheat(i) => match CHEAT_ROWS[i] {
            Cheat::GodMode(_) => {
                if (to == 1) != title_cheats::god_mode() {
                    title_cheats::ask(Cheat::GodMode(to == 1));
                }
            }
            Cheat::SetHour(_) => {
                s.menu.look.hour = to as u8 % 24;
                title_cheats::ask(Cheat::SetHour(s.menu.look.hour));
            }
            Cheat::SpawnVehicle(_) => {
                s.menu.look.vehicle = (to % CHEAT_VEHICLES.len()) as u8;
                title_cheats::ask(Cheat::SpawnVehicle(s.menu.look.vehicle));
            }
            c => title_cheats::ask(c),
        },
    }
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    s.menu.look.row.resize(n, 0);
    s.menu.look.tab = s.menu.look.tab.min(n - 1);
    let tab = s.menu.look.tab;
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row[tab].min(list.len().saturating_sub(1));
    let armed = s.menu.note.as_deref() == Some(t("look.restart.again"));
    s.menu.note = None;
    // Reset the tab? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            for item in &list {
                if let Item::Opt(o) = *item
                    && s.opts[o].env.is_none()
                {
                    menu::change(s, o, None);
                }
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = list.get(at).and_then(|i| values_of(s, i)) else {
            s.menu.look.choosing = None;
            return;
        };
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            set_to(s, list[at], k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[tab] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.look.row[tab] = (at + 1) % list.len();
    } else if act & PREV_PAGE != 0 {
        s.menu.look.tab = (tab + n - 1) % n;
    } else if act & NEXT_PAGE != 0 {
        s.menu.look.tab = (tab + 1) % n;
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask_reset = true;
    } else if act & CONFIRM != 0
        && let Some((n, now)) = list.get(at).and_then(|i| values_of(s, i))
        && n > 2
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match list.get(at) {
            Some(Item::Export) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Some(Item::Import) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Some(Item::Restart) => {
                if act & CONFIRM != 0 {
                    if !armed {
                        s.menu.note = Some(t("look.restart.again").to_owned());
                    } else if !super::extra::restart() {
                        s.menu.note = Some(t("look.restart.failed").to_owned());
                    }
                }
            }
            Some(Item::Style) => {
                if act & RESET == 0 || menu::classic(s) {
                    menu::switch_style(s);
                }
            }
            Some(Item::Text) => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Some(Item::Heap) => {
                if act & RESET == 0 {
                    let now = super::extra::asked().or(super::extra::heap().flatten());
                    let to = match now {
                        Some(1024) if !back => 2048,
                        Some(2048) if back => 1024,
                        Some(mb @ (1024 | 2048)) => mb,
                        _ => if back { 2048 } else { 1024 },
                    };
                    if Some(to) != now && !super::extra::set_heap(to) {
                        s.menu.note = Some(t("look.heap.refused").to_owned());
                    }
                }
            }
            Some(&Item::Start(i)) if super::extra::STARTS[i].key == "graphics_preset" => {
                if act & CONFIRM != 0 {
                    super::extra::toggle_performance_preset(s);
                } else if act & RIGHT != 0 {
                    super::extra::apply_performance_preset(s);
                } else if act & (RESET | LEFT) != 0 {
                    super::extra::restore_performance_preset(s);
                }
            }
            Some(&Item::Start(i)) if super::extra::fixed(i) => {
                s.menu.note = Some(t("look.start.fixed").to_owned());
            }
            Some(&Item::Start(i)) => {
                let n = super::extra::STARTS[i].values.len();
                let now = super::extra::current(s, i);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                super::extra::set(s, i, to);
            }
            Some(Item::See) => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(2);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Some(&Item::Cheat(i)) => match CHEAT_ROWS[i] {
                // A switch: either arrow or A turns it over; X turns it off.
                Cheat::GodMode(_) => {
                    let on = title_cheats::god_mode();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::GodMode(!on));
                    }
                }
                // The arrows pick the hour or the vehicle (A opens the list).
                Cheat::SetHour(_) if act & (LEFT | RIGHT) != 0 => {
                    s.menu.look.hour = if back { (s.menu.look.hour + 23) % 24 } else { (s.menu.look.hour + 1) % 24 };
                }
                Cheat::SpawnVehicle(_) if act & (LEFT | RIGHT) != 0 => {
                    let n = CHEAT_VEHICLES.len() as u8;
                    s.menu.look.vehicle = if back { (s.menu.look.vehicle + n - 1) % n } else { (s.menu.look.vehicle + 1) % n };
                }
                // A press of A makes the cheat.
                _ if act & CONFIRM != 0 => title_cheats::ask(cheat_of(s, i)),
                _ => {}
            },
            Some(Item::Console) if menu::console_fixed() => {
                s.menu.note = Some(t("look.console.cli").to_owned());
            }
            Some(Item::Console) => {
                if act & RESET == 0 || menu::series_s(s) {
                    menu::switch_console(s);
                }
            }
            // The Performance tab's figures are only shown.
            Some(Item::Stat(..)) => {}
            // A Tools button: A presses it (2026-12-07, as on Mudskipper).
            Some(&Item::Tool(i)) => {
                if act & CONFIRM != 0 {
                    s.menu.note = press_tool(i);
                }
            }
            Some(Item::KeyboardDriving) => {
                let now = usize::from(mouse::keyboard_driving_wanted());
                let to = if act & RESET != 0 { 0 } else { 1 - now };
                if to != now {
                    menu::set_keyboard_driving(s, to != 0);
                }
            }
            Some(&Item::Opt(o)) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => menu::change(s, o, None),
                None => {
                    let count = s.opts[o].def.choices.len() + 1;
                    let now = menu::index(s.opts[o].wanted);
                    let next = if back { (now + count - 1) % count } else { (now + 1) % count };
                    menu::change(s, o, menu::pick(next));
                }
            },
            None => {}
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}


fn upper(text: &str, chinese: bool) -> String {
    if chinese { text.to_owned() } else { text.to_uppercase() }
}

/// The sizes of the new look's text: kept value, message key, scale (as Darner's).
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

fn text_size(s: &State) -> (&'static str, &'static str, f32) {
    let kept = menu::value(s, "text");
    TEXTS.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(TEXTS[0])
}

/// The text size kept in the menu's file, by its name (`small` when none).
pub(super) fn text_name(s: &State) -> &'static str {
    text_size(s).0
}

/// The names of the text sizes, the default first.
pub(super) fn text_names() -> Vec<&'static str> {
    TEXTS.iter().map(|t| t.0).collect()
}

fn heap_name(mb: Option<u32>) -> String {
    match mb {
        Some(mb) => format!("{mb} MiB"),
        None => format!("512 MiB ({})", t("look.heap.driver_default")),
    }
}

fn console_name(series_s: bool) -> &'static str {
    if series_s { "Xbox Series S" } else { "Xbox Series X" }
}

fn view(s: &State) -> View {
    let chinese = larp_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let style_words = [t("look.menu_style.new").to_owned(), t("look.menu_style.classic").to_owned()];
    let console_words = [console_name(false).to_owned(), console_name(true).to_owned()];
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    for section in &tabs[tab].sections {
        lines.push(Line::Heading(upper(t(section.title), chinese)));
        for item in &section.items {
            if n == at {
                picked = lines.len();
            }
            n += 1;
            lines.push(match *item {
                Item::Style => Line::Row {
                    label: t("look.menu_style.label").to_owned(),
                    value: style_words[usize::from(menu::classic(s))].clone(),
                    values: style_words.to_vec(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Export => Line::Row {
                    label: t("look.share.export.label").to_owned(),
                    value: t("look.share.export.value").to_owned(),
                    values: vec![t("look.share.export.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Import => Line::Row {
                    label: t("look.share.import.label").to_owned(),
                    value: t("look.share.import.value").to_owned(),
                    values: vec![t("look.share.import.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Restart => Line::Row {
                    label: t("look.restart.label").to_owned(),
                    value: t("look.restart.value").to_owned(),
                    values: vec![t("look.restart.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::KeyboardDriving => {
                    let on = mouse::keyboard_driving_wanted();
                    let pending = on != crate::vehicle::keyboard_driving();
                    pending_any |= pending;
                    Line::Row {
                        label: t("controls.keyboard_driving.label").to_owned(),
                        value: t(if on { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
                        values: vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()],
                        control: Control::Switch(on),
                        dim: false,
                        pending,
                    }
                }
                Item::Text => Line::Row {
                    label: t("look.text.label").to_owned(),
                    value: t(text_size(s).1).to_owned(),
                    values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Heap => {
                    let read = super::extra::heap();
                    let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
                    pending_any |= pending;
                    let shown = super::extra::asked().map(Some).or(read);
                    Line::Row {
                        label: t("look.heap.label").to_owned(),
                        value: shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name),
                        values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                        control: Control::Choice,
                        dim: read.is_none(),
                        pending,
                    }
                }
                Item::Start(i) => {
                    let o = &super::extra::STARTS[i];
                    let at = super::extra::current(s, i);
                    let fixed = super::extra::fixed(i);
                    let values: Vec<String> = o.values.iter().map(|v| super::extra::name(v.1).to_owned()).collect();
                    let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
                    Line::Row {
                        label: t(&format!("look.start.{}.label", o.key)).to_owned(),
                        value: values[at].clone(),
                        control: if off_on { Control::Switch(o.values[at].0 == "1") } else { Control::Choice },
                        values,
                        dim: fixed,
                        pending: false,
                    }
                }
                Item::See => Line::Row {
                    label: t("look.see.label").to_owned(),
                    value: format!("{} %", menu::see(s)),
                    values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Console => {
                    let chosen = menu::series_s(s);
                    let running = crate::console::current() == crate::console::Console::SeriesS;
                    let pending = !menu::console_fixed() && chosen != running;
                    pending_any |= pending;
                    Line::Row {
                        label: t("look.console.label").to_owned(),
                        value: console_words[usize::from(chosen)].clone(),
                        values: console_words.to_vec(),
                        control: Control::Choice,
                        dim: menu::console_fixed(),
                        pending,
                    }
                }
                Item::Stat(sec, row) => {
                    // A figure: its value alone (no arrows), the pink dot if it is worth a look.
                    let (label, value, warn) = super::perftab::row(&tabs[tab].stats, sec, row);
                    Line::Row { label, values: vec![value.clone()], value, control: Control::Choice, dim: false, pending: warn }
                }
                // A Tools button: its word alone, as the restart's (2026-12-07).
                Item::Tool(i) => Line::Row {
                    label: t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned(),
                    value: tool_button(i).to_owned(),
                    values: vec![tool_button(i).to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Cheat(i) => {
                    let (value, values, control) = cheat_values(s, i);
                    Line::Row {
                        label: CHEAT_ROWS[i].label().to_owned(),
                        value,
                        values,
                        control,
                        dim: !matches!(title_cheats::offered(CHEAT_ROWS[i]), Some(Ok(()))),
                        pending: false,
                    }
                }
                Item::Opt(o) => {
                    let opt = &s.opts[o];
                    let label = menu::setting_label(opt.def).to_owned();
                    match &opt.env {
                        Some((text, _)) => Line::Row {
                            label,
                            value: text.clone(),
                            values: vec![text.clone()],
                            control: Control::Choice,
                            dim: true,
                            pending: false,
                        },
                        None => {
                            let values: Vec<String> = std::iter::once(opt.display_text(None))
                                .chain((0..opt.def.choices.len()).map(|i| opt.display_text(Some(i))))
                                .collect();
                            let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
                            let control = match opt.wanted {
                                Some(i) if texts == ["off", "on"] => Control::Switch(i == 1),
                                _ => Control::Choice,
                            };
                            let pending = opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_));
                            pending_any |= pending;
                            let values: Vec<String> = values.into_iter().enumerate().map(|(j, v)| with_size(s, opt, j.checked_sub(1), v)).collect();
                            let value = with_size(s, opt, opt.wanted, opt.display_text(opt.wanted));
                            Line::Row { label, value, values, control, dim: unused(s, opt), pending }
                        }
                    }
                }
            });
        }
    }
    let (help_title, help_text, options, mut notes) = match list.get(at) {
        Some(Item::Style) => (
            t("look.menu_style.label").to_owned(),
            t("look.menu_style.about").to_owned(),
            vec![(style_words[0].clone(), !menu::classic(s)), (style_words[1].clone(), menu::classic(s))],
            Vec::new(),
        ),
        Some(Item::Export) => (
            t("look.share.export.label").to_owned(),
            larp_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Import) => (
            t("look.share.import.label").to_owned(),
            t("look.share.import.about").to_owned(),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Restart) => (
            t("look.restart.label").to_owned(),
            t("look.restart.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::KeyboardDriving) => (
            t("controls.keyboard_driving.label").to_owned(),
            t("controls.about.keyboard_driving").to_owned(),
            vec![
                (t("menu.choice.off").to_owned(), !mouse::keyboard_driving_wanted()),
                (t("menu.choice.on").to_owned(), mouse::keyboard_driving_wanted()),
            ],
            Vec::new(),
        ),
        Some(Item::Text) => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Some(Item::Heap) => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", larp_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Some(&Item::Start(i)) => {
            let o = &super::extra::STARTS[i];
            let at = super::extra::current(s, i);
            let mut notes = if matches!(
                o.key,
                "display_mode"
                    | "graphics_preset"
                    | "ds_trigger_strength"
                    | "ds_lightbar"
                    | "haptics_gain"
            ) || o.key.starts_with("panel_")
                || (o.key == "ds_haptics" && crate::modules::gameinput::dualsense_haptics_live())
            {
                Vec::new()
            } else {
                vec![t("look.console.next").to_owned()]
            };
            if super::extra::fixed(i) {
                notes.push(larp_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            // The row's variable with LARP_MENU_VARS=1 (2026-12-07, plan UI-7).
            if let Some(var) = o.first.filter(|_| super::extra::show_vars()) {
                notes.push(format!("\t{}: {var}", t("menu.meta.variable")));
            }
            (
                t(&format!("look.start.{}.label", o.key)).to_owned(),
                t(&format!("look.start.{}.about", o.key)).to_owned(),
                o.values.iter().enumerate().map(|(j, v)| (super::extra::name(v.1).to_owned(), j == at)).collect(),
                notes,
            )
        }
        Some(Item::See) => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Some(Item::Console) => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let mut notes = vec![t("look.console.next").to_owned()];
            if menu::console_fixed() {
                notes.push(t("look.console.cli").to_owned());
            }
            notes.push(format!("\t{}", larp_core::i18n::format("menu.status.this_run", &[&console_name(running)])));
            (
                t("look.console.label").to_owned(),
                t("look.console.about").to_owned(),
                vec![(console_words[0].clone(), !chosen), (console_words[1].clone(), chosen)],
                notes,
            )
        }
        Some(&Item::Stat(sec, _)) => {
            let (title, about) = super::perftab::help(&tabs[tab].stats, sec);
            (t(title).to_owned(), t(about).to_owned(), Vec::new(), vec![format!("\t{}", t("look.perf.refresh"))])
        }
        Some(&Item::Tool(i)) => (
            t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned(),
            t(&format!("menu.tool.{}.about", TOOL_ROWS[i])).to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(&Item::Cheat(i)) => {
            let cheat = cheat_of(s, i);
            let (value, values, _) = cheat_values(s, i);
            let options = if values.len() > 1 { values.iter().map(|v| (v.clone(), *v == value)).collect() } else { Vec::new() };
            let mut notes = Vec::new();
            match title_cheats::offered(cheat) {
                None => notes.push(t("look.cheat.checking").to_owned()),
                Some(Err(why)) => notes.push(why),
                Some(Ok(())) => {}
            }
            if let Some((made, text)) = title_cheats::last(cheat) {
                notes.push(format!("{}\t{text}", t(if made { "look.cheat.made" } else { "look.cheat.refused" })));
            }
            (cheat.label().to_owned(), cheat.about().to_owned(), options, notes)
        }
        Some(&Item::Opt(o)) => {
            let opt = &s.opts[o];
            // The default named for whose it is: the game's or the layer's.
            let layer = opt.def.target.layer_default().is_some();
            let short = larp_core::i18n::text(if layer { "menu.value.default" } else { "menu.value.title" });
            let shown = opt.display_text(None);
            let whose = t(if layer { "look.default.layer_name" } else { "look.default.title_name" });
            // "Default (Larp): DLSS ...", the value known after a colon.
            let detail = shown.strip_prefix(short).map(str::trim).and_then(|d| d.strip_prefix('(')).and_then(|d| d.strip_suffix(')'));
            let default_text = match detail {
                Some(d) if !d.is_empty() => format!("{whose}: {d}"),
                _ => whose.to_owned(),
            };
            let mut options = vec![(with_size(s, opt, None, default_text), opt.wanted.is_none())];
            options.extend((0..opt.def.choices.len()).map(|i| (with_size(s, opt, Some(i), opt.display_text(Some(i))), opt.wanted == Some(i))));
            let mut notes = Vec::new();
            if matches!(opt.def.key, "scaling_mode" | "upscaler_mode") {
                let (w, h) = output_size(s);
                notes.push(larp_core::i18n::format("look.res.output", &[&format!("{w} × {h}")]));
                if unused(s, opt) {
                    notes.push(t(if opt.def.key == "scaling_mode" { "look.res.unused_upscaler" } else { "look.res.needs_upscaler" }).to_owned());
                }
            }
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => notes.push(larp_core::i18n::format("menu.effect.env", &[&var, text])),
                _ => {
                    let when = opt.when(s.live);
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        larp_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
                    } else {
                        super::ours_status(opt.def.target)
                    };
                    // A line after a tab: plain help under the pink note, in white.
                    notes.push(format!("{}\t{running}", super::file::when_localized(when)));
                }
            }
            if opt.env.is_none() {
                // What the first value, the default, is.
                let key = if opt.def.target.layer_default().is_some() { "look.default.layer" } else { "look.default.title" };
                notes.push(format!("	{}", t(key)));
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            (menu::setting_label(opt.def).to_owned(), menu::setting_about(opt.def).to_owned(), options, notes)
        }
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    if tabs[tab].sections.iter().any(|s| s.title == "look.section.untested") {
        notes.push(format!("\t{}", t("menu.page_about.untested")));
    }
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    View {
        chinese,
        title: t("look.title").to_owned(),
        engine: t("look.engine").to_owned(),
        tabs: tabs.iter().map(|t_| upper(t(t_.name), chinese)).collect(),
        tab,
        lines,
        picked,
        help_title: upper(&help_title, chinese),
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        pad: s.menu.look.pad,
        ask_reset: s.menu.look.ask_reset,
        see: menu::see(s),
        text: text_size(s).2,
        words: Words {
            options: t("look.options").to_owned(),
            buttons: [
                (upper(t("look.foot.reset_all"), chinese), 'Y'),
                (upper(t("look.foot.reset_default"), chinese), 'X'),
                (upper(t("look.foot.switch_tab"), chinese), 'T'),
                (upper(t("look.foot.select"), chinese), 'A'),
                (upper(t("look.foot.back"), chinese), 'B'),
            ],
            reset_title: upper(t("look.reset.title"), chinese),
            reset_text: t("look.reset.text").to_owned(),
            yes: upper(t("look.reset.yes"), chinese),
            no: upper(t("look.reset.no"), chinese),
            // A switch's words, which the painter read itself before it moved
            // to the shared menu crate (2026-12-07, plan UI-1).
            on: t("menu.choice.on").to_owned(),
            off: t("menu.choice.off").to_owned(),
        },
    }
}

/// A cheat row's value, its values and its control: god mode a switch, the
/// hour and the vehicle a list, the others a press of A.
fn cheat_values(s: &State, i: usize) -> (String, Vec<String>, Control) {
    match CHEAT_ROWS[i] {
        Cheat::GodMode(_) => {
            let on = title_cheats::god_mode();
            let words = vec![larp_core::i18n::text("menu.choice.off").to_owned(), larp_core::i18n::text("menu.choice.on").to_owned()];
            (words[usize::from(on)].clone(), words, Control::Switch(on))
        }
        Cheat::SetHour(_) => {
            let values: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).collect();
            (values[usize::from(s.menu.look.hour)].clone(), values, Control::Choice)
        }
        Cheat::SpawnVehicle(_) => {
            let values: Vec<String> = CHEAT_VEHICLES.iter().map(|v| v.1.to_owned()).collect();
            (values[usize::from(s.menu.look.vehicle)].clone(), values, Control::Choice)
        }
        _ => {
            let word = t("look.cheat.do").to_owned();
            (word.clone(), vec![word], Control::Choice)
        }
    }
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a super::Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

/// The value an option has in the file (the environment's first), if any.
fn value_of(opt: &super::Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output size chosen (at the next start), else the console's default.
fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(value_of) {
        Some(v) => larp_game::settings::size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

/// Whether DLSS or FSR upscales (the default is the layer's DLSS or FSR).
fn upscaler_on(s: &State) -> bool {
    opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| v != 0.0)
}

/// Whether the option does nothing as the others stand.
fn unused(s: &State, opt: &super::Opt) -> bool {
    match opt.def.key {
        "scaling_mode" => upscaler_on(s),
        "upscaler_mode" => !upscaler_on(s),
        _ => false,
    }
}

/// The render size of a value of the render scale or of the upscaler's mode,
/// after its name: "2/3 · 1280 × 720".
fn with_size(s: &State, opt: &super::Opt, pick: Option<usize>, text: String) -> String {
    let (w, h) = output_size(s);
    let size = match opt.def.key {
        "scaling_mode" => {
            let i = match pick {
                Some(i) => Some(i),
                None => opt.title.map(|v| v as usize),
            };
            i.and_then(|i| opt.def.choices.get(i)).and_then(|c| {
                let (a, b) = c.text.split_once('/')?;
                let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
                Some(((w as f64 * a / b).round() as u32, (h as f64 * a / b).round() as u32))
            })
        }
        "upscaler_mode" => {
            let r = match &opt.env {
                Some((_, v)) => *v,
                None => pick.map_or(0.5, |i| opt.def.choices[i].value),
            };
            let side = |x: u32| (((x as f64 * r) / 16.0).round() as u32 * 16).max(16);
            Some((side(w), side(h)))
        }
        _ => None,
    };
    match size {
        Some((a, b)) => format!("{text} · {a} × {b}"),
        None => text,
    }
}

/// Shows the menu as it stands in the new look, from the next present on.
/// False if it cannot be (the caller shows the classic panel).
pub(super) fn show(s: &State) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    let v = view(s);
    // A first painting here, small, tells whether GDI paints at all.
    if paint(&v, 320, 180).is_none() {
        return false;
    }
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint(&v, w, h)));
    true
}


// ---------------------------------------------------------------- rows

/// Larp's answers about its option rows for the shared menu (plan UI-3,
/// 2026-12-07): each option of `settings.ini` as a shared row, placed by the
/// shared table, with its value, whether it is shown and what fixes it. The
/// parity test and Mudskipper's menu (UI-5) read the rows through it.
pub(super) struct LarpRows<'a>(pub(super) &'a mut State);

fn effect(when: When) -> rows::Effect {
    match when {
        When::Now => rows::Effect::Now,
        When::Reset => rows::Effect::Reset,
        When::Start(_) => rows::Effect::NextStart,
    }
}

impl rows::Backend for LarpRows<'_> {
    fn rows(&self) -> Vec<rows::Row> {
        self.0
            .opts
            .iter()
            .map(|o| {
                let (tab, section) = match o.def.page {
                    Page::Untested => (rows::untested_tab(o.def.key), rows::UNTESTED),
                    Page::Picture => rows::place(o.def.key).unwrap_or((rows::Tab::Display, rows::OTHER)),
                };
                let texts: Vec<&str> = o.def.choices.iter().map(|c| c.text).collect();
                let kind = if texts == ["off", "on"] {
                    rows::Kind::Switch
                } else {
                    rows::Kind::Choice(std::iter::once("default").chain(texts).map(str::to_owned).collect())
                };
                rows::Row {
                    key: o.def.key.to_owned(),
                    tab,
                    section,
                    label: o.def.label.to_owned(),
                    help: o.def.about.to_owned(),
                    kind,
                    default: "default".to_owned(),
                    effect: effect(o.def.when),
                }
            })
            .collect()
    }

    fn get(&self, key: &str) -> Option<String> {
        let o = opt_of(self.0, key)?;
        Some(match (&o.env, o.wanted) {
            (Some((text, _)), _) => text.clone(),
            (None, Some(i)) => o.def.choices[i].text.to_owned(),
            (None, None) => "default".to_owned(),
        })
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        let Some(o) = self.0.opts.iter().position(|o| o.def.key == key) else { return false };
        if self.0.opts[o].env.is_some() {
            return false;
        }
        let to = if value == "default" {
            0
        } else {
            match self.0.opts[o].def.choices.iter().position(|c| c.text == value) {
                Some(i) => i + 1,
                None => return false,
            }
        };
        set_to(self.0, Item::Opt(o), to);
        true
    }

    fn availability(&self, key: &str) -> rows::Availability {
        let Some(o) = opt_of(self.0, key) else { return rows::Availability::Hidden };
        if let Some(by) = self.fixed_by(key) {
            return rows::Availability::Dimmed(format!("Fixed by {by}"));
        }
        if unused(self.0, o) {
            return rows::Availability::Dimmed("Not used with the upscaler chosen".to_owned());
        }
        rows::Availability::Shown
    }

    fn fixed_by(&self, key: &str) -> Option<String> {
        let o = opt_of(self.0, key)?;
        o.env.as_ref().map(|_| o.def.env.unwrap_or("an environment variable").to_owned())
    }

    fn readout(&self, _key: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `untested_tabs` moved with `untested_tab` to the shared row table
    // (`mudskipper-menu` `rows.rs`, 2026-12-07, plan UI-3).

    #[test]
    fn controls_tab_includes_keyboard_driving_toggle() {
        // (The layout is the shared table's since UI-3: R5-3 merge, 2026-12-07.)
        let controls = rows::LAYOUT
            .iter()
            .find(|(tab, _)| *tab == rows::Tab::Controls)
            .expect("controls tab");
        assert!(
            controls
                .1
                .iter()
                .any(|(_, items)| items.contains(&"*keyboard_driving"))
        );
    }

    fn sample(ask_reset: bool) -> View {
        let row = |label: &str, control| Line::Row {
            label: label.into(),
            value: "b".into(),
            values: vec!["a".into(), "b".into()],
            control,
            dim: false,
            pending: true,
        };
        View {
            chinese: false,
            title: "MUDSKIPPER".into(),
            engine: "NVIDIA engine".into(),
            tabs: (0..7).map(|i| format!("TAB NUMBER {i}")).collect(),
            tab: 5,
            lines: vec![Line::Heading("H".into()), row("one", Control::Choice), row("two", Control::Switch(true))],
            picked: 1,
            help_title: "T".into(),
            help_text: "some help text that wraps".into(),
            options: vec![("a".into(), true), ("b".into(), false)],
            choosing: None,
            notes: vec!["note\tplain".into()],
            foot_note: Some("pending".into()),
            pad: false,
            ask_reset,
            see: 20,
            text: 1.0,
            words: Words {
                options: "Options".into(),
                buttons: [('Y', "RESET ALL"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
                reset_title: "RESET?".into(),
                reset_text: "text".into(),
                yes: "YES".into(),
                no: "NO".into(),
                // As the painter read them before the move (2026-12-07, UI-1),
                // so the menu shot stays the same.
                on: t("menu.choice.on").to_owned(),
                off: t("menu.choice.off").to_owned(),
            },
        }
    }

    #[test]
    fn paints() {
        for ask in [false, true] {
            let (w, h, px) = paint(&sample(ask), 1280, 720).expect("painted");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] == 255));
        }
        // The background is see-through.
        let (_, _, px) = paint(&sample(false), 1280, 720).unwrap();
        assert!(px.iter().any(|p| p[3] == 204));
    }

    /// A picture of the look in `LARP_MENU_SHOT` (a .ppm file), to compare with Darner's.
    #[test]
    #[ignore = "writes a picture; run with LARP_MENU_SHOT"]
    fn look_picture() {
        let Some(path) = std::env::var_os("LARP_MENU_SHOT") else { return };
        let (w, h, px) = paint(&sample(false), 1920, 1080).unwrap();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            ppm.extend_from_slice(&p[..3]);
        }
        std::fs::write(path, ppm).unwrap();
    }
}
