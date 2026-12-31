//! F1 settings panel (2026-12-18). The shared painter draws the page list,
//! rows and help for the selected setting. This backend builds the pages
//! from the controls this engine can apply, routes keyboard, controller and
//! mouse input, and keeps track of changes that require a restart.

use std::sync::{Arc, Mutex};

use cmac_game::settings::{Page, When};

use crate::title_cheats::{self, Cheat};

#[cfg(test)]
use crate::modules::gameinput::mouse;

use super::State;
// 2026-12-18: F1 shares the panel geometry with the other renderer.
use mudskipper_menu::input::{Hit, Hits};
use mudskipper_menu::rows;
use mudskipper_menu::side::{Ask, OPTION_BUTTON, SideLine, SideView, SideWords, paint_side_box, side_scroll};
use mudskipper_menu::view::Control;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

mod more;
pub(super) use more::{hint, keys, shown_keys};

/// Where the cursor is in the menu.
#[derive(Default)]
pub(super) struct Place {
    /// The page shown, by its place in [`PAGES`].
    page: usize,
    /// Per page of [`PAGES`]: the line picked (an index into its entries).
    row: Vec<usize>,
    /// Per page of [`PAGES`]: how far its list stands scrolled, in the look's reference
    /// pixels (`mudskipper_menu::side::side_scroll`). Kept so that moving back up from
    /// the bottom moves the highlight inside the list instead of dragging the list with
    /// it.
    scroll: Vec<f32>,
    /// The keys move in the page list (true; where the menu opens) or in
    /// the page's lines (2026-12-09).
    in_pages: bool,
    /// Remember the expanded group when changing pages (2026-12-18).
    open: [Option<&'static str>; PAGES.len()],
    /// Asking whether to reset the page's options to their defaults.
    ask_reset: bool,
    /// The names of the settings changed since the menu opened that wait for
    /// a restart, asked about as it closes, restart now or later (2026-12-09).
    ask_restart: Option<Vec<String>>,
    /// Those settings' values when the menu opened ([`restart_values`]).
    at_open: Vec<(String, String, String, bool)>,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
    /// The digits typed so far into the custom frame-rate cap's row while
    /// Enter opened it for typing (2026-12-12, [`Item::TypedCap`]).
    pub(super) typing: Option<String>,
    /// The search, the changes that can be taken back, the groups opened at once (2026-12-22).
    more: more::More,
    /// The Cheats tab's hour and vehicle picked.
    hour: u8,
    /// The vehicle picked: its index in the game's vehicle list (2026-12-09).
    vehicle: u16,
}

/// The Cheats tab's rows (`Item::Cheat`), Mudskipper's Cheats tab's order.
const CHEAT_ROWS: [Cheat; 10] = [
    Cheat::GodMode(false),
    Cheat::Heal,
    // $100,000 a press here (2026-12-09).
    Cheat::AddCash(1),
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

/// Mudskipper's Tools buttons on cmac (2026-12-07:
/// Mudskipper's F1 menu items ported into cmac's menu, one menu on both
/// engines): the row's key, as Mudskipper's (`menu.tool.<key>.*` words, shared
/// by both engines' catalog), in Mudskipper's Tools tab's order.
// (`addons` since 2026-12-19: the add-on data packs mounted for this run,
// `crate::modules::addon_data`; shown, and pressed to list them in the log.)
// (`achievements` since 2026-12-22: it opens their page, `super::sheet::awards`; it stands at the top of
// the Picture page, not in the Tools part.)
const TOOL_ROWS: [&str; 6] = ["counters", "vram", "recording", "pipelines", "addons", ACHIEVEMENTS];
const ACHIEVEMENTS: &str = "achievements";

/// The Tools tab's sections from Mudskipper's (indices into [`TOOL_ROWS`]),
/// before the tab's own rows.
const TOOL_SECTIONS: [(&str, &[usize]); 4] = [
    ("menu.section.telemetry", &[0, 1]),
    ("menu.section.recording", &[2]),
    ("menu.section.caches", &[3]),
    ("menu.section.addon_data", &[4]),
];

/// A Tools row's button: what pressing it does now (the add-on data row:
/// how many packs this run reads).
fn tool_button(i: usize) -> String {
    match TOOL_ROWS[i] {
        "recording" if cmac_gpu::overlay::record::recording() => t("menu.tool.recording.stop").to_owned(),
        "recording" => t("menu.tool.recording.start").to_owned(),
        "addons" => match crate::modules::addon_data::mounted().len() {
            0 => t("menu.tool.addons.none").to_owned(),
            n => cmac_core::i18n::format("menu.tool.addons.count", &[&n]),
        },
        ACHIEVEMENTS => super::sheet::awards::summary(),
        key => cmac_core::i18n::text(match key {
            "counters" => "menu.tool.counters.button",
            "vram" => "menu.tool.vram.button",
            _ => "menu.tool.pipelines.button",
        })
        .to_owned(),
    }
}

/// The add-on data packs this run reads, a line each (the row's help).
fn addon_lines() -> Vec<String> {
    crate::modules::addon_data::mounted()
        .into_iter()
        .map(|(name, files, replaces)| cmac_core::i18n::format("menu.tool.addons.pack", &[&name, &files, &replaces]))
        .collect()
}

/// Presses a Tools row's button: what it wrote, as the foot's note ("... —
/// written to log."), or none for the recording, whose corner mark shows it.
fn press_tool(i: usize) -> Option<String> {
    let label = t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned();
    let done = match TOOL_ROWS[i] {
        "recording" => {
            cmac_gpu::overlay::record::toggle();
            return None;
        }
        ACHIEVEMENTS => {
            super::sheet::awards::open(None);
            return None;
        }
        "counters" => cmac_gpu::menutools::log_counters(),
        "vram" => cmac_gpu::menutools::log_video_memory(),
        "addons" => {
            let lines = addon_lines();
            if lines.is_empty() {
                tracing::info!("add-on data: no pack mounted this run");
            }
            for line in lines {
                tracing::info!("add-on data: {line}");
            }
            true
        }
        _ => cmac_gpu::menutools::save_pipelines(),
    };
    done.then(|| cmac_core::i18n::format("menu.tool.written", &[&label]))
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

/// A row of a page: an option (an index into the state's) or one of the
/// menu's own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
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
    /// The recommended settings for this PC, reviewed before anything changes
    /// (`super::recommend`).
    Recommend,
    /// Starts the game again (two presses).
    Restart,
    /// Ends the game.
    Exit,
    /// A cheat of the Cheats tab (an index into [`CHEAT_ROWS`]).
    Cheat(usize),
    /// A button of the Tools tab, Mudskipper's (an index into [`TOOL_ROWS`];
    /// 2026-12-07).
    Tool(usize),
    /// A figure of the Performance group: its section and its row there
    /// (`super::perftab`). Only shown, never changed.
    Stat(usize, usize),
    /// The frame-rate cap typed as a number (2026-12-12): Enter opens it for typing, the digits and Backspace edit,
    /// Enter sets, Esc leaves; the arrows step by 5; Space or X off
    /// (`menu::set_typed_cap`).
    TypedCap,
}

/// How far the arrows step the typed frame-rate cap ([`Item::TypedCap`]).
const TYPED_CAP_STEP: u32 = 5;

/// Whether a number is being typed into the custom frame-rate cap's row
/// (2026-12-12, [`Item::TypedCap`]): the menu's poll gives it the digits.
pub(super) fn typing(s: &State) -> bool {
    s.menu.look.typing.is_some()
}

/// A key pressed while a number is typed: a digit (the row or the number
/// pad) is added, up to three; Backspace takes the last one off, Delete all.
/// Whether it was one of those (2026-12-12, [`Item::TypedCap`]).
pub(super) fn type_key(s: &mut State, vk: u8) -> bool {
    let Some(text) = s.menu.look.typing.as_mut() else { return false };
    match vk {
        0x30..=0x39 | 0x60..=0x69 => {
            if text.len() < 3 {
                text.push(char::from(b'0' + (vk & 0x0F)));
            }
            true
        }
        0x08 => {
            text.pop();
            true
        }
        0x2E => {
            text.clear();
            true
        }
        _ => false,
    }
}

/// The typed cap now, in frames a second, if one is set.
fn typed_cap(s: &State) -> Option<u32> {
    s.opts.iter().find(|o| o.def.key == "frame_rate").and_then(|o| o.typed).map(|v| v as u32)
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

/// One of the shared table's tabs as cmac fills it: a part of a page, or one
/// of the Graphics page's groups.
struct Part {
    tab: rows::Tab,
    name: &'static str,
    sections: Vec<Section>,
    /// The Performance tab's figures, read with the tabs; empty for the others.
    stats: Vec<cmac_gpu::overlay::perfpage::Section>,
}

// 2026-12-26: the launcher's pages, by the launcher's names, in its order. They were the four F10 pages since
// 2026-12-18, the first of them a list of 45 rows.
struct PageDef {
    name: &'static str,
    tabs: &'static [rows::Tab],
}

const CONTROLS: &str = "look.tab.controls";
const EXPERIMENTAL: &str = "menu.page.untested";
const PAGES: [PageDef; 9] = [
    PageDef { name: "look.tab.display", tabs: &[rows::Tab::Display] },
    PageDef { name: "look.tab.upscaling", tabs: &[rows::Tab::Upscaling, rows::Tab::Frames, rows::Tab::Neural] },
    PageDef { name: "look.page.graphics", tabs: &[rows::Tab::Quality] },
    PageDef { name: "look.section.ray_tracing", tabs: &[rows::Tab::RayTracing] },
    PageDef { name: "look.page.effects", tabs: &[rows::Tab::Effects] },
    PageDef { name: "look.tab.hud", tabs: &[rows::Tab::Hud, rows::Tab::Performance] },
    PageDef { name: CONTROLS, tabs: &[rows::Tab::Controls] },
    PageDef { name: "launcher.hub.advanced", tabs: &[rows::Tab::Tools, rows::Tab::Memory, rows::Tab::Engine, rows::Tab::Cheats] },
    PageDef { name: EXPERIMENTAL, tabs: &UNTESTED_TABS },
];
/// A page as it stands: its place in [`PAGES`] and its parts with rows.
struct Shown {
    def: usize,
    parts: Vec<Part>,
}

/// Group keys remain stable when changing language (2026-12-18).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Entry {
    Group(&'static str),
    Item(Item),
}

/// A line of a page as it is laid out: a group, a section's heading, a row.
enum Slot {
    Group(usize),
    Heading(&'static str),
    Item(usize, Item),
}

// The places of the rows are the shared menu crate's row table
// (`mudskipper_menu::rows`, since 2026-12-07, plan UI-3).

/// The tabs of the rows whose effect is not known yet.
const UNTESTED_TABS: [rows::Tab; 5] = [rows::Tab::Quality, rows::Tab::Shadows, rows::Tab::Textures, rows::Tab::Water, rows::Tab::Lighting];

/// Whether the Performance group's figures are on screen: the Graphics page
/// shown with that group open (only then are they measured and read).
fn performance_shown(s: &State) -> bool {
    // 2026-12-18: look up the group in the current layout so reordering
    // pages cannot start or stop stats collection on another page.
    more::is_open(s, s.menu.look.page, super::perftab::NAME)
        && PAGES.get(s.menu.look.page).is_some_and(|p| p.tabs.contains(&rows::Tab::Performance))
}

/// The parts with the options there are, every option in one of them, and
/// the Performance part last.
fn parts(s: &State) -> Vec<Part> {
    let mut parts = other_parts(s);
    let stats = super::perftab::read(!menu::classic(s) && performance_shown(s));
    let sections = super::perftab::counts(&stats)
        .into_iter()
        .enumerate()
        .map(|(i, n)| Section { title: stats[i].title, items: (0..n).map(|r| Item::Stat(i, r)).collect() })
        .collect();
    parts.push(Part { tab: rows::Tab::Performance, name: super::perftab::NAME, sections, stats });
    parts
}

// 2026-12-18: split the tested quality controls from the experimental
// fields that used to share one tab. Keep the two inventories disjoint.
fn pages(s: &State) -> Vec<Shown> {
    let mut all = parts(s);
    let mut experimental = Vec::new();
    for part in &mut all {
        if let Some(i) = part.sections.iter().position(|section| section.title == rows::UNTESTED) {
            let section = part.sections.remove(i);
            experimental.push(Part {
                tab: part.tab, name: part.name, sections: vec![Section { title: part.name, ..section }], stats: Vec::new(),
            });
        }
    }
    all.retain(|p| !p.sections.is_empty());
    PAGES.iter().enumerate().filter_map(|(def, page)| {
        let mut parts: Vec<Part> = Vec::new();
        // The page's rows of [`rows::MORE`], in one group at its end (2026-12-30).
        let mut more: Option<Part> = None;
        let source = if page.name == EXPERIMENTAL { &mut experimental } else { &mut all };
        for tab in page.tabs {
            while let Some(i) = source.iter().position(|part| part.tab == *tab) {
                let part = source.remove(i);
                match &mut more {
                    _ if part.name != rows::MORE_NAME => parts.push(part),
                    Some(more) => more.sections.extend(part.sections),
                    None => more = Some(part),
                }
            }
        }
        parts.extend(more);
        (!parts.is_empty()).then_some(Shown { def, parts })
    }).collect()
}

// The first settings are immediately usable. Secondary groups expand
// in place without adding pages or hiding the rest of the list.
fn collapsible(page: &Shown, part: &Part) -> bool {
    use rows::Tab;
    match PAGES[page.def].name {
        EXPERIMENTAL => true,
        // (The Advanced page's first rows, Restart game among them, are in no group: 2026-12-30.)
        _ => part.name == rows::MORE_NAME || matches!(part.tab, Tab::Neural | Tab::Memory | Tab::Engine | Tab::Performance | Tab::Cheats),
    }
}

/// Whether the menu shows the Performance figures now (drawn again once a
/// second while it does).
pub(super) fn on_performance(s: &State) -> bool {
    !menu::classic(s) && !s.opts.is_empty() && performance_shown(s)
}

/// Whether a start row takes effect only at the next start: all but those
/// changed at once (the panels', the display mode, the preset, the
/// DualSense's, as the help notes say). The mouse's sensitivity, its Y and
/// wheel inversion, and the vehicle camera's auto-center with its hook, go
/// through the live controls store at once (upstream #4570, release/v1.3.1
/// rc.4, taken 2026-12-10).
///
/// By the start rows' one rule since 2026-12-22 (`extra::live_now`, the F1
/// plan's step 4): this kept a list of its own, which had VSync as changed at
/// once where the other had it wait. A key that is no start row waits.
fn waits_for_restart(key: &str) -> bool {
    super::extra::start(key).is_none_or(|i| !super::extra::live_now(&super::extra::STARTS[i]))
}

/// Whether a row is shown: not one the menu no longer shows (the shared
/// table's `HIDDEN`), and not the FSR version on an NVIDIA card (2026-12-09), nor AMD Anti-Lag 2 there
/// (2026-12-10: an AMD card's, so NVIDIA's menu stays as it was).
///
/// Since 2026-12-11, each card maker's rows for that maker's card only: the AMD
/// ones (FSR version, Anti-Lag 2) on an AMD card alone, so not on an Intel
/// card either, and the NVIDIA ones ([`NVIDIA_ONLY`]) on an NVIDIA card alone.
fn shown_key(key: &str) -> bool {
    // 2026-12-18: keep existing input preferences working in saved files.
    // Exclude the rows before placement so they cannot reappear in Other.
    if matches!(key,
        "left_stick_sensitivity" | "left_stick_curve" | "right_stick_sensitivity" | "right_stick_curve"
        | "+controls" | "+sensitivity" | "+invert_y" | "+wheel_invert" | "+vehicle_auto_center"
        | "+ds_lightbar" | "*keyboard_driving" | "*mod_key" | "*mod_pad"
    ) {
        return false;
    }
    // Only offer XeSS FG when the existing runtime is
    // configured. A saved request stays reachable so it can be cleared.
    if key == "+xess_fg" {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        return *AVAILABLE.get_or_init(|| {
            std::env::var_os("CMAC_XESS_FG").is_some() ||
                std::env::var_os("CMAC_XESS_PATH").is_some_and(|path| {
                    let dir = std::path::Path::new(&path);
                    dir.is_absolute() && dir.join("libxess_fg.dll").is_file() && dir.join("libxell.dll").is_file()
                })
        });
    }
    // 2026-12-19, the components audit: each optional component's row only where it is
    // installed (a saved choice stays reachable so it can be cleared): Streamline's
    // folder for its backend, the third-party MFG Unlocker, the DLSS INT8 runtime; and
    // Reflex 2 Frame Warp's `nvngx_latewarp.dll`, the launcher's Frame Warp add-on.
    if let Some(installed) = installed_for(key) {
        static FOUND: std::sync::OnceLock<[bool; 4]> = std::sync::OnceLock::new();
        let found = FOUND.get_or_init(|| {
            [
                std::env::var_os("CMAC_FG_BACKEND").is_some() || cmac_gpu::slfg::dir().is_some(),
                std::env::var_os("CMAC_MFG_UNLOCKER").is_some() || cmac_gpu::streamline::mfg_unlocker_path().is_some(),
                std::env::var_os("CMAC_DLSS_INT8").is_some()
                    || cmac_gpu::streamline::dlss_int8_dir().is_some_and(|d| cmac_gpu::streamline::dlss_int8_present(&d)),
                cmac_gpu::framewarp::native::may_stand_in() || cmac_gpu::framewarp::latewarp_dll_path().is_some(),
            ]
        });
        if !found[installed] {
            return false;
        }
    }
    !rows::HIDDEN.contains(&key)
        && !(AMD_ONLY.contains(&key) && !cmac_gpu::hwinfo::amd_card())
        // (No choice of FSR 4 on an AMD card not made for it, 2026-12-26.)
        && !(key == "+fsr_version" && cmac_gpu::hwinfo::amd_card_before_fsr4())
        && !(NVIDIA_ONLY.contains(&key) && !cmac_gpu::card_is_nvidia())
}

/// The optional component a row needs installed ([`shown_key`]), by its
/// index there.
fn installed_for(key: &str) -> Option<usize> {
    match key {
        "+fg_backend" => Some(0),
        "+mfg_unlocker" => Some(1),
        "+dlss_int8" => Some(2),
        "frame_warp" | "frame_warp_reach" => Some(3),
        _ => None,
    }
}

/// Rows only an AMD card has (2026-12-11, [`shown_key`]).
const AMD_ONLY: [&str; 2] = ["+fsr_version", "antilag2"];

/// Rows only an NVIDIA card has (2026-12-11, [`shown_key`]): Reflex, NVIDIA's
/// driver setting, NVIDIA's shader heap; the same list CMAC for AMD leaves
/// out (its `look.rs`).
// 2026-12-18: the filter and preset both belong to the DLSS path. 2026-12-19, the add-ons audit:
// DLSS 5's two rows too (NVIDIA's model on DLSS's picture; on an Intel card where cmac plays they
// did nothing). 2026-12-22: and DLSS 5's eight live controls, Beer RR, which runs on DLSS Ray
// Reconstruction, and the shader translator's row (`cmac_gpu::lmb081`, for NVIDIA cards alone); and
// the two rows of Streamline's frame generation and of NVIDIA's ray tracing calls.
const NVIDIA_ONLY: [&str; 24] = [
    "reflex",
    "frame_warp",
    "frame_warp_reach",
    "nvapi_cvv",
    "*heap",
    "+fg_backend",
    "+mfg_unlocker",
    "+upscaler_sharpener",
    "+dlss_preset",
    "+dlss_int8",
    "+shader_translator",
    "neural_rendering",
    "neural_rendering_scale",
    "neural_rendering_passes",
    "neural_rendering_style",
    "neural_rendering_strength",
    "neural_rendering_detail",
    "neural_rendering_local_tone",
    "neural_rendering_skin_detail",
    "neural_rendering_auto_mask",
    "neural_rendering_preset",
    "+rr_raw",
    "+sl_hudless",
    "+rt_nvapi_native",
];

/// The parts of options and cheats, every option shown in one of them.
fn other_parts(s: &State) -> Vec<Part> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    // A row not shown is not put under "Other" either: one the menu no
    // longer shows, and AMD Anti-Lag 2 on an NVIDIA card ([`shown_key`]).
    for (o, opt) in s.opts.iter().enumerate() {
        if !shown_key(opt.def.key) {
            placed[o] = true;
        }
    }
    let folded = rows::MORE.iter().map(|part| (part, rows::MORE_NAME));
    let mut parts: Vec<Part> = rows::LAYOUT
        .iter()
        .map(|part| (part, part.0.key()))
        .chain(folded)
        .map(|((tab, sections), name)| Part {
            tab: *tab,
            name,
            stats: Vec::new(),
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .filter(|&&k| shown_key(k))
                        .filter_map(|&k| {
                            match k {

                                "*see" => return Some(Item::See),
                                "*text" => return Some(Item::Text),
                                "*heap" => return Some(Item::Heap),
                                "*recommend" => return Some(Item::Recommend),
                                "*restart" => return Some(Item::Restart),
                                "*exit" => return Some(Item::Exit),
                                "*export" => return Some(Item::Export),
                                "*import" => return Some(Item::Import),
                                "*console" => return Some(Item::Console),
                                // Under the frame-rate cap, where there is one (2026-12-12).
                                "*frame_cap_typed" => return find("frame_rate").map(|_| Item::TypedCap),
                                _ => {}
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start);
                            }
                            let o = find(k).filter(|&o| matches!(s.opts[o].def.page, Page::Picture | Page::Untested))?;
                            placed[o] = true;
                            Some(Item::Opt(o))
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // (The Controls page's rows were a list of their own here since 2026-12-18, so that the shared
    // layout could not bring input editing back: [`shown_key`] keeps those rows out now.)
    // Tested options this layout does not name: under "Other" in the first part.
    let other: Vec<Item> = (0..s.opts.len()).filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture).map(Item::Opt).collect();
    parts[0].sections.push(Section { title: rows::OTHER, items: other });
    // 2026-12-18: distinguish experimental fields from verified controls.
    // Honour the same hidden-row filter as for picture settings so known
    // unused fields cannot reappear in an experimental group.
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if !placed[o] && opt.def.page == Page::Untested {
            let at = UNTESTED_TABS.iter().position(|&t| t == rows::untested_tab(opt.def.key)).unwrap_or(0);
            untested[at].push(Item::Opt(o));
        }
    }
    for (tab, items) in UNTESTED_TABS.iter().zip(untested) {
        let section = Section { title: rows::UNTESTED, items };
        match parts.iter_mut().find(|p| p.tab == *tab) {
            Some(part) => part.sections.push(section),
            None => parts.push(Part { tab: *tab, name: tab.key(), sections: vec![section], stats: Vec::new() }),
        }
    }
    // Mudskipper's Cheats tab, last, never shown since 2026-12-11 (2026-12-07,
    // plan UI-7, as MUD_CHEATS does there).
    if super::extra::cheats_tab() {
        parts.push(Part {
            tab: rows::Tab::Cheats,
            name: rows::Tab::Cheats.key(),
            stats: Vec::new(),
            sections: CHEAT_SECTIONS
                .iter()
                .map(|(title, rows)| Section { title, items: rows.iter().map(|&i| Item::Cheat(i)).collect() })
                .collect(),
        });
    }
    // Mudskipper's Tools buttons with the page's other rows few need (2026-12-07:
    // Mudskipper's menu items in cmac's menu), a row of the same section after them.
    if let Some(part) = parts.iter_mut().find(|p| p.tab == rows::Tab::Tools && p.name == rows::MORE_NAME) {
        let mut own = std::mem::take(&mut part.sections);
        for (title, tools) in TOOL_SECTIONS {
            let mut items: Vec<Item> = tools.iter().map(|&i| Item::Tool(i)).collect();
            if let Some(i) = own.iter().position(|section| section.title == title) {
                items.extend(own.remove(i).items);
            }
            part.sections.push(Section { title, items });
        }
        part.sections.extend(own);
    }
    // The achievements first of all, where the menu opens (2026-12-22): above the first heading,
    // in a section of the page's own name, which gets none ([`slots`]).
    if let Some(i) = TOOL_ROWS.iter().position(|k| *k == ACHIEVEMENTS) {
        parts[0].sections.insert(0, Section { title: PAGES[0].name, items: vec![Item::Tool(i)] });
    }
    for p in &mut parts {
        p.sections.retain(|s| !s.items.is_empty());
    }
    parts.retain(|p| !p.sections.is_empty());
    parts
}

/// The page's lines in order: for a page of groups each group, and an open
/// group's headings and rows; for the others the headings and rows.
fn slots(s: &State, page: &Shown) -> Vec<Slot> {
    let mut out = Vec::new();
    for (i, part) in page.parts.iter().enumerate() {
        let groups = collapsible(page, part);
        if groups {
            out.push(Slot::Group(i));
            if !more::is_open(s, page.def, part.name) {
                continue;
            }
        }
        for section in &part.sections {
            // 2026-12-18: omit duplicate page headings so the display rows
            // fit together, including gamma and exposure, at normal scale.
            let repeated_title = out.is_empty() && t(section.title) == t(PAGES[page.def].name);
            if !(repeated_title || groups && section.title == part.name) {
                out.push(Slot::Heading(section.title));
            }
            out.extend(section.items.iter().map(|&item| Slot::Item(i, item)));
        }
    }
    out
}

/// What the keys move between on the page.
fn entries(s: &State, page: &Shown) -> Vec<Entry> {
    slots(s, page)
        .into_iter()
        .filter_map(|slot| match slot {
            Slot::Group(i) => Some(Entry::Group(page.parts[i].name)),
            Slot::Heading(_) => None,
            Slot::Item(_, item) => Some(Entry::Item(item)),
        })
        .collect()
}

/// Every row of the page, in its closed groups too (for its reset).
fn all_items(page: &Shown) -> Vec<Item> {
    page.parts.iter().flat_map(|p| p.sections.iter().flat_map(|s| s.items.iter().copied())).collect()
}

// 2026-12-18: the page shortcut only resets graphics. Never reset
// controls.ini from the feedback page, even when using a controller.
fn can_reset_page(s: &State, page: &Shown) -> bool {
    all_items(page).iter().any(|item| matches!(item, Item::Opt(o) if s.opts[*o].env.is_none()))
}

/// Reset of option `o`, for the row's X and the page's Y: to the value
/// recommended for this PC, else to its default (2026-12-22, the F1 plan's
/// step 5, `recommend::reset_in`). It was the raw default for every option,
/// which is frame generation off, the upscaler's performance mode and the
/// game's own frame-rate cap. False when the option is left as it is,
/// because the reset would make it worse.
fn reset_opt(s: &mut State, o: usize) -> bool {
    use super::recommend::ResetTo;
    match super::recommend::reset(s, o) {
        ResetTo::Recommended(i) => menu::change(s, o, Some(i)),
        ResetTo::Default => menu::change(s, o, None),
        ResetTo::Kept => return false,
    }
    true
}

// 2026-12-18: expose Xbox and PS5 only. Preserve the existing automatic
// default, launcher overrides and legacy profiles until the user edits them.
// Indices refer to the unchanged prompts table in extra::STARTS.
const ICONS: [(usize, &str); 2] = [(1, "Xbox"), (2, "PS5")];

fn icons(i: usize) -> bool {
    super::extra::STARTS[i].key == "prompts"
}

fn icon_choice(index: usize) -> Option<usize> {
    ICONS.iter().position(|&(stored, _)| stored == index)
}

fn t(key: &str) -> &str {
    cmac_core::i18n::text(key)
}

/// Whether an option's choices are off and on alone.
fn off_or_on(opt: &super::Opt) -> bool {
    matches!(opt.def.choices, [off, on] if off.text == "off" && on.text == "on")
}

/// What such an option is at its default: the engine's own, or the title's once it is known; none
/// for every other option, and until then.
fn default_on(opt: &super::Opt) -> Option<bool> {
    if !off_or_on(opt) {
        return None;
    }
    if super::taa_skipped(opt.def.key) {
        return Some(false);
    }
    match (opt.def.target.layer_default(), opt.title) {
        (Some("on"), _) => Some(true),
        (Some("off"), _) => Some(false),
        (Some(_), _) | (None, None) => None,
        (None, Some(v)) => opt.def.choices.iter().position(|c| (c.value - v).abs() < 1e-4).map(|i| i == 1),
    }
}

/// Where such an option stands: a row of it is a switch, off on the left and on on the right, and
/// its default no third place among them (2026-12-26; at its default it was a list of three before).
fn switch_at(opt: &super::Opt) -> Option<bool> {
    if off_or_on(opt) { opt.wanted.map(|i| i == 1).or_else(|| default_on(opt)) } else { None }
}

/// The picks option `o`'s row goes through ([`menu::index`]), and the place among them it has.
fn picks(s: &State, o: usize) -> (Vec<usize>, usize) {
    if let Some(on) = switch_at(&s.opts[o]) {
        return (vec![1, 2], usize::from(on));
    }
    let offered = menu::offered(s, o);
    let set = menu::index(s.opts[o].wanted);
    let at = offered.iter().position(|&i| i == set).unwrap_or(0);
    (offered, at)
}

/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        // The choices the menu offers, and where the one set stands among them.
        Item::Opt(o) if s.opts[o].env.is_none() => {
            let (picks, at) = picks(s, o);
            Some((picks.len(), at))
        }

        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if icons(i) && !super::extra::fixed(i) => {
            Some((ICONS.len(), icon_choice(super::extra::current(s, i)).unwrap_or_default()))
        }
        Item::Start(i) if !super::extra::fixed(i) => {
            let order = super::extra::shown_order(&super::extra::STARTS[i]);
            let now = super::extra::current(s, i);
            Some((order.len(), order.iter().position(|&n| n == now).unwrap_or(0)))
        }
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::Console if !menu::console_fixed() => Some((2, usize::from(menu::series_s(s)))),
        Item::Cheat(i) => match CHEAT_ROWS[i] {
            Cheat::GodMode(_) => Some((2, usize::from(title_cheats::god_mode()))),
            Cheat::SetHour(_) => Some((24, usize::from(s.menu.look.hour))),
            // No list for the vehicles: the game has hundreds; the arrows step (2026-12-09).
            _ => None,
        },
        _ => None,
    }
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            // `to` counts the offered choices.
            let (picks, at) = picks(s, o);
            if to != at && let Some(&to) = picks.get(to) {
                menu::change(s, o, menu::pick(to));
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
        Item::Start(i) if icons(i) => {
            if let Some(&(stored, _)) = ICONS.get(to)
                && !super::extra::fixed(i) && super::extra::current(s, i) != stored
            {
                super::extra::set(s, i, stored);
            }
        }
        Item::Start(i) => {
            // (`to` counts them as they are shown, 2026-12-26.)
            let Some(&to) = super::extra::shown_order(&super::extra::STARTS[i]).get(to) else { return };
            // (2026-12-11, round 3 upstream sync: upstream #2626, Youness El
            // Alami, 792dc65c: a sensitivity between two presets is set to the
            // one picked, though the nearest preset's index is the one asked.)
            if !super::extra::selection(s, i).selected(to) {
                super::extra::set(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::Console => {
            if (to == 1) != menu::series_s(s) {
                menu::switch_console(s);
            }
        }
        // (The typed cap has no list: 2026-12-12.)
        Item::Restart | Item::Exit | Item::Export | Item::Import | Item::Recommend | Item::Stat(..) | Item::Tool(_) | Item::TypedCap => {}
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
            c => title_cheats::ask(c),
        },
    }
}

// ---------------------------------------------------------------- opening and closing

/// The rows whose change waits for a restart, as they stand: key, name,
/// value, and whether it waits now (2026-12-09, for the question on closing).
fn restart_values(s: &State) -> Vec<(String, String, String, bool)> {
    let mut out = Vec::new();
    for opt in &s.opts {
        if opt.env.is_none() && matches!(opt.when(s.live), When::Start(_)) {
            out.push((opt.def.key.to_owned(), menu::setting_label(opt.def).to_owned(), format!("{:?}", opt.wanted), opt.wanted != opt.running));
        }
    }
    for (i, start) in super::extra::STARTS.iter().enumerate() {
        if waits_for_restart(start.key) && !super::extra::fixed(i) && shown_key(&format!("+{}", start.key)) {
            let label = menu::start_label(start.key).to_owned();
            // (Set back to what this run started with, a row of the menu's
            // file waits no more: 2026-12-22, `extra::waiting`.)
            let waits = start.store != super::extra::Store::Menu || super::extra::waiting(s, i);
            out.push((format!("+{}", start.key), label, super::extra::current(s, i).to_string(), waits));
        }
    }
    let read = super::extra::heap();
    let asked = super::extra::asked();
    out.push(("*heap".to_owned(), t("look.heap.label").to_owned(), format!("{asked:?}"), asked.is_some_and(|a| Some(Some(a)) != read)));
    if !menu::console_fixed() {
        let chosen = menu::series_s(s);
        let running = crate::console::current() == crate::console::Console::SeriesS;
        out.push(("*console".to_owned(), t("look.console.label").to_owned(), chosen.to_string(), chosen != running));
    }
    out
}

/// The names of the rows changed since the menu opened whose change still
/// waits for a restart.
fn restart_changes(s: &State) -> Vec<String> {
    let before = &s.menu.look.at_open;
    restart_values(s)
        .into_iter()
        .filter(|(key, _, value, waits)| *waits && before.iter().find(|b| b.0 == *key).is_none_or(|b| b.2 != *value))
        .map(|(_, name, _, _)| name)
        .collect()
}

/// The menu opened: the page list has the keys, the groups are as they were left (closed until
/// 2026-12-30), and what waits for a restart now is noted (2026-12-09).
pub(super) fn opened(s: &mut State) {
    // (A theme picked in the launcher since: 2026-12-30.)
    cmac_gpu::overlay::wear_theme();
    let values = restart_values(s);
    let p = &mut s.menu.look;
    p.in_pages = true;
    p.open.fill(None);
    p.ask_reset = false;
    p.ask_restart = None;
    p.choosing = None;
    // (Nothing is being typed at an opening: 2026-12-12.)
    p.typing = None;
    p.at_open = values;
    more::opened(s);
}

/// Whether the menu may close now. With changes made since it opened that
/// wait for a restart it asks first, restart now or later, and stays open;
/// closing again while it asks is "later" (2026-12-09).
pub(super) fn may_close(s: &mut State) -> bool {
    if menu::classic(s) || s.opts.is_empty() || s.menu.review.is_some() {
        return true;
    }
    if s.menu.look.ask_restart.take().is_some() {
        return true;
    }
    let names = restart_changes(s);
    if names.is_empty() {
        return true;
    }
    s.menu.look.ask_restart = Some(names);
    s.menu.look.ask_reset = false;
    s.menu.look.choosing = None;
    false
}

/// A row that cannot be changed here: why, at the foot, and the row shakes its head (2026-12-22).
fn refuse(s: &mut State, why: String) {
    super::sheet::tell(super::sheet::Sign::Refused, t("look.sheet.refused").to_owned());
    s.menu.note = Some(why);
}

/// Closes the menu, asking first as [`may_close`] does.
pub(super) fn leave(s: &mut State) {
    if may_close(s) {
        menu::close(s);
    }
}

// ---------------------------------------------------------------- keys

/// The page shown's place among `pages`, the first if it is not there.
fn page_at(s: &State, pages: &[Shown]) -> usize {
    pages.iter().position(|p| p.def == s.menu.look.page).unwrap_or(0)
}

/// The menu's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let pages = pages(s);
    if pages.is_empty() {
        return;
    }
    s.menu.look.row.resize(PAGES.len(), 0);
    let at_page = page_at(s, &pages);
    s.menu.look.page = pages[at_page].def;
    let page = &pages[at_page];
    let list = entries(s, page);
    let row = &mut s.menu.look.row[page.def];
    *row = (*row).min(list.len().saturating_sub(1));
    let at = *row;
    let armed = s.menu.note.as_deref() == Some(t("look.restart.again"));
    let armed_exit = s.menu.note.as_deref() == Some(t("look.exit.again"));
    s.menu.note = None;
    // Restart for the changes made? Now, or later (the menu closes).
    if s.menu.look.ask_restart.is_some() {
        if act & CONFIRM != 0 {
            if !super::extra::restart(s) {
                s.menu.look.ask_restart = None;
                s.menu.note = Some(t("look.restart.failed").to_owned());
            }
        } else if act & BACK != 0 {
            s.menu.look.ask_restart = None;
            menu::close(s);
        }
        return;
    }
    // Reset the page? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            // To this PC's recommended values (2026-12-22, `reset_opt`);
            // what it leaves as it is, is said.
            let mut kept = Vec::new();
            for item in all_items(page) {
                if let Item::Opt(o) = item
                    && s.opts[o].env.is_none()
                    && !reset_opt(s, o)
                {
                    kept.push(menu::setting_label(s.opts[o].def).to_owned());
                }
            }
            if !kept.is_empty() {
                s.menu.note = Some(cmac_core::i18n::format("look.reset.kept", &[&kept.join(", ")]));
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // The search takes the rest while it is open (2026-12-22).
    if more::finding(s) {
        more::act(s, act);
        return;
    }
    // Typing the custom frame-rate cap (2026-12-12, [`Item::TypedCap`]):
    // Enter sets what was typed (nothing typed: off), Esc leaves the cap as
    // it was; nothing else moves while it is open.
    if let Some(text) = s.menu.look.typing.clone() {
        if act & CONFIRM != 0 {
            s.menu.look.typing = None;
            if text.is_empty() {
                menu::set_typed_cap(s, None);
            } else if let Some(cap) = menu::typed_cap_of(&text) {
                menu::set_typed_cap(s, Some(cap));
            } else {
                s.menu.note = Some(t("look.frame_cap_typed.refused").to_owned());
            }
        } else if act & BACK != 0 {
            s.menu.look.typing = None;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = (match list.get(at) {
            Some(Entry::Item(i)) => values_of(s, i),
            _ => None,
        }) else {
            s.menu.look.choosing = None;
            return;
        };
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            if let Some(&Entry::Item(item)) = list.get(at) {
                set_to(s, item, k);
            }
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    // Q and E (LB and RB) turn the pages from anywhere.
    let n = pages.len();
    if act & (PREV_PAGE | NEXT_PAGE) != 0 {
        let to = if act & PREV_PAGE != 0 { (at_page + n - 1) % n } else { (at_page + 1) % n };
        s.menu.look.page = pages[to].def;
        return;
    }
    if act & RESET_ALL != 0 && !s.menu.look.in_pages {
        s.menu.look.ask_reset = can_reset_page(s, page);
        return;
    }
    // In the page list: up and down pick the page, right or Enter go into it.
    if s.menu.look.in_pages {
        if act & UP != 0 {
            s.menu.look.page = pages[(at_page + n - 1) % n].def;
        } else if act & DOWN != 0 {
            s.menu.look.page = pages[(at_page + 1) % n].def;
        } else if act & (RIGHT | CONFIRM) != 0 && !list.is_empty() {
            s.menu.look.in_pages = false;
        } else if act & RESET != 0 {
            super::sheet::awards::open(None);
        } else if act & BACK != 0 {
            leave(s);
        }
        return;
    }
    if list.is_empty() {
        s.menu.look.in_pages = true;
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[page.def] = (at + list.len() - 1) % list.len();
        return;
    }
    if act & DOWN != 0 {
        s.menu.look.row[page.def] = (at + 1) % list.len();
        return;
    }
    // A group: Enter opens or closes it, right opens, left closes; one is
    // open at a time, the cursor stays on it.
    if let Some(&Entry::Group(tab)) = list.get(at) {
        let open = more::is_open(s, page.def, tab);
        let to = if act & CONFIRM != 0 {
            Some(!open)
        } else if act & RIGHT != 0 {
            Some(true)
        } else if act & LEFT != 0 {
            Some(false)
        } else {
            None
        };
        if let Some(to) = to {
            more::set_open(s, page.def, tab, to);
            more::keep_open(s);
            let now = entries(s, page);
            if let Some(i) = now.iter().position(|e| *e == Entry::Group(tab)) {
                s.menu.look.row[page.def] = i;
            }
        } else if act & BACK != 0 {
            s.menu.look.in_pages = true;
        }
        return;
    }
    let Some(&Entry::Item(item)) = list.get(at) else { return };
    if act & CONFIRM != 0
        && let Some((n, now)) = values_of(s, &item)
        && n > 2
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match item {
            Item::Export => {
                if act & CONFIRM != 0 {
                    // (The folder it opens has `settings.ini` as the menu
                    // shows it: 2026-12-22, a change is written after a pause.)
                    menu::flush(s);
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Item::Import => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Item::Recommend => {
                if act & CONFIRM != 0 {
                    super::recommend::open(s, false);
                }
            }
            Item::Restart => {
                if act & CONFIRM != 0 {
                    if !armed {
                        s.menu.note = Some(t("look.restart.again").to_owned());
                    } else if !super::extra::restart(s) {
                        s.menu.note = Some(t("look.restart.failed").to_owned());
                    }
                }
            }
            Item::Exit => {
                if act & CONFIRM != 0 {
                    if armed_exit {
                        super::extra::exit(s);
                    }
                    s.menu.note = Some(t("look.exit.again").to_owned());
                }
            }

            Item::Text => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Item::Heap => {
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
            Item::Start(i) if super::extra::STARTS[i].key == "graphics_preset" => {
                if act & CONFIRM != 0 {
                    super::extra::toggle_performance_preset(s);
                } else if act & RIGHT != 0 {
                    super::extra::apply_performance_preset(s);
                } else if act & (RESET | LEFT) != 0 {
                    super::extra::restore_performance_preset(s);
                }
            }
            Item::Start(i) if super::extra::fixed(i) => refuse(s, t("look.start.fixed").to_owned()),
            Item::Start(i) if icons(i) => {
                if act & RESET != 0 {
                    super::extra::set(s, i, super::extra::rest_of(s, i));
                } else {
                    let next = icon_choice(super::extra::current(s, i)).map_or(usize::from(back), |at| 1 - at);
                    set_to(s, item, next);
                }
            }
            Item::Start(i) => {
                let order = super::extra::shown_order(&super::extra::STARTS[i]);
                let n = order.len();
                let kept = super::extra::current(s, i);
                let now = order.iter().position(|&v| v == kept).unwrap_or(0);
                // (Reset is the value the row has with nothing kept, `extra::rest_of`: not always the first.)
                let to = if act & RESET != 0 {
                    super::extra::rest_of(s, i)
                } else if back {
                    order[(now + n - 1) % n]
                } else {
                    order[(now + 1) % n]
                };
                super::extra::set(s, i, to);
            }
            Item::See => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(2);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Item::Cheat(i) => match CHEAT_ROWS[i] {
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
                    // Through every vehicle the game has, by kind (2026-12-09).
                    let n = title_cheats::vehicle_count().max(1);
                    s.menu.look.vehicle = if back { (s.menu.look.vehicle % n + n - 1) % n } else { (s.menu.look.vehicle + 1) % n };
                }
                // A press of A makes the cheat.
                _ if act & CONFIRM != 0 => title_cheats::ask(cheat_of(s, i)),
                _ => {}
            },
            Item::Console if menu::console_fixed() => refuse(s, t("look.console.cli").to_owned()),
            Item::Console => {
                if act & RESET == 0 || menu::series_s(s) {
                    menu::switch_console(s);
                }
            }
            // The Performance figures are only shown.
            Item::Stat(..) => {}
            // A Tools button: A presses it (2026-12-07, as on Mudskipper).
            Item::Tool(i) => {
                if act & CONFIRM != 0 {
                    s.menu.note = press_tool(i);
                }
            }
            // The typed frame-rate cap (2026-12-12): Enter opens it for
            // typing, the arrows step it by 5 (from the cap there is now, 60
            // where it is uncapped), Space or X turns it off.
            Item::TypedCap => {
                if act & RESET != 0 {
                    menu::set_typed_cap(s, None);
                } else if act & CONFIRM != 0 {
                    s.menu.look.typing = Some(String::new());
                } else {
                    let o = s.opts.iter().position(|o| o.def.key == "frame_rate");
                    let now = typed_cap(s)
                        .or_else(|| o.and_then(|o| s.opts[o].written()).map(|v| v as u32).filter(|v| menu::TYPED_CAPS.contains(v)))
                        .unwrap_or(60);
                    let to = if back { now.saturating_sub(TYPED_CAP_STEP) } else { now + TYPED_CAP_STEP };
                    let to = to.clamp(*menu::TYPED_CAPS.start(), *menu::TYPED_CAPS.end());
                    menu::set_typed_cap(s, Some(to));
                }
            }
            Item::Opt(o) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => refuse(s, cmac_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => {
                    if !reset_opt(s, o) {
                        s.menu.note = Some(cmac_core::i18n::format("look.reset.kept", &[&menu::setting_label(s.opts[o].def)]));
                    }
                }
                None => {
                    // Round the offered choices.
                    let (picks, at) = picks(s, o);
                    let next = menu::step_offered(&picks, picks.get(at).copied().unwrap_or(0), !back);
                    menu::change(s, o, menu::pick(next));
                }
            },
        }
    } else if act & BACK != 0 {
        // Back from the rows goes to the page list; from there it closes.
        s.menu.look.in_pages = true;
    }
}

// ---------------------------------------------------------------- mouse

/// Where the last picture put what a mouse can use, and the size it was
/// painted at (2026-12-09: the sidebar look takes clicks).
static HITS: Mutex<Option<(u32, u32, Hits)>> = Mutex::new(None);

/// A click of the left button at `(x, y)` of a window `w` x `h` (its client
/// area) while the menu shows: what it is on, as the keys would do it. A
/// page is opened, a group opened or closed, a row picked (and pressed when
/// picked already), an arrow steps the value, a foot button presses its key.
pub(super) fn click(s: &mut State, x: f32, y: f32, w: f32, h: f32) {
    if menu::classic(s) || w <= 0.0 || h <= 0.0 {
        return;
    }
    let Some((hit, at)) = ({
        let held = HITS.lock().unwrap_or_else(|e| e.into_inner());
        // 2026-12-18: invert the overlay's centered aspect correction. This
        // keeps clicks over their rows on letterboxed and ultrawide clients.
        held.as_ref().map(|(pw, ph, hits)| {
            let [l, t, sw, sh] = cmac_gpu::planes::picture_area([w as u32, h as u32], (*pw, *ph));
            let at = ((x / w - l) * *pw as f32 / sw, (y / h - t) * *ph as f32 / sh);
            (hits.at(at.0, at.1), at)
        })
    }) else {
        return;
    };
    // A click on the game beside the drawers closes the menu, as in another port
    // (`larp-ingame-ui/src/shell.rs`, node::SCRIM; 2026-12-22): asked first, as F1 is, where a
    // change waits for a restart. Not while a number is typed (2026-12-18, below). On what is
    // said of the last change it takes that back.
    if s.menu.look.ask_restart.is_none() && !s.menu.look.ask_reset && super::sheet::on_toast(at.0, at.1) {
        more::undo(s);
        return;
    }
    if hit == Hit::Nothing && s.menu.look.typing.is_none() && super::sheet::beside(at.0, at.1) {
        if s.menu.look.ask_restart.is_none() && !s.menu.look.ask_reset {
            leave(s);
        }
        return;
    }
    // A question: its two answers.
    if s.menu.look.ask_restart.is_some() || s.menu.look.ask_reset {
        if let Hit::Button(b) = hit {
            act_on(s, if b == 0 { CONFIRM } else { BACK });
        }
        return;
    }
    // The sheet's own buttons, and the search's rows (2026-12-22).
    if let Hit::Button(b) = hit && b >= super::sheet::RESTART_NOW {
        more::press(s, b);
        return;
    }
    if more::finding(s) {
        more::click(s, hit);
        return;
    }
    // 2026-12-18: a click outside the floating panel must not submit an
    // unfinished cap. A choice on the card follows the same validation
    // and confirmation path as a keyboard or controller selection.
    if hit == Hit::Nothing {
        return;
    }
    if let Hit::Button(b) = hit && b >= OPTION_BUTTON {
        let pages = pages(s);
        let Some(page) = pages.get(page_at(s, &pages)) else { return };
        let index = b - OPTION_BUTTON;
        let row = s.menu.look.row.get(page.def).copied().unwrap_or(0);
        if !s.menu.look.in_pages && s.menu.look.typing.is_none()
            && let Some(Entry::Item(item)) = entries(s, page).get(row)
            && values_of(s, item).is_some_and(|(len, _)| index < len)
        {
            s.menu.look.choosing = Some(index);
            // (A click that chooses counts as the key would: `super::sheet`.)
            super::sheet::tap(CONFIRM, std::time::Instant::now());
            act_on(s, CONFIRM);
        }
        return;
    }
    // A click while a cap is typed sets it, as Enter does (2026-12-12, the
    // typed frame-rate cap).
    if s.menu.look.typing.is_some() {
        act_on(s, CONFIRM);
        return;
    }
    match hit {
        Hit::Tab(i) => {
            let pages = pages(s);
            if let Some(p) = pages.get(i) {
                s.menu.look.page = p.def;
                s.menu.look.choosing = None;
                s.menu.look.in_pages = false;
            }
        }
        Hit::Row(line) => {
            let pages = pages(s);
            let Some(page) = pages.get(page_at(s, &pages)) else { return };
            // The line's entry: the lines are the slots in order.
            let Some(entry) = slots(s, page)
                .into_iter()
                .take(line + 1)
                .filter(|slot| !matches!(slot, Slot::Heading(_)))
                .count()
                .checked_sub(1)
            else {
                return;
            };
            let again = !s.menu.look.in_pages && s.menu.look.row.get(page.def) == Some(&entry);
            s.menu.look.row.resize(PAGES.len(), 0);
            s.menu.look.row[page.def] = entry;
            s.menu.look.in_pages = false;
            s.menu.look.choosing = None;
            let group = matches!(entries(s, page).get(entry), Some(Entry::Group(_)));
            if group || again {
                super::sheet::tap(CONFIRM, std::time::Instant::now());
                act_on(s, CONFIRM);
            }
        }
        Hit::Arrow { line, right } => {
            click_row(s, line);
            // (The arrow clicked is pushed as the key's would be: `super::sheet`.)
            super::sheet::tap(if right { RIGHT } else { LEFT }, std::time::Instant::now());
            act_on(s, if right { RIGHT } else { LEFT });
        }
        Hit::Button(b) => {
            // Footer buttons vary by selection. Use the same row for the
            // mouse hit as the painter used for the button labels (2026-12-18).
            let pages = pages(s);
            let Some(page) = pages.get(page_at(s, &pages)) else { return };
            let list = entries(s, page);
            let row = s.menu.look.row.get(page.def).copied().unwrap_or(0).min(list.len().saturating_sub(1));
            let key = foot_buttons(s, page, list.get(row)).get(b).map(|(_, k)| *k);
            let act = match key {
                Some('Y') => RESET_ALL,
                Some('X') => RESET,
                Some('A') => CONFIRM,
                Some('B') => BACK,
                _ => 0,
            };
            if act != 0 {
                super::sheet::tap(act, std::time::Instant::now());
                act_on(s, act);
            }
        }
        Hit::Track { .. } | Hit::Nothing => {}
    }
}

/// Picks the row on `line` of the page shown.
fn click_row(s: &mut State, line: usize) {
    let pages = pages(s);
    let Some(page) = pages.get(page_at(s, &pages)) else { return };
    let count = slots(s, page).into_iter().take(line + 1).filter(|slot| !matches!(slot, Slot::Heading(_))).count();
    if let Some(entry) = count.checked_sub(1) {
        s.menu.look.row.resize(PAGES.len(), 0);
        s.menu.look.row[page.def] = entry;
        s.menu.look.in_pages = false;
        s.menu.look.choosing = None;
    }
}

/// The wheel turned while the menu shows: the cursor moves a line a notch.
pub(super) fn wheel(s: &mut State, notches: i32) {
    if menu::classic(s) || notches == 0 {
        return;
    }
    let act = if notches > 0 { UP } else { DOWN };
    for _ in 0..notches.unsigned_abs().min(8) {
        act_on(s, act);
    }
}

// ---------------------------------------------------------------- the picture

/// The sizes of the new look's text: kept value, message key, scale.
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

pub(super) fn text_size(s: &State) -> (&'static str, &'static str, f32) {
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

/// The default upscaler's or frame generator's name: GDFG for the generator on an AMD card (`amd`),
/// which has no DLSS and is offered no other of its own.
fn default_maker_name(target: cmac_game::settings::Target, amd: bool) -> &'static str {
    if amd && target == cmac_game::settings::Target::FrameGenerator { "GDFG" } else { "DLSS / FSR" }
}

/// The value an option stands for at its default, named as a game's menu
/// names it, not "game (2)" (2026-12-09): the game's own value by its choice's name ("High"), the engine's
/// by its own ("DLSS or FSR"); "Game's choice" until the game's is known.
fn default_name(opt: &super::Opt) -> String {
    // 2026-12-18: the compact F1 value and its checked option must show
    // both fallback technologies on a single line.
    if matches!(opt.def.target, cmac_game::settings::Target::Upscaler | cmac_game::settings::Target::FrameGenerator) {
        return default_maker_name(opt.def.target, menu::Card::now().amd).to_owned();
    }
    // (Named "Default" itself.)
    if opt.def.target == cmac_game::settings::Target::TextureDetail {
        return opt.display_text(None);
    }
    if opt.def.target.layer_default().is_none()
        && !super::taa_skipped(opt.def.key)
        && let Some(v) = opt.title
    {
        return match opt.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            Some(c) => super::display_choice(opt.def.target, c.text),
            None => opt.number(v),
        };
    }
    // "Default (DLSS or FSR)", "Default (0)": what is in the brackets.
    let shown = opt.display_text(None);
    match shown.rsplit_once('(').and_then(|(_, r)| r.strip_suffix(')')).map(str::trim) {
        Some(inner) if !inner.is_empty() => inner.to_owned(),
        _ => t("look.value.game_choice").to_owned(),
    }
}

/// A row of the page as a line of the picture; `pending` is set when its
/// change waits for a restart.
fn line_of(s: &State, part: &Part, item: Item, pending_any: &mut bool) -> SideLine {
    let plain = |label: String, value: String| SideLine::Row {
        label,
        values: vec![value.clone()],
        value,
        control: Control::Choice,
        dim: false,
        pending: false,
        default: false,
    };
    match item {

        Item::Export => plain(t("look.share.export.label").to_owned(), t("look.share.export.value").to_owned()),
        Item::Import => plain(t("look.share.import.label").to_owned(), t("look.share.import.value").to_owned()),
        Item::Recommend => plain(t("recommend.row.label").to_owned(), t("recommend.row.value").to_owned()),
        Item::Restart => plain(t("look.restart.label").to_owned(), t("look.restart.value").to_owned()),
        Item::Exit => plain(t("look.exit.label").to_owned(), t("look.exit.value").to_owned()),
        // The typed frame-rate cap (2026-12-12): what is being typed with a
        // cursor, else the cap set, else off (the cap's choice above applies).
        Item::TypedCap => {
            let typed = typed_cap(s);
            // (In an input box since 2026-12-12 evening: the digits typed with a caret in a lit frame, else what is
            // set. Mudskipper's menu draws the same box.)
            let value = match (&s.menu.look.typing, typed) {
                (Some(text), _) => text.clone(),
                (None, Some(cap)) => format!("{cap} fps"),
                (None, None) => t("menu.choice.off").to_owned(),
            };
            let fixed = s.opts.iter().any(|o| o.def.key == "frame_rate" && o.env.is_some());
            SideLine::Row {
                label: t("look.frame_cap_typed.label").to_owned(),
                values: vec![value.clone()],
                value,
                control: Control::Input(s.menu.look.typing.is_some()),
                dim: fixed,
                pending: false,
                default: typed.is_none() && s.menu.look.typing.is_none(),
            }
        }
        Item::Text => SideLine::Row {
            label: t("look.text.label").to_owned(),
            value: t(text_size(s).1).to_owned(),
            values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
            control: Control::Choice,
            dim: false,
            pending: false,
            default: false,
        },
        Item::Heap => {
            let read = super::extra::heap();
            let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
            *pending_any |= pending;
            let shown = super::extra::asked().map(Some).or(read);
            SideLine::Row {
                label: t("look.heap.label").to_owned(),
                value: shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name),
                values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                control: Control::Choice,
                dim: read.is_none(),
                pending,
                default: false,
            }
        }
        Item::Start(i) if icons(i) => {
            let at = super::extra::current(s, i);
            let name = icon_choice(at).map_or_else(
                || super::extra::name(super::extra::STARTS[i].values[at].1),
                |j| ICONS[j].1,
            );
            // The mark of a change that waits for a restart, as below (2026-12-22).
            let pending = super::extra::waiting(s, i);
            *pending_any |= pending;
            SideLine::Row {
                label: menu::start_label("prompts").to_owned(),
                value: name.to_owned(),
                values: ICONS.iter().map(|&(_, label)| label.to_owned()).collect(),
                control: Control::Choice,
                dim: super::extra::fixed(i),
                pending,
                default: at == 0,
            }
        }
        Item::Start(i) => {
            let o = &super::extra::STARTS[i];
            // (Upstream #2626, 2026-12-11: a sensitivity between the presets
            // shows as it is, not as the nearest preset.)
            let at = super::extra::selection(s, i);
            let fixed = super::extra::fixed(i);
            let values: Vec<String> = super::extra::shown_order(o).into_iter().map(|n| super::extra::name(o.values[n].1).to_owned()).collect();
            let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
            // A start row changed from what this run started with shows the
            // mark of a change that waits for a restart, as an option's row
            // does (2026-12-22, the F1 plan's step 4: it never did, so nothing
            // on the row said that the change was not in the game yet).
            let pending = super::extra::waiting(s, i);
            *pending_any |= pending;
            SideLine::Row {
                label: menu::row_name(menu::start_label(o.key)),
                value: at.custom.map_or_else(|| super::extra::name(o.values[at.index].1).to_owned(), |sens| sens.to_string()),
                // (By its word: a row's value for On need not be "1", as 16x filtering's "16".)
                control: if off_on { Control::Switch(o.values[at.index].1 == "menu.choice.on") } else { Control::Choice },
                values,
                dim: fixed || (o.key == "rr_raw" && super::beer_rr::needs_rr(s)),
                pending,
                default: false,
            }
        }
        Item::See => SideLine::Row {
            label: t("look.see.label").to_owned(),
            value: format!("{} %", menu::see(s)),
            values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
            control: Control::Choice,
            dim: false,
            pending: false,
            default: false,
        },
        Item::Console => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let pending = !menu::console_fixed() && chosen != running;
            *pending_any |= pending;
            let words = [console_name(false).to_owned(), console_name(true).to_owned()];
            SideLine::Row {
                label: t("look.console.label").to_owned(),
                value: words[usize::from(chosen)].clone(),
                values: words.to_vec(),
                control: Control::Choice,
                dim: menu::console_fixed(),
                pending,
                default: false,
            }
        }
        Item::Stat(sec, row) => {
            // A figure: its value alone (no arrows), the pink dot if it is worth a look.
            let (label, value, warn) = super::perftab::row(&part.stats, sec, row);
            SideLine::Row { label, values: vec![value.clone()], value, control: Control::Choice, dim: false, pending: warn, default: false }
        }
        // A Tools button: its word alone, as the restart's (2026-12-07).
        Item::Tool(i) => plain(t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned(), tool_button(i)),
        Item::Cheat(i) => {
            let (value, values, control) = cheat_values(s, i);
            SideLine::Row {
                label: CHEAT_ROWS[i].label().to_owned(),
                value,
                values,
                control,
                dim: !matches!(title_cheats::offered(CHEAT_ROWS[i]), Some(Ok(()))),
                pending: false,
                default: false,
            }
        }
        Item::Opt(o) => {
            let opt = &s.opts[o];
            let label = menu::row_name(menu::setting_label(opt.def));
            match &opt.env {
                Some((text, value)) => {
                    // (The launcher's switch says `up1`: named as the row names it.)
                    let text = match opt.def.target {
                        cmac_game::settings::Target::TextureDetail => super::display_choice(opt.def.target, &opt.number(*value)),
                        _ => text.clone(),
                    };
                    SideLine::Row {
                        label,
                        value: text.clone(),
                        values: vec![text],
                        control: Control::Choice,
                        dim: true,
                        pending: false,
                        default: false,
                    }
                }
                None => {
                    // Only the choices offered; the one set is always among them.
                    let (picks, set) = picks(s, o);
                    let values: Vec<String> = picks
                        .iter()
                        .map(|&j| {
                            let at = j.checked_sub(1);
                            with_size(s, opt, at, if at.is_none() { default_name(opt) } else { opt.display_text(at) })
                        })
                        .collect();
                    let control = switch_at(opt).map_or(Control::Choice, Control::Switch);
                    let pending = opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_));
                    *pending_any |= pending;
                    let value = values[set].clone();
                    SideLine::Row { label, value, values, control, dim: unused(s, opt), pending, default: opt.wanted.is_none() }
                }
            }
        }
    }
}

/// The help card's title, text, options and notes for the row picked.
fn help_of(s: &State, part: Option<&Part>, item: Item) -> (String, String, Vec<(String, bool)>, Vec<String>) {
    match item {

        Item::Export => (
            t("look.share.export.label").to_owned(),
            cmac_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Item::Import => (t("look.share.import.label").to_owned(), t("look.share.import.about").to_owned(), Vec::new(), vec![t("look.share.effect").to_owned()]),
        Item::Recommend => (t("recommend.row.label").to_owned(), t("recommend.row.about").to_owned(), Vec::new(), Vec::new()),
        Item::Restart => (t("look.restart.label").to_owned(), t("look.restart.about").to_owned(), Vec::new(), Vec::new()),
        Item::Exit => (t("look.exit.label").to_owned(), t("look.exit.about").to_owned(), Vec::new(), Vec::new()),
        // The typed frame-rate cap (2026-12-12): what to do, and while typing
        // the keys again as the card's note.
        Item::TypedCap => (
            t("look.frame_cap_typed.label").to_owned(),
            t("look.frame_cap_typed.about").to_owned(),
            Vec::new(),
            if s.menu.look.typing.is_some() { vec![t("look.frame_cap_typed.typing").to_owned()] } else { Vec::new() },
        ),
        Item::Text => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Item::Heap => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", cmac_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Item::Start(i) => {
            let o = &super::extra::STARTS[i];
            // (Upstream #2626, 2026-12-11: no preset is marked for a sensitivity
            // between them.)
            let at = super::extra::selection(s, i);
            let mut notes = if waits_for_restart(o.key) { vec![t("look.console.next").to_owned()] } else { Vec::new() };
            if super::extra::fixed(i) {
                notes.push(cmac_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            // While its change waits: what this run still has (2026-12-22).
            if super::extra::waiting(s, i) {
                notes.push(format!("\t{}", cmac_core::i18n::format("menu.status.this_run", &[&super::extra::started_name(s, i)])));
            }
            // Beer RR on, and what it runs on is not chosen (2026-12-22), or off without
            // Ray Reconstruction.
            if o.key == "rr_raw" && (super::beer_rr::idle(s) || super::beer_rr::needs_rr(s)) {
                notes.push(t("look.start.rr_raw.needs").to_owned());
            }
            // The row's variable with CMAC_MENU_VARS=1 (2026-12-07, plan UI-7).
            if let Some(var) = o.first.filter(|_| super::extra::show_vars()) {
                notes.push(format!("\t{}: {var}", t("menu.meta.variable")));
            }
            (
                menu::start_label(o.key).to_owned(),
                menu::short(&format!("+{}", o.key), t(&format!("look.start.{}.about", o.key))),
                if icons(i) {
                    ICONS.iter().map(|&(j, name)| (name.to_owned(), at.selected(j))).collect()
                } else {
                    super::extra::shown_order(o).into_iter().map(|j| (super::extra::name(o.values[j].1).to_owned(), at.selected(j))).collect()
                },
                notes,
            )
        }
        Item::See => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Item::Console => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let mut notes = vec![t("look.console.next").to_owned()];
            if menu::console_fixed() {
                notes.push(t("look.console.cli").to_owned());
            }
            notes.push(format!("\t{}", cmac_core::i18n::format("menu.status.this_run", &[&console_name(running)])));
            (
                t("look.console.label").to_owned(),
                t("look.console.about").to_owned(),
                vec![(console_name(false).to_owned(), !chosen), (console_name(true).to_owned(), chosen)],
                notes,
            )
        }
        Item::Stat(sec, _) => {
            let stats: &[cmac_gpu::overlay::perfpage::Section] = part.map_or(&[], |p| &p.stats);
            let (title, about) = super::perftab::help(stats, sec);
            (t(title).to_owned(), t(about).to_owned(), Vec::new(), vec![format!("\t{}", t("look.perf.refresh"))])
        }
        Item::Tool(i) => (
            t(&format!("menu.tool.{}.label", TOOL_ROWS[i])).to_owned(),
            menu::short(&format!("tool_{}", TOOL_ROWS[i]), t(&format!("menu.tool.{}.about", TOOL_ROWS[i]))),
            Vec::new(),
            if TOOL_ROWS[i] == "addons" { addon_lines() } else { Vec::new() },
        ),
        Item::Cheat(i) => {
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
        Item::Opt(o) => {
            let opt = &s.opts[o];
            // The default first, as "Default · High" (2026-12-09).
            let default_text = format!("{} · {}", t("menu.value.default"), default_name(opt));
            let options = match switch_at(opt) {
                // A switch's two places, its default marked where it is.
                Some(on) => [false, true]
                    .into_iter()
                    .map(|v| (if default_on(opt) == Some(v) { default_text.clone() } else { opt.display_text(Some(usize::from(v))) }, v == on))
                    .collect(),
                // The default and the choices offered, in the order [`values_of`] counts them.
                None => menu::offered(s, o)
                    .into_iter()
                    .map(menu::pick)
                    .map(|p| {
                        let text = match p {
                            None if opt.def.target != cmac_game::settings::Target::TextureDetail => default_text.clone(),
                            _ => opt.display_text(p),
                        };
                        (with_size(s, opt, p, text), opt.wanted == p)
                    })
                    .collect(),
            };
            let mut notes = Vec::new();
            if matches!(opt.def.key, "scaling_mode" | "upscaler_mode") {
                let (w, h) = output_size(s);
                notes.push(cmac_core::i18n::format("look.res.output", &[&format!("{w} × {h}")]));
                if unused(s, opt) {
                    notes.push(t(if opt.def.key == "scaling_mode" { "look.res.unused_upscaler" } else { "look.res.needs_upscaler" }).to_owned());
                }
            }
            // DLSS 5's controls say why they are dimmed.
            if opt.def.key.starts_with("neural_rendering_") && unused(s, opt) {
                notes.push(t("look.res.needs_neural").to_owned());
            }
            // Mud-Vision, the frame generator an AMD card is offered in GDFG's place (2026-12-30):
            // what it is, on that card only (another card's help as before).
            if opt.def.target == cmac_game::settings::Target::FrameGenerator && menu::Card::now().amd {
                notes.push(format!("\t{}", t("menu.choice.mud_vision.about")));
            }
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => {
                    notes.push(cmac_core::i18n::format("menu.effect.env", &[&var, text]));
                    // (The finer textures of the launcher's choice may be held back too.)
                    if opt.def.target == cmac_game::settings::Target::TextureDetail {
                        notes.extend(Some(super::ours_status(opt.def.target)).filter(|status| !status.is_empty()));
                    }
                }
                _ => {
                    // (GDFG generates at once, but Mud-Vision only in a run that began with it.)
                    let when = if super::mud_vision_waits(opt) { When::Start("Mud-Vision is set up at the start") } else { opt.when(s.live) };
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        cmac_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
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
                notes.push(format!("\t{}", t(key)));
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            // A row whose effect on this PC is not known yet says so.
            if opt.def.page == Page::Untested {
                notes.push(format!("\t{}", t("menu.page_about.untested")));
            }
            (menu::setting_label(opt.def).to_owned(), menu::short(opt.def.key, &menu::setting_about(opt.def)), options, notes)
        }
    }
}

/// Show only actions supported by the selected setting (2026-12-18).
fn foot_buttons(s: &State, page: &Shown, entry: Option<&Entry>) -> Vec<(String, char)> {
    let mut out = Vec::new();
    let editing = s.menu.look.choosing.is_some() || s.menu.look.typing.is_some();
    if s.menu.look.in_pages {
        out.push((t("achievements.title").to_uppercase(), 'X'));
    }
    if !s.menu.look.in_pages && !editing {
        if can_reset_page(s, page) {
            out.push((t("look.foot.reset_all").to_uppercase(), 'Y'));
        }
        let reset = match entry {
            Some(Entry::Item(Item::TypedCap)) => true,
            Some(Entry::Item(Item::Heap | Item::Cheat(_))) => false,
            Some(Entry::Item(item)) => values_of(s, item).is_some(),
            _ => false,
        };
        if reset {
            // An option's row goes to this PC's recommended value where it
            // has one (2026-12-22, `reset_opt`): "Reset" there, "Reset to
            // default" on the other rows as before.
            let key = if matches!(entry, Some(Entry::Item(Item::Opt(_)))) { "look.foot.reset" } else { "look.foot.reset_default" };
            out.push((t(key).to_uppercase(), 'X'));
        }
    }
    if s.menu.look.in_pages || !matches!(entry, Some(Entry::Item(Item::Stat(..)))) {
        out.push((t("look.foot.select").to_uppercase(), 'A'));
    }
    out.push((t("look.foot.back").to_uppercase(), 'B'));
    out
}

#[cfg(test)]
fn view(s: &mut State) -> SideView {
    marked_view(s).0
}

/// The view, and for each of its lines when a change of it takes effect (the animated
/// painter's marks, 2026-12-22; made in the one walk, so that the two always agree: the
/// Performance group's figures can be more at a second asking).
fn marked_view(s: &mut State) -> (SideView, Vec<super::sheet::Mark>) {
    let mut marks = Vec::new();
    let chinese = cmac_core::i18n::language().starts_with("zh");
    let pages = pages(s);
    let at_page = page_at(s, &pages);
    let page = &pages[at_page];
    let list = entries(s, page);
    let at = s.menu.look.row.get(page.def).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    let mut picked_part: Option<usize> = None;
    for slot in slots(s, page) {
        match slot {
            Slot::Group(i) => {
                let part = &page.parts[i];
                if n == at {
                    picked = lines.len();
                    picked_part = Some(i);
                }
                n += 1;
                let count = if part.tab == rows::Tab::Performance {
                    t("look.group.live").to_owned()
                } else {
                    let rows = part.sections.iter().map(|s| s.items.len()).sum::<usize>();
                    cmac_core::i18n::format("look.group.count", &[&rows.to_string()])
                };
                lines.push(SideLine::Group { title: t(part.name).to_owned(), open: more::is_open(s, page.def, part.name), count });
                marks.push(super::sheet::Mark::None);
            }
            Slot::Heading(title) => {
                lines.push(SideLine::Heading(t(title).to_owned()));
                marks.push(super::sheet::Mark::None);
            }
            Slot::Item(i, item) => {
                if n == at {
                    picked = lines.len();
                    picked_part = Some(i);
                }
                n += 1;
                lines.push(line_of(s, &page.parts[i], item, &mut pending_any));
                marks.push(mark_of(s, item));
            }
        }
    }
    // What the card says: the page's when the page list has the keys or a
    // group is picked, else the row's.
    let (help_title, help_text, options, notes) = match (s.menu.look.in_pages, list.get(at)) {
        (false, Some(&Entry::Item(item))) => help_of(s, picked_part.map(|i| &page.parts[i]), item),
        (false, Some(&Entry::Group(name))) => {
            (t(name).to_owned(), t("look.group.about").to_owned(), Vec::new(), Vec::new())
        }
        _ => (t(PAGES[page.def].name).to_owned(), t("look.page.about").to_owned(), Vec::new(), Vec::new()),
    };
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    let ask = if let Some(names) = &s.menu.look.ask_restart {
        Some(Ask {
            title: t("look.ask_restart.title").to_owned(),
            text: t("look.ask_restart.text").to_owned(),
            items: names.clone(),
            yes: t("look.ask_restart.now").to_uppercase(),
            no: t("look.ask_restart.later").to_uppercase(),
        })
    } else if s.menu.look.ask_reset {
        // (Its own words since 2026-12-22, as it goes to this PC's recommended
        // values; the other engine's menu keeps `look.reset.title` and `.text`.)
        Some(Ask {
            title: t("look.reset.recommended_title").to_owned(),
            text: t("look.reset.recommended_text").to_owned(),
            items: Vec::new(),
            yes: t("look.reset.yes").to_uppercase(),
            no: t("look.reset.no").to_uppercase(),
        })
    } else {
        None
    };
    let def = page.def;
    let mut v = SideView {
        chinese,
        title: t("look.title").to_owned(),
        engine: cmac_gpu::engine_name().to_owned(),
        pages: pages.iter().map(|p| t(PAGES[p.def].name).to_owned()).collect(),
        page: at_page,
        in_pages: s.menu.look.in_pages,
        heading: t(PAGES[page.def].name).to_owned(),
        lines,
        picked,
        scroll: 0.0,
        help_title,
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        pad: s.menu.look.pad,
        ask,
        see: menu::see(s),
        text: text_size(s).2,
        words: SideWords {
            options: t("look.options").to_owned(),
            buttons: foot_buttons(s, page, list.get(at)),
            on: t("menu.choice.on").to_owned(),
            off: t("menu.choice.off").to_owned(),
            default: t("menu.value.default").to_uppercase(),
            pages_hint: t("look.foot.switch_page").to_owned(),
        },
    };
    s.menu.look.scroll.resize(PAGES.len(), 0.0);
    // (The animated painter's list is higher than the shared look's: its own measure of the
    // same rule there, 2026-12-22.)
    let stood = s.menu.look.scroll[def];
    v.scroll = if motion() { super::sheet::scroll(&v.lines, v.picked, stood) } else { side_scroll(&v.lines, v.picked, stood) };
    s.menu.look.scroll[def] = v.scroll;
    more::searched(s, &mut v, &mut marks);
    (v, marks)
}

/// A cheat row's value, its values and its control: god mode a switch, the
/// hour and the vehicle a list, the others a press of A.
fn cheat_values(s: &State, i: usize) -> (String, Vec<String>, Control) {
    match CHEAT_ROWS[i] {
        Cheat::GodMode(_) => {
            let on = title_cheats::god_mode();
            let words = vec![cmac_core::i18n::text("menu.choice.off").to_owned(), cmac_core::i18n::text("menu.choice.on").to_owned()];
            (words[usize::from(on)].clone(), words, Control::Switch(on))
        }
        Cheat::SetHour(_) => {
            let values: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).collect();
            (values[usize::from(s.menu.look.hour)].clone(), values, Control::Choice)
        }
        Cheat::SpawnVehicle(_) => {
            // The vehicle picked only: the game has hundreds (2026-12-09).
            let name = title_cheats::vehicle_name(s.menu.look.vehicle);
            (name.clone(), vec![name], Control::Choice)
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
        Some(v) => cmac_game::settings::size_of(v),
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
        // DLSS 5's eight controls do nothing while it is off. Its resolution row stays as
        // it was.
        k if k.starts_with("neural_rendering_") && k != "neural_rendering_scale" => {
            opt_of(s, "neural_rendering").and_then(value_of) != Some(1.0)
        }
        // The reflection test changes what Ray Reconstruction is told (2026-12-22).
        "reflection_test" => opt_of(s, "ray_reconstruction").and_then(value_of) != Some(1.0),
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

/// Whether the menu is the animated painter's: wherever that can paint and the card can place
/// its parts. No choice since 2026-12-23: the "Menu animations" row, whose Off brought back the menu from before, is gone, and
/// a `menu_motion` kept in the menu's own file has no say.
pub(super) fn motion() -> bool {
    super::sheet::able()
}

/// Which side of the screen the menu pulls out from (the "Menu position" row, `+menu_side`;
/// 2026-12-22): the right one unless another was chosen.
fn side_of(s: &State) -> super::sheet::Side {
    use super::sheet::Side;
    match menu::value(s, "menu_side").as_deref() {
        Some("left") => Side::Left,
        Some("centre") => Side::Centre,
        _ => Side::Right,
    }
}

/// The view as the animated painter shows it.
fn scene_of(s: &State, mut view: SideView, marks: Vec<super::sheet::Mark>) -> super::sheet::Scene {
    // (What waits for a restart is said with its two answers: not as the plain line.)
    if s.menu.note.is_none() {
        view.foot_note = None;
    }
    super::sheet::Scene {
        side: side_of(s),
        marks,
        words: sheet_words(),
        glyphs: glyphs(s),
        find: more::field(s, &view),
        waiting: more::waiting(s),
        tools: more::tools(s),
        view,
    }
}

/// When a change of `item` takes effect, for the mark on its row.
fn mark_of(s: &State, item: Item) -> super::sheet::Mark {
    use super::sheet::Mark;
    let of_opt = |opt: &super::Opt| match (&opt.env, opt.when(s.live)) {
        (Some(_), _) => Mark::None,
        (None, When::Start(_)) => Mark::Restart,
        (None, When::Now | When::Reset) => Mark::Live,
    };
    match item {
        Item::Opt(o) => of_opt(&s.opts[o]),
        Item::TypedCap => s.opts.iter().find(|o| o.def.key == "frame_rate").map_or(Mark::None, of_opt),
        Item::See | Item::Text => Mark::Live,
        Item::Heap => Mark::Restart,
        Item::Console if menu::console_fixed() => Mark::None,
        Item::Console => Mark::Restart,
        Item::Start(i) if super::extra::fixed(i) => Mark::None,
        Item::Start(i) if super::extra::live_now(&super::extra::STARTS[i]) => Mark::Live,
        Item::Start(_) => Mark::Restart,
        Item::Export | Item::Import | Item::Recommend | Item::Restart | Item::Exit | Item::Cheat(_) | Item::Tool(_) | Item::Stat(..) => Mark::None,
    }
}

fn sheet_words() -> super::sheet::Words {
    super::sheet::Words {
        live: t("look.sheet.live").to_owned(),
        restart: t("look.sheet.restart").to_owned(),
        restart_needed: t("look.sheet.restart_needed").to_owned(),
        applied: t("look.sheet.applied").to_owned(),
        saved: t("look.sheet.saved").to_owned(),
        undo: t("look.sheet.undo").to_owned(),
    }
}

/// The signs of the hint row: the keyboard's caps, or the pad's as its row says (Xbox,
/// PlayStation) or, left to follow, as the pad used last is.
pub(super) fn glyphs(s: &State) -> super::sheet::Glyphs {
    use super::sheet::Glyphs;
    use crate::modules::gameinput::{LastInput, last_input};
    if !s.menu.look.pad {
        return Glyphs::Keys;
    }
    let chosen = super::extra::start("prompts").map(|i| super::extra::STARTS[i].values[super::extra::current(s, i)].0);
    match chosen {
        Some("playstation") => Glyphs::PlayStation,
        Some("xbox" | "nintendo") => Glyphs::Xbox,
        _ if last_input() == Some(LastInput::PlayStationPad) => Glyphs::PlayStation,
        _ => Glyphs::Xbox,
    }
}

/// The frame rate now, from the Performance tab's own figures; none while there are none.
pub(super) fn fps() -> Option<f32> {
    let sections = super::perftab::read(true);
    let value = &sections.first()?.stats.first()?.value;
    value.split_once(" fps")?.0.trim().parse().ok()
}

/// Where the picture just painted put what a mouse can use, for an output `w` x `h`.
pub(super) fn keep_hits(w: u32, h: u32, hits: Hits) {
    *HITS.lock().unwrap_or_else(|e| e.into_inner()) = Some((w, h, hits));
}

/// Shows the menu as it stands, from the next present on. False if it
/// cannot be (the caller shows the classic panel).
pub(super) fn show(s: &mut State) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    more::note(s);
    let (v, marks) = marked_view(s);
    // This engine's own animated painter (2026-12-22, `super::sheet`). Where it cannot paint, or
    // its painting failed in this run, the shared look's picture stands in for it.
    if motion() {
        let scene = scene_of(s, v.clone(), marks);
        if super::sheet::show(scene, std::time::Instant::now(), fps) {
            return true;
        }
    }
    super::sheet::forget();
    if super::sheet::awards::plain() {
        return true;
    }
    // A first painting here, small, tells whether GDI paints at all.
    if paint_side_box(&v, 320, 180).is_none() {
        return false;
    }
    cmac_gpu::overlay::show_painted(Arc::new(move |w, h| {
        // 2026-12-18: Middle centers this smaller texture. Uploading only the
        // panel keeps the scene visible even in the opaque copy fallback.
        // A fault in the painting shows nothing this time and is said; it
        // never takes the game's frame or the menu down with it (2026-12-18:
        // a capsule's rounding panicked here and F1 stopped working).
        let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| paint_side_box(&v, w, h))).unwrap_or_else(|_| {
            tracing::warn!(w, h, "settings menu: its painting failed; not shown this time");
            None
        });
        let (pw, ph, px, hits) = painted?;
        *HITS.lock().unwrap_or_else(|e| e.into_inner()) = Some((w, h, hits));
        Some((pw, ph, px))
    }));
    true
}

// ---------------------------------------------------------------- rows

/// Cmac's answers about its option rows for the shared menu (plan UI-3,
/// 2026-12-07): each option of `settings.ini` as a shared row, placed by the
/// shared table, with its value, whether it is shown and what fixes it. The
/// parity test and Mudskipper's menu (UI-5) read the rows through it.
pub(super) struct CmacRows<'a>(pub(super) &'a mut State);

fn effect(when: When) -> rows::Effect {
    match when {
        When::Now => rows::Effect::Now,
        When::Reset => rows::Effect::Reset,
        When::Start(_) => rows::Effect::NextStart,
    }
}

impl rows::Backend for CmacRows<'_> {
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
        // (By the choice itself: [`set_to`] counts places in the row, which leaves some choices
        // out and shows others in another order.)
        if menu::index(self.0.opts[o].wanted) != to {
            menu::change(self.0, o, menu::pick(to));
        }
        true
    }

    fn availability(&self, key: &str) -> rows::Availability {
        let Some(o) = opt_of(self.0, key) else { return rows::Availability::Hidden };
        if let Some(by) = self.fixed_by(key) {
            return rows::Availability::Dimmed(format!("Fixed by {by}"));
        }
        if unused(self.0, o) {
            // (DLSS 5's controls are unused for another reason, 2026-12-22.)
            let why = match key {
                "reflection_test" => "Not used while Ray Reconstruction is off",
                _ if key.starts_with("neural_rendering_") => "Not used while DLSS 5 is off",
                _ => "Not used with the upscaler chosen",
            };
            return rows::Availability::Dimmed(why.to_owned());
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

// (`pub(super)`: upstream #2535, Andper, b31fd01d, shares `with_controls`
// with `share`'s tests; 2026-12-11, round 3 upstream sync.)
#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // 2026-12-18: exercise the actual F1 tables without launching the title
    // or reading the player's settings file. Optional shots use the same
    // destination as the shared menu's picture tests.
    #[test]
    fn f1_panel_pages() {
        let file = super::super::file::File::parse("");
        let path = std::env::temp_dir().join(format!("f1-preview-{}.ini", std::process::id()));
        let mut s = State {
            opts: super::super::startup_options(&path, &file),
            path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        opened(&mut s);
        let pages = pages(&s);
        assert!(!pages.is_empty());
        for (i, page) in pages.iter().enumerate() {
            s.menu.look.page = page.def;
            s.menu.look.in_pages = false;
            let v = view(&mut s);
            assert_eq!(v.page, i);
            // Every page at the usual screens too (2026-12-18: 2560 x 1440
            // stopped on a capsule's rounding).
            for (sw, sh) in [(1280, 720), (1600, 900), (2560, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
                assert!(paint_side_box(&v, sw, sh).is_some(), "{} at {sw} x {sh}", v.heading);
            }
            let (w, h, px, hits) = paint_side_box(&v, 1920, 1080).unwrap();
            assert!(w < 1920 && h < 1080);
            assert_eq!(hits.tabs.len(), pages.len());
            assert!(hits.rows.iter().any(|(_, j)| *j == v.picked), "{}", v.heading);
            if let Some(dir) = std::env::var_os("MUD_MENU_SHOT") {
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in px {
                    ppm.extend_from_slice(&p[..3]);
                }
                std::fs::write(std::path::Path::new(&dir).join(format!("f1-{i}.ppm")), ppm).unwrap();
            }
        }
    }

    // 2026-12-22: the animated painter (`super::super::sheet`) over the same tables. Every
    // row of every page, closed and with each group open in turn, is painted at rest and
    // checked: what a mouse can go to is painted where it is clicked, and the picked row's
    // target holds the focus outline. Whatever rows the tables hold are taken as they come
    // (none is named or counted here). With `MUD_MENU_SHOT`, a picture of each page.
    #[test]
    fn f1_sheet_pages() {
        let file = super::super::file::File::parse("");
        let path = std::env::temp_dir().join(format!("f1-sheet-{}.ini", std::process::id()));
        let mut s = State {
            opts: super::super::startup_options(&path, &file),
            path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        opened(&mut s);
        let all = pages(&s);
        let mut rows = 0;
        for (i, page) in all.iter().enumerate() {
            s.menu.look.page = page.def;
            s.menu.look.in_pages = false;
            let groups: Vec<Option<&'static str>> =
                std::iter::once(None).chain(page.parts.iter().filter(|p| collapsible(page, p)).map(|p| Some(p.name))).collect();
            for (j, group) in groups.into_iter().enumerate() {
                s.menu.look.open[page.def] = group;
                for at in 0..entries(&s, page).len() {
                    s.menu.look.row.resize(PAGES.len(), 0);
                    s.menu.look.row[page.def] = at;
                    let (view, marks) = marked_view(&mut s);
                    assert_eq!(view.page, i);
                    let scene = scene_of(&s, view, marks);
                    assert_eq!(scene.marks.len(), scene.view.lines.len(), "a mark for each line");
                    let name = if at == 0 { format!("f1-sheet-{i}-{j}") } else { String::new() };
                    super::super::sheet::checked(&scene, 1920, 1080, &name);
                    if at == 0 {
                        for (sw, sh) in [(1280, 720), (1600, 900), (2560, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
                            super::super::sheet::checked(&scene, sw, sh, "");
                        }
                    }
                    rows += 1;
                }
            }
        }
        assert!(rows > 40, "{rows} rows were checked");
    }

    /// The first pages in every theme of the launcher (`theme-<id>-f1-<page>` where
    /// `MUD_MENU_SHOT` names a folder). Run alone:
    /// `cargo test -p cmac-hle --lib f1_in_every_theme -- --ignored`.
    #[test]
    #[ignore = "changes the theme of the whole test process: run it alone"]
    fn f1_in_every_theme() {
        use mudskipper_menu::skins;
        let file = super::super::file::File::parse("");
        let path = std::env::temp_dir().join(format!("f1-themes-{}.ini", std::process::id()));
        let mut s = State {
            opts: super::super::startup_options(&path, &file),
            path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        opened(&mut s);
        let all = pages(&s);
        for (n, skin) in skins::ALL.iter().enumerate() {
            skins::wear(n, None);
            for (i, page) in all.iter().enumerate().take(4) {
                s.menu.look.page = page.def;
                s.menu.look.in_pages = false;
                s.menu.look.row.resize(PAGES.len(), 0);
                s.menu.look.row[page.def] = 1;
                let (view, marks) = marked_view(&mut s);
                let scene = scene_of(&s, view, marks);
                super::super::sheet::checked(&scene, 1920, 1080, &format!("theme-{}-f1-{i}", skin.id));
            }
        }
        skins::wear(0, None);
    }

    /// No name in the list and no explanation in the card is cut off, in any language, at the
    /// normal text size; at the larger ones what is cut is printed. Run alone, as the awards'
    /// own language test: `cargo test -p cmac-hle --lib no_word_is_cut -- --ignored --nocapture`.
    #[test]
    #[ignore = "changes the display language of the whole test process: run it alone"]
    fn no_word_is_cut_in_any_language() {
        let mut bad = Vec::new();
        for (tag, _) in cmac_core::i18n::languages() {
            cmac_core::i18n::set_language(Some(tag));
            let file = super::super::file::File::parse("");
            // (A folder of its own for each: the groups left open are kept beside it.)
            let dir = std::env::temp_dir().join(format!("f1-words-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("settings.ini");
            let mut s = State {
                opts: super::super::startup_options(&path, &file),
                path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
            };
            opened(&mut s);
            for page in &pages(&s) {
                s.menu.look.page = page.def;
                s.menu.look.in_pages = false;
                if page.parts.iter().any(|part| collapsible(page, part)) {
                    more::press(&mut s, super::super::sheet::OPEN_ALL);
                }
                s.menu.look.row.resize(PAGES.len(), 0);
                for at in 0..entries(&s, page).len() {
                    s.menu.look.row[page.def] = at;
                    let (mut view, _) = marked_view(&mut s);
                    for scale in [1.0, 1.12, 1.25, 1.4] {
                        view.text = scale;
                        for (w, h) in [(1280, 720), (1920, 1080), (3440, 1440)] {
                            for word in super::super::sheet::cut(&view, w, h) {
                                let line = format!("{tag} x{scale}: {word}");
                                if !bad.contains(&line) {
                                    bad.push(line);
                                }
                            }
                        }
                    }
                }
            }
            let _ = std::fs::remove_dir_all(dir);
        }
        cmac_core::i18n::set_language(None);
        for line in &bad {
            println!("cut  {line}");
        }
        let normal: Vec<_> = bad.iter().filter(|l| l.contains(" x1: ")).collect();
        assert!(normal.is_empty(), "{normal:#?}");
    }

    // One menu since 2026-12-23: neither an old "Menu animations" off nor the classic style kept
    // in the menu's file brings another one back, and neither is a row.
    #[test]
    fn an_old_choice_of_another_menu_has_no_say() {
        let file = super::super::file::File::parse("");
        // (A folder of its own: the menu's file is written beside the settings file.)
        let dir = std::env::temp_dir().join(format!("f1-motion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.ini");
        let mut s = State {
            opts: super::super::startup_options(&path, &file),
            path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        assert!(!menu::classic(&s));
        menu::set_value(&mut s, "menu_motion", Some("0"));
        menu::set_value(&mut s, "style", Some("classic"));
        assert!(!menu::classic(&s), "one menu");
        assert!(super::super::extra::start("menu_motion").is_none());
        for key in ["look.sheet.live", "look.sheet.restart", "look.sheet.restart_needed", "look.sheet.applied", "look.sheet.saved"] {
            assert!(cmac_core::i18n::lookup(key).is_some(), "{key} is in the catalog");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    // `untested_tabs` moved with `untested_tab` to the shared row table
    // (`mudskipper-menu` `rows.rs`, 2026-12-07, plan UI-3).

    /// Every row of another port's v1.3.1 release candidate (screen effects, field of
    /// view, weather fix) has a place in the shared row table and is an option, and its
    /// strings are in the catalog. cmac's HDR rows are not here: HDR stays removed
    /// (R5-5). (cmac's two tests on its own table, rewritten for the shared one in the
    /// merge of 2026-12-09.)
    #[test]
    fn the_release_candidates_rows_are_placed_and_are_options() {
        let placed = |key: &str| rows::place(key).is_some();
        for key in [
            "vignette",
            "film_grain",
            "lens_flares",
            "motion_blur",
            "fov_third_on_foot",
            "fov_third_vehicle",
            "fov_first_on_foot",
            "fov_first_vehicle",
            "weather_fix",
        ] {
            assert!(cmac_game::settings::SETTINGS.iter().any(|s| s.key == key), "{key} is no option");
            assert!(placed(key), "{key} has no row");
        }
        for key in ["hdr", "hdr_paper_white", "hdr_peak_nits"] {
            assert!(!placed(key), "{key} has a row: HDR stays removed");
        }
        // Its strings are in the catalog (every locale has every English key: `cmac_core::i18n`).
        for key in ["look.section.weather", "setting.weather_fix.label", "setting.weather_fix.about"] {
            assert_ne!(cmac_core::i18n::text(key), key, "{key} has no text");
        }
    }

    /// Rows: the screen effects in the Camera & Effects page's Screen effects section,
    /// the world rows in the Graphics page's Quality group, every one an option with its
    /// strings in the catalog.
    #[test]
    fn vodkas_rows_are_placed_and_named() {
        for key in ["depth_of_field", "aim_vignette", "dark_edges", "heat_haze"] {
            assert!(cmac_game::settings::SETTINGS.iter().any(|s| s.key == key), "{key} is no option");
            assert_eq!(rows::place(key), Some((rows::Tab::Effects, "look.section.effects")), "{key}");
        }
        for key in ["draw_scale", "crowd_density", "traffic_density"] {
            assert!(cmac_game::settings::SETTINGS.iter().any(|s| s.key == key), "{key} is no option");
            assert_eq!(rows::place(key), Some((rows::Tab::Quality, "look.section.world_detail")), "{key}");
        }
        for key in ["depth_of_field", "aim_vignette", "dark_edges", "heat_haze", "draw_scale", "crowd_density", "traffic_density"] {
            for part in ["label", "about"] {
                let message = format!("setting.{key}.{part}");
                assert_ne!(cmac_core::i18n::text(&message), message, "{message} has no text");
            }
        }
        assert_ne!(t("look.section.world_detail"), "look.section.world_detail");
    }

    /// DLSS 5's eight controls: each an option beside DLSS 5's own two rows, an NVIDIA
    /// card's alone, with its strings in the catalog; dimmed while DLSS 5 is off, and its
    /// resolution row as it was.
    #[test]
    fn dlss5s_controls_are_placed_named_and_dimmed_while_it_is_off() {
        let keys = [
            "neural_rendering_passes",
            "neural_rendering_style",
            "neural_rendering_strength",
            "neural_rendering_detail",
            "neural_rendering_local_tone",
            "neural_rendering_skin_detail",
            "neural_rendering_auto_mask",
            "neural_rendering_preset",
        ];
        for key in keys {
            assert!(cmac_game::settings::SETTINGS.iter().any(|s| s.key == key), "{key} is no option");
            assert_eq!(rows::place(key), Some((rows::Tab::Neural, "setting.neural_rendering.label")), "{key}");
            assert!(NVIDIA_ONLY.contains(&key), "{key} is shown on other cards");
            for part in ["label", "about"] {
                let message = format!("setting.{key}.{part}");
                assert_ne!(cmac_core::i18n::text(&message), message, "{message} has no text");
            }
        }
        for key in ["look.res.needs_neural", "menu.choice.natural", "menu.choice.standard", "menu.choice.cinematic"] {
            assert_ne!(t(key), key, "{key} has no text");
        }
        let file = super::super::file::File::parse("");
        let path = std::env::temp_dir().join(format!("f1-dlss5-{}.ini", std::process::id()));
        let mut s = State {
            opts: super::super::startup_options(&path, &file),
            path, file, menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        let at = |s: &State, key: &str| s.opts.iter().position(|o| o.def.key == key).unwrap();
        let dimmed = |s: &State| keys.map(|key| unused(s, &s.opts[at(s, key)]));
        assert_eq!(dimmed(&s), [true; 8], "DLSS 5 is off by default");
        let on = at(&s, "neural_rendering");
        s.opts[on].wanted = Some(1);
        assert_eq!(dimmed(&s), [false; 8], "DLSS 5 on");
        s.opts[on].wanted = Some(0);
        assert_eq!(dimmed(&s), [true; 8], "DLSS 5 turned off");
        assert!(!unused(&s, &s.opts[at(&s, "neural_rendering_scale")]), "its resolution row as it was");
    }

    // 2026-12-26: the launcher's pages, in its order.
    #[test]
    fn the_f1_pages_are_the_launchers() {
        let names: Vec<_> = PAGES.iter().map(|p| t(p.name)).collect();
        assert_eq!(names, ["Display", "Upscaling", "Graphics", "Ray tracing", "Camera & effects", "HUD and stats", "Controls", "Advanced", "Experimental"]);        for tab in rows::Tab::ALL {
            assert!(PAGES.iter().any(|page| page.tabs.contains(&tab)), "{tab:?} on no page");
        }
        for key in [
            "look.page.about",
            "look.group.about",
            "look.group.live",
            "look.value.game_choice",
            "look.ask_restart.title",
            "look.ask_restart.text",
            "look.ask_restart.now",
            "look.ask_restart.later",
            "look.foot.switch_page",
            "look.section.display",
        ] {
            assert_ne!(t(key), key, "{key} has no text");
        }
        assert_eq!(cmac_core::i18n::format("look.group.count", &[&"12"]), "12 settings");
    }

    /// The default frame generator is GDFG on an AMD card; the upscaler's name and every other
    /// card's stay.
    #[test]
    fn the_default_frame_generator_is_gdfg_on_an_amd_card() {
        use cmac_game::settings::Target;
        assert_eq!(default_maker_name(Target::FrameGenerator, true), "GDFG");
        for (target, amd) in [(Target::FrameGenerator, false), (Target::Upscaler, true), (Target::Upscaler, false)] {
            assert_eq!(default_maker_name(target, amd), "DLSS / FSR", "{target:?}, AMD {amd}");
        }
    }

    /// Only start rows changed at once are left out of the restart question.
    #[test]
    fn start_rows_that_change_at_once_need_no_restart() {
        // The mouse's rows are live since upstream #4570 (taken 2026-12-10).
        // (VSync with them since 2026-12-22: every present reads it.)
        // (And the FPS counter, which the overlay switches at once: 2026-12-22.)
        for key in [
            "display_mode",
            "graphics_preset",
            "panel_scale",
            "ds_lightbar",
            "sensitivity",
            "invert_y",
            "wheel_invert",
            "vsync",
            "fps_counter",
        ] {
            assert!(!waits_for_restart(key), "{key}");
        }
        for key in ["fg_backend", "stream_budget", "ray_tracing", "upscaler_sharpener", "dlss_preset"] {
            assert!(waits_for_restart(key), "{key}");
        }
        // One rule for the question on closing, the help's note and the row's
        // own log line (2026-12-22, the F1 plan's step 4: two lists, which
        // disagreed about VSync).
        for start in super::super::extra::STARTS {
            assert_eq!(waits_for_restart(start.key), !super::super::extra::live_now(start), "{}", start.key);
        }
    }

    /// A start row whose change waits for a restart says what this run still
    /// has, and no more once it is set back (2026-12-22, the F1 plan's step 4;
    /// `extra`'s tests have the mark's own rule).
    #[test]
    fn a_waiting_start_row_says_what_this_run_has() {
        use super::super::extra;
        let i = extra::start("fg_backend").expect("fg_backend");
        if extra::fixed(i) {
            return; // CMAC_FG_BACKEND set where the tests run: the row is fixed
        }
        let dir = std::env::temp_dir().join(format!("f1-waiting-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(), menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        let says = |s: &State| {
            let note = format!("\t{}", cmac_core::i18n::format("menu.status.this_run", &[&extra::started_name(s, i)]));
            help_of(s, None, Item::Start(i)).3.contains(&note)
        };
        let was = extra::current(&s, i);
        let before = says(&s);
        extra::set(&mut s, i, (was + 1) % extra::STARTS[i].values.len());
        let changed = says(&s);
        extra::set(&mut s, i, was);
        let back = says(&s);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!before && changed && !back, "before {before}, changed {changed}, set back {back}");
    }

    /// The reset's own words are in the catalog, and the note names the rows
    /// it left as they were (2026-12-22, the F1 plan's step 5).
    #[test]
    fn the_resets_words_are_in_the_catalog() {
        for key in ["look.foot.reset", "look.reset.recommended_title", "look.reset.recommended_text", "look.reset.kept"] {
            assert_ne!(t(key), key, "{key} has no text");
        }
        let note = cmac_core::i18n::format("look.reset.kept", &[&"Frame generation, Frame-rate cap"]);
        assert!(note.starts_with("Frame generation, Frame-rate cap: "), "{note}");
    }

    /// The rows taken out of the menu are not shown (2026-12-09).
    #[test]
    fn the_rows_taken_out_are_not_shown() {
        for key in mudskipper_menu::rows::HIDDEN.iter().copied() {
            assert!(!shown_key(key), "{key} is shown");
        }
        assert!(shown_key("resolution") && shown_key("*text"));
    }

    // 2026-12-18: another port uses different names for 21 of these fields. Compare the
    // actual fields reachable after opening each F1 group, independently of translation.
    #[test]
    fn f1_reaches_every_vodka_077_untested_field() {
        const EXPECTED: [usize; 81] = [
            0x49c, 0x4a0, 0x4a8, 0x4ac, 0x4b4, 0x4b8, 0x4bc, 0x4c0, 0x4c4, 0x4c8, 0x4d0, 0x4d4,
            0x4d8, 0x4dc, 0x4f0, 0x4f4, 0x4f8, 0x4fc, 0x500, 0x504, 0x508, 0x50c, 0x514, 0x518,
            0x51c, 0x520, 0x524, 0x528, 0x52c, 0x530, 0x534, 0x538, 0x53c, 0x540, 0x544, 0x548,
            0x54c, 0x550, 0x554, 0x558, 0x55c, 0x560, 0x564, 0x568, 0x57c, 0x580, 0x584, 0x588,
            0x58c, 0x590, 0x591, 0x59c, 0x5a0, 0x5a4, 0x5a8, 0x5a9, 0x5ac, 0x5b4, 0x5b8, 0x5c4,
            0x5c8, 0x5cc, 0x5d0, 0x5d4, 0x5d8, 0x5dc, 0x5e0, 0x5e8, 0x5ec, 0x5f0, 0x5f4, 0x5f8,
            0x604, 0x608, 0x60c, 0x610, 0x614, 0x618, 0x619, 0x61c, 0x620,
        ];
        with_controls(b"", |s, _| {
            s.opts = super::super::startup_options(&s.path, &s.file);
            let shown = pages(s);
            assert_eq!(shown.len(), PAGES.len());
            // (Those a game's own graphics menu has stand on Graphics and Ray tracing since
            // 2026-12-26, the rest on Experimental: each on one page.)
            let mut found = std::collections::BTreeSet::new();
            for page in &shown {
                for item in all_items(page) {
                    let Item::Opt(i) = item else { continue };
                    if s.opts[i].def.page != Page::Untested {
                        assert_ne!(PAGES[page.def].name, EXPERIMENTAL, "{}", s.opts[i].def.key);
                        continue;
                    }
                    if let cmac_game::settings::Target::Field { at, .. } = s.opts[i].def.target {
                        assert!(found.insert(at), "duplicate {at:#x}");
                    }
                }
            }
            for at in EXPECTED {
                assert!(found.contains(&at), "missing {at:#x}");
            }
        });
    }

    /// 2026-12-26: off on the left and on on the right.
    /// An option of off and on alone is a switch wherever its default is known: two places in the
    /// row and on the card, one press from the one to the other, and its default back by a reset.
    #[test]
    fn an_option_of_off_and_on_is_a_switch_at_its_default_too() {
        with_controls(b"", |s, _| {
            s.opts = super::super::startup_options(&s.path, &s.file);
            let mut seen = 0;
            for o in 0..s.opts.len() {
                if !off_or_on(&s.opts[o]) || s.opts[o].env.is_some() {
                    continue;
                }
                // (The title's own defaults are known once it has made its settings.)
                if s.opts[o].def.target.layer_default().is_none() {
                    s.opts[o].title = Some(1.0);
                }
                let key = s.opts[o].def.key;
                let Some(resting) = default_on(&s.opts[o]) else { continue };
                seen += 1;
                assert_eq!(s.opts[o].wanted, None, "{key}");
                let item = Item::Opt(o);
                assert_eq!(values_of(s, &item), Some((2, usize::from(resting))), "{key}");
                let (_, _, options, _) = help_of(s, None, item);
                assert_eq!(options.iter().map(|x| x.1).collect::<Vec<_>>(), [!resting, resting], "{key}");
                assert!(options[usize::from(resting)].0.contains(t("menu.value.default")), "{key}");
                // Its own place taken again changes nothing.
                set_to(s, item, usize::from(resting));
                assert_eq!(s.opts[o].wanted, None, "{key}");
                set_to(s, item, usize::from(!resting));
                assert_eq!((s.opts[o].wanted, switch_at(&s.opts[o])), (Some(usize::from(!resting)), Some(!resting)), "{key}");
                set_to(s, item, usize::from(resting));
                assert_eq!(switch_at(&s.opts[o]), Some(resting), "{key}");
            }
            assert!(seen > 12, "{seen} switches");
        });
    }

    /// The switch of a start row stands where its word says, whatever its value for On is
    /// written as.
    #[test]
    fn a_start_rows_switch_agrees_with_its_word() {
        use super::super::extra::{self, Store};
        let part = Part { tab: rows::Tab::Display, name: "", sections: Vec::new(), stats: Vec::new() };
        with_controls(b"", |s, _| {
            let mut seen = Vec::new();
            for (i, o) in extra::STARTS.iter().enumerate() {
                let words: Vec<&str> = o.values.iter().map(|v| v.1).collect();
                let two = words.len() == 2 && words.contains(&"menu.choice.on") && words.contains(&"menu.choice.off");
                if !two || o.store != Store::Menu || extra::fixed(i) {
                    continue;
                }
                for (to, word) in words.iter().enumerate() {
                    // (Kept in the file alone: setting a row may reach the window or the pad.)
                    menu::set_value(s, o.key, Some(o.values[to].0));
                    if extra::current(s, i) != to {
                        continue; // a row that shows what runs now, not what is kept
                    }
                    let line = line_of(s, &part, Item::Start(i), &mut false);
                    let SideLine::Row { control: Control::Switch(on), value, .. } = line else { panic!("{} is no switch", o.key) };
                    assert_eq!((on, value.as_str()), (*word == "menu.choice.on", extra::name(word)), "{}", o.key);
                    seen.push((o.key, on));
                }
            }
            assert!(seen.contains(&("aniso16", true)) && seen.contains(&("aniso16", false)), "{seen:?}");
            assert!(seen.len() > 12, "{seen:?}");
        });
    }

    // 2026-12-18: test the populated panel, including the experimental
    // pass. An option must not disappear, land in Other, or appear twice.
    #[test]
    fn f1_places_each_available_setting_once() {
        with_controls(b"", |s, _| {
            s.opts = super::super::startup_options(&s.path, &s.file);
            let mut shown = std::collections::BTreeMap::new();
            for part in other_parts(s) {
                for section in part.sections {
                    for item in section.items {
                        if let Item::Opt(i) = item {
                            let key = s.opts[i].def.key;
                            assert_ne!(section.title, rows::OTHER, "{key}");
                            assert!(shown.insert(key, part.tab).is_none(), "{key}");
                        }
                    }
                }
            }
            for opt in &s.opts {
                let key = opt.def.key;
                assert_eq!(shown.contains_key(key), shown_key(key), "{key}");
            }
            for key in ["first_person", "fov_first_on_foot", "depth_of_field", "motion_blur"] {
                assert_eq!(shown[key], rows::Tab::Effects);
            }
            for (key, tab) in [("gamma", rows::Tab::Display), ("exposure", rows::Tab::Display), ("sync_interval", rows::Tab::Engine), ("ray_reconstruction", rows::Tab::RayTracing), ("water_quality", rows::Tab::Quality)] {
                assert_eq!(shown[key], tab, "{key}");
            }
            for key in ["upscaler_sharpener", "dlss_preset"] {
                assert!(super::super::extra::start(key).is_some());
                assert_eq!(rows::place(&format!("+{key}")).unwrap().0, rows::Tab::Upscaling);
            }
        });
    }

    // 2026-12-11 (round 3 upstream sync): upstream #2626's tests (Youness El
    // Alami, 792dc65c), with #2535's with_controls shared with share.
    // The input store initializes once per process. Run the named test again
    // with its own controls file and known environment defaults.
    pub(in crate::settings) fn with_controls(ini: &[u8], check: impl FnOnce(&mut State, &std::path::Path)) {
        const CHILD: &str = "CMAC_TEST_F10_CONTROLS_CHILD";
        let thread = std::thread::current();
        let test = thread.name().expect("named test");
        let name = test.rsplit("::").next().unwrap();
        let scratch = |pid| std::env::temp_dir().join(format!("cmac-{name}-{pid}"));
        if std::env::var_os(CHILD).is_none() {
            let dir = scratch(std::process::id());
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("controls.ini");
            std::fs::write(&path, ini).unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env(CHILD, std::process::id().to_string())
                .env("CMAC_CONTROLS_INI", &path)
                .env("CMAC_MOUSE_SENS", "0.75")
                .env("CMAC_MOUSE_INVERT_Y", "1")
                .env("CMAC_WHEEL_SCROLL_INVERT", "1")
                .env("CMAC_VEHICLE_AUTO_CENTER", "0")
                .output().unwrap();
            let _ = std::fs::remove_dir_all(dir);
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let parent: u32 = std::env::var(CHILD).unwrap().parse().unwrap();
        let path = scratch(parent).join("controls.ini");
        assert_eq!(mouse::controls_path(), path);
        let mut s = State {
            path: path.with_extension("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(), menu: menu::Menu::default(), manager: None, live: false, applied: false,
        };
        check(&mut s, &path);
    }

    // 2026-12-18: use the real F1 hit table and scratch settings store to
    // test a direct click in a letterboxed client and an outside click.
    #[test]
    fn f1_clicks_follow_the_centered_picture() {
        with_controls(b"", |s, _| {
            let pages = pages(s);

            let (page, row) = pages.iter().find_map(|p| {
                entries(s, p).iter().position(|e| *e == Entry::Item(Item::See)).map(|row| (p, row))
            }).expect("transparency row");
            s.menu.look.page = page.def;
            s.menu.look.row.resize(PAGES.len(), 0);
            s.menu.look.row[page.def] = row;
            s.menu.look.in_pages = false;
            let v = view(s);
            let (_, _, _, hits) = paint_side_box(&v, 1920, 1080).unwrap();
            let &(r, _) = hits.buttons.iter().find(|(_, id)| *id == OPTION_BUTTON + 3).unwrap();
            *HITS.lock().unwrap() = Some((1920, 1080, hits));
            let [l, t, sw, sh] = cmac_gpu::planes::picture_area([3440, 1440], (1920, 1080));
            let x = (l + sw * (r.x0 + r.x1) / 3840.) * 3440.;
            let y = (t + sh * (r.y0 + r.y1) / 2160.) * 1440.;
            click(s, x, y, 3440., 1440.);
            assert_eq!(menu::see(s), menu::SEES[3]);
            assert!(s.menu.look.choosing.is_none());
            s.menu.look.typing = Some("72".to_owned());
            click(s, 1., 1., 3440., 1440.);
            assert_eq!(s.menu.look.typing.as_deref(), Some("72"));
        });
    }

    // 2026-12-18: keep edits and reset shortcuts away from bindings.
    #[test]
    fn f1_feedback_only_preserves_the_input_profile() {
        let custom = b"profile = custom\njump = E\nsensitivity = 1.48\n";
        with_controls(custom, |s, path| {
            s.opts = super::super::startup_options(&s.path, &s.file);
            opened(s);
            let shown = pages(s);
            let page = shown.iter().find(|p| PAGES[p.def].name == CONTROLS).unwrap();
            let keys = all_items(page).into_iter().map(|item| match item {
                Item::Start(i) => super::super::extra::STARTS[i].key,
                _ => panic!("unexpected controls item {item:?}"),
            }).collect::<Vec<_>>();
            // (2026-12-22: with the pull curve's and trigger rumble's rows, and the third test build's six for the controller.)
            // (2026-12-30: the last six stand under "More".)
            assert_eq!(keys, ["prompts", "ds_triggers", "ds_trigger_strength", "ds_haptics", "haptics_gain", "ds_speaker", "ds_speaker_gain",
                "ds_trigger_pull", "ds_trigger_rumble", "ds_rumble_hum", "ds_bt_haptics", "ds_ps5_feel", "ds_police_radio"]);
            assert!(!can_reset_page(s, page));
            s.menu.look.page = page.def;
            s.menu.look.in_pages = false;
            act_on(s, RESET_ALL);
            assert!(!s.menu.look.ask_reset);
            assert_eq!(std::fs::read(path).unwrap(), custom);
        });
    }

    #[test]
    fn f1_prompt_choices_round_trip_without_changing_the_default() {
        with_controls(b"", |s, _| {
            let i = super::super::extra::start("prompts").unwrap();
            let item = Item::Start(i);
            let (_, _, opts, _) = help_of(s, None, item);
            assert_eq!(opts, [("Xbox".to_owned(), false), ("PS5".to_owned(), false)]);
            assert_eq!(menu::value(s, "prompts"), None);
            s.menu.look.page = PAGES.iter().position(|p| p.name == CONTROLS).unwrap();
            s.menu.look.in_pages = false;
            act_on(s, RIGHT);
            assert_eq!(menu::value(s, "prompts").as_deref(), Some("xbox"));
            act_on(s, CONFIRM);
            assert_eq!(menu::value(s, "prompts").as_deref(), Some("playstation"));
            assert_eq!(values_of(s, &item), Some((2, 1)));
            act_on(s, RESET);
            assert_eq!(menu::value(s, "prompts"), None);
            set_to(s, item, 1);
            assert_eq!(menu::value(s, "prompts").as_deref(), Some("playstation"));
            set_to(s, item, 0);
            assert_eq!(menu::value(s, "prompts").as_deref(), Some("xbox"));
        });
    }

    #[test]
    fn f10_controls_survive_a_key_rebind() {
        use super::super::extra::{STARTS, selection, shown_order, start};
        let untouched = "; Caméra\r\nfocus = F\r\n";
        let ini = format!("{untouched}profile = custom\r\njump = E\r\nsensitivity = 1.48\r\ninvert_y = off\r\nwheel_invert = off\r\nvehicle_auto_center = on\r\n");
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(ini.encode_utf16().flat_map(u16::to_le_bytes));
        with_controls(&bytes, |s, path| {
            let sens = start("sensitivity").unwrap();
            let before = selection(s, sens);
            assert_eq!(before.custom, Some(1.48));
            assert_eq!(STARTS[sens].values[before.index].0, "1.5");
            assert!(!before.selected(before.index));
            set_to(s, Item::Start(sens), before.index);
            assert_eq!(mouse::look_sensitivity(), 1.5);
            assert!(selection(s, sens).selected(before.index));
            let one = STARTS[sens].values.iter().position(|&(v, _)| v == "1").unwrap();
            set_to(s, Item::Start(sens), one);
            assert_eq!(mouse::look_sensitivity(), 1.0);
            assert!(selection(s, sens).selected(one));
            // The first F10 save converts the UTF-16 fixture to UTF-8.
            assert!(std::fs::read_to_string(path).unwrap().starts_with(untouched));
            for key in ["invert_y", "wheel_invert", "vehicle_auto_center"] {
                assert!(selection(s, start(key).unwrap()).selected(0), "{key} from controls.ini");
            }
            for (key, value) in [("sensitivity", "2"), ("invert_y", "1"), ("wheel_invert", "1"), ("vehicle_auto_center", "auto")] {
                let i = start(key).unwrap();
                let choice = STARTS[i].values.iter().position(|&(v, _)| v == value).unwrap();
                set_to(s, Item::Start(i), shown_order(&STARTS[i]).iter().position(|&n| n == choice).unwrap());
                assert!(selection(s, i).selected(choice), "{key}");
            }
            mouse::rebind_control("jump", b'Q').unwrap();
            let after = std::fs::read_to_string(path).unwrap();
            assert!(after.starts_with(untouched));
            for line in ["jump = Q", "sensitivity = 2.00", "invert_y = 1", "wheel_invert = 1", "vehicle_auto_center = auto"] {
                assert!(after.lines().any(|l| l == line), "{line} missing from {after}");
            }
        });
    }

    #[test]
    fn f10_reads_effective_values_and_updates_the_first_key_after_a_bom() {
        use super::super::extra::{STARTS, selection, start};
        let ini = "\u{FEFF}sensitivity = 2\r\nprofile = custom\r\ninvert_y = 1\r\nINVERT_Y = 0\r\nwheel_invert = 0\r\nwheel_invert =\r\n";
        with_controls(ini.as_bytes(), |s, path| {
            for (key, value) in [("sensitivity", "2"), ("invert_y", "0"), ("wheel_invert", "0"), ("vehicle_auto_center", "0")] {
                let i = start(key).unwrap();
                let choice = STARTS[i].values.iter().position(|&(v, _)| v == value).unwrap();
                assert!(selection(s, i).selected(choice), "{key}");
            }
            let i = start("sensitivity").unwrap();
            let choice = STARTS[i].values.iter().position(|&(v, _)| v == "3").unwrap();
            set_to(s, Item::Start(i), choice);
            let saved = std::fs::read_to_string(path).unwrap();
            assert_eq!(saved.lines().next(), Some("\u{FEFF}sensitivity = 3.00"));
            assert_eq!(saved.matches("sensitivity =").count(), 1);
        });
    }

    #[test]
    fn f10_can_override_all_four_environment_defaults() {
        use super::super::extra::{STARTS, selection, shown_order, start};
        with_controls(b"profile = custom\r\njump = E\r\n", |s, path| {
            for (key, initial, edit, saved) in [
                ("sensitivity", "0.75", "2", "2.00"),
                ("invert_y", "1", "0", "0"),
                ("wheel_invert", "1", "0", "0"),
                ("vehicle_auto_center", "0", "auto", "auto"),
            ] {
                let i = start(key).unwrap();
                let values = STARTS[i].values;
                let index = |value: &str| values.iter().position(|&(v, _)| v == value).unwrap();
                let shown = |value: &str| shown_order(&STARTS[i]).iter().position(|&n| n == index(value)).unwrap();
                assert_eq!(values_of(s, &Item::Start(i)), Some((values.len(), shown(initial))), "{key}");
                set_to(s, Item::Start(i), shown(edit));
                assert!(selection(s, i).selected(index(edit)), "{key}");
                let text = std::fs::read_to_string(path).unwrap();
                let line = format!("{key} = {saved}");
                assert!(text.lines().any(|l| l == line), "{line} missing from {text}");
            }
        });
    }
}
