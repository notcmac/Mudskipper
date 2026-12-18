//! Mudskipper's F1 menu, drawn by the shared menu crate (plan UI-5, made
//! 2026-12-07), in larp's sidebar look since 2026-12-11.
//!
//! 2026-12-11, the user's request: "include the updated f1, f2, f3, f4, f5
//! menu and all that jazz we have in nvidia and amd larp and make it useful
//! for the mudskipper amd build". F1 (and F10) now open the menu larp's F1
//! shows on both of larp's builds (`mudskipper_menu::side`, larp's "Sidebar,
//! Mudskipper style" of 2026-12-09, `settings::look` there): every page in one
//! list at the left (Display, Controls, Upscaling, Graphics, HUD and stats,
//! Memory & Tools, Cheats), the page's rows in the middle, what the picked row
//! does in a card at the right. The Graphics page holds groups that start
//! closed (Quality, Shadows, Textures, Water and volumetrics, Lighting,
//! Performance), one open at a time. The menu opens in the page list.
//!
//! Keys, as larp's: up and down pick, right or Enter go into a page, left and
//! right step a value, Enter switches a switch or opens the list of a row with
//! more than two values, Space (X) resets the row, F (Y) asks to reset the
//! page, Q and E (LB and RB) turn the pages from anywhere, Esc or Backspace
//! (B) go back to the page list and from there close the menu
//! (`super::input` hands Esc and B to the menu while it [`takes_back`]). The
//! mouse: a page in the list opens it, a click picks a row and a second one
//! presses it, a group opens or closes, an arrow steps, a foot button is its
//! key, the wheel moves a line a notch. The picture is painted again only when
//! what it shows changes, through the overlay's own painter (sRGB, FP16, PQ).
//!
//! Every row drives one of this engine's own settings ([`MudRows`]): the live
//! switches (`crate::live`), the upscaler (FSR 4 on an RX 9000, FSR 3.1
//! otherwise) and its profile, FSR frame generation and its
//! frames per game frame, the frame cap, the window mode, the game's quality
//! levels (asked of the game at once), and for the next start the output
//! resolution, the graphics preset, ray tracing and its parts
//! (`MUD_RT_PARTS`) and AMD Anti-Lag 2, kept where the launcher reads them
//! (`overlay.txt`, or the store's `[mudskipper]` part: `super::save`) so its
//! rows and these stay one choice. The Performance group shows
//! the HUD's figures, read every frame it is open.
//!
//! Larp's rows with nothing behind them on this engine are left out: DLSS,
//! Reflex, NVIDIA's shader heap, larp's own `LARP_*` switches, the field of
//! view and the screen effects (both hook the game in larp's HLE, which this
//! engine does not have), the console choice, the restart and the settings'
//! export and import. The protected lighting rows (the Lighting group) are
//! shown as they were; their code is not touched.
//!
//! `MUD_MENU=old` still brings back the egui menu (`super::ui`), unchanged.
//!
//! 2026-12-18, the owner: "the f1 menu on nvidia is the same as amd, but ... if
//! you're on an AMD card ... you get AMD settings". The pages are now the NVIDIA
//! engine's four after Astra's rebuild ([`PAGES`]): Picture, Effects, Graphics
//! (Experimental) and Controls. The simple view of 2026-12-13 below gave way
//! to the experimental page: its preset buttons and Advanced switch are no
//! longer shown.
//!
//! 2026-12-13, the user's request: the Graphics page shows by default only
//! three graphics presets (Low, Medium, Console) and an Advanced switch, "so
//! people dont have graphical issues and it just works". The presets and the
//! switch stand at the top of the page, outside its groups; while Advanced is
//! off (its default, kept as `graphics_advanced`) the per-quality groups
//! (Quality, Shadows, Textures, Water, Lighting) are hidden and ray tracing's
//! two rows stand under their own heading instead; with it on, every group is
//! as before. A preset button does what the graphics preset row does (the
//! game's own quality levels for the next start, the launcher's `graphics`);
//! it leaves ray tracing alone. The rule is the shared table's
//! (`mudskipper_menu::rows::shown_in_view`), for both engines' F1.
//!
//! 2026-12-11 (later), the user's request after testing the build: "the f1
//! and f5 arent 1 to 1 like nvidia they look slithgly different make it look
//! 1 to 1 same for all menus, 1 to 1 means that all options for nvidia are
//! shown and the nvidia options arent shown in amd and visa versa". So each
//! row here now stands where larp's F1 puts the same setting (its section and
//! its place in `mudskipper_menu::rows::LAYOUT`, [`LARP_ROWS`]), under larp's
//! words for it; numbers are drawn as larp draws every row (a value between
//! two arrows, no slider); a switch's card lists Off and On as larp's does;
//! the cheats say "Apply" and offer larp's 24 hours and one vehicle at a
//! time; the Tools buttons sit in larp's three sections; the ground lets as
//! much of the game through as larp's (20 %) and the foot shows the pad's
//! buttons once a pad was used, as larp's. The picture exposure row is not
//! shown, as larp hides its picture rows (the user's "remove the picture tab
//! from view" for larp's F1, 2026-12-09); its kept value still applies. The
//! lighting rows (protected) keep their group and their code. What names
//! the engine stays this engine's (the user: "1 to 1 but still different
//! based on nvidia or larp"): the title and the AMD engine badge, and the
//! help texts that say what this engine does.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use mudskipper_menu::input::{Hit, Hits};
use mudskipper_menu::rows::{Availability, Backend, Effect, Kind, Row, Tab};
use mudskipper_menu::side::{Ask, SideLine, SideView, SideWords, paint_side, side_scroll};
use mudskipper_menu::view::Control;

use super::lang::{t, tf};
use crate::live::{self, Entry};

/// Whether F1 opens the shared menu: by default since 2026-12-07 (later),
/// `MUD_MENU=old` (or `egui`) for the egui menu.
///
/// Changed 2026-12-07 on the user's word: a friend on an AMD card opened F1
/// and got the old Mudskipper menu while NVIDIA's larp showed the shared one
/// ("WE NEED ONE UNIVERSAL MENU"). The parity rule's off-until-checked
/// default gave way to that: both engines now open the same menu, as AMD and
/// NVIDIA are not to differ unless the user says so. (Before: on only with
/// `MUD_MENU=shared`, plan UI-5.)
pub(crate) fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = choose(std::env::var("MUD_MENU").ok().as_deref());
        if on {
            tracing::info!("overlay: the F1 menu is the shared menu, both engines' one (MUD_MENU=old for the egui menu)");
        } else {
            tracing::info!("overlay: the F1 menu is the egui menu (MUD_MENU=old)");
        }
        on
    })
}

/// The shared menu unless `MUD_MENU` names the old one (`old` or `egui`);
/// `shared` or anything else keeps the shared one (2026-12-07).
fn choose(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["old", "egui"].iter().any(|old| v.trim().eq_ignore_ascii_case(old)))
}

// ---------------------------------------------------------------- the menu's open and back (2026-12-11)

/// The menu was opened since it last drew: it starts in the page list, every
/// group closed, as larp's does (2026-12-11, the user's request above).
static JUST_OPENED: AtomicBool = AtomicBool::new(true);
/// Whether Esc and a pad's B go back inside the menu (from a page's rows, a
/// value's list or the reset question) rather than closing it: set at the end
/// of each frame the menu draws.
static BACK_HERE: AtomicBool = AtomicBool::new(false);

/// The last press came from a pad: the foot shows the pad's buttons (A, B,
/// X, Y, LB / RB) instead of the keys, as larp's F1 does (`menu::from_pad`
/// there). Set by `super::input` (2026-12-11, the user's "1 to 1" request).
static PAD: AtomicBool = AtomicBool::new(false);

/// Whether the last press the menu got came from a pad (true) or from the
/// keyboard or the mouse (false), as larp's `settings::menu::from_pad`
/// (2026-12-11).
pub(crate) fn from_pad(pad: bool) {
    PAD.store(pad, Relaxed);
}

/// The menu was opened (`super::input::menu_changed`, 2026-12-11).
pub(crate) fn opened() {
    JUST_OPENED.store(true, Relaxed);
    BACK_HERE.store(false, Relaxed);
}

/// Whether Esc and a pad's B are the menu's own "back" now (the input hands
/// them to it instead of closing the menu; 2026-12-11, larp's back: rows,
/// then the page list, then closed).
pub(crate) fn takes_back() -> bool {
    asked() && BACK_HERE.load(Relaxed)
}

// ---------------------------------------------------------------- the rows

/// Whether F1 shows a Cheats section: never (2026-12-11, the user: "also
/// remvoe cheat section on f1"). Its rows and the row that turned it on are
/// left out (the F11 mod menu that had them went on 2026-12-18).
const CHEATS_IN_F1: bool = false;

/// The frame cap's two live rows, shown as one choice in frames a second
/// (`*frame_cap`, 2026-12-11) and not as rows of their own.
const CAP_SET: &str = "MUD_FRAME_INTERVAL_MS set";
const CAP_MS: &str = "MUD_FRAME_INTERVAL_MS";

/// Where a live setting is shown: its tab and its section's message key
/// (2026-12-11, larp's pages and sections for this engine's rows); `None`:
/// not a row of its own. The protected lighting rows keep their place
/// together, in the Graphics page's Lighting group.
fn place_live(e: &Entry) -> Option<(Tab, &'static str)> {
    // The row that turned the Cheats section on: not in F1, as the section
    // is not (2026-12-11, [`CHEATS_IN_F1`]).
    if e.name() == "MUD_CHEATS" && !CHEATS_IN_F1 {
        return None;
    }
    // One of larp's rows: where larp's F1 puts it (2026-12-11, "1 to 1").
    if let Some(place) = larp_key(e.name()).and_then(mudskipper_menu::rows::place) {
        return Some(place);
    }
    Some(match e.name() {
        // Not shown, as larp's F1 shows no picture rows (its gamma and
        // exposure are `rows::HIDDEN`, the user's "remove the picture tab
        // from view", 2026-12-09); the value kept still applies (2026-12-11).
        "MUD_EXPOSURE" => return None,
        CAP_SET | CAP_MS => return None,
        // Mudskipper's own rows larp lacks, beside the nearest of larp's
        // (2026-12-11): frame generation's frames and view under it, the
        // startup card with the indicators, the HUD's scale with the panels.
        "MUD_FRAMEGEN_TIMES" | "MUD_FRAMEGEN_VIEW" => (Tab::Upscaling, "look.section.generation"),
        "MUD_STARTUP_CARD" => (Tab::Hud, "look.section.indicators"),
        "MUD_OVERLAY_SCALE" => (Tab::Hud, "look.section.panels"),
        _ => match e.group {
            "Lighting" => (Tab::Lighting, "look.tab.lighting"),
            "Textures" => (Tab::Memory, "look.tab.textures"),
            "Frame pacing" => (Tab::Engine, "look.tab.engine"),
            // The recording's own switches (the read-backs).
            _ => (Tab::Tools, "look.tab.tools"),
        },
    })
}

/// This engine's rows that are rows of larp's F1, by larp's key in the
/// shared table (`mudskipper_menu::rows::LAYOUT`): placed and ordered by that
/// table as larp's are, so both engines' pages list them alike (2026-12-11,
/// the user's "1 to 1" request).
const LARP_ROWS: &[(&str, &str)] = &[
    ("MUD_BORDERLESS", "+display_mode"),
    ("*output", "resolution"),
    ("*frame_cap", "frame_rate"),
    // The frame cap typed as a number, under the cap (2026-12-12, the to-do
    // list: "fps cap, allow user input in f1 settings under frame rate cap in
    // display"; cmac's row of the same key).
    (extra::TYPED_CAP_ROW, extra::TYPED_CAP_ROW),
    ("*text", "*text"),
    ("*language", "language"),
    // (`MUD_CHEATS`, larp's `+cheats`: gone from F1 with the Cheats section,
    // 2026-12-11, [`CHEATS_IN_F1`].)
    ("MUD_MOUSE_SENS", "+sensitivity"),
    ("MUD_MOUSE_INVERT_Y", "+invert_y"),
    ("MUD_MAP_WHEEL_INVERT", "+wheel_invert"),
    ("MUD_FIRST_PERSON", "first_person"),
    ("MUD_NO_AUTO_CENTER", "+vehicle_auto_center"),
    ("MUD_PROMPTS", "+prompts"),
    ("MUD_DS_TRIGGERS", "+ds_triggers"),
    ("MUD_PANEL", "+perf_overlay"),
    ("MUD_FPS_COUNTER", "+fps_counter"),
    ("MUD_PIPELINE_WAIT_MS", "+pipeline_wait"),
    ("MUD_REC_PICTURES", "+rec_pictures"),
    ("*fsr_profile", "upscaler"),
    ("*fsr_version", "+fsr_version"),
    ("MUD_FSR_FRAMEGEN", "frame_generation"),
    ("*antilag", "antilag2"),
    ("*preset", "graphics_preset"),
    ("*ray_tracing", "+ray_tracing"),
];

/// Larp's key for row `key`, if larp's F1 has the row.
fn larp_key(key: &str) -> Option<&'static str> {
    LARP_ROWS.iter().find(|(k, _)| *k == key).map(|(_, l)| *l)
}

/// Mudskipper's own rows larp's F1 lacks, each just after the row it is
/// beside (2026-12-11): (row, the row before it).
const BESIDE: &[(&str, &str)] = &[
    ("MUD_FRAMEGEN_TIMES", "MUD_FSR_FRAMEGEN"),
    ("MUD_FRAMEGEN_VIEW", "MUD_FRAMEGEN_TIMES"),
    ("*rt_parts", "*ray_tracing"),
    ("MUD_STARTUP_CARD", "MUD_FPS_COUNTER"),
];

/// The place of larp's key `key` in the shared table, counted through.
fn layout_index(key: &str) -> Option<usize> {
    mudskipper_menu::rows::LAYOUT.iter().flat_map(|(_, sections)| sections.iter().flat_map(|(_, keys)| keys.iter())).position(|k| *k == key)
}

/// A row's place in its tab, as larp's F1 orders it (2026-12-11, "1 to 1";
/// before, a list of this engine's own): the Tools buttons first (larp puts
/// them before its Tools rows), then by the place of larp's row in the
/// shared table (the row's own larp key, or the game's field a quality row
/// sets), a row of Mudskipper's own just after the one it is [`BESIDE`];
/// rows with neither keep their order after these.
fn rank(key: &str) -> (usize, usize) {
    if key.starts_with("*tool.") {
        return (0, 0);
    }
    if let Some(&(_, after)) = BESIDE.iter().find(|(k, _)| *k == key) {
        let (at, n) = rank(after);
        return (at, n + 1);
    }
    let larp: Option<&str> = larp_key(key).or_else(|| extra::knob_field(key)).or_else(|| key.strip_prefix(extra::OPT));
    (larp.and_then(layout_index).map_or(usize::MAX, |i| i + 1), 0)
}

/// Larp's words for a live setting that is one of larp's rows (2026-12-11,
/// "1 to 1"): its label's message key and its help's, `None` keeping this
/// engine's help where larp's speaks of larp's own parts.
fn larp_words(name: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match name {
        "MUD_BORDERLESS" => ("look.start.display_mode.label", Some("look.start.display_mode.about")),
        "MUD_CHEATS" => ("look.start.cheats.label", Some("look.start.cheats.about")),
        "MUD_MOUSE_SENS" => ("look.start.sensitivity.label", None),
        "MUD_MOUSE_INVERT_Y" => ("look.start.invert_y.label", Some("look.start.invert_y.about")),
        "MUD_MAP_WHEEL_INVERT" => ("look.start.wheel_invert.label", Some("look.start.wheel_invert.about")),
        "MUD_FIRST_PERSON" => ("setting.first_person.label", None),
        "MUD_NO_AUTO_CENTER" => ("look.start.vehicle_auto_center.label", Some("look.start.vehicle_auto_center.about")),
        "MUD_PROMPTS" => ("look.start.prompts.label", Some("look.start.prompts.about")),
        "MUD_DS_TRIGGERS" => ("look.start.ds_triggers.label", Some("look.start.ds_triggers.about")),
        "MUD_PANEL" => ("look.start.perf_overlay.label", Some("look.start.perf_overlay.about")),
        "MUD_FPS_COUNTER" => ("look.start.fps_counter.label", Some("look.start.fps_counter.about")),
        "MUD_PIPELINE_WAIT_MS" => ("look.start.pipeline_wait.label", Some("look.start.pipeline_wait.about")),
        "MUD_REC_PICTURES" => ("look.start.rec_pictures.label", Some("look.start.rec_pictures.about")),
        "MUD_FSR_FRAMEGEN" => ("setting.frame_generation.label", None),
        _ => return None,
    })
}

fn entry(key: &str) -> Option<&'static Entry> {
    live::entries().iter().find(|e| e.name() == key)
}

/// The variable a setting's name stands for ("MUD_AMBIENT_SHADE strength" is
/// one of `MUD_AMBIENT_SHADE`'s values).
fn variable(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// Whether the launcher chose `var` itself (`MUD_LAUNCHER_SET`), not the
/// player by hand in its Extra box: such a row stays free in the menu, as in
/// the egui one. On the 2026-12-07 AMD runs the shared menu held every one
/// (frame generation, the frame cap, the ambient light, HDR...), so the
/// Frames tab's rows did not move. `MUD_MENU_LAUNCHER_FREE=0`: held again.
fn launcher_chose(var: &str) -> bool {
    static SET: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    if !crate::toggled!("MUD_MENU_LAUNCHER_FREE") {
        return false;
    }
    SET.get_or_init(|| launcher_set(std::env::var("MUD_LAUNCHER_SET").ok().as_deref())).iter().any(|k| k == var)
}

/// The names in `MUD_LAUNCHER_SET`'s value.
fn launcher_set(value: Option<&str>) -> Vec<String> {
    value.unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty()).map(str::to_uppercase).collect()
}

/// Whether `var` was set for this run by hand (the environment, or the
/// launcher's Extra box): a row it sets is held (2026-12-11, for the
/// next-start rows too).
fn set_by_hand(var: &str) -> bool {
    live::environment().iter().any(|(k, _)| k == var) && !launcher_chose(var)
}

fn number_text(v: f32, decimals: usize, unit: &str) -> String {
    if unit.is_empty() { format!("{v:.decimals$}") } else { format!("{v:.decimals$} {unit}") }
}

fn value_text(e: &Entry) -> String {
    match e.kind {
        live::Kind::Bool(b) => if b.get() { "on" } else { "off" }.to_owned(),
        live::Kind::Number { value, decimals, unit, .. } => number_text(value.get(), decimals, unit),
    }
}

/// Live settings of whole steps shown by name, as larp's rows name them
/// (2026-12-11): their words, from the least step.
fn live_words(name: &str) -> Option<Vec<String>> {
    let w = |k: &'static str| t(k).to_owned();
    Some(match name {
        "MUD_BORDERLESS" => vec![w("look.display.windowed"), w("look.display.borderless")],
        "MUD_PROMPTS" => vec![w("menu.choice.auto"), "Xbox".to_owned(), "PlayStation".to_owned(), w("look.prompts.keys")],
        "MUD_DS_TRIGGERS" => vec![w("menu.choice.auto"), w("menu.choice.on"), w("menu.choice.off")],
        "MUD_FRAMEGEN_TIMES" => vec!["2\u{d7}".to_owned(), "3\u{d7}".to_owned(), "4\u{d7}".to_owned()],
        // Named as larp's row names it, "Auto-center the camera when
        // driving": on while `MUD_NO_AUTO_CENTER` is off (2026-12-11, "1 to
        // 1"); the switch itself is as it was.
        "MUD_NO_AUTO_CENTER" => vec![w("menu.choice.on"), w("menu.choice.off")],
        _ => return None,
    })
}

/// Where a live setting shown by name stands among its words: (now, how many).
fn live_place(e: &Entry) -> Option<(usize, usize)> {
    let n = live_words(e.name())?.len();
    Some(match e.kind {
        live::Kind::Bool(b) => (usize::from(b.get()), n),
        live::Kind::Number { value, min, .. } => (((value.get() - min).round().max(0.0) as usize).min(n - 1), n),
    })
}

/// Sets a live setting shown by name to its word `i`.
fn live_set_place(e: &Entry, i: usize) {
    match e.kind {
        live::Kind::Bool(_) => MudRows.set(e.name(), if i != 0 { "on" } else { "off" }),
        live::Kind::Number { min, .. } => MudRows.set(e.name(), &(min + i as f32).to_string()),
    };
}

/// Mudskipper's answers about its rows for the shared menu.
pub(crate) struct MudRows;

impl Backend for MudRows {
    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = live::entries()
            .iter()
            .filter_map(|e| {
                let (tab, section) = place_live(e)?;
                // A row larp's F1 has under larp's words (the window mode
                // since 2026-12-11, every such row since the user's "1 to 1"
                // request of 2026-12-11), else this engine's own.
                let (label, help) = match larp_words(e.name()) {
                    Some((label, help)) => (t(label), help.map_or_else(|| super::lang::entry_about(e), t)),
                    None => (super::lang::entry_label(e), super::lang::entry_about(e)),
                };
                let kind = match (live_words(e.name()), &e.kind) {
                    (Some(words), _) => Kind::Choice(words),
                    (None, live::Kind::Bool(_)) => Kind::Switch,
                    (None, &live::Kind::Number { min, max, decimals, unit, .. }) => {
                        Kind::Number { min, max, step: 10f32.powi(-(decimals as i32)), unit: unit.to_owned() }
                    }
                };
                let default = match e.kind {
                    live::Kind::Bool(b) => if b.start() { "on" } else { "off" }.to_owned(),
                    live::Kind::Number { value, decimals, unit, .. } => number_text(value.start(), decimals, unit),
                };
                Some(Row { key: e.name().to_owned(), tab, section, label: label.to_owned(), help: help.to_owned(), kind, default, effect: Effect::Now })
            })
            .collect();
        // The menu's own rows (2026-12-07, plan UI-5; larp's rows for this
        // engine since 2026-12-11).
        rows.extend(extra::rows());
        // (Stable: rows of the same rank keep their order. Each rank read
        // once: a quality row's asks the game's settings, 2026-12-11.)
        rows.sort_by_cached_key(|r| rank(&r.key));
        rows
    }

    fn get(&self, key: &str) -> Option<String> {
        if extra::is(key) {
            return extra::shown(key).map(|s| s.0);
        }
        entry(key).map(value_text)
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        let Some(e) = entry(key) else { return false };
        if self.fixed_by(key).is_some() {
            return false;
        }
        // The cap counts frames shown (60 with 2x holds the game at 30), so a
        // change of frame generation or of its frames keeps the cap in frames
        // shown and moves the game's interval to it (2026-12-13, the user: "in
        // amd, if they turn on frame gen in launcher they cant turn it off in
        // the f1 menu fix"): F1's switch left the launcher's interval as it
        // was, so with it off the game stayed held at half the cap (a quarter
        // with 4x; 15 fps under the 30 fps cap) and the cap row said 30.
        let shown_cap = matches!(key, "MUD_FSR_FRAMEGEN" | "MUD_FRAMEGEN_TIMES").then(extra::cap_ms).flatten();
        match e.kind {
            live::Kind::Bool(b) => b.set(matches!(value.trim(), "on" | "1" | "true")),
            live::Kind::Number { value: v, min, max, .. } => {
                let Some(n) = value.split_whitespace().next().and_then(|t| t.parse::<f32>().ok()) else { return false };
                v.set(n.clamp(min, max));
            }
        }
        if let Some(apply) = e.apply {
            apply();
        }
        // The launcher reads the frames per game frame from the menu's
        // settings as it reads frame generation's switch (2026-12-11), so
        // F1's choice is the next start's too.
        if key == "MUD_FRAMEGEN_TIMES" {
            extra::choose_value("framegen_times", &format!("{:.0}", live::FRAMEGEN_TIMES.get()));
        }
        // (Uncapped stays uncapped: no interval to move.)
        if let Some(shown) = shown_cap.filter(|ms| *ms > 0.0) {
            extra::set_cap_ms(shown);
        }
        true
    }

    fn availability(&self, key: &str) -> Availability {
        if extra::is(key) {
            return extra::availability(key);
        }
        match (entry(key), self.fixed_by(key)) {
            (None, _) => Availability::Hidden,
            (Some(_), Some(by)) => Availability::Dimmed(tf("look.start.fixed_by", &[&by])),
            (Some(_), None) => Availability::Shown,
        }
    }

    fn fixed_by(&self, key: &str) -> Option<String> {
        let var = variable(key);
        set_by_hand(var).then(|| var.to_owned())
    }

    fn readout(&self, key: &str) -> Option<String> {
        key.starts_with("*perf.").then(|| extra::shown(key).map(|s| s.0)).flatten()
    }
}

/// The rows of one frame and whether each is shown, read once (an
/// availability reads the cheats' state; 2026-12-11).
struct Table {
    rows: Vec<Row>,
    avail: Vec<Availability>,
}

impl Table {
    /// Every row and whether it is shown. Since 2026-12-18 there is no
    /// simple view (2026-12-13's preset buttons and Advanced switch): as on
    /// the NVIDIA engine's F1, the game's quality levels the shared layout does
    /// not name stand on the Graphics (Experimental) page ([`Table::experimental`]),
    /// so the buttons and the switch are not shown. Their kept values still
    /// apply (the owner, 2026-12-18: "the f1 menu on nvidia is the same as amd").
    fn read() -> Table {
        let rows = MudRows.rows();
        let avail = rows
            .iter()
            .map(|r| if r.section == mudskipper_menu::rows::PRESET_SECTION { Availability::Hidden } else { MudRows.availability(&r.key) })
            .collect();
        Table { rows, avail }
    }

    fn shown(&self, i: usize) -> bool {
        self.avail[i] != Availability::Hidden
    }

    /// Whether row `i` is on the Graphics (Experimental) page: a per-quality
    /// row (the Quality, Shadows, Textures, Water and Lighting tabs) the
    /// shared layout does not name, as the NVIDIA engine's experimental
    /// fields; ray tracing and its parts stay with the graphics preset.
    fn experimental(&self, i: usize) -> bool {
        use mudskipper_menu::rows::{ADVANCED_TABS, SIMPLE_KEEP, place};
        let r = &self.rows[i];
        ADVANCED_TABS.contains(&r.tab)
            && !SIMPLE_KEEP.contains(&r.key.as_str())
            && larp_key(&r.key).or_else(|| extra::knob_field(&r.key)).and_then(place).is_none()
    }

    /// Whether row `i` is shown on page `page`.
    fn on_page(&self, i: usize, page: usize) -> bool {
        let def = &PAGES[page];
        self.shown(i) && def.tabs.contains(&self.rows[i].tab) && self.experimental(i) == def.experimental
    }
}

// ---------------------------------------------------------------- pages (2026-12-11; four since 2026-12-18)

/// A page of the list at the left: its name's message key, the shared
/// table's tabs it shows one after the other, those of them shown as groups
/// that start closed, and whether it holds the experimental rows.
struct PageDef {
    name: &'static str,
    tabs: &'static [Tab],
    groups: &'static [Tab],
    experimental: bool,
}

/// The NVIDIA engine's four pages (`cmac-hle` `settings/look.rs` `PAGES`,
/// Astra's F1 rebuild of 2026-12-18), for this engine's rows since the same
/// evening (the owner: "the f1 menu on nvidia is the same as amd ... if you're
/// on an AMD card ... you get AMD settings"): Picture, with the HUD, memory,
/// tools, frame pacing, performance and cheats as groups under the display,
/// upscaler and quality rows; Effects; Graphics (Experimental), the game's
/// quality levels in groups; Controls.
const PAGES: [PageDef; 4] = [
    PageDef {
        name: "menu.page.picture",
        tabs: &[
            Tab::Display,
            Tab::Upscaling,
            Tab::Frames,
            Tab::Quality,
            Tab::Hud,
            Tab::Memory,
            Tab::Tools,
            Tab::Engine,
            Tab::Performance,
            Tab::Cheats,
        ],
        groups: &[Tab::Hud, Tab::Memory, Tab::Tools, Tab::Engine, Tab::Performance, Tab::Cheats],
        experimental: false,
    },
    PageDef { name: "look.page.effects", tabs: &[Tab::Effects], groups: &[], experimental: false },
    PageDef {
        name: "look.page.untested",
        tabs: &mudskipper_menu::rows::ADVANCED_TABS,
        groups: &mudskipper_menu::rows::ADVANCED_TABS,
        experimental: true,
    },
    PageDef { name: "look.tab.controls", tabs: &[Tab::Controls], groups: &[], experimental: false },
];

/// A line of a page as it is laid out: a group (by its tab), a section's
/// heading (its message key), a row (its place in the table).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Slot {
    Group(Tab),
    Heading(&'static str),
    Row(usize),
}

/// The rows of `tab` on page `page`, by section, in the order the sections
/// first come.
fn sections(table: &Table, page: usize, tab: Tab) -> Vec<(&'static str, Vec<usize>)> {
    let mut out: Vec<(&'static str, Vec<usize>)> = Vec::new();
    for (i, r) in table.rows.iter().enumerate().filter(|(i, r)| r.tab == tab && table.on_page(*i, page)) {
        match out.iter_mut().find(|(s, _)| *s == r.section) {
            Some((_, items)) => items.push(i),
            None => out.push((r.section, vec![i])),
        }
    }
    out
}

/// The pages with rows, by their places in [`PAGES`].
fn pages(table: &Table) -> Vec<usize> {
    (0..PAGES.len()).filter(|&p| (0..table.rows.len()).any(|i| table.on_page(i, p))).collect()
}

/// Page `page`'s lines with group `open` open.
fn slots(table: &Table, page: usize, open: Option<Tab>) -> Vec<Slot> {
    let def = &PAGES[page];
    let mut out = Vec::new();
    for &tab in def.tabs {
        let secs = sections(table, page, tab);
        if secs.is_empty() {
            continue;
        }
        let group = def.groups.contains(&tab);
        if group {
            out.push(Slot::Group(tab));
            if open != Some(tab) {
                continue;
            }
        }
        for (title, items) in secs {
            // (A group's own name is not said again over its rows.)
            if !(group && title == tab.key()) {
                out.push(Slot::Heading(title));
            }
            out.extend(items.into_iter().map(Slot::Row));
        }
    }
    out
}

/// What the keys move between on a page: its groups and rows.
fn entries(table: &Table, page: usize, open: Option<Tab>) -> Vec<Slot> {
    slots(table, page, open).into_iter().filter(|s| !matches!(s, Slot::Heading(_))).collect()
}
// ---------------------------------------------------------------- the menu's state and keys (2026-12-11)

/// What the menu keeps between frames (larp's `look` state, 2026-12-11).
struct Menu {
    /// The page shown, by its place in [`PAGES`].
    page: usize,
    /// The keys move in the page list (true) or in the page's rows.
    in_pages: bool,
    /// Each page's picked entry and how far its list stands scrolled.
    row: [usize; PAGES.len()],
    scroll: [f32; PAGES.len()],
    /// The Graphics page's open group.
    open: Option<Tab>,
    /// The value the cursor is on while one is chosen from a row's list.
    choosing: Option<usize>,
    /// The digits typed so far into the typed frame cap's row while Enter
    /// opened it for typing (2026-12-12, `extra::TYPED_CAP_ROW`).
    typing: Option<String>,
    /// The page's reset asked about (yes or no).
    ask_reset: bool,
    /// A line for the foot (a row that is held, ...), until the next key.
    note: Option<String>,
    /// The view last painted, at what size, and its places for the mouse.
    shown: Option<(SideView, [u32; 2])>,
    hits: Hits,
    texture: Option<egui::TextureHandle>,
}

impl Default for Menu {
    fn default() -> Self {
        Menu {
            page: 0,
            in_pages: true,
            row: [0; PAGES.len()],
            scroll: [0.0; PAGES.len()],
            open: None,
            choosing: None,
            typing: None,
            ask_reset: false,
            note: None,
            shown: None,
            hits: Hits::default(),
            texture: None,
        }
    }
}

impl Menu {
    /// Opened: the page list has the keys, every group is closed (larp's
    /// `look::opened`).
    fn opened(&mut self) {
        self.in_pages = true;
        self.open = None;
        self.choosing = None;
        // (Nothing is being typed at an opening: 2026-12-12.)
        self.typing = None;
        self.ask_reset = false;
        self.note = None;
    }

    /// A key while a number is typed (2026-12-12, `extra::TYPED_CAP_ROW`):
    /// a digit is added, up to three; Backspace takes the last one off,
    /// Delete all.
    fn type_in(&mut self, what: Typed) {
        let Some(text) = self.typing.as_mut() else { return };
        match what {
            Typed::Digit(d) if text.len() < 3 => text.push(d),
            Typed::Digit(_) => {}
            Typed::Back => {
                text.pop();
            }
            Typed::Clear => text.clear(),
        }
    }
}

/// What a key does to a number being typed (2026-12-12).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Typed {
    Digit(char),
    Back,
    Clear,
}

/// A key or a press as the menu takes it in this frame, in order: a menu
/// action, or an edit of the number being typed (2026-12-12).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    Act(u32),
    Type(Typed),
}

static MENU: Mutex<Option<Menu>> = Mutex::new(None);

/// Held by the tests that drive [`MENU`] (here, and `ui`'s, whose menu is
/// this one by default): run beside each other, one moved the menu's page
/// and pick under the other (`clicks_open_a_page_and_press_a_row` failed in a
/// full run of the diagnostics tests, 2026-12-12, passing alone).
#[cfg(test)]
pub(crate) static MENU_TESTS: Mutex<()> = Mutex::new(());

// The menu's actions, as larp's (`settings::menu`).
const UP: u32 = 1;
const DOWN: u32 = 2;
const LEFT: u32 = 4;
const RIGHT: u32 = 8;
const CONFIRM: u32 = 0x10;
const BACK: u32 = 0x20;
const PREV_PAGE: u32 = 0x40;
const NEXT_PAGE: u32 = 0x80;
/// X on a pad, Space.
const RESET: u32 = 0x400;
/// Y on a pad, F.
const RESET_ALL: u32 = 0x800;

/// The action of a key pressed while the menu shows.
fn act_of(key: egui::Key) -> Option<u32> {
    use egui::Key as K;
    Some(match key {
        K::ArrowUp => UP,
        K::ArrowDown => DOWN,
        K::ArrowLeft => LEFT,
        K::ArrowRight => RIGHT,
        K::Enter => CONFIRM,
        K::Escape | K::Backspace => BACK,
        K::Q => PREV_PAGE,
        K::E => NEXT_PAGE,
        K::Space => RESET,
        K::F => RESET_ALL,
        _ => return None,
    })
}

/// Where row `r` stands among its values and how many it has (a row with a
/// list); `now` is `n` where none of them is the current one.
fn place_of(r: &Row) -> Option<(usize, usize)> {
    if extra::is(&r.key) {
        return extra::place(&r.key);
    }
    entry(&r.key).and_then(live_place)
}

/// Row `key` set to its value `i`.
fn pick_value(key: &str, i: usize) {
    if extra::is(key) {
        extra::set_place(key, i);
    } else if let Some(e) = entry(key) {
        live_set_place(e, i);
    }
}

/// Steps the row `key` one step (`right`: up), or switches it.
fn step(key: &str, right: bool) {
    if extra::is(key) {
        extra::step(key, right);
        return;
    }
    let Some(e) = entry(key) else { return };
    if let Some((now, n)) = live_place(e) {
        live_set_place(e, if right { (now + 1) % n } else { (now + n - 1) % n });
        return;
    }
    match e.kind {
        live::Kind::Bool(b) => {
            MudRows.set(key, if b.get() { "off" } else { "on" });
        }
        live::Kind::Number { value, min, max, decimals, .. } => {
            let s = 10f32.powi(-(decimals as i32));
            let to = ((value.get() / s).round() + if right { 1.0 } else { -1.0 }) * s;
            MudRows.set(key, &to.clamp(min, max).to_string());
        }
    }
}

/// Enter (A) on a row that opens no list: a switch switches, a row of two
/// values steps, a cheat or a tool runs.
fn press(key: &str) {
    if extra::is(key) {
        extra::press(key);
    } else if let Some(e) = entry(key) {
        match e.kind {
            live::Kind::Bool(_) => step(key, true),
            live::Kind::Number { .. } if live_place(e).is_some() => step(key, true),
            live::Kind::Number { .. } => {}
        }
    }
}

/// Space (X): the row back to what the run started with; `all` for the
/// page's reset, which leaves the menu's own rows (text size, language) as
/// they are, as larp's does.
fn reset_row(key: &str, all: bool) {
    if extra::is(key) {
        extra::reset(key, all);
    } else if let Some(e) = entry(key)
        && MudRows.fixed_by(key).is_none()
    {
        e.reset();
    }
}

/// Every row of page `page` back to what the run started with (larp's Y).
fn reset_page(table: &Table, page: usize) {
    for (i, r) in table.rows.iter().enumerate() {
        if table.on_page(i, page) && table.avail[i] == Availability::Shown {
            reset_row(&r.key, true);
        }
    }
}

/// The page shown's place among `pages`, the first if it is not there.
fn page_at(m: &Menu, pages: &[usize]) -> usize {
    pages.iter().position(|&p| p == m.page).unwrap_or(0)
}

/// The menu's share of a key (larp's `look::act_on`, 2026-12-11); false once
/// it closes.
fn act_on(m: &mut Menu, table: &Table, act: u32) -> bool {
    let pages = pages(table);
    if pages.is_empty() {
        return act & BACK == 0;
    }
    let at_page = page_at(m, &pages);
    m.page = pages[at_page];
    let page = m.page;
    let list = entries(table, page, m.open);
    let at = m.row[page].min(list.len().saturating_sub(1));
    m.row[page] = at;
    m.note = None;
    // Reset the page? Yes or no, nothing else.
    if m.ask_reset {
        if act & CONFIRM != 0 {
            reset_page(table, page);
            m.ask_reset = false;
        } else if act & BACK != 0 {
            m.ask_reset = false;
        }
        return true;
    }
    // Typing the frame cap (2026-12-12, `extra::TYPED_CAP_ROW`): Enter sets
    // what was typed (nothing typed: off), Esc leaves the cap as it was;
    // nothing else moves while it is open.
    if let Some(text) = m.typing.clone() {
        if act & CONFIRM != 0 {
            m.typing = None;
            if text.is_empty() {
                extra::set_typed(None);
            } else if let Some(cap) = extra::typed_cap_of(&text) {
                extra::set_typed(Some(cap));
            } else {
                m.note = Some(t("look.frame_cap_typed.refused").to_owned());
            }
        } else if act & BACK != 0 {
            m.typing = None;
        }
        return true;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = m.choosing {
        let Some(&Slot::Row(i)) = list.get(at) else {
            m.choosing = None;
            return true;
        };
        let Some((_, n)) = place_of(&table.rows[i]) else {
            m.choosing = None;
            return true;
        };
        if act & UP != 0 {
            m.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            m.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            m.choosing = None;
            pick_value(&table.rows[i].key, k);
        } else if act & BACK != 0 {
            m.choosing = None;
        }
        return true;
    }
    // Q and E (LB and RB) turn the pages from anywhere.
    let n = pages.len();
    if act & (PREV_PAGE | NEXT_PAGE) != 0 {
        m.page = pages[if act & PREV_PAGE != 0 { (at_page + n - 1) % n } else { (at_page + 1) % n }];
        return true;
    }
    if act & RESET_ALL != 0 {
        m.ask_reset = true;
        return true;
    }
    // In the page list: up and down pick the page, right or Enter go into it.
    if m.in_pages {
        if act & UP != 0 {
            m.page = pages[(at_page + n - 1) % n];
        } else if act & DOWN != 0 {
            m.page = pages[(at_page + 1) % n];
        } else if act & (RIGHT | CONFIRM) != 0 && !list.is_empty() {
            m.in_pages = false;
        } else if act & BACK != 0 {
            return false;
        }
        return true;
    }
    if list.is_empty() {
        m.in_pages = true;
        return true;
    }
    if act & UP != 0 {
        m.row[page] = (at + list.len() - 1) % list.len();
        return true;
    }
    if act & DOWN != 0 {
        m.row[page] = (at + 1) % list.len();
        return true;
    }
    // A group: Enter opens or closes it, right opens, left closes; one is
    // open at a time, the cursor stays on it.
    if let Some(&Slot::Group(tab)) = list.get(at) {
        let open = m.open == Some(tab);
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
            m.open = to.then_some(tab);
            if let Some(i) = entries(table, page, m.open).iter().position(|e| *e == Slot::Group(tab)) {
                m.row[page] = i;
            }
        } else if act & BACK != 0 {
            m.in_pages = true;
        }
        return true;
    }
    let Some(&Slot::Row(i)) = list.get(at) else { return true };
    let r = &table.rows[i];
    if act & BACK != 0 {
        // Back from the rows goes to the page list; from there it closes.
        m.in_pages = true;
        return true;
    }
    if act & (LEFT | RIGHT | CONFIRM | RESET) == 0 {
        return true;
    }
    // A row held by a variable says so and stays as it is.
    if let Availability::Dimmed(why) = &table.avail[i] {
        m.note = Some(why.clone());
        return true;
    }
    // The typed frame cap (2026-12-12): Enter opens it for typing, the
    // arrows step it by 5, Space or X turns it off.
    if r.key == extra::TYPED_CAP_ROW {
        if act & CONFIRM != 0 {
            m.typing = Some(String::new());
        } else if act & RESET != 0 {
            extra::set_typed(None);
        } else {
            extra::step_typed(act & RIGHT != 0);
        }
        return true;
    }
    if act & CONFIRM != 0 {
        match place_of(r) {
            Some((now, n)) if n > 2 && !extra::is_action(&r.key) => m.choosing = Some(now.min(n - 1)),
            _ => press(&r.key),
        }
    } else if act & RESET != 0 {
        reset_row(&r.key, false);
    } else {
        step(&r.key, act & RIGHT != 0);
    }
    true
}

/// The entry on painted line `line` of the page shown.
fn entry_of_line(m: &Menu, table: &Table, line: usize) -> Option<usize> {
    slots(table, m.page, m.open).into_iter().take(line + 1).filter(|s| !matches!(s, Slot::Heading(_))).count().checked_sub(1)
}

/// A click of the left button on `hit` (larp's `look::click`, 2026-12-11): a
/// page is opened, a group opened or closed, a row picked (and pressed when
/// picked already), an arrow steps the value, a foot button presses its key.
/// False once the menu closes.
fn click(m: &mut Menu, table: &Table, hit: Hit) -> bool {
    // A question: its two answers.
    if m.ask_reset {
        return match hit {
            Hit::Button(b) => act_on(m, table, if b == 0 { CONFIRM } else { BACK }),
            _ => true,
        };
    }
    // A click while a cap is typed sets it, as Enter does (2026-12-12).
    if m.typing.is_some() {
        return act_on(m, table, CONFIRM);
    }
    match hit {
        Hit::Tab(i) => {
            if let Some(&p) = pages(table).get(i) {
                m.page = p;
                m.choosing = None;
                m.in_pages = false;
            }
            true
        }
        Hit::Row(line) => {
            let Some(at) = entry_of_line(m, table, line) else { return true };
            let again = !m.in_pages && m.row[m.page] == at;
            m.row[m.page] = at;
            m.in_pages = false;
            m.choosing = None;
            let group = matches!(entries(table, m.page, m.open).get(at), Some(Slot::Group(_)));
            if group || again { act_on(m, table, CONFIRM) } else { true }
        }
        Hit::Arrow { line, right } => {
            if let Some(at) = entry_of_line(m, table, line) {
                m.row[m.page] = at;
                m.in_pages = false;
                m.choosing = None;
            }
            act_on(m, table, if right { RIGHT } else { LEFT })
        }
        Hit::Button(b) => {
            let act = match foot_buttons(m.in_pages).get(b).map(|(_, k)| *k) {
                Some('Y') => RESET_ALL,
                Some('X') => RESET,
                Some('A') => CONFIRM,
                Some('B') => BACK,
                _ => 0,
            };
            if act != 0 { act_on(m, table, act) } else { true }
        }
        Hit::Track { .. } | Hit::Nothing => true,
    }
}

// ---------------------------------------------------------------- the picture (2026-12-11)

/// The foot's buttons: their words and keys (in the page list only selecting
/// and going back do anything), as larp's.
fn foot_buttons(in_pages: bool) -> Vec<(String, char)> {
    let chinese = mudskipper_core::i18n::language().starts_with("zh");
    let word = |k: &'static str| if chinese { t(k).to_owned() } else { t(k).to_uppercase() };
    let mut out = vec![
        (word("look.foot.reset_all"), 'Y'),
        (word("look.foot.reset_default"), 'X'),
        (word("look.foot.select"), 'A'),
        (word("look.foot.back"), 'B'),
    ];
    if in_pages {
        out.retain(|b| matches!(b.1, 'A' | 'B'));
    }
    out
}

/// A row's value as shown, its values (a list's), and its control.
fn shown(r: &Row) -> (String, Vec<String>, Control) {
    if extra::is(&r.key) {
        return extra::shown(&r.key).unwrap_or_else(|| (String::new(), Vec::new(), Control::Choice));
    }
    let Some(e) = entry(&r.key) else { return (String::new(), Vec::new(), Control::Choice) };
    if let (Some(words), Some((now, _))) = (live_words(e.name()), live_place(e)) {
        return (words[now].clone(), words, Control::Choice);
    }
    match e.kind {
        live::Kind::Bool(b) => (String::new(), Vec::new(), Control::Switch(b.get())),
        // A number as larp's F1 draws every row that is not a switch: its
        // value between two arrows, no slider (2026-12-11, the user's "1 to
        // 1" request; before, `Control::Number`'s slider). The two "values"
        // are its ends, for the painter's arrows; left and right still step
        // it as before.
        live::Kind::Number { value, min, max, decimals, unit } => {
            (number_text(value.get(), decimals, unit), vec![number_text(min, decimals, unit), number_text(max, decimals, unit)], Control::Choice)
        }
    }
}

/// Row `i` as a line of the picture, and whether its change waits for the
/// next start.
fn line_of(table: &Table, i: usize) -> (SideLine, bool) {
    let r = &table.rows[i];
    if r.key == extra::GRAPH {
        let value = extra::shown(&r.key).map(|s| s.0).unwrap_or_default();
        return (SideLine::Graph { label: r.label.clone(), value, points: extra::graph() }, false);
    }
    let (value, values, control) = shown(r);
    let pending = extra::pending(&r.key);
    let line = SideLine::Row {
        label: r.label.clone(),
        value,
        values,
        control,
        dim: !matches!(table.avail[i], Availability::Shown),
        pending,
        default: extra::untouched(&r.key),
    };
    (line, pending)
}

/// What the card at the right says: its title, its text, a list's values
/// (the current one marked) and its notes.
fn card(m: &Menu, table: &Table, page: usize, picked: Option<Slot>) -> (String, String, Vec<(String, bool)>, Vec<String>) {
    match (m.in_pages, picked) {
        (false, Some(Slot::Row(i))) => {
            let r = &table.rows[i];
            let mut notes = Vec::new();
            if let Availability::Dimmed(why) = &table.avail[i] {
                notes.push(why.clone());
            }
            // While the cap is typed, the keys again (2026-12-12).
            if m.typing.is_some() && r.key == extra::TYPED_CAP_ROW {
                notes.push(t("look.frame_cap_typed.typing").to_owned());
            }
            if r.effect == Effect::NextStart {
                notes.push(t("look.console.next").to_owned());
            }
            let (_, values, control) = shown(r);
            let options = match (place_of(r), control) {
                (Some((now, _)), _) if values.len() > 1 && !extra::is_action(&r.key) => {
                    values.into_iter().enumerate().map(|(j, v)| (v, j == now)).collect()
                }
                // A switch's card lists Off and On, the one set marked, as
                // larp's start rows and god mode do (2026-12-11, "1 to 1").
                (_, Control::Switch(on)) => vec![(t("menu.choice.off").to_owned(), !on), (t("menu.choice.on").to_owned(), on)],
                _ => Vec::new(),
            };
            // A Performance figure's card is its section's, as larp's
            // (`perftab::help`: the section's title and what it shows;
            // 2026-12-11, "1 to 1").
            if r.tab == Tab::Performance {
                return (t(r.section).to_owned(), r.help.clone(), options, notes);
            }
            (r.label.clone(), r.help.clone(), options, notes)
        }
        (false, Some(Slot::Group(tab))) => (t(tab.key()).to_owned(), t("look.group.about").to_owned(), Vec::new(), Vec::new()),
        _ => (t(PAGES[page].name).to_owned(), t("look.page.about").to_owned(), Vec::new(), Vec::new()),
    }
}

/// What the picture shows now (larp's `look::view`, 2026-12-11).
fn view(m: &mut Menu, table: &Table) -> SideView {
    let chinese = mudskipper_core::i18n::language().starts_with("zh");
    let pages = pages(table);
    let at_page = page_at(m, &pages);
    let page = pages.get(at_page).copied().unwrap_or(0);
    // (The page shown is the one the mouse's lines are of.)
    m.page = page;
    let list = entries(table, page, m.open);
    let at = m.row[page].min(list.len().saturating_sub(1));
    let mut lines = Vec::new();
    let (mut picked, mut n, mut pending_any) = (0, 0, false);
    for slot in slots(table, page, m.open) {
        match slot {
            Slot::Group(tab) => {
                if n == at {
                    picked = lines.len();
                }
                n += 1;
                let count = if tab == Tab::Performance {
                    t("look.group.live").to_owned()
                } else {
                    let rows: usize = sections(table, page, tab).iter().map(|s| s.1.len()).sum();
                    tf("look.group.count", &[&rows])
                };
                lines.push(SideLine::Group { title: t(tab.key()).to_owned(), open: m.open == Some(tab), count });
            }
            Slot::Heading(title) => lines.push(SideLine::Heading(t(title).to_owned())),
            Slot::Row(i) => {
                if n == at {
                    picked = lines.len();
                }
                n += 1;
                let (mut line, pending) = line_of(table, i);
                // The typed cap's digits with a cursor while it is typed (2026-12-12).
                if let (Some(text), SideLine::Row { value, values, control, .. }) = (&m.typing, &mut line)
                    && table.rows[i].key == extra::TYPED_CAP_ROW
                {
                    // (In its input box, lit, with a caret after the digits: 2026-12-12 evening.)
                    *value = text.clone();
                    *values = vec![value.clone()];
                    *control = Control::Input(true);
                }
                pending_any |= pending;
                lines.push(line);
            }
        }
    }
    let (help_title, help_text, options, notes) = card(m, table, page, list.get(at).copied());
    let foot_note = match &m.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    let ask = m.ask_reset.then(|| Ask {
        title: t("look.reset.title").to_owned(),
        text: t("look.reset.text").to_owned(),
        items: Vec::new(),
        yes: t("look.reset.yes").to_uppercase(),
        no: t("look.reset.no").to_uppercase(),
    });
    let mut v = SideView {
        chinese,
        title: t("look.title").to_owned(),
        // The engine's own name stays (2026-12-11, the user: "1 to 1 but
        // still different based on nvidia or larp"): this engine's badge,
        // not larp's.
        engine: t("look.engine.amd").to_owned(),
        pages: pages.iter().map(|&p| t(PAGES[p].name).to_owned()).collect(),
        page: at_page,
        in_pages: m.in_pages,
        heading: t(PAGES[page].name).to_owned(),
        lines,
        picked,
        scroll: 0.0,
        help_title,
        help_text,
        options,
        choosing: m.choosing,
        notes,
        foot_note,
        // The pad's buttons at the foot once a pad was used, and as much of
        // the game through the ground as larp's F1 lets (its `SEE_DEFAULT`,
        // Darner's 20 %; its see-through row is not shown): 2026-12-11, the
        // user's "1 to 1" request (before: never the pad's, 10 %).
        pad: PAD.load(Relaxed),
        ask,
        see: 20,
        text: extra::text_scale(),
        words: SideWords {
            options: t("look.options").to_owned(),
            buttons: foot_buttons(m.in_pages),
            on: t("menu.choice.on").to_owned(),
            off: t("menu.choice.off").to_owned(),
            default: t("menu.value.default").to_uppercase(),
            pages_hint: t("look.foot.switch_page").to_owned(),
        },
    };
    // The page's list stays where it stood, moved only as far as the picked
    // line needs; kept per page (upstream larp #4408, as larp's).
    v.scroll = side_scroll(&v.lines, v.picked, m.scroll[page]);
    m.scroll[page] = v.scroll;
    v
}

/// The shared menu for this frame; false once closed (Back from the page
/// list). The Tools rows' actions go to `actions`, as the egui menu's do.
pub(crate) fn menu(ctx: &egui::Context, stats: &super::ui::Stats, actions: &mut Vec<super::ui::Action>) -> bool {
    extra::take_stats(stats);
    let mut guard = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let m = guard.get_or_insert_with(Menu::default);
    if JUST_OPENED.swap(false, Relaxed) {
        m.opened();
    }
    let table = Table::read();

    // Keys, in the order pressed (their repeats too). While a frame cap is
    // typed (2026-12-12, `extra::TYPED_CAP_ROW`) the digits typed, Backspace
    // and Delete edit it, Backspace no longer going back.
    let typing = m.typing.is_some();
    let mut acts = Vec::new();
    ctx.input(|i| {
        for e in &i.events {
            match e {
                egui::Event::Text(text) if typing => {
                    acts.extend(text.chars().filter(char::is_ascii_digit).map(|d| Input::Type(Typed::Digit(d))));
                }
                egui::Event::Key { key: egui::Key::Backspace, pressed: true, .. } if typing => acts.push(Input::Type(Typed::Back)),
                egui::Event::Key { key: egui::Key::Delete, pressed: true, .. } if typing => acts.push(Input::Type(Typed::Clear)),
                egui::Event::Key { key, pressed: true, .. } => {
                    if let Some(act) = act_of(*key) {
                        acts.push(Input::Act(act));
                    }
                }
                _ => {}
            }
        }
    });
    // The mouse, on the picture last painted (its pixels are the screen's).
    let ppp = ctx.pixels_per_point();
    let (pos, pressed, wheel) =
        ctx.input(|i| (i.pointer.interact_pos().map(|p| (p.x * ppp, p.y * ppp)), i.pointer.primary_pressed(), i.raw_scroll_delta.y));
    let mut open = true;
    for input in acts {
        match input {
            Input::Act(act) => open = act_on(m, &table, act),
            Input::Type(what) => m.type_in(what),
        }
        if !open {
            break;
        }
    }
    if open
        && pressed
        && let Some((x, y)) = pos
    {
        let hit = m.hits.at(x, y);
        open = click(m, &table, hit);
    }
    // The wheel: a line a notch, as larp's (at most eight a frame).
    if open && wheel != 0.0 {
        let notches = match (wheel / 40.0).round() as i32 {
            0 => wheel.signum() as i32,
            n => n,
        };
        for _ in 0..notches.unsigned_abs().min(8) {
            open = act_on(m, &table, if notches > 0 { UP } else { DOWN });
        }
    }

    // The picture, of what the keys and the mouse left: painted again only
    // when what it shows or its size changed.
    let table = Table::read();
    let v = view(m, &table);
    let screen = ctx.content_rect();
    let size = [(screen.width() * ppp).round().max(64.0) as u32, (screen.height() * ppp).round().max(36.0) as u32];
    let stale = m.shown.as_ref().is_none_or(|(old, at)| *old != v || *at != size);
    if stale && let Some((w, h, px, hits)) = paint_side(&v, size[0], size[1]) {
        let bytes: Vec<u8> = px.into_iter().flatten().collect();
        let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &bytes);
        match &mut m.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => m.texture = Some(ctx.load_texture("mudskipper shared menu", image, egui::TextureOptions::LINEAR)),
        }
        m.hits = hits;
        m.shown = Some((v, size));
    }
    if let Some(t) = &m.texture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("mudskipper shared menu")))
            .image(t.id(), screen, uv, egui::Color32::WHITE);
    }
    BACK_HERE.store(open && (!m.in_pages || m.choosing.is_some() || m.ask_reset), Relaxed);
    extra::take_actions(actions);
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One menu for both engines by default; the egui one only when named
    /// (2026-12-07, the user's word).
    #[test]
    fn the_shared_menu_is_the_default_and_old_brings_back_the_egui_one() {
        assert!(choose(None));
        assert!(choose(Some("shared")));
        assert!(choose(Some("")));
        assert!(!choose(Some("old")));
        assert!(!choose(Some(" EGUI ")));
    }

    /// The cap counts frames shown, so frame generation switched in F1 moves
    /// the game's interval, not the cap (2026-12-13, the user: "in amd, if
    /// they turn on frame gen in launcher they cant turn it off in the f1 menu
    /// fix"): 60 fps with 2x holds the game at 30; off, at 60, not at 30.
    #[test]
    fn frame_generation_switched_in_f1_keeps_the_cap_in_frames_shown() {
        let sixty = 1000.0 / 60.0;
        assert!((extra::game_interval_ms(sixty, 2.0) - 2.0 * sixty).abs() < 1e-3, "2x at 60: the game at 30");
        assert!((extra::game_interval_ms(sixty, 1.0) - sixty).abs() < 1e-3, "off at 60: the game at 60");
        assert!((extra::game_interval_ms(1000.0 / 30.0, 4.0) - 1000.0 / 7.5).abs() < 1e-2, "4x at 30");
        assert_eq!(extra::game_interval_ms(400.0, 4.0), 1000.0, "at most a second");
    }

    #[test]
    fn the_launchers_settings_are_read_by_name() {
        assert_eq!(launcher_set(Some("MUD_HDR, mud_ambient,,")), ["MUD_HDR", "MUD_AMBIENT"]);
        assert!(launcher_set(None).is_empty());
    }

    /// The page of `name` (a message key) among those shown.
    fn page_of(table: &Table, name: &str) -> usize {
        pages(table).into_iter().find(|&p| PAGES[p].name == name).unwrap_or_else(|| panic!("no page {name}"))
    }

    /// Larp's pages, and every live setting on one of them but the frame
    /// cap's pair, which is the Display page's one choice (2026-12-11).
    #[test]
    fn larps_pages_hold_every_live_setting() {
        let table = Table::read();
        // The NVIDIA engine's pages (2026-12-18).
        for name in ["menu.page.picture", "look.page.effects", "look.tab.controls", "look.page.untested"] {
            page_of(&table, name);
        }
        // (And the picture's exposure, as larp shows no picture rows:
        // 2026-12-11, "1 to 1"; and the Cheats section's switch, as F1 has
        // no Cheats section, the same evening.)
        for e in live::entries() {
            let on_a_page = table.rows.iter().any(|r| r.key == e.name());
            assert_eq!(on_a_page, ![CAP_SET, CAP_MS, "MUD_EXPOSURE", "MUD_CHEATS"].contains(&e.name()), "{}", e.name());
        }
        // No Cheats page, and none of its rows shown (2026-12-11).
        assert!(pages(&table).into_iter().all(|p| PAGES[p].name != "look.tab.cheats"));
        assert!(table.rows.iter().enumerate().all(|(i, r)| !r.key.starts_with("*cheat.") || !table.shown(i)));
        // The protected lighting rows are the Lighting group's, together.
        let lighting = table.rows.iter().filter(|r| r.tab == Tab::Lighting).count();
        assert_eq!(lighting, live::entries().iter().filter(|e| e.group == "Lighting").count());
        // The rows larp's F1 has for this engine.
        let find = |key: &str| table.rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!(find("*frame_cap").tab, Tab::Display);
        // (The typed cap, 2026-12-12.)
        assert_eq!(find(extra::TYPED_CAP_ROW).tab, Tab::Display);
        assert_eq!(find("*output").tab, Tab::Display);
        assert_eq!(find("*antilag").tab, Tab::Upscaling);
        assert_eq!(find("MUD_FSR_FRAMEGEN").section, "look.section.generation");
        for key in ["*preset", "*ray_tracing", "*rt_parts"] {
            assert_eq!(find(key).tab, Tab::Quality);
            assert_eq!(find(key).effect, Effect::NextStart);
        }
        assert!(matches!(&find("*language").kind, Kind::Choice(v) if v.len() == 1 + mudskipper_core::i18n::count()));
        // The NVIDIA engine's hooked rows, where it has them (2026-12-18).
        for (key, section) in [
            ("fov_third_on_foot", "look.section.fov"),
            ("fov_first_vehicle", "look.section.fov"),
            ("vignette", "look.section.effects"),
            ("aim_vignette", "look.section.effects"),
            ("perf_alerts", "look.section.panels"),
        ] {
            assert_eq!(find(&format!("{}{key}", extra::OPT)).section, section, "{key}");
        }
        assert_eq!(find("*opt.weather_fix").effect, Effect::NextStart);
        assert_eq!(find("*opt.rain_fix").effect, Effect::Now);
        // Nothing of larp's with nothing behind it here: the NVIDIA engine's
        // shader rewrites are its translator's alone.
        for gone in ["upscaler", "reflex", "*heap", "*console", "*restart", "*opt.depth_of_field", "*opt.dark_edges", "*opt.heat_haze"] {
            assert!(table.rows.iter().all(|r| r.key != gone), "{gone}");
        }
    }

    /// (2026-12-12, the to-do list's typed frame-rate cap) The row sits on
    /// Display right under the cap; Enter opens it for typing, three digits
    /// at most, Backspace and Delete edit, Esc leaves without a change; only
    /// 20 to 500 is a cap.
    #[test]
    fn the_frame_cap_is_typed_under_the_cap() {
        let _one = MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let table = Table::read();
        let display = page_of(&table, "menu.page.picture");
        let keys: Vec<&str> = entries(&table, display, None)
            .into_iter()
            .filter_map(|s| match s {
                Slot::Row(i) => Some(table.rows[i].key.as_str()),
                _ => None,
            })
            .collect();
        let cap = keys.iter().position(|k| *k == "*frame_cap").expect("the cap");
        assert_eq!(keys.get(cap + 1), Some(&extra::TYPED_CAP_ROW), "{keys:?}");
        let mut m = Menu { page: display, in_pages: false, ..Menu::default() };
        m.row[display] = cap + 1;
        if table.avail[table.rows.iter().position(|r| r.key == extra::TYPED_CAP_ROW).unwrap()] == Availability::Shown {
            assert!(act_on(&mut m, &table, CONFIRM));
            assert_eq!(m.typing.as_deref(), Some(""));
            for d in ['1', '4', '4', '9'] {
                m.type_in(Typed::Digit(d));
            }
            assert_eq!(m.typing.as_deref(), Some("144"));
            m.type_in(Typed::Back);
            assert_eq!(m.typing.as_deref(), Some("14"));
            m.type_in(Typed::Clear);
            assert_eq!(m.typing.as_deref(), Some(""));
            // Up and down do nothing while it is typed; Esc leaves it.
            assert!(act_on(&mut m, &table, DOWN));
            assert_eq!(m.row[display], cap + 1);
            assert!(act_on(&mut m, &table, BACK));
            assert!(m.typing.is_none() && !m.in_pages);
        }
        assert_eq!(extra::typed_cap_of(" 75 "), Some(75));
        assert_eq!(extra::typed_cap_of("20"), Some(20));
        assert_eq!(extra::typed_cap_of("500"), Some(500));
        assert_eq!(extra::typed_cap_of("19"), None);
        assert_eq!(extra::typed_cap_of("501"), None);
        assert_eq!(extra::typed_cap_of(""), None);
    }

    /// The groups start closed and open one at a time: the experimental
    /// page's all, the Picture page's under its display, upscaler and quality
    /// rows; the Performance group shows the figures (2026-12-11; on the
    /// NVIDIA engine's pages since 2026-12-18).
    #[test]
    fn the_groups_open_one_at_a_time() {
        extra::take_stats(&crate::overlay::ui::Stats::default());
        let table = Table::read();
        let experimental = page_of(&table, "look.page.untested");
        let closed = slots(&table, experimental, None);
        assert!(closed.iter().all(|s| matches!(s, Slot::Group(_))), "{closed:?}");
        assert!(closed.contains(&Slot::Group(Tab::Lighting)));
        let picture = page_of(&table, "menu.page.picture");
        let lines = slots(&table, picture, None);
        let first_group = lines.iter().position(|s| matches!(s, Slot::Group(_))).expect("a group");
        assert!(lines[first_group..].iter().all(|s| matches!(s, Slot::Group(_))), "{lines:?}");
        assert!(lines[..first_group].iter().any(|s| matches!(s, Slot::Row(i) if table.rows[*i].key == "*frame_cap")));
        assert!(lines.contains(&Slot::Group(Tab::Performance)) && lines.contains(&Slot::Group(Tab::Hud)));
        let graphics = picture;
        let open = slots(&table, graphics, Some(Tab::Performance));
        let figures = open.iter().filter(|s| matches!(s, Slot::Row(i) if table.rows[*i].tab == Tab::Performance)).count();
        assert!(figures >= 10, "{figures} figures");
        assert!(open.iter().any(|s| matches!(s, Slot::Row(i) if table.rows[*i].key == extra::GRAPH)));
        assert!(open.contains(&Slot::Heading("look.section.perf_frames")));
    }

    /// Larp's keys: the menu opens in the page list, right goes in, back
    /// comes out and closes from there, Q and E turn pages, Enter opens a
    /// group (2026-12-11).
    #[test]
    fn the_keys_go_in_and_back_as_larps() {
        let table = Table::read();
        let mut m = Menu::default();
        assert!(m.in_pages);
        assert!(act_on(&mut m, &table, DOWN));
        assert_eq!(m.page, pages(&table)[1]);
        assert!(act_on(&mut m, &table, RIGHT));
        assert!(!m.in_pages);
        assert!(act_on(&mut m, &table, NEXT_PAGE));
        assert_eq!(m.page, pages(&table)[2]);
        assert!(act_on(&mut m, &table, BACK));
        assert!(m.in_pages);
        // The experimental page: Enter on its first group opens it.
        m.page = page_of(&table, "look.page.untested");
        assert!(act_on(&mut m, &table, CONFIRM));
        let first = entries(&table, m.page, None).iter().position(|s| matches!(s, Slot::Group(_))).expect("a group");
        let Slot::Group(tab) = entries(&table, m.page, None)[first] else { unreachable!() };
        m.row[m.page] = first;
        assert!(act_on(&mut m, &table, CONFIRM));
        assert_eq!(m.open, Some(tab));
        assert!(act_on(&mut m, &table, LEFT));
        assert_eq!(m.open, None);
        // Y asks, B answers no.
        assert!(act_on(&mut m, &table, RESET_ALL));
        assert!(m.ask_reset);
        assert!(act_on(&mut m, &table, BACK));
        assert!(!m.ask_reset);
        assert!(act_on(&mut m, &table, BACK));
        assert!(!act_on(&mut m, &table, BACK), "back from the page list closes");
    }

    /// The next start's rows keep the launcher's names and values, and are
    /// marked while their change waits (2026-12-11).
    #[test]
    fn the_next_start_rows_keep_the_launchers_names() {
        // (The preset buttons' test sets the same kept preset: 2026-12-13.)
        let _one = MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let table = Table::read();
        let rt_parts = table.rows.iter().find(|r| r.key == "*rt_parts").unwrap();
        assert!(matches!(&rt_parts.kind, Kind::Choice(v) if v.len() == 4));
        assert!(!extra::pending("*rt_parts"));
        pick_value("*rt_parts", 3);
        assert_eq!(extra::chosen("rt_parts").as_deref(), Some("all"));
        assert!(extra::pending("*rt_parts"));
        reset_row("*rt_parts", false);
        assert!(!extra::pending("*rt_parts"));
        pick_value("*preset", 3);
        assert_eq!(extra::chosen("graphics").as_deref(), Some("high"));
        pick_value("*output", 2);
        assert_eq!(extra::chosen("output").as_deref(), Some("2560x1440"));
        press("*antilag");
        assert!(extra::chosen("amd_antilag").is_some_and(|v| v == "on" || v == "off"));
    }

    /// The NVIDIA engine's layout (2026-12-18): no preset buttons or Advanced
    /// switch shown (2026-12-13's simple view); the graphics preset, ray
    /// tracing and its parts on the Picture page's quality rows; the
    /// protected lighting rows on the experimental page. The buttons' and the
    /// switch's code still works for a value kept before.
    #[test]
    fn the_quality_rows_stand_as_on_nvidia() {
        use mudskipper_menu::rows::{ADVANCED, PRESETS};
        let _one = MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let table = Table::read();
        let picture = page_of(&table, "menu.page.picture");
        let experimental = page_of(&table, "look.page.untested");
        let at = |key: &str| table.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
        for key in [ADVANCED, PRESETS[0].key, PRESETS[1].key, PRESETS[2].key] {
            assert!(!table.shown(at(key)), "{key}");
        }
        for key in ["*preset", "*ray_tracing", "*rt_parts"] {
            assert!(table.on_page(at(key), picture) && !table.on_page(at(key), experimental), "{key}");
        }
        for (i, r) in table.rows.iter().enumerate().filter(|(i, r)| r.tab == Tab::Lighting && table.shown(*i)) {
            assert!(table.on_page(i, experimental), "{}", r.key);
        }
        // Every row shown is on exactly one page.
        for i in (0..table.rows.len()).filter(|&i| table.shown(i)) {
            assert_eq!((0..PAGES.len()).filter(|&p| table.on_page(i, p)).count(), 1, "{}", table.rows[i].key);
        }
        // A preset button still keeps the launcher's preset for the next start.
        press(PRESETS[0].key);
        assert_eq!(extra::chosen("graphics").as_deref(), Some("low"));
        reset_row("*preset", false);
    }
    /// The frame cap's choices are the launcher's, in milliseconds a frame.
    #[test]
    fn the_frame_caps_are_the_launchers() {
        let ms: Vec<f32> = extra::CAPS.iter().map(|c| c.0).collect();
        assert_eq!(ms, [33.333, 25.0, 16.667, 11.111, 8.333, 6.944, 0.0]);
    }

    /// One frame of the menu at 1920x1080 points and `ppp` pixels a point,
    /// with `events`, as `host::panel` runs it.
    fn frame(ctx: &egui::Context, ppp: f32, events: Vec<egui::Event>) -> bool {
        let stats = crate::overlay::ui::Stats::default();
        let points = egui::vec2(1920.0, 1080.0);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
            events,
            focused: true,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let mut open = true;
        let _ = ctx.run(raw, |ctx| {
            open = menu(ctx, &stats, &mut Vec::new());
        });
        open
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() }
    }

    /// A click at the middle of `r` (the picture's pixels).
    fn click_at(ctx: &egui::Context, ppp: f32, r: mudskipper_menu::input::Rect) {
        let at = egui::pos2((r.x0 + r.x1) / 2.0 / ppp, (r.y0 + r.y1) / 2.0 / ppp);
        frame(ctx, ppp, vec![egui::Event::PointerMoved(at)]);
        frame(ctx, ppp, vec![button(at, true)]);
        frame(ctx, ppp, vec![button(at, false)]);
    }

    /// The mouse, as larp's: a page in the list opens it, a click picks a
    /// switch and a second one switches it, an arrow steps (2026-12-11; the
    /// 2026-12-07 case "the sliders and toggles dont work"). Only rows with
    /// nothing behind them but their value are pressed (no setting kept).
    #[test]
    fn clicks_open_a_page_and_press_a_row() {
        let _serial = MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let ppp = 1.5;
        let ctx = egui::Context::default();
        assert!(frame(&ctx, ppp, Vec::new()));
        let shown = || {
            let g = MENU.lock().unwrap();
            let m = g.as_ref().unwrap();
            (m.hits.clone(), m.shown.as_ref().unwrap().0.clone(), m.in_pages, m.page)
        };
        let (hits, v, in_pages, _) = shown();
        assert!(in_pages, "the menu opens in the page list");
        let page = v.pages.iter().position(|p| p == t("menu.page.picture")).expect("Picture");
        let (r, _) = hits.tabs.iter().copied().find(|&(_, i)| i == page).unwrap();
        click_at(&ctx, ppp, r);
        // (The memory, tools and frame pacing rows are groups of the Picture
        // page since 2026-12-18: the first with a switch of no hook opened,
        // and picked so the list shows it.)
        let group = {
            let table = Table::read();
            let mut g = MENU.lock().unwrap();
            let m = g.as_mut().unwrap();
            let quiet_switch = |i: usize| entry(&table.rows[i].key).is_some_and(|e| e.apply.is_none() && matches!(e.kind, live::Kind::Bool(_)));
            let group = [Tab::Memory, Tab::Tools, Tab::Engine]
                .into_iter()
                .find(|&tab| sections(&table, m.page, tab).iter().flat_map(|s| s.1.iter()).any(|&i| quiet_switch(i)))
                .expect("a group with a switch");
            m.open = Some(group);
            // (Its last row picked, so the list is moved down to show its rows.)
            let list = entries(&table, m.page, m.open);
            let at = list.iter().position(|s| *s == Slot::Group(group)).expect("the group");
            m.row[m.page] = at + list[at + 1..].iter().take_while(|s| matches!(s, Slot::Row(_))).count();
            group
        };
        assert!(frame(&ctx, ppp, Vec::new()));
        let (hits, v, in_pages, page) = shown();
        assert!(!in_pages);
        // The live setting on each painted line, if it has no hook.
        let table = Table::read();
        let quiet: Vec<bool> = slots(&table, page, Some(group))
            .into_iter()
            .map(|s| matches!(s, Slot::Row(i) if entry(&table.rows[i].key).is_some_and(|e| e.apply.is_none())))
            .collect();
        let quiet = |l: usize| quiet.get(l).copied().unwrap_or(false);
        let switch = |v: &SideView, l: usize| match &v.lines[l] {
            SideLine::Row { control: Control::Switch(on), dim: false, .. } => Some(*on),
            _ => None,
        };
        // (Not the line picked on going in: a click there presses it at once.)
        let (r, line) =
            hits.rows.iter().copied().find(|&(_, l)| l != v.picked && quiet(l) && switch(&v, l).is_some()).expect("a switch row");
        let before = switch(&v, line);
        click_at(&ctx, ppp, r);
        let (hits, v, ..) = shown();
        assert_eq!(switch(&v, line), before, "the first click only picks");
        assert_eq!(v.picked, line);
        // (Where the line is now: the list may have moved to show it.)
        let (r, _) = hits.rows.iter().copied().find(|&(_, l)| l == line).expect("the row still shown");
        click_at(&ctx, ppp, r);
        assert_ne!(switch(&shown().1, line), before, "the second click switches");
        // An arrow of a number row steps it (drawn as larp's rows since
        // 2026-12-11: its value between arrows, no slider).
        let (hits, v, ..) = shown();
        let below_most: Vec<bool> = slots(&table, page, Some(group))
            .into_iter()
            .map(|s| {
                matches!(s, Slot::Row(i) if entry(&table.rows[i].key)
                    .is_some_and(|e| matches!(e.kind, live::Kind::Number { value, max, .. } if value.get() < max - 0.01)))
            })
            .collect();
        let number = |v: &SideView, l: usize| match &v.lines[l] {
            SideLine::Row { control: Control::Choice, dim: false, value, .. } if below_most.get(l).copied().unwrap_or(false) => Some(value.clone()),
            _ => None,
        };
        if let Some((r, line, _)) = hits.arrows.iter().copied().find(|&(_, l, right)| right && quiet(l) && number(&v, l).is_some()) {
            let was = number(&v, line);
            click_at(&ctx, ppp, r);
            assert_ne!(number(&shown().1, line), was, "the arrow did not step the row");
        }
        // Back as they were for the other tests.
        for e in live::entries().iter().filter(|e| e.changed() && e.apply.is_none()) {
            e.reset();
        }
    }

    /// A picture of the Graphics page with its Lighting group open in
    /// `MUD_MENU_SHOT` (a .ppm file), to look at beside larp's
    /// `LARP_MENU_SHOT` (2026-12-07, plan UI-5; the sidebar since 2026-12-11).
    #[test]
    #[ignore = "writes a picture; run with MUD_MENU_SHOT"]
    fn menu_picture() {
        let Some(path) = std::env::var_os("MUD_MENU_SHOT") else { return };
        let table = Table::read();
        let mut m = Menu { page: page_of(&table, "look.page.untested"), in_pages: false, open: Some(Tab::Lighting), ..Menu::default() };
        let v = view(&mut m, &table);
        let (w, h, px, hits) = paint_side(&v, 1920, 1080).unwrap();
        assert!(!hits.rows.is_empty() && !hits.tabs.is_empty());
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            ppm.extend_from_slice(&p[..3]);
        }
        std::fs::write(path, ppm).unwrap();
    }

    /// Every page painted at the usual screens, as the NVIDIA F1's test does
    /// (2026-12-18: the shared painter stopped there at 2560 x 1440 on a
    /// capsule's rounding); with `MUD_MENU_SHOT=<folder>` each page's picture.
    #[test]
    fn every_page_paints_at_every_screen() {
        let _held = MENU_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let table = Table::read();
        let pages = pages(&table);
        assert!(!pages.is_empty());
        for (i, &page) in pages.iter().enumerate() {
            let open = PAGES[page].groups.iter().copied().find(|&t| !sections(&table, page, t).is_empty());
            let mut m = Menu { page, in_pages: false, open, ..Menu::default() };
            let v = view(&mut m, &table);
            for (sw, sh) in [(1280, 720), (1600, 900), (2560, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
                assert!(paint_side(&v, sw, sh).is_some(), "{} at {sw} x {sh}", v.heading);
            }
            if let Some(dir) = std::env::var_os("MUD_MENU_SHOT") {
                let (w, h, px, _) = paint_side(&v, 1920, 1080).unwrap();
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in px {
                    ppm.extend_from_slice(&p[..3]);
                }
                std::fs::write(std::path::Path::new(&dir).join(format!("amd-f1-{i}.ppm")), ppm).unwrap();
            }
        }
    }

    /// The egui menu's other rows are there (2026-12-07, plan UI-5): the FSR
    /// pickers, the cheats, the tools.
    #[test]
    fn the_egui_menus_other_rows_are_rows() {
        let rows = MudRows.rows();
        let find = |key: &str| rows.iter().find(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!(find("*fsr_profile").tab, Tab::Upscaling);
        assert_eq!(find("*fsr_version").tab, Tab::Upscaling);
        for key in ["*cheat.god", "*cheat.heal", "*cheat.time", "*cheat.spawn"] {
            assert_eq!(find(key).tab, Tab::Cheats);
        }
        for key in ["*tool.counters", "*tool.vram", "*tool.recording", "*tool.pipelines"] {
            assert_eq!(find(key).tab, Tab::Tools);
            assert!(extra::shown(key).is_some_and(|b| !b.0.is_empty()), "{key}");
        }
        // The hour row steps around larp's 24 hours (2026-12-11).
        let first = extra::shown("*cheat.time").map(|s| s.0);
        for _ in 0..24 {
            extra::step("*cheat.time", true);
        }
        assert_eq!(extra::shown("*cheat.time").map(|s| s.0), first);
        // A cheat's button says larp's "Apply"; the Tools buttons are in
        // larp's three sections (2026-12-11, "1 to 1").
        assert_eq!(extra::shown("*cheat.heal").map(|s| s.0).as_deref(), Some(t("look.cheat.do")));
        assert_eq!(find("*tool.counters").section, "menu.section.telemetry");
        assert_eq!(find("*tool.recording").section, "menu.section.recording");
        assert_eq!(find("*tool.pipelines").section, "menu.section.caches");
    }

    /// The rows larp's F1 has stand in larp's sections and in larp's order
    /// (`rows::LAYOUT`), each of Mudskipper's own just after the row it is
    /// beside (2026-12-11, the user's "1 to 1" request).
    #[test]
    fn the_rows_stand_where_larps_do() {
        let table = Table::read();
        let at = |key: &str| table.rows.iter().position(|r| r.key == key);
        for &(mud, larp) in LARP_ROWS {
            let Some(i) = at(mud) else { continue };
            let (tab, section) = mudskipper_menu::rows::place(larp).unwrap_or_else(|| panic!("{larp} is not in the shared table"));
            assert_eq!((table.rows[i].tab, table.rows[i].section), (tab, section), "{mud}");
        }
        // Larp's order, within each tab.
        let mut placed: Vec<(usize, usize, Tab)> =
            LARP_ROWS.iter().filter_map(|&(mud, larp)| Some((at(mud)?, layout_index(larp)?, table.rows[at(mud)?].tab))).collect();
        placed.sort();
        for w in placed.windows(2) {
            if w[0].2 == w[1].2 {
                assert!(w[0].1 < w[1].1, "{:?} before {:?}", table.rows[w[0].0].key, table.rows[w[1].0].key);
            }
        }
        for &(own, after) in BESIDE {
            if let (Some(a), Some(b)) = (at(after), at(own)) {
                assert!(a < b, "{own} after {after}");
            }
        }
        // Larp's words and draw: no sliders, the window mode and the
        // camera's centring as larp names them.
        let row = |key: &str| &table.rows[at(key).unwrap_or_else(|| panic!("{key}"))];
        assert_eq!(row("MUD_BORDERLESS").label, t("look.start.display_mode.label"));
        assert_eq!(row("MUD_NO_AUTO_CENTER").label, t("look.start.vehicle_auto_center.label"));
        assert_eq!(row("*fsr_profile").label, t("setting.upscaler.label"));
        for (i, r) in table.rows.iter().enumerate() {
            if table.shown(i) && r.key != extra::GRAPH {
                assert!(!matches!(line_of(&table, i).0, SideLine::Row { control: Control::Number(_), .. }), "{} has a slider", r.key);
            }
        }
    }
}

// ------------------------------------------------------- the menu's own rows

/// The rows beyond the live settings, their keys starting with `*`: the egui
/// menu's language, upscaler and FSR version pickers, the Cheats tab, the
/// Tools tab's buttons and the Performance figures (2026-12-07, plan UI-5);
/// and since 2026-12-11 (the user's request: "include the updated f1 ... and
/// make it useful for the mudskipper amd build") larp's rows for this engine:
/// the frame cap in frames a second, the menu's text size (the mod menu's
/// key and pad chord until 2026-12-18), the game's quality levels, and the next start's output
/// resolution, graphics preset, ray tracing and its parts and Anti-Lag 2.
mod extra {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use mudskipper_core::i18n;
    use mudskipper_menu::rows::{Availability, Backend, Effect, Kind, Row, Tab};
    use mudskipper_menu::view::Control;

    use super::{CAP_MS, CAP_SET, MudRows};
    use crate::overlay::feed::{self, CHEAT_VEHICLES, Cheat, TitleKnob};
    use crate::overlay::lang::{t, tf};
    use crate::overlay::ui::{self, Action, FSR_PROFILES, FSR_VERSIONS, Stats};

    /// The cheats run by Enter or a click, by key.
    const CHEAT_ACTIONS: [(&str, Cheat); 7] = [
        ("*cheat.heal", Cheat::Heal),
        ("*cheat.cash", Cheat::AddCash),
        ("*cheat.clear_wanted", Cheat::ClearWanted),
        ("*cheat.wanted_up", Cheat::WantedUp),
        ("*cheat.wanted_down", Cheat::WantedDown),
        ("*cheat.repair", Cheat::RepairVehicle),
        ("*cheat.weather", Cheat::NextWeather),
    ];

    /// The hours the time-of-day row offers: every hour from 00:00, as larp's
    /// F1 (2026-12-11, the user's "1 to 1" request; before, the egui menu's
    /// four: 06:00, 12:00, 19:00, 00:00). The row's place is the hour.
    const HOURS: usize = 24;

    fn hour_words() -> Vec<String> {
        (0..HOURS).map(|h| format!("{h:02}:00")).collect()
    }

    /// The Tools tab's buttons, by key: the action, its words, and its
    /// section, larp's (`TOOL_SECTIONS` in its `settings::look`: telemetry,
    /// recording, caches; 2026-12-11, "1 to 1"; before, one section).
    const TOOLS: [(&str, Action, &str, &str); 4] = [
        ("*tool.counters", Action::DumpCounters, "counters", "menu.section.telemetry"),
        ("*tool.vram", Action::LogVideoMemory, "vram", "menu.section.telemetry"),
        ("*tool.recording", Action::Recording, "recording", "menu.section.recording"),
        ("*tool.pipelines", Action::SavePipelines, "pipelines", "menu.section.caches"),
    ];

    /// The hour and the vehicle picked on their rows (taken by Enter).
    static HOUR: AtomicUsize = AtomicUsize::new(0);
    static VEHICLE: AtomicUsize = AtomicUsize::new(0);

    /// The Tools tab's actions asked for since the menu last handed them on.
    static ASKED: Mutex<Vec<Action>> = Mutex::new(Vec::new());

    // A row's parts, as the shared table has them.
    fn row(key: &str, tab: Tab, section: &'static str, label: &str, help: &str, kind: Kind, effect: Effect) -> Row {
        Row { key: key.to_owned(), tab, section, label: label.to_owned(), help: help.to_owned(), kind, default: String::new(), effect }
    }

    /// The text of a value's word: a message key (it has a dot), the game's
    /// choice (empty), or the word itself (a size, "30 fps").
    fn word(w: &'static str) -> String {
        if w.is_empty() {
            t("look.value.game_choice").to_owned()
        } else if w.contains('.') {
            t(w).to_owned()
        } else {
            w.to_owned()
        }
    }

    /// The next value from `now` of `n` (`now` = `n`: none of them now).
    fn next_of(now: usize, n: usize, right: bool) -> usize {
        match (now >= n, right) {
            (true, true) => 0,
            (true, false) => n.saturating_sub(1),
            (false, true) => (now + 1) % n.max(1),
            (false, false) => (now + n - 1) % n.max(1),
        }
    }

    // ------------------------------------------------ the values kept (2026-12-11)

    /// The menu's kept values by their settings key, read once from the
    /// settings (`crate::overlay::saved`; none in the tests) and kept here as
    /// they change: no file read on each frame.
    static CHOSEN: Mutex<Vec<(&'static str, Option<String>)>> = Mutex::new(Vec::new());
    /// The settings keys changed in this run from the menu.
    static CHANGED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    /// The value kept for `key`, if any.
    pub(super) fn chosen(key: &'static str) -> Option<String> {
        let mut kept = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, v)) = kept.iter().find(|(k, _)| *k == key) {
            return v.clone();
        }
        let v = if cfg!(test) { None } else { crate::overlay::saved(key) };
        kept.push((key, v.clone()));
        v
    }

    /// Keeps `value` for `key`: in the settings where the launcher reads them
    /// (`crate::overlay::save`: `overlay.txt` or the store's part), not in
    /// the tests.
    pub(super) fn choose_value(key: &'static str, value: &str) {
        {
            let mut kept = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
            match kept.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = Some(value.to_owned()),
                None => kept.push((key, Some(value.to_owned()))),
            }
        }
        let mut changed = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
        if !changed.contains(&key) {
            changed.push(key);
        }
        if !cfg!(test) {
            crate::overlay::save(key, value);
        }
    }

    fn changed(key: &str) -> bool {
        CHANGED.lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
    }

    // ------------------------------------------------ the next start's rows (2026-12-11)

    /// A row the next start takes: its row key, the settings key the launcher
    /// reads it by (`Choices::read`, the same values as its own file), the
    /// variable the launcher sets from it, its values and their words, and
    /// whether it shows as a switch (off, on).
    struct Next {
        key: &'static str,
        saved: &'static str,
        var: &'static str,
        values: &'static [(&'static str, &'static str)],
        switch: bool,
    }

    const NEXT: [Next; 5] = [
        Next {
            key: "*output",
            saved: "output",
            var: "MUD_OUTPUT",
            values: &[("", ""), ("1920x1080", "1920 \u{d7} 1080"), ("2560x1440", "2560 \u{d7} 1440"), ("3840x2160", "3840 \u{d7} 2160")],
            switch: false,
        },
        Next {
            key: "*preset",
            saved: "graphics",
            var: "MUD_TITLE_QUALITY",
            values: &[("low", "menu.choice.low"), ("medium", "menu.choice.medium"), ("console", "menu.choice.console"), ("high", "menu.choice.high")],
            switch: false,
        },
        Next { key: "*ray_tracing", saved: "ray_tracing", var: "MUD_RT_HOST", values: &[("0", "menu.choice.off"), ("1", "menu.choice.on")], switch: true },
        // `MUD_RT_PARTS` (`crate::rt::parts`): set at the start from the kept
        // value (`crate::overlay::export_start_rows`).
        Next {
            key: "*rt_parts",
            saved: "rt_parts",
            var: "MUD_RT_PARTS",
            values: &[
                ("reflect,shadow", "look.mud.rt_parts.default"),
                ("reflect", "look.mud.rt_parts.reflect"),
                ("shadow", "look.mud.rt_parts.shadow"),
                ("all", "look.mud.rt_parts.all"),
            ],
            switch: false,
        },
        Next { key: "*antilag", saved: "amd_antilag", var: "MUD_ANTILAG", values: &[("off", "menu.choice.off"), ("on", "menu.choice.on")], switch: true },
    ];

    fn next(key: &str) -> Option<&'static Next> {
        NEXT.iter().find(|n| n.key == key)
    }

    fn next_words(n: &Next) -> Vec<String> {
        n.values.iter().map(|(_, w)| word(w)).collect()
    }

    /// What this run started with, from the variable the launcher set.
    fn next_at_start(n: &Next) -> usize {
        let env = std::env::var(n.var).ok();
        let v = env.as_deref().map(str::trim).filter(|v| !v.is_empty());
        match n.key {
            "*output" => v.and_then(|v| n.values.iter().position(|(k, _)| k.eq_ignore_ascii_case(v))).unwrap_or(0),
            "*preset" => preset_of(v),
            "*ray_tracing" => usize::from(v == Some("1")),
            "*rt_parts" => rt_parts_of(v),
            // Anti-Lag 2: on unless 0 or off (`crate::antilag`).
            _ => usize::from(!matches!(v, Some("0" | "off"))),
        }
    }

    /// The launcher's preset a `MUD_TITLE_QUALITY` stands for, by its hair
    /// level (its Low, Medium and High set 0, 1 and 3; the console's sets
    /// none).
    fn preset_of(v: Option<&str>) -> usize {
        let hair = v.and_then(|v| v.split(',').find_map(|kv| kv.trim().strip_prefix("hairQuality=")));
        match hair.map(str::trim) {
            Some("0") => 0,
            Some("1") => 1,
            Some("3") => 3,
            _ => 2,
        }
    }

    /// The parts a `MUD_RT_PARTS` names, as one of the row's values.
    fn rt_parts_of(v: Option<&str>) -> usize {
        let Some(v) = v else { return 0 };
        let mut words: Vec<String> = v.split([',', ' ', ';', '+']).map(|w| w.trim().to_ascii_lowercase()).filter(|w| !w.is_empty()).collect();
        words.sort();
        words.dedup();
        match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["reflect"] => 1,
            ["shadow"] => 2,
            ["all"] => 3,
            _ => 0,
        }
    }

    fn next_now(n: &Next) -> usize {
        chosen(n.saved)
            .and_then(|v| n.values.iter().position(|(k, _)| k.eq_ignore_ascii_case(v.trim())))
            .unwrap_or_else(|| next_at_start(n))
    }

    fn next_set(n: &Next, i: usize) {
        let i = i.min(n.values.len() - 1);
        choose_value(n.saved, n.values[i].0);
        tracing::info!("menu: {} = {} for the next start ({})", n.saved, n.values[i].0, n.var);
    }

    // ------------------------------------------------ the simple view's presets (2026-12-13)

    /// The graphics preset row's place in [`NEXT`].
    const PRESET_NEXT: usize = 1;

    /// The simple view's preset button `key`: its place among
    /// `mudskipper_menu::rows::PRESETS` and its value's place in the graphics
    /// preset row (2026-12-13).
    fn preset_button(key: &str) -> Option<(usize, usize)> {
        let at = mudskipper_menu::rows::PRESETS.iter().position(|p| p.key == key)?;
        let saved = mudskipper_menu::rows::PRESETS[at].saved;
        let value = NEXT[PRESET_NEXT].values.iter().position(|(v, _)| *v == saved)?;
        Some((at, value))
    }

    /// A preset button pressed (2026-12-13): the same as choosing its value
    /// on the graphics preset row, so the game's own quality levels of that
    /// preset are kept for the next start under the launcher's `graphics`
    /// key, one choice with the launcher's game graphics. Ray tracing and its
    /// parts are left as they are.
    fn choose_preset(key: &str) {
        if let Some((_, value)) = preset_button(key) {
            next_set(&NEXT[PRESET_NEXT], value);
        }
    }

    /// Whether the Graphics page shows every individual setting (the Advanced
    /// switch, kept as `graphics_advanced`; off unless kept on: 2026-12-13).
    pub(super) fn advanced() -> bool {
        chosen(mudskipper_menu::rows::ADVANCED_SAVED).is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
    }

    /// The Advanced switch set and kept (2026-12-13).
    pub(super) fn set_advanced(on: bool) {
        choose_value(mudskipper_menu::rows::ADVANCED_SAVED, if on { "on" } else { "off" });
        tracing::info!(on, "menu: the Graphics page's advanced settings shown");
    }

    // ------------------------------------------------ the frame cap (2026-12-11)

    /// The launcher's frame caps (`launcher::choices::CAPS`): milliseconds a
    /// frame and their words; 0 is no wait at all (uncapped).
    pub(super) const CAPS: [(f32, &str); 7] = [
        (33.333, "30 fps"),
        (25.0, "40 fps"),
        (16.667, "60 fps"),
        (11.111, "90 fps"),
        (8.333, "120 fps"),
        (6.944, "144 fps"),
        (0.0, "menu.choice.uncapped"),
    ];

    fn cap_words() -> Vec<String> {
        CAPS.iter().map(|(_, w)| word(w)).collect()
    }

    /// Frames shown for each of the game's: the frames per game frame while
    /// frame generation is on, else one. The cap counts the frames shown, as
    /// the launcher's does (and larp's, since 2026-12-08: 60 with 2x holds
    /// the game at 30), so this row and the launcher's stay one choice.
    fn shown_per_frame() -> f32 {
        if crate::live::FRAMEGEN.get() { crate::live::FRAMEGEN_TIMES.get().round().clamp(2.0, 4.0) } else { 1.0 }
    }

    /// The frame clock's interval in frames shown (ms), `None` for the
    /// game's own (no interval of ours). (Also read by `MudRows::set` before
    /// frame generation changes, 2026-12-13.)
    pub(super) fn cap_ms() -> Option<f32> {
        crate::live::FRAME_INTERVAL_SET.get().then(|| crate::live::FRAME_INTERVAL_MS.get() / shown_per_frame())
    }

    /// The cap the frame clock keeps now among [`CAPS`]; `None` for the
    /// game's own or one not offered.
    fn cap_now() -> Option<usize> {
        let ms = cap_ms()?;
        CAPS.iter().position(|(c, _)| (c - ms).abs() < 0.05)
    }

    fn cap_text() -> String {
        match (cap_now(), cap_ms()) {
            (Some(i), _) => word(CAPS[i].1),
            (None, None) => word(""),
            (None, Some(ms)) if ms > 0.0 => format!("{:.0} fps", 1000.0 / ms),
            (None, Some(_)) => word(CAPS[CAPS.len() - 1].1),
        }
    }

    /// The frame clock at cap `i`, at once: the interval first, then the
    /// switch (`crate::frame::interval_changed` runs for each); then the cap
    /// in frames shown kept as `frame_interval_ms`, the launcher's value,
    /// over the game's interval that keeps.
    fn set_cap(i: usize) {
        set_cap_ms(CAPS[i.min(CAPS.len() - 1)].0);
    }

    /// [`set_cap`] for an interval of `shown` ms a frame shown (2026-12-12:
    /// also the typed cap's, [`TYPED_CAP_ROW`]; and `MudRows::set`'s after
    /// frame generation changes, 2026-12-13).
    pub(super) fn set_cap_ms(shown: f32) {
        let ms = game_interval_ms(shown, shown_per_frame());
        let set = MudRows.set(CAP_MS, &ms.to_string());
        if set && MudRows.set(CAP_SET, "on") {
            choose_value("frame_interval_ms", &format!("{shown:.3}"));
        }
    }

    /// The game's interval (ms) for a cap of `shown` ms a frame shown with
    /// `per_frame` frames shown for each of the game's (2026-12-13, pulled out
    /// of [`set_cap_ms`] for its test): at most a second.
    pub(super) fn game_interval_ms(shown: f32, per_frame: f32) -> f32 {
        (shown * per_frame).min(1000.0)
    }

    // ------------------------------------------------ the typed frame cap (2026-12-12)

    /// The row of the frame cap typed as a number, under the cap (2026-12-12,
    /// the to-do list: "fps cap, allow user input in f1 settings under frame
    /// rate cap in display"; cmac's `look::Item::TypedCap`, one to one): Enter
    /// opens it for typing, the digits and Backspace edit, Enter sets, Esc
    /// leaves; the arrows step by 5; Space or X off. It is the same frame
    /// clock as the cap's row: a cap not among [`CAPS`] is a typed one.
    pub(super) const TYPED_CAP_ROW: &str = "*frame_cap_typed";
    /// The caps that can be typed, in frames a second (cmac's `TYPED_CAPS`).
    pub(super) const TYPED_CAPS: std::ops::RangeInclusive<u32> = 20..=500;
    /// How far the arrows step it.
    const TYPED_STEP: u32 = 5;

    /// A typed cap's text as a cap, if it is one ([`TYPED_CAPS`]).
    pub(super) fn typed_cap_of(text: &str) -> Option<u32> {
        text.trim().parse::<u32>().ok().filter(|cap| TYPED_CAPS.contains(cap))
    }

    /// The typed cap now: the frame clock's cap in frames shown where it is
    /// none of [`CAPS`].
    pub(super) fn typed_now() -> Option<u32> {
        let ms = cap_ms().filter(|ms| *ms > 0.0)?;
        cap_now().is_none().then(|| (1000.0 / ms).round() as u32)
    }

    /// The typed row's value: the cap, or off.
    fn typed_text() -> String {
        typed_now().map_or_else(|| t("menu.choice.off").to_owned(), |cap| format!("{cap} fps"))
    }

    /// The typed cap set (`None`: off, the nearest of the cap's own choices
    /// in its place).
    pub(super) fn set_typed(cap: Option<u32>) {
        match cap.filter(|c| TYPED_CAPS.contains(c)) {
            Some(cap) => {
                set_cap_ms(1000.0 / cap as f32);
                tracing::info!("menu: frame cap typed = {cap} fps");
            }
            None => {
                let Some(now) = typed_now() else { return };
                let near = (0..CAPS.len() - 1).min_by(|&a, &b| {
                    let off = |i: usize| (1000.0 / CAPS[i].0 - now as f32).abs();
                    off(a).total_cmp(&off(b))
                });
                if let Some(i) = near {
                    set_cap(i);
                }
            }
        }
    }

    /// The arrows on the typed row: 5 up or down from the cap now (60 where
    /// the game's own or uncapped holds it).
    pub(super) fn step_typed(right: bool) {
        let now = cap_ms().filter(|ms| *ms > 0.0).map_or(60, |ms| (1000.0 / ms).round() as u32);
        let to = if right { now + TYPED_STEP } else { now.saturating_sub(TYPED_STEP) };
        set_typed(Some(to.clamp(*TYPED_CAPS.start(), *TYPED_CAPS.end())));
    }

    // ------------------------------------------------ the menu's text size (2026-12-11)

    /// The text sizes larp's sidebar offers: kept value, message key, scale.
    const TEXTS: [(&str, &str, f32); 4] =
        [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

    fn text_now() -> usize {
        chosen("menu_text").and_then(|v| TEXTS.iter().position(|(k, ..)| *k == v.trim())).unwrap_or(0)
    }

    /// The scale of the menu's text.
    pub(super) fn text_scale() -> f32 {
        TEXTS[text_now()].2
    }

    // ------------------------------------------------ the game's quality levels (2026-12-11)

    /// The levels asked of the game from these rows and not read back yet:
    /// each request names them all, as one replaces the one before
    /// (`feed::request_title_settings`).
    static KNOBS_ASKED: Mutex<Vec<(&'static str, u32)>> = Mutex::new(Vec::new());

    /// The level of row `key` (`*knob.<name>`), and whether the game's levels
    /// can be changed now.
    fn knob(key: &str) -> Option<(TitleKnob, bool)> {
        let name = key.strip_prefix("*knob.")?;
        let s = feed::title_settings()?;
        let k = s.knobs.iter().find(|k| k.name == name)?.clone();
        Some((k, s.edit.is_ok()))
    }

    /// What the row shows: the value asked for while the game has not taken
    /// it, else the game's.
    fn knob_now(k: &TitleKnob) -> u32 {
        KNOBS_ASKED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(n, _)| *n == k.name).map_or(k.value, |a| a.1)
    }

    /// Asks the game for level `v` of `k` at once: the request, then made at
    /// the game's next call into ours (`feed::force_title_settings`: its
    /// settings update runs while loading only, so a change waited for ever
    /// otherwise; the egui menu's "Force apply").
    fn ask_knob(k: &TitleKnob, v: u32) {
        let Some(s) = feed::title_settings() else { return };
        if s.edit.is_err() {
            return;
        }
        let mut asked = KNOBS_ASKED.lock().unwrap_or_else(|e| e.into_inner());
        asked.retain(|(n, want)| *n != k.name && s.knobs.iter().find(|x| x.name == *n).is_some_and(|x| x.value != *want));
        asked.push((k.name, v));
        feed::request_title_settings(asked.clone());
        feed::force_title_settings();
    }

    /// The game's field a quality row (`*knob.<name>`) sets, by its key in
    /// the shared table: the row is ordered by larp's place for that field
    /// (2026-12-11, "1 to 1").
    pub(super) fn knob_field(key: &str) -> Option<&'static str> {
        let name = key.strip_prefix("*knob.")?;
        feed::title_settings()?.knobs.iter().find(|k| k.name == name).map(|k| k.field.key)
    }

    fn knob_rows() -> Vec<Row> {
        let Some(s) = feed::title_settings() else { return Vec::new() };
        s.knobs
            .iter()
            .map(|k| {
                // Their place as larp's menu gives the title's fields: its
                // layout's, else by the field's key in the group's own part.
                let (tab, section) = mudskipper_menu::rows::place(k.field.key).unwrap_or_else(|| {
                    let tab = mudskipper_menu::rows::untested_tab(k.field.key);
                    (tab, tab.key())
                });
                let label = match ui::knob_label(k.name) {
                    "" => k.name,
                    label => label,
                };
                let values = ui::knob_choices(k).into_iter().map(|v| ui::knob_value(k.name, v)).collect();
                row(&format!("*knob.{}", k.name), tab, section, label, ui::knob_description(k.name), Kind::Choice(values), Effect::Reset)
            })
            .collect()
    }

    // ------------------------------------------------ the Performance group (2026-12-11)

    /// The last frames' times as bars (larp's "Last n frames" line).
    pub(super) const GRAPH: &str = "*perf.graph";

    /// The Performance group's figures of the last frame the menu drew:
    /// section (message key), label, value, and whether it is the bars.
    static FIGURES: Mutex<Vec<(&'static str, String, String, bool)>> = Mutex::new(Vec::new());
    /// The last frames' times (ms), the oldest first.
    static POINTS: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    /// How many of the last frames the bars show.
    const BARS: usize = 120;

    const FRAMES: &str = "look.section.perf_frames";
    const STEPS: &str = "look.section.perf_steps";
    const HARDWARE: &str = "look.section.perf_hardware";
    const MEMORY: &str = "look.section.perf_memory";
    const PIPELINES: &str = "look.section.perf_pipelines";

    /// A section's help.
    fn about(section: &str) -> &'static str {
        t(match section {
            FRAMES => "look.mud.perf.about.frames",
            STEPS => "look.mud.perf.about.steps",
            HARDWARE => "look.perf.about.hardware",
            MEMORY => "look.mud.perf.about.memory",
            _ => "look.perf.about.pipelines",
        })
    }

    /// Larp's figure words with a capital first letter ("longest").
    fn capital(s: &str) -> String {
        let mut chars = s.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
    }

    /// The figures from `s`, with larp's Performance page's words
    /// (`perfpage.*`) where this engine has the figure.
    pub(super) fn take_stats(s: &Stats) {
        let (shown_fps, generated) = ui::shown_rate(s);
        let gib = |b: u64| b as f64 / f64::from(1u32 << 30);
        // (Its times are `(when, ms)`.)
        let points: Vec<f32> = s.history.iter().skip(s.history.len().saturating_sub(BARS)).map(|h| h.1).collect();
        let mut sorted = points.clone();
        sorted.sort_by(f32::total_cmp);
        let bars = match (sorted.first(), sorted.last()) {
            (Some(short), Some(long)) => format!("{short:.1} / {:.1} / {long:.1} ms", sorted[sorted.len() / 2]),
            _ => "\u{2014}".to_owned(),
        };
        let mut out = vec![(FRAMES, t("perfpage.rate").to_owned(), format!("{:.0} fps \u{b7} {:.1} ms", s.fps, s.frame_ms), false)];
        if generated.is_some() {
            out.push((FRAMES, t("perfpage.presented").to_owned(), format!("{shown_fps:.0} fps"), false));
        }
        let upscaler = crate::overlay::upscaler().unwrap_or_else(|| t("perfpage.upscaler_own").to_owned());
        let [made, loaded, _] = s.pipelines;
        out.extend([
            (FRAMES, capital(t("perf.1pct_low")), format!("{:.0} fps", s.low1_fps), false),
            (FRAMES, capital(t("perf.longest")), format!("{:.1} ms", s.max_ms), false),
            (FRAMES, tf("perfpage.history", &[&points.len()]), bars, true),
            (STEPS, t("perfpage.card_ms").to_owned(), format!("{:.1} ms \u{b7} {:.0}%", s.card_ms, s.card_busy), false),
            (STEPS, t("perfpage.submit_ms").to_owned(), format!("{:.1} ms", s.submit_ms), false),
            (STEPS, t("perfpage.draws").to_owned(), s.draws.to_string(), false),
            (STEPS, t("perfpage.output").to_owned(), format!("{} \u{d7} {} \u{b7} {upscaler}", s.size.0, s.size.1), false),
            (HARDWARE, t("perfpage.cpu_load").to_owned(), format!("{:.0}%", s.cpu_pct), false),
            (HARDWARE, "CPU".to_owned(), s.cpu_name.clone(), false),
            (HARDWARE, t("perfpage.gpu").to_owned(), s.gpu_name.clone(), false),
            (MEMORY, "VRAM".to_owned(), s.vram_local.map_or_else(|| "\u{2014}".to_owned(), |(u, b)| format!("{:.1} / {:.1} GiB", gib(u), gib(b))), false),
            // (2026-12-13: the game's RAM as Task Manager counts it, and
            // without the card's memory, which the driver charges to the
            // process's commit: the commit shown before was 29-39 GB in play.)
            (MEMORY, t("perfpage.process_ram").to_owned(), format!("{:.1} GiB", gib(s.ram_working)), false),
            (MEMORY, t("perfpage.ram_less_card").to_owned(), format!("{:.1} GiB", gib(s.ram_less_card)), false),
            (MEMORY, t("perfpage.system_ram").to_owned(), format!("{:.1} / {:.1} GiB", gib(s.ram_used), gib(s.ram_total)), false),
            (PIPELINES, t("perfpage.pipelines").to_owned(), format!("{made} / {loaded}"), false),
            (PIPELINES, t("menu.perf.compiling_now").to_owned(), s.pipelines_making.to_string(), false),
            (PIPELINES, t("perfpage.shader_cache").to_owned(), format!("{} / {}", s.shader_cache.0, s.shader_cache.1), false),
        ]);
        // (The VRAM tier under the VRAM row, while the 12 GB control's tiers
        // are on, `MUD_VRAM_TIERS`.)
        if let Some(tier) = &s.vram_tier
            && let Some(at) = out.iter().position(|row| row.0 == MEMORY)
        {
            out.insert(at + 1, (MEMORY, t("perfpage.vram_tier").to_owned(), tier.clone(), false));
        }
        *FIGURES.lock().unwrap_or_else(|e| e.into_inner()) = out;
        *POINTS.lock().unwrap_or_else(|e| e.into_inner()) = points;
    }

    /// The last frames' times.
    pub(super) fn graph() -> Vec<f32> {
        POINTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The actions the Tools rows asked for, handed on to the overlay.
    pub(super) fn take_actions(into: &mut Vec<Action>) {
        into.append(&mut ASKED.lock().unwrap_or_else(|e| e.into_inner()));
    }

    // ------------------------------------------------ the rows

    fn languages() -> Vec<String> {
        let auto = tf("language.auto", &[&i18n::language_name(i18n::system_language()).unwrap_or("English")]);
        std::iter::once(auto).chain(i18n::languages().map(|(_, name)| name.to_owned())).collect()
    }

    fn fsr_next() -> (String, String) {
        ui::fsr_next(chosen("fsr_profile").as_deref(), chosen("fsr_version").as_deref())
    }

    /// Every row of the menu's own.
    pub(super) fn rows() -> Vec<Row> {
        let display = "look.section.display";
        // Larp's labels for the rows larp's F1 has (2026-12-11, the user's
        // "1 to 1" request): Resolution, Upscaler, FSR version, Graphics
        // preset and Language as larp names them; this engine's help kept
        // where it says what this engine does.
        let mut out = vec![
            row("*output", Tab::Display, display, t("setting.resolution.label"), t("look.mud.output.about"), Kind::Choice(next_words(&NEXT[0])), Effect::NextStart),
            row("*frame_cap", Tab::Display, display, t("setting.frame_rate.label"), t("look.mud.frame_cap.about"), Kind::Choice(cap_words()), Effect::Now),
            // (2026-12-12, [`TYPED_CAP_ROW`].)
            row(TYPED_CAP_ROW, Tab::Display, display, t("look.frame_cap_typed.label"), t("look.frame_cap_typed.about"), Kind::Choice(vec![typed_text()]), Effect::Now),
            row("*text", Tab::Display, display, t("look.text.label"), t("look.text.about"), Kind::Choice(TEXTS.iter().map(|x| word(x.1)).collect()), Effect::Now),
            row("*language", Tab::Display, display, t("setting.language.label"), t("language.row.about"), Kind::Choice(languages()), Effect::Now),
            row(
                "*fsr_profile",
                Tab::Upscaling,
                "look.section.upscaler",
                t("setting.upscaler.label"),
                t("menu.fsr.about"),
                Kind::Choice(FSR_PROFILES.iter().map(|(_, k)| t(k).to_owned()).collect()),
                Effect::NextStart,
            ),
            row(
                "*fsr_version",
                Tab::Upscaling,
                "look.section.upscaler",
                t("look.start.fsr_version.label"),
                t("menu.fsr_version.about"),
                Kind::Choice(FSR_VERSIONS.iter().map(|(_, k)| t(k).to_owned()).collect()),
                Effect::Now,
            ),
            row("*antilag", Tab::Upscaling, "look.section.latency", t("setting.antilag2.label"), t("look.mud.antilag.about"), Kind::Switch, Effect::NextStart),
            row("*preset", Tab::Quality, Tab::Quality.key(), t("setting.graphics_preset.label"), t("look.mud.preset.about"), Kind::Choice(next_words(&NEXT[1])), Effect::NextStart),
            row("*ray_tracing", Tab::Quality, Tab::Quality.key(), t("look.start.ray_tracing.label"), t("look.start.ray_tracing.about"), Kind::Switch, Effect::NextStart),
            row("*rt_parts", Tab::Quality, Tab::Quality.key(), t("look.mud.rt_parts.label"), t("look.mud.rt_parts.about"), Kind::Choice(next_words(&NEXT[3])), Effect::NextStart),
        ];
        // The simple view's three preset buttons and its Advanced switch, at
        // the top of the Graphics page (2026-12-13, the user: three presets,
        // Low, Medium and Console, and an Advanced switch "so people dont have
        // graphical issues and it just works").
        let presets = mudskipper_menu::rows::PRESET_SECTION;
        for p in mudskipper_menu::rows::PRESETS {
            out.push(row(p.key, Tab::Quality, presets, t(p.label), t(p.about), Kind::Choice(vec![preset_word(p.key)]), Effect::NextStart));
        }
        out.push(row(mudskipper_menu::rows::ADVANCED, Tab::Quality, presets, t("look.advanced.label"), t("look.advanced.about"), Kind::Switch, Effect::Now));
        out.extend(knob_rows());
        out.extend(opt_rows());
        let player = "look.section.player";
        out.push(row(
            "*cheat.god",
            Tab::Cheats,
            player,
            crate::overlay::lang::cheat_label(Cheat::GodMode(false)),
            crate::overlay::lang::cheat_about(Cheat::GodMode(false)),
            Kind::Switch,
            Effect::Now,
        ));
        for (key, cheat) in CHEAT_ACTIONS {
            let section = match cheat {
                Cheat::Heal | Cheat::AddCash => player,
                Cheat::ClearWanted | Cheat::WantedUp | Cheat::WantedDown => "look.section.wanted",
                _ => "look.section.world",
            };
            let label = crate::overlay::lang::cheat_label(cheat);
            // Larp's word on a cheat's button, "Apply" (2026-12-11, "1 to 1";
            // before, the cheat's name again).
            out.push(row(key, Tab::Cheats, section, label, crate::overlay::lang::cheat_about(cheat), Kind::Choice(vec![t("look.cheat.do").to_owned()]), Effect::Now));
        }
        out.push(row(
            "*cheat.time",
            Tab::Cheats,
            "look.section.world",
            t("cheat.set_hour.label"),
            crate::overlay::lang::cheat_about(Cheat::SetHour(0)),
            Kind::Choice(hour_words()),
            Effect::Now,
        ));
        // "Spawn vehicle", as larp's row is called (2026-12-11, "1 to 1").
        out.push(row(
            "*cheat.spawn",
            Tab::Cheats,
            "look.section.spawn",
            t("modmenu.spawn.label"),
            crate::overlay::lang::cheat_about(Cheat::SpawnVehicle(0)),
            Kind::Choice(CHEAT_VEHICLES.iter().map(|(_, v)| (*v).to_owned()).collect()),
            Effect::Now,
        ));
        for (key, _, words, section) in TOOLS {
            let (label, about) = tool_words(words);
            out.push(row(key, Tab::Tools, section, label, about, Kind::Choice(vec![tool_button(words)]), Effect::Now));
        }
        for (i, (section, label, _, bars)) in FIGURES.lock().unwrap_or_else(|e| e.into_inner()).iter().enumerate() {
            let key = if *bars { GRAPH.to_owned() } else { format!("*perf.{i}") };
            out.push(row(&key, Tab::Performance, section, label, about(section), Kind::Readout, Effect::Now));
        }
        out
    }

    // ------------------------------------------------ the NVIDIA engine's hooked rows (2026-12-18)

    /// The row key of an option of `crate::title_options`: this prefix and
    /// the shared table's key.
    pub(super) const OPT: &str = "*opt.";

    fn opt_of(key: &str) -> Option<(usize, &'static crate::title_options::Opt)> {
        crate::title_options::find(key.strip_prefix(OPT)?)
    }

    /// Whether the option is a switch (off, on).
    fn opt_switch(o: &crate::title_options::Opt) -> bool {
        o.choices.len() == 2 && o.choices[0].0 == "off" && o.choices[1].0 == "on"
    }

    /// An option's list: its choices' words, the title's own first where it
    /// has no default of ours (the field of view).
    fn opt_words(o: &crate::title_options::Opt) -> Vec<String> {
        let own = o.default.is_none().then(|| t("menu.value.default").to_owned());
        let word = |w: &str| match w.chars().next() {
            Some(c) if c.is_ascii_digit() => w.to_owned(),
            _ => crate::title_options::choice_key(w).map_or_else(|| w.to_owned(), |k| t(k).to_owned()),
        };
        own.into_iter().chain(o.choices.iter().map(|c| word(c.0))).collect()
    }

    /// Where the option's value now is in [`opt_words`].
    fn opt_index(o: &crate::title_options::Opt) -> usize {
        let at = crate::title_options::now(o.key).and_then(|n| n.0);
        match (o.default, at) {
            (None, None) => 0,
            (None, Some(i)) => i + 1,
            (Some(d), at) => at.unwrap_or(d),
        }
    }

    /// The options' rows, where the shared table places them.
    fn opt_rows() -> Vec<Row> {
        crate::title_options::OPTS
            .iter()
            .filter_map(|o| {
                let (tab, section) = mudskipper_menu::rows::place(o.key)?;
                let kind = if opt_switch(o) { Kind::Switch } else { Kind::Choice(opt_words(o)) };
                let effect = if o.next_start { Effect::NextStart } else { Effect::Now };
                Some(row(&format!("{OPT}{}", o.key), tab, section, t(o.label), t(o.about), kind, effect))
            })
            .collect()
    }

    fn tool_words(words: &str) -> (&'static str, &'static str) {
        match words {
            "counters" => (t("menu.tool.counters.label"), t("menu.tool.counters.about")),
            "vram" => (t("menu.tool.vram.label"), t("menu.tool.vram.about")),
            "recording" => (t("menu.tool.recording.label"), t("menu.tool.recording.about")),
            _ => (t("menu.tool.pipelines.label"), t("menu.tool.pipelines.about")),
        }
    }

    fn tool_button(words: &str) -> String {
        match words {
            "counters" => t("menu.tool.counters.button"),
            "vram" => t("menu.tool.vram.button"),
            "recording" if crate::overlay::record::recording() => t("menu.tool.recording.stop"),
            "recording" => t("menu.tool.recording.start"),
            _ => t("menu.tool.pipelines.button"),
        }
        .to_owned()
    }

    /// Whether `key` is one of these rows.
    pub(super) fn is(key: &str) -> bool {
        key.starts_with('*')
    }

    /// Whether the row runs something (a cheat, a tool, a preset button since
    /// 2026-12-13) rather than holding a value: Enter runs it, no list opens.
    pub(super) fn is_action(key: &str) -> bool {
        key.starts_with("*cheat.") || key.starts_with("*tool.") || preset_button(key).is_some()
    }

    /// A preset button's word (2026-12-13): "Chosen" on the preset the next
    /// start takes, else "Choose".
    fn preset_word(key: &str) -> String {
        let chosen = preset_button(key).is_some_and(|(_, value)| next_now(&NEXT[PRESET_NEXT]) == value);
        t(if chosen { "look.preset.chosen" } else { "look.preset.choose" }).to_owned()
    }

    /// A value and its list.
    fn list(values: Vec<String>, now: usize) -> (String, Vec<String>, Control) {
        let value = values.get(now).cloned().unwrap_or_default();
        (value, values, Control::Choice)
    }

    /// One value, no list (a cheat's or a tool's button, a figure).
    fn single(value: String) -> (String, Vec<String>, Control) {
        (value.clone(), vec![value], Control::Choice)
    }

    /// The row's value as shown, its values, and its control.
    pub(super) fn shown(key: &str) -> Option<(String, Vec<String>, Control)> {
        if let Some(n) = next(key) {
            let now = next_now(n);
            return Some(if n.switch { (String::new(), Vec::new(), Control::Switch(now == 1)) } else { list(next_words(n), now) });
        }
        if key.starts_with("*knob.") {
            let (k, _) = knob(key)?;
            let choices = ui::knob_choices(&k);
            let now = knob_now(&k);
            let values = choices.iter().map(|&v| ui::knob_value(k.name, v)).collect();
            return Some((ui::knob_value(k.name, now), values, Control::Choice));
        }
        // The simple view's buttons and switch (2026-12-13).
        if preset_button(key).is_some() {
            return Some(single(preset_word(key)));
        }
        if key == mudskipper_menu::rows::ADVANCED {
            return Some((String::new(), Vec::new(), Control::Switch(advanced())));
        }
        if let Some((_, o)) = opt_of(key) {
            return Some(if opt_switch(o) {
                (String::new(), Vec::new(), Control::Switch(opt_index(o) == 1))
            } else {
                list(opt_words(o), opt_index(o))
            });
        }
        Some(match key {
            "*frame_cap" => (cap_text(), cap_words(), Control::Choice),
            // (2026-12-12; what is being typed is the menu's, `view`.)
            // An input box since 2026-12-12 evening (the user: "a input box"): its text, framed.
            TYPED_CAP_ROW => { let text = typed_text(); (text.clone(), vec![text], Control::Input(false)) }
            "*text" => list(TEXTS.iter().map(|x| word(x.1)).collect(), text_now()),
            "*language" => list(languages(), crate::live::LANGUAGE.get().map_or(0, |n| n + 1)),
            "*fsr_profile" => {
                let p = fsr_next().0;
                list(FSR_PROFILES.iter().map(|(_, k)| t(k).to_owned()).collect(), FSR_PROFILES.iter().position(|(k, _)| *k == p).unwrap_or(0))
            }
            "*fsr_version" => {
                let v = fsr_next().1;
                list(FSR_VERSIONS.iter().map(|(_, k)| t(k).to_owned()).collect(), FSR_VERSIONS.iter().position(|(k, _)| *k == v).unwrap_or(0))
            }
            "*cheat.god" => (String::new(), Vec::new(), Control::Switch(feed::god_mode())),
            "*cheat.time" => list(hour_words(), HOUR.load(Relaxed) % HOURS),
            // The vehicle picked alone, as larp's row shows it (2026-12-11,
            // "1 to 1"): left and right still go through them.
            "*cheat.spawn" => single(CHEAT_VEHICLES[VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len()].1.to_owned()),
            // Larp's "Apply" (2026-12-11, "1 to 1").
            k if k.starts_with("*cheat.") => {
                CHEAT_ACTIONS.iter().find(|(c, _)| *c == k)?;
                single(t("look.cheat.do").to_owned())
            }
            k if k.starts_with("*tool.") => single(TOOLS.iter().find(|(c, ..)| *c == k).map(|(_, _, w, _)| tool_button(w))?),
            GRAPH => single(FIGURES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|f| f.3)?.2.clone()),
            k if k.starts_with("*perf.") => {
                let i: usize = k["*perf.".len()..].parse().ok()?;
                single(FIGURES.lock().unwrap_or_else(|e| e.into_inner()).get(i)?.2.clone())
            }
            _ => return None,
        })
    }

    /// Where the row's value is among its values, and how many there are
    /// (the first is `n` where none of them is the value now).
    pub(super) fn place(key: &str) -> Option<(usize, usize)> {
        if let Some(n) = next(key) {
            return Some((next_now(n), n.values.len()));
        }
        if key.starts_with("*knob.") {
            let (k, _) = knob(key)?;
            let choices = ui::knob_choices(&k);
            let now = knob_now(&k);
            return Some((choices.iter().position(|&v| v == now).unwrap_or(choices.len()), choices.len()));
        }
        if let Some((_, o)) = opt_of(key) {
            return Some((opt_index(o), opt_words(o).len()));
        }
        Some(match key {
            "*frame_cap" => (cap_now().unwrap_or(CAPS.len()), CAPS.len()),
            "*text" => (text_now(), TEXTS.len()),
            "*language" => (crate::live::LANGUAGE.get().map_or(0, |n| n + 1), 1 + i18n::count()),
            "*fsr_profile" => {
                let p = fsr_next().0;
                (FSR_PROFILES.iter().position(|(k, _)| *k == p).unwrap_or(0), FSR_PROFILES.len())
            }
            "*fsr_version" => {
                let v = fsr_next().1;
                (FSR_VERSIONS.iter().position(|(k, _)| *k == v).unwrap_or(0), FSR_VERSIONS.len())
            }
            "*cheat.time" => (HOUR.load(Relaxed) % HOURS, HOURS),
            "*cheat.spawn" => (VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len(), CHEAT_VEHICLES.len()),
            _ => return None,
        })
    }

    /// Whether the row is shown, dimmed (with why) or hidden.
    pub(super) fn availability(key: &str) -> Availability {
        if key.starts_with("*cheat.") {
            // F1 has no Cheats section on any engine (2026-12-11, the user:
            // "also remvoe cheat section on f1").
            // Hidden whatever `MUD_CHEATS` holds, so a saved "on" cannot bring
            // the section back.
            if !super::CHEATS_IN_F1 || !crate::live::CHEATS.get() {
                return Availability::Hidden;
            }
            let cheats = feed::cheats();
            let Some(each) = cheats.each.as_ref() else { return Availability::Dimmed(t("menu.cheats.verifying").to_owned()) };
            let kind = match key {
                "*cheat.god" => Cheat::GodMode(false),
                "*cheat.time" => Cheat::SetHour(0),
                "*cheat.spawn" => Cheat::SpawnVehicle(0),
                k => CHEAT_ACTIONS.iter().find(|(c, _)| *c == k).map_or(Cheat::Heal, |(_, c)| *c),
            };
            return match each.iter().find(|e| e.0 == kind).map(|e| e.1.clone()) {
                Some(Ok(())) => Availability::Shown,
                Some(Err(why)) => Availability::Dimmed(why),
                None => Availability::Dimmed(t("menu.cheats.not_checked").to_owned()),
            };
        }
        // An option whose hook is not in says so (2026-12-18).
        if opt_of(key).is_some() {
            return if crate::title_options::available(&key[OPT.len()..]) {
                Availability::Shown
            } else {
                Availability::Dimmed(t("menu.status.no_hooks").to_owned())
            };
        }
        // A variable set by hand holds the row (2026-12-11: not the
        // launcher's own, which the menu changes; before, any
        // `MUD_FSR_VERSION` held the FSR version).
        // (The FSR version: held by any `MUD_FSR_VERSION`, as before.)
        if key == "*fsr_version" && std::env::var_os("MUD_FSR_VERSION").is_some() {
            return Availability::Dimmed(tf("look.start.fixed_by", &[&"MUD_FSR_VERSION"]));
        }
        let held_by = match key {
            // (The typed cap is the same frame clock: 2026-12-12.)
            "*frame_cap" | TYPED_CAP_ROW => Some(CAP_MS),
            // The preset buttons are the graphics preset row's values, held
            // by the same variable (2026-12-13).
            k if preset_button(k).is_some() => Some(NEXT[PRESET_NEXT].var),
            k => next(k).map(|n| n.var),
        };
        if let Some(var) = held_by.filter(|v| super::set_by_hand(v)) {
            return Availability::Dimmed(tf("look.start.fixed_by", &[&var]));
        }
        if key.starts_with("*knob.") {
            return match feed::title_settings().map(|s| s.edit) {
                Some(Err(why)) => Availability::Dimmed(why),
                _ => Availability::Shown,
            };
        }
        Availability::Shown
    }

    /// Whether the row's change waits for the next start.
    pub(super) fn pending(key: &str) -> bool {
        if let Some(n) = next(key) {
            return changed(n.saved) && next_now(n) != next_at_start(n);
        }
        if key == "*fsr_profile" {
            return changed("fsr_profile");
        }
        if let Some((_, o)) = opt_of(key) {
            return o.next_start && crate::title_options::changed(o.key);
        }
        // The preset button chosen while its preset waits for the next start
        // (2026-12-13).
        if let Some((_, value)) = preset_button(key) {
            let n = &NEXT[PRESET_NEXT];
            return changed(n.saved) && next_now(n) == value && next_now(n) != next_at_start(n);
        }
        knob(key).is_some_and(|(k, _)| knob_now(&k) != k.value)
    }

    /// Whether the row stands at what the launcher started this run with and
    /// was never chosen here or in the launcher (larp's DEFAULT tag).
    pub(super) fn untouched(key: &str) -> bool {
        if let Some((_, o)) = opt_of(key) {
            return crate::title_options::now(o.key).is_some_and(|n| !n.1);
        }
        next(key).is_some_and(|n| chosen(n.saved).is_none())
    }

    /// The row set to its value `i`.
    pub(super) fn set_place(key: &str, i: usize) {
        if let Some(n) = next(key) {
            next_set(n, i);
            return;
        }
        if key.starts_with("*knob.") {
            if let Some((k, true)) = knob(key)
                && let Some(&v) = ui::knob_choices(&k).get(i)
            {
                ask_knob(&k, v);
            }
            return;
        }
        if let Some((_, o)) = opt_of(key) {
            let at = if o.default.is_none() { i.checked_sub(1) } else { Some(i) };
            crate::title_options::set(o.key, at);
            return;
        }
        match key {
            "*frame_cap" => set_cap(i),
            "*text" => choose_value("menu_text", TEXTS[i.min(TEXTS.len() - 1)].0),
            "*language" => crate::live::LANGUAGE.set(i.checked_sub(1)),
            "*fsr_profile" => {
                let (profile, version) = fsr_next();
                let picked = FSR_PROFILES[i.min(FSR_PROFILES.len() - 1)].0;
                choose_value("fsr_profile", picked);
                if picked != profile && crate::upscale_live::ask_profile(picked) {
                    tracing::info!("menu: FSR profile {picked} asked while the game runs (MUD_LIVE_UPSCALER)");
                }
                tracing::info!("menu: FSR for the next start = {picked} (version {version})");
            }
            "*fsr_version" => {
                let (profile, version) = fsr_next();
                let picked = FSR_VERSIONS[i.min(FSR_VERSIONS.len() - 1)].0;
                choose_value("fsr_version", picked);
                if picked != version {
                    crate::overlay::choose_fsr_version(picked);
                }
                tracing::info!("menu: FSR for the next start = {profile} (version {picked})");
            }
            "*cheat.time" => HOUR.store(i % HOURS, Relaxed),
            "*cheat.spawn" => VEHICLE.store(i % CHEAT_VEHICLES.len(), Relaxed),
            _ => {}
        }
    }

    /// The row moved one step (`right`: on); actions are run by [`select`].
    pub(super) fn step(key: &str, right: bool) {
        if key == "*cheat.god" {
            select(key);
        } else if key == mudskipper_menu::rows::ADVANCED {
            // (Left, right and Enter switch it, as any switch: 2026-12-13.)
            set_advanced(!advanced());
        } else if let Some((now, n)) = place(key) {
            set_place(key, next_of(now, n, right));
        } else if let Some(n) = next(key) {
            next_set(n, 1 - next_now(n).min(1));
        }
    }

    /// Enter (A) where no list opens: a switch switches, a row of two values
    /// steps, a cheat or a tool runs.
    pub(super) fn press(key: &str) {
        if is_action(key) {
            select(key);
        } else if let Some(n) = next(key).filter(|n| n.switch) {
            next_set(n, 1 - next_now(n).min(1));
        } else {
            step(key, true);
        }
    }

    /// The row back to what the run started with (Space, X); `all` for the
    /// page's reset, which leaves the menu's own rows alone.
    pub(super) fn reset(key: &str, all: bool) {
        if let Some(n) = next(key) {
            if next_now(n) != next_at_start(n) {
                next_set(n, next_at_start(n));
            }
            return;
        }
        if key.starts_with("*knob.") {
            if let Some((k, true)) = knob(key)
                && knob_now(&k) != k.start
            {
                ask_knob(&k, k.start);
            }
            return;
        }
        if let Some((_, o)) = opt_of(key) {
            if crate::title_options::now(o.key).is_some_and(|n| n.1) {
                crate::title_options::set(o.key, None);
            }
            return;
        }
        match key {
            "*frame_cap" => {
                for name in [CAP_MS, CAP_SET] {
                    if let Some(e) = super::entry(name)
                        && MudRows.fixed_by(name).is_none()
                    {
                        e.reset();
                    }
                }
                // (Kept in frames shown, as [`set_cap`] keeps it.)
                if let Some(ms) = cap_ms() {
                    choose_value("frame_interval_ms", &format!("{ms:.3}"));
                }
            }
            "*text" if !all => set_place(key, 0),
            "*language" if !all => crate::live::LANGUAGE.set(None),
            // The Advanced switch back to off by Space alone; the page's
            // reset leaves the view as it is (2026-12-13).
            mudskipper_menu::rows::ADVANCED if !all && advanced() => set_advanced(false),
            "*cheat.god" if !all && feed::god_mode() => select(key),
            _ => {}
        }
    }

    /// Enter or a click on the row: a cheat or a tool run, the hour or the
    /// vehicle picked taken, god mode switched.
    pub(super) fn select(key: &str) {
        if !matches!(availability(key), Availability::Shown) {
            return;
        }
        // A preset button (2026-12-13).
        if preset_button(key).is_some() {
            choose_preset(key);
            return;
        }
        match key {
            "*cheat.god" => feed::request_cheat(Cheat::GodMode(!feed::god_mode())),
            "*cheat.time" => feed::request_cheat(Cheat::SetHour((HOUR.load(Relaxed) % HOURS) as u8)),
            "*cheat.spawn" => feed::request_cheat(Cheat::SpawnVehicle((VEHICLE.load(Relaxed) % CHEAT_VEHICLES.len()) as u8)),
            k if k.starts_with("*cheat.") => {
                if let Some((_, c)) = CHEAT_ACTIONS.iter().find(|(c, _)| *c == k) {
                    feed::request_cheat(*c);
                }
            }
            k if k.starts_with("*tool.") => {
                match TOOLS.iter().find(|(c, ..)| *c == k) {
                    // The recording is started and stopped here, as the
                    // egui menu's Tools tab does.
                    Some((_, Action::Recording, ..)) => crate::overlay::record::toggle(),
                    Some((_, action, ..)) => ASKED.lock().unwrap_or_else(|e| e.into_inner()).push(*action),
                    None => {}
                }
            }
            _ => {}
        }
    }
}
