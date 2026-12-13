//! The mod menu (2026-12-09, the user: "click a key or a particular
//! combination of button on the controller that you wouldnt normally press
//! to open a side menu for the mod menu"): a side panel at the left of the
//! screen, opened with F11 or by holding RB and pressing the d-pad's left
//! (both can be changed in F1 > Controls > Mod menu). The d-pad or the
//! arrows move, A or Enter picks, left and right change a value, B or
//! Escape goes back; the game gets no input while it is open, as with F1.
//!
//! Our own, native, not a port of a trainer: the cheats are the game's own
//! functions (`crate::title_cheats`), with the cheat menu's fixes of the same
//! day (cars spawned once their model has loaded and named, cash of the
//! amount picked, positions saved and teleported to, never wanted).
//!
//! The panel is painted by `mudskipper_menu::panel` into the overlay's middle
//! picture, as the F1 menu is; the two are never open together.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use mudskipper_menu::panel::{PanelKind, PanelRow, PanelView, paint_panel};

use crate::title_cheats::{self, CASH_AMOUNTS, Cheat, POSITION_SLOTS};

use super::State;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, RESET, RIGHT, UP};

/// The panel's submenus.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Sub {
    #[default]
    Main,
    Player,
    Vehicle,
    World,
    Teleport,
}

impl Sub {
    const ALL: [Sub; 5] = [Sub::Main, Sub::Player, Sub::Vehicle, Sub::World, Sub::Teleport];

    fn name(self) -> &'static str {
        match self {
            Sub::Main => "Main menu",
            Sub::Player => "Player",
            Sub::Vehicle => "Vehicle",
            Sub::World => "World",
            Sub::Teleport => "Teleport",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Sub::Main => "",
            Sub::Player => "God mode, never wanted, noclip, health, cash and the wanted level.",
            Sub::Vehicle => "Spawn any of the game's own vehicles, picked by kind, or repair the one you are in.",
            Sub::World => "The time of day and the weather.",
            Sub::Teleport => "Go to the map's waypoint, or save where you are in a slot and go back there later; the slots are kept for the next time.",
        }
    }

    fn index(self) -> usize {
        Sub::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// Where the panel is and the values picked on it.
#[derive(Default)]
pub(super) struct Panel {
    /// The panel is what the open menu shows (not F1's settings).
    pub(super) open: bool,
    sub: Sub,
    /// The row picked in each submenu.
    row: [usize; 5],
    /// The vehicle picked: its index in the game's vehicle list
    /// (`title_cheats::vehicle_count`; 2026-12-09, every vehicle the game has).
    vehicle: u16,
    hour: u8,
    /// The amount of cash (an index into `CASH_AMOUNTS`), $100,000 first.
    cash: u8,
    slot: u8,
    /// The keys and the kept positions read from the menu's file.
    loaded: bool,
}

/// A row of a submenu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Line {
    Go(Sub),
    Cheat(Cheat),
    /// The position slot the save and the teleport use.
    Slot,
    /// The kind of vehicle the spawn row steps through (2026-12-09).
    Kind,
}

fn lines(p: &Panel) -> Vec<Line> {
    match p.sub {
        Sub::Main => vec![Line::Go(Sub::Player), Line::Go(Sub::Vehicle), Line::Go(Sub::World), Line::Go(Sub::Teleport)],
        Sub::Player => vec![
            Line::Cheat(Cheat::GodMode(false)),
            Line::Cheat(Cheat::NeverWanted(false)),
            // Noclip (2026-12-09, the user: "fix no clip").
            Line::Cheat(Cheat::Noclip(false)),
            Line::Cheat(Cheat::Heal),
            Line::Cheat(Cheat::AddCash(p.cash)),
            Line::Cheat(Cheat::ClearWanted),
            Line::Cheat(Cheat::WantedUp),
            Line::Cheat(Cheat::WantedDown),
        ],
        // No seat belt since 2026-12-13 (the user: "remove seatbelt from ... mod
        // menu its bugged"; it was last here since 2026-12-12 evening). Its code
        // stays in `title_cheats` for a fix, its hook no longer put in (cmac's
        // `run`), so the game's way out of a seat runs as it is. The same on the
        // Mudskipper engine's menu.
        Sub::Vehicle => vec![
            Line::Kind,
            Line::Cheat(Cheat::SpawnVehicle(p.vehicle)),
            Line::Cheat(Cheat::RepairVehicle),
            // Menyoo's auto-fix (2026-12-12 evening).
            Line::Cheat(Cheat::AutoRepair(false)),
        ],
        Sub::World => vec![Line::Cheat(Cheat::SetHour(p.hour)), Line::Cheat(Cheat::NextWeather)],
        // The map's waypoint first (2026-12-09, the user: "fix way point teleport").
        Sub::Teleport => vec![Line::Cheat(Cheat::TeleportWaypoint), Line::Slot, Line::Cheat(Cheat::SavePosition(p.slot)), Line::Cheat(Cheat::Teleport(p.slot))],
    }
}

// ---------------------------------------------------------------- the keys

/// The keyboard keys the panel can be opened with: virtual key and name; 0 is
/// off; the first is the default. F11 since 2026-12-09: cmac's F8 already
/// cycles the vehicle camera's auto-center (and records passes while the
/// pass recorder is on), so F8 opened the panel and changed the camera too.
/// Picked in F1, F8 opens only the panel. Kept in the menu's file by name.
pub(super) const KEYS: [(u8, &str); 6] = [(0x7A, "F11"), (0x77, "F8"), (0x7B, "F12"), (0x2D, "Insert"), (0x24, "Home"), (0, "")];
/// The pad chords it can be opened with, by their message keys (the last: off).
/// `crate::modules::gameinput` knows their buttons by the same order.
pub(super) const PADS: [&str; 5] = ["look.mod_pad.rb_left", "look.mod_pad.rb_right", "look.mod_pad.lb_left", "look.mod_pad.lb_right", ""];

/// The key and the pad chord chosen, as indices into [`KEYS`] and [`PADS`]
/// (read by the input's poll, which takes no lock of the menu's state).
static KEY: AtomicU8 = AtomicU8::new(0);
static PAD: AtomicU8 = AtomicU8::new(0);

/// The keyboard key that opens the panel (0: none) and the pad chord's place
/// in [`PADS`] (`None`: none).
pub(crate) fn opening_keys() -> (u8, Option<usize>) {
    let key = KEYS[usize::from(KEY.load(Relaxed)).min(KEYS.len() - 1)].0;
    let pad = usize::from(PAD.load(Relaxed)).min(PADS.len() - 1);
    (key, (pad + 1 < PADS.len()).then_some(pad))
}

/// The key's index, as chosen in F1.
pub(super) fn key_index() -> usize {
    usize::from(KEY.load(Relaxed)).min(KEYS.len() - 1)
}

/// The pad chord's index, as chosen in F1.
pub(super) fn pad_index() -> usize {
    usize::from(PAD.load(Relaxed)).min(PADS.len() - 1)
}

/// The key chosen in F1 (kept in the menu's file).
pub(super) fn set_key(s: &mut State, i: usize) {
    let i = i.min(KEYS.len() - 1);
    KEY.store(i as u8, Relaxed);
    let name = if KEYS[i].0 == 0 { "off" } else { KEYS[i].1 };
    menu::set_value(s, "mod_key", (i != 0).then_some(name));
}

/// The pad chord chosen in F1 (kept in the menu's file).
pub(super) fn set_pad(s: &mut State, i: usize) {
    let i = i.min(PADS.len() - 1);
    PAD.store(i as u8, Relaxed);
    let name = ["rb_left", "rb_right", "lb_left", "lb_right", "off"][i];
    menu::set_value(s, "mod_pad", (i != 0).then_some(name));
}

/// The keys' names in F1: the key's, then the pad chord's.
pub(super) fn key_name(i: usize) -> String {
    match KEYS.get(i) {
        Some((0, _)) | None => cmac_core::i18n::text("menu.choice.off").to_owned(),
        Some((_, name)) => (*name).to_owned(),
    }
}

pub(super) fn pad_name(i: usize) -> String {
    match PADS.get(i) {
        Some(&"") | None => cmac_core::i18n::text("menu.choice.off").to_owned(),
        Some(key) => cmac_core::i18n::text(key).to_owned(),
    }
}

/// The keys and the kept positions read from the menu's file, once (the
/// input's first poll).
pub(super) fn load(s: &mut State) {
    if s.menu.panel.loaded {
        return;
    }
    s.menu.panel.loaded = true;
    s.menu.panel.cash = 1;
    if let Some(k) = menu::value(s, "mod_key") {
        let i = if k == "off" { KEYS.len() - 1 } else { KEYS.iter().position(|x| x.1.eq_ignore_ascii_case(&k)).unwrap_or(0) };
        KEY.store(i as u8, Relaxed);
    }
    if let Some(p) = menu::value(s, "mod_pad") {
        let i = ["rb_left", "rb_right", "lb_left", "lb_right", "off"].iter().position(|x| *x == p).unwrap_or(0);
        PAD.store(i as u8, Relaxed);
    }
    for slot in 0..POSITION_SLOTS as u8 {
        let Some(text) = menu::value(s, &format!("mod_pos{}", slot + 1)) else { continue };
        let v: Vec<f32> = text.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if let [x, y, z] = v[..] {
            title_cheats::restore_position(slot, [x, y, z]);
        }
    }
}

/// The kept positions written to the menu's file when they changed.
fn keep_positions(s: &mut State) {
    for slot in 0..POSITION_SLOTS as u8 {
        let Some(at) = title_cheats::saved_position(slot) else { continue };
        let text = format!("{:.2},{:.2},{:.2}", at[0], at[1], at[2]);
        let key = format!("mod_pos{}", slot + 1);
        if menu::value(s, &key).as_deref() != Some(text.as_str()) {
            menu::set_value(s, &key, Some(&text));
        }
    }
}

// ---------------------------------------------------------------- opening, closing, keys

/// The panel opened: at its main menu.
pub(super) fn opened(s: &mut State) {
    load(s);
    let p = &mut s.menu.panel;
    p.open = true;
    p.sub = Sub::Main;
}

/// The panel closing: the kept positions written.
pub(super) fn closing(s: &mut State) {
    if s.menu.panel.open {
        keep_positions(s);
    }
    s.menu.panel.open = false;
}

/// The panel's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    keep_positions(s);
    let list = lines(&s.menu.panel);
    let at_sub = s.menu.panel.sub.index();
    let row = s.menu.panel.row[at_sub].min(list.len().saturating_sub(1));
    s.menu.panel.row[at_sub] = row;
    if act & UP != 0 {
        s.menu.panel.row[at_sub] = (row + list.len() - 1) % list.len().max(1);
        return;
    }
    if act & DOWN != 0 {
        s.menu.panel.row[at_sub] = (row + 1) % list.len().max(1);
        return;
    }
    if act & BACK != 0 {
        if s.menu.panel.sub == Sub::Main {
            menu::close(s);
        } else {
            s.menu.panel.sub = Sub::Main;
        }
        return;
    }
    let Some(&line) = list.get(row) else { return };
    let (left, right) = (act & LEFT != 0, act & RIGHT != 0);
    let step = |n: usize, now: usize| if left { (now + n - 1) % n } else { (now + 1) % n };
    match line {
        Line::Go(sub) => {
            if act & (CONFIRM | RIGHT) != 0 {
                s.menu.panel.sub = sub;
            }
        }
        Line::Slot => {
            if left || right || act & CONFIRM != 0 {
                s.menu.panel.slot = step(POSITION_SLOTS, usize::from(s.menu.panel.slot)) as u8;
            }
        }
        // Another kind: its first vehicle picked.
        Line::Kind => {
            let kinds = title_cheats::vehicle_kinds();
            if (left || right || act & CONFIRM != 0) && !kinds.is_empty() {
                let now = title_cheats::vehicle_kind_of(s.menu.panel.vehicle);
                s.menu.panel.vehicle = kinds[step(kinds.len(), now)].1;
            }
        }
        Line::Cheat(cheat) => {
            let p = &mut s.menu.panel;
            match cheat {
                Cheat::GodMode(_) if act & (CONFIRM | LEFT | RIGHT | RESET) != 0 => {
                    let on = title_cheats::god_mode();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::GodMode(!on));
                    }
                }
                Cheat::NeverWanted(_) if act & (CONFIRM | LEFT | RIGHT | RESET) != 0 => {
                    let on = title_cheats::never_wanted();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::NeverWanted(!on));
                    }
                }
                Cheat::Noclip(_) if act & (CONFIRM | LEFT | RIGHT | RESET) != 0 => {
                    let on = title_cheats::noclip();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::Noclip(!on));
                    }
                }
                // A toggle as the others (2026-12-12 evening).
                Cheat::SeatBelt(_) if act & (CONFIRM | LEFT | RIGHT | RESET) != 0 => {
                    let on = title_cheats::seat_belt();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::SeatBelt(!on));
                    }
                }
                Cheat::AutoRepair(_) if act & (CONFIRM | LEFT | RIGHT | RESET) != 0 => {
                    let on = title_cheats::auto_repair();
                    if act & RESET == 0 || on {
                        title_cheats::ask(Cheat::AutoRepair(!on));
                    }
                }
                Cheat::AddCash(_) if left || right => p.cash = step(CASH_AMOUNTS.len(), usize::from(p.cash)) as u8,
                // Through the vehicles of the kind picked (2026-12-09).
                Cheat::SpawnVehicle(_) if left || right => {
                    let kinds = title_cheats::vehicle_kinds();
                    if let Some(&(_, first, n)) = kinds.get(title_cheats::vehicle_kind_of(p.vehicle)) {
                        p.vehicle = first + step(usize::from(n), usize::from(p.vehicle.saturating_sub(first))) as u16;
                    }
                }
                Cheat::SetHour(_) if left || right => p.hour = step(24, usize::from(p.hour)) as u8,
                Cheat::SavePosition(_) | Cheat::Teleport(_) if left || right => p.slot = step(POSITION_SLOTS, usize::from(p.slot)) as u8,
                Cheat::GodMode(_) | Cheat::NeverWanted(_) | Cheat::Noclip(_) | Cheat::SeatBelt(_) | Cheat::AutoRepair(_) => {}
                c if act & CONFIRM != 0 => title_cheats::ask(c),
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------- the picture

fn row_of(p: &Panel, line: Line) -> PanelRow {
    match line {
        Line::Go(sub) => PanelRow { label: sub.name().to_owned(), value: String::new(), kind: PanelKind::Sub, dim: false },
        Line::Slot => {
            let kept = title_cheats::saved_position(p.slot).map_or("empty", |_| "saved");
            PanelRow { label: "Position slot".to_owned(), value: format!("Slot {} ({kept})", p.slot + 1), kind: PanelKind::Choice, dim: false }
        }
        Line::Kind => {
            let kinds = title_cheats::vehicle_kinds();
            let value = kinds
                .get(title_cheats::vehicle_kind_of(p.vehicle))
                .map_or_else(|| "read in the world".to_owned(), |k| format!("{} ({})", k.0, k.2));
            PanelRow { label: "Kind".to_owned(), value, kind: PanelKind::Choice, dim: kinds.is_empty() }
        }
        Line::Cheat(cheat) => {
            let dim = !matches!(title_cheats::offered(cheat), Some(Ok(())));
            let (label, value, kind) = match cheat {
                Cheat::GodMode(_) => (cheat.label().to_owned(), String::new(), PanelKind::Toggle(title_cheats::god_mode())),
                Cheat::NeverWanted(_) => (cheat.label().to_owned(), String::new(), PanelKind::Toggle(title_cheats::never_wanted())),
                Cheat::Noclip(_) => (cheat.label().to_owned(), String::new(), PanelKind::Toggle(title_cheats::noclip())),
                // (2026-12-12 evening.)
                Cheat::SeatBelt(_) => (cheat.label().to_owned(), String::new(), PanelKind::Toggle(title_cheats::seat_belt())),
                Cheat::AutoRepair(_) => (cheat.label().to_owned(), String::new(), PanelKind::Toggle(title_cheats::auto_repair())),
                Cheat::AddCash(i) => (cheat.label().to_owned(), title_cheats::dollars(CASH_AMOUNTS[usize::from(i).min(CASH_AMOUNTS.len() - 1)]), PanelKind::Choice),
                Cheat::SpawnVehicle(i) => ("Spawn vehicle".to_owned(), title_cheats::vehicle_name(i), PanelKind::Choice),
                Cheat::SetHour(h) => (cheat.label().to_owned(), format!("{h:02}:00"), PanelKind::Choice),
                Cheat::SavePosition(slot) => (format!("Save position to slot {}", slot + 1), String::new(), PanelKind::Action),
                Cheat::Teleport(slot) => (format!("Teleport to slot {}", slot + 1), String::new(), PanelKind::Action),
                c => (c.label().to_owned(), String::new(), PanelKind::Action),
            };
            PanelRow { label, value, kind, dim }
        }
    }
}

fn view(s: &State) -> PanelView {
    let p = &s.menu.panel;
    let list = lines(p);
    let picked = p.row[p.sub.index()].min(list.len().saturating_sub(1));
    let (about, note) = match list.get(picked) {
        Some(Line::Go(sub)) => (sub.about().to_owned(), None),
        Some(Line::Slot) => ("Pick the slot to save to and teleport to; left and right change it.".to_owned(), None),
        Some(Line::Kind) => (
            format!(
                "The kind of vehicle to spawn; left and right change it. The game has {} vehicles of its own.",
                title_cheats::vehicle_count()
            ),
            None,
        ),
        Some(Line::Cheat(cheat)) => {
            let mut note = title_cheats::last(*cheat);
            match title_cheats::offered(*cheat) {
                None => note = Some((false, "The game is not running yet.".to_owned())),
                Some(Err(why)) => note = Some((false, why)),
                Some(Ok(())) => {}
            }
            (cheat.about().to_owned(), note)
        }
        None => (String::new(), None),
    };
    let (key, pad) = opening_keys();
    let close = if s.menu.look.pad {
        pad.map_or_else(|| "B close".to_owned(), |i| format!("{} close", pad_name(i)))
    } else if key != 0 {
        format!("{} close", key_name(key_index()))
    } else {
        "Esc close".to_owned()
    };
    let hint = if s.menu.look.pad {
        format!("A select · B back · ◀ ▶ change · {close}")
    } else {
        format!("Enter select · Esc back · ← → change · {close}")
    };
    PanelView {
        chinese: cmac_core::i18n::language().starts_with("zh"),
        title: "MUDSKIPPER".to_owned(),
        path: p.sub.name().to_uppercase(),
        rows: list.iter().map(|&l| row_of(p, l)).collect(),
        picked,
        about,
        note,
        hint,
        text: 1.0,
    }
}

/// Shows the panel as it stands; false if it cannot be painted.
pub(super) fn show(s: &State) -> bool {
    let v = view(s);
    // A first painting here, small, tells whether GDI paints at all.
    if paint_panel(&v, 320, 180).is_none() {
        return false;
    }
    cmac_gpu::overlay::show_painted(Arc::new(move |w, h| paint_panel(&v, w, h)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every submenu is reached from the main menu, and every cheat of the
    /// cheats module is on the panel (2026-12-09).
    #[test]
    fn every_cheat_is_on_the_panel() {
        let mut p = Panel::default();
        let main = lines(&p);
        for sub in &Sub::ALL[1..] {
            assert!(main.contains(&Line::Go(*sub)), "{sub:?}");
        }
        let mut kinds = Vec::new();
        for sub in Sub::ALL {
            p.sub = sub;
            kinds.extend(lines(&p).into_iter().filter_map(|l| match l {
                Line::Cheat(c) => Some(c.kind()),
                _ => None,
            }));
        }
        // All but the seat belt, taken off the menu while it is bugged
        // (2026-12-13, the user: "remove seatbelt from ... mod menu its bugged").
        for cheat in Cheat::ALL {
            let on_panel = kinds.contains(&cheat.kind());
            if matches!(cheat, Cheat::SeatBelt(_)) {
                assert!(!on_panel, "the seat belt is off the menu while it is bugged");
            } else {
                assert!(on_panel, "{cheat:?} is not on the panel");
            }
        }
    }

    /// The opening keys: F11 and RB with the d-pad's left by default, each
    /// can be off; F8 can still be picked (2026-12-09).
    #[test]
    fn the_opening_keys_default_and_turn_off() {
        assert_eq!(KEYS[0], (0x7A, "F11"));
        assert!(KEYS.contains(&(0x77, "F8")));
        assert_eq!(PADS[0], "look.mod_pad.rb_left");
        assert_eq!(KEYS[KEYS.len() - 1].0, 0);
        assert_eq!(PADS[PADS.len() - 1], "");
        for key in &PADS[..PADS.len() - 1] {
            assert_ne!(cmac_core::i18n::text(key), *key, "{key} has no text");
        }
    }
}
