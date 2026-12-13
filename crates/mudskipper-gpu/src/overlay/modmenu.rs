//! The F11 mod menu on Mudskipper's own engine (added 2026-12-11 for the
//! user's request: "include the updated f1, f2, f3, f4, f5 menu and all that
//! jazz we have in nvidia and amd larp and make it useful for the mudskipper
//! amd build", the mod menu being part of it).
//!
//! Ported from larp's tree (`nvidia/larp` and `amd/larp`,
//! `crates/larp-hle/src/settings/modmenu.rs`, this project's own code there
//! from 2026-12-09; GPL-3.0-or-later like the rest of larp). It is a side
//! panel at the left of the screen. F11 opens it, or holding RB and pressing
//! the d-pad's left. Both can be changed in F1 > Controls > Mod menu, kept
//! under larp's own names `mod_key` and `mod_pad`.
//!
//! Keys on the panel:
//! - the arrows or the d-pad move;
//! - Enter or A picks;
//! - left and right change a value;
//! - Esc, Backspace or B go back, and close it from the main menu;
//! - Space or X turn a switch off;
//! - F1 (or the pad's F1 chord) over it shows the F1 menu instead, as on larp.
//!
//! The title gets no input while it shows, as with F1.
//!
//! Its entries are the game's own functions, made on the game's update by
//! `mudskipper_hle::mod_cheats` (larp's `title_cheats`, ported). That crate
//! registers itself here ([`set_cheats`]) because this one cannot call it.
//! An entry the game's code does not offer (another build) is left out of
//! the panel instead of shown dimmed: the user's rule that no entry may do
//! nothing.
//!
//! The panel is painted by `mudskipper_menu::panel`, the painter larp's
//! panel uses, into an egui texture over the picture, as
//! `super::shared_menu` paints the F1 menu.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use mudskipper_menu::panel::{PanelKind, PanelRow, PanelView, paint_panel};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F1, VK_F10, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_UP,
};

use super::lang::{t, tf};

/// An entry of the mod menu: larp's `title_cheats::Cheat`, kept the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModCheat {
    Heal,
    ClearWanted,
    WantedUp,
    WantedDown,
    RepairVehicle,
    NextWeather,
    /// The clock moved on to this hour (0-23).
    SetHour(u8),
    /// One of the game's vehicles: its index in the list read from the
    /// game's model registry (`mudskipper_hle::mod_cheats`).
    SpawnVehicle(u16),
    /// Cash: the index of the amount in [`CASH_AMOUNTS`].
    AddCash(u8),
    /// God mode on (`true`) or off.
    GodMode(bool),
    /// Never wanted on or off.
    NeverWanted(bool),
    /// Keeps where the player is in this slot (0-4).
    SavePosition(u8),
    /// Moves the player (and the vehicle they are in) to the slot's place.
    Teleport(u8),
    /// Noclip on or off.
    Noclip(bool),
    /// Moves the player (and the vehicle) to the waypoint set on the map.
    TeleportWaypoint,
    /// Seat belt on or off: while on, the player is not thrown out of a
    /// vehicle in a crash nor knocked off a motorbike or bicycle (2026-12-12
    /// evening, the user: "its in vehichle, seatbelt and motorbike grip no
    /// fall off"; `mudskipper_hle::mod_cheats`, as the CMAC Engine's).
    SeatBelt(bool),
    /// Auto repair on or off: while on, the vehicle the player is in is
    /// repaired every second (2026-12-12 evening, Menyoo's auto-fix, from the
    /// to-do list's "take mods from him that we don't have too").
    AutoRepair(bool),
}

impl ModCheat {
    /// Each kind once (an hour, a vehicle, on or off stand for all).
    // (16 since the seat belt, 17 since auto repair, 2026-12-12 evening.)
    pub const ALL: [ModCheat; 17] = [
        ModCheat::Heal,
        ModCheat::ClearWanted,
        ModCheat::WantedUp,
        ModCheat::WantedDown,
        ModCheat::RepairVehicle,
        ModCheat::NextWeather,
        ModCheat::SetHour(0),
        ModCheat::SpawnVehicle(0),
        ModCheat::AddCash(0),
        ModCheat::GodMode(false),
        ModCheat::NeverWanted(false),
        ModCheat::SavePosition(0),
        ModCheat::Teleport(0),
        ModCheat::Noclip(false),
        ModCheat::TeleportWaypoint,
        ModCheat::SeatBelt(false),
        ModCheat::AutoRepair(false),
    ];

    /// The entry without its value.
    pub fn kind(self) -> ModCheat {
        match self {
            ModCheat::SetHour(_) => ModCheat::SetHour(0),
            ModCheat::SpawnVehicle(_) => ModCheat::SpawnVehicle(0),
            ModCheat::AddCash(_) => ModCheat::AddCash(0),
            ModCheat::GodMode(_) => ModCheat::GodMode(false),
            ModCheat::NeverWanted(_) => ModCheat::NeverWanted(false),
            ModCheat::SavePosition(_) => ModCheat::SavePosition(0),
            ModCheat::Teleport(_) => ModCheat::Teleport(0),
            ModCheat::Noclip(_) => ModCheat::Noclip(false),
            ModCheat::SeatBelt(_) => ModCheat::SeatBelt(false),
            ModCheat::AutoRepair(_) => ModCheat::AutoRepair(false),
            c => c,
        }
    }

    /// What the log calls it (English, as larp's log does; the panel's
    /// words come from the catalogues).
    pub fn label(self) -> &'static str {
        match self {
            ModCheat::Heal => "Heal",
            ModCheat::ClearWanted => "Clear wanted level",
            ModCheat::WantedUp => "Wanted level +1",
            ModCheat::WantedDown => "Wanted level -1",
            ModCheat::RepairVehicle => "Repair vehicle",
            ModCheat::NextWeather => "Next weather",
            ModCheat::SetHour(_) => "Time of day",
            ModCheat::SpawnVehicle(_) => "Spawn vehicle",
            ModCheat::AddCash(_) => "Add cash",
            ModCheat::GodMode(_) => "God mode",
            ModCheat::NeverWanted(_) => "Never wanted",
            ModCheat::SavePosition(_) => "Save position",
            ModCheat::Teleport(_) => "Teleport to saved position",
            ModCheat::Noclip(_) => "Noclip",
            ModCheat::TeleportWaypoint => "Teleport to waypoint",
            // (2026-12-12 evening.)
            ModCheat::SeatBelt(_) => "Seat belt",
            ModCheat::AutoRepair(_) => "Auto repair",
        }
    }
}

/// The cash a press of "Add cash" asks for (larp's amounts).
pub const CASH_AMOUNTS: [i64; 4] = [10_000, 100_000, 1_000_000, 10_000_000];

/// The position slots of [`ModCheat::SavePosition`] and [`ModCheat::Teleport`].
pub const POSITION_SLOTS: usize = 5;

/// `n` dollars with separators (larp's `title_cheats::dollars`).
pub fn dollars(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if n < 0 { "-" } else { "" })
}

/// What makes the entries work: `mudskipper_hle::mod_cheats`, which makes
/// them with the game's own functions on the game's update.
pub trait Cheats: Sync {
    /// Whether `cheat` is offered (`Err`: why not; `None`: not known yet).
    fn offered(&self, cheat: ModCheat) -> Option<Result<(), String>>;
    /// Asks for `cheat`: made on the game's next update.
    fn ask(&self, cheat: ModCheat);
    /// What came of the last `cheat` of its kind: made, and what was read back or why not.
    fn last(&self, cheat: ModCheat) -> Option<(bool, String)>;
    fn god_mode(&self) -> bool;
    fn never_wanted(&self) -> bool;
    fn noclip(&self) -> bool;
    /// Whether the seat belt is on (2026-12-12 evening; off where nothing
    /// serves it).
    fn seat_belt(&self) -> bool {
        false
    }
    /// Whether auto repair is on (2026-12-12 evening; off where nothing serves it).
    fn auto_repair(&self) -> bool {
        false
    }
    /// The kinds of the game's vehicles, as (the game's kind byte, the
    /// kind's first vehicle's index, how many); empty until read in the world.
    fn vehicle_kinds(&self) -> Vec<(u8, u16, u16)>;
    /// Vehicle `i`'s own name from the game's text, once found; `None` keeps
    /// its kind and number (2026-12-12, the to-do list: "in mod menu for all
    /// vehicles their names should be there instead of car 1 helicopter 1
    /// etc"; the CMAC Engine's menu shows the same).
    fn vehicle_label(&self, i: u16) -> Option<String> {
        let _ = i;
        None
    }
    /// The place kept in `slot`, if any.
    fn saved_position(&self, slot: u8) -> Option<[f32; 3]>;
    /// Puts a place back in `slot` (read from the settings at the start).
    fn restore_position(&self, slot: u8, at: [f32; 3]);
}

static CHEATS: OnceLock<&'static dyn Cheats> = OnceLock::new();

/// Registers what makes the entries work (`mudskipper_hle::mod_cheats`,
/// before the title runs). Without it the mod menu's key does nothing.
pub fn set_cheats(cheats: &'static dyn Cheats) {
    let _ = CHEATS.set(cheats);
}

fn cheats() -> Option<&'static dyn Cheats> {
    CHEATS.get().copied()
}

// ---------------------------------------------------------------- the keys

/// The keyboard keys the panel can be opened with: virtual key and name; 0
/// is off; the first is the default (larp's `KEYS`, the same names in the
/// settings).
const KEYS: [(u16, &str); 6] = [(0x7A, "F11"), (0x77, "F8"), (0x7B, "F12"), (0x2D, "Insert"), (0x24, "Home"), (0, "")];
/// The pad chords it can be opened with, by their catalogue keys (the last:
/// off), and as the settings keep them (larp's `PADS`).
const PADS: [&str; 5] = ["look.mod_pad.rb_left", "look.mod_pad.rb_right", "look.mod_pad.lb_left", "look.mod_pad.lb_right", ""];
const PAD_VALUES: [&str; 5] = ["rb_left", "rb_right", "lb_left", "lb_right", "off"];

// The pads' buttons, as `mudskipper_hle`'s gameinput passes them to `super::input::pad`.
const PAD_MENU: u32 = 0x1;
const PAD_VIEW: u32 = 0x2;
const PAD_A: u32 = 0x4;
const PAD_B: u32 = 0x8;
const PAD_X: u32 = 0x10;
const PAD_UP: u32 = 0x40;
const PAD_DOWN: u32 = 0x80;
const PAD_LEFT: u32 = 0x100;
const PAD_RIGHT: u32 = 0x200;
const PAD_LB: u32 = 0x400;
const PAD_RB: u32 = 0x800;
/// [`PADS`]' chords as buttons (larp's gameinput `CHORDS`).
const CHORDS: [u32; 4] = [PAD_RB | PAD_LEFT, PAD_RB | PAD_RIGHT, PAD_LB | PAD_LEFT, PAD_LB | PAD_RIGHT];

/// The key's place in [`KEYS`] for the kept value `mod_key` (unset: F11).
fn key_index(value: Option<&str>) -> usize {
    match value.map(str::trim) {
        None | Some("") => 0,
        Some(v) if v.eq_ignore_ascii_case("off") => KEYS.len() - 1,
        Some(v) => KEYS.iter().position(|k| !k.1.is_empty() && k.1.eq_ignore_ascii_case(v)).unwrap_or(0),
    }
}

/// The chord's place in [`PADS`] for the kept value `mod_pad` (unset: RB + left).
fn pad_index(value: Option<&str>) -> usize {
    match value.map(str::trim) {
        None | Some("") => 0,
        Some(v) => PAD_VALUES.iter().position(|p| p.eq_ignore_ascii_case(v)).unwrap_or(0),
    }
}

/// The key and the chord chosen, read from the settings at most once a
/// second (F1 > Controls may change them while playing): when read, and the
/// two indices.
static CHOSEN: Mutex<Option<(u64, usize, usize)>> = Mutex::new(None);

fn chosen() -> (usize, usize) {
    let now = crate::host::now_ms();
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    match *c {
        Some((at, key, pad)) if now.saturating_sub(at) < 1000 => (key, pad),
        _ => {
            let key = key_index(super::saved("mod_key").as_deref());
            let pad = pad_index(super::saved("mod_pad").as_deref());
            *c = Some((now, key, pad));
            (key, pad)
        }
    }
}

/// The key that opens the panel (0: none).
fn opening_key() -> u16 {
    KEYS[chosen().0].0
}

/// The chord that opens the panel, if any.
fn opening_chord() -> Option<u32> {
    CHORDS.get(chosen().1).copied()
}

// The panel's actions, as larp's menu names them.
const UP: u32 = 1;
const DOWN: u32 = 2;
const LEFT: u32 = 4;
const RIGHT: u32 = 8;
const CONFIRM: u32 = 16;
const BACK: u32 = 32;
const RESET: u32 = 64;

/// The actions pressed since the last frame, in order.
static ACTS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The last action came from a pad (the hint at the foot names its buttons).
static BY_PAD: AtomicBool = AtomicBool::new(false);
/// The panel was just opened: the next frame starts at its main menu.
static OPENED: AtomicBool = AtomicBool::new(false);

fn push(act: u32, by_pad: bool) {
    BY_PAD.store(by_pad, Relaxed);
    let mut acts = ACTS.lock().unwrap_or_else(|e| e.into_inner());
    if acts.len() < 64 {
        acts.push(act);
    }
}

/// Opens the panel when nothing is open, closes it when it shows (larp's
/// mod key). The F1 menu open: nothing.
fn toggle() {
    if super::mod_menu_shown() {
        super::set_menu(false);
    } else if !super::captured() {
        ACTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        OPENED.store(true, Relaxed);
        super::open_mod_menu();
        tracing::info!("overlay: the mod menu (F11); while open the title gets no keyboard or mouse");
    }
}

/// Shift, Ctrl or Alt held (the mod key acts without them: Shift+F11 is
/// another key's).
fn modifiers_held(now: bool) -> bool {
    let down = |vk: VIRTUAL_KEY| {
        // SAFETY: plain queries of the key state.
        unsafe { if now { GetAsyncKeyState(i32::from(vk)) < 0 } else { GetKeyState(i32::from(vk)) < 0 } }
    };
    down(VK_SHIFT) || down(VK_CONTROL) || down(VK_MENU)
}

/// A key message, on the window's thread (`super::input::message`, before
/// the shared hotkey table): true when the mod menu took it. Its key opens
/// and closes the panel; while it shows, the arrows, Enter, Esc, Backspace
/// and Space are its own, and F1 or F10 show the F1 menu instead.
pub(crate) fn key(vk: u16, down: bool, repeat: bool) -> bool {
    if cheats().is_none() {
        return false;
    }
    let opener = opening_key();
    if opener != 0 && vk == opener && !modifiers_held(false) {
        if down && !repeat {
            BY_PAD.store(false, Relaxed);
            toggle();
        }
        return true;
    }
    if !super::mod_menu_shown() {
        return false;
    }
    if (vk == VK_F1 || vk == VK_F10) && !modifiers_held(false) {
        if down && !repeat {
            super::set_mod(false);
        }
        return true;
    }
    let act = match vk {
        VK_UP => UP,
        VK_DOWN => DOWN,
        VK_LEFT => LEFT,
        VK_RIGHT => RIGHT,
        VK_RETURN => CONFIRM,
        VK_ESCAPE | VK_BACK => BACK,
        VK_SPACE => RESET,
        _ => return false,
    };
    if down {
        push(act, false);
    }
    true
}

/// The pads' buttons at each poll (`super::input::pad`, first): true when
/// the mod menu took them. The chord opens and closes the panel; while it
/// shows, the d-pad moves (held: repeats), A picks, B goes back, X turns a
/// switch off, and the F1 menu's chords show the F1 menu instead.
pub(crate) fn pad(buttons: u32) -> bool {
    /// A direction held repeats after this, then this often (ms), as the F1 menu's.
    const REPEAT_AFTER: u64 = 350;
    const REPEAT_EVERY: u64 = 90;
    const DIRECTIONS: [(u32, u32); 4] = [(PAD_UP, UP), (PAD_DOWN, DOWN), (PAD_LEFT, LEFT), (PAD_RIGHT, RIGHT)];
    static HELD: AtomicU32 = AtomicU32::new(0);
    static NEXT_REPEAT: AtomicU64 = AtomicU64::new(0);
    let before = HELD.swap(buttons, Relaxed);
    if cheats().is_none() {
        return false;
    }
    let pressed = buttons & !before;
    let shown = super::mod_menu_shown();
    if let Some(chord) = opening_chord()
        && buttons & chord == chord
        && pressed & chord != 0
        && (shown || !super::captured())
    {
        BY_PAD.store(true, Relaxed);
        toggle();
        return true;
    }
    if !shown {
        return false;
    }
    let chord = |c: u32| buttons & c == c && pressed & c != 0;
    if chord(PAD_VIEW | PAD_MENU) || chord(PAD_LB | PAD_RB | PAD_VIEW) {
        super::set_mod(false);
        return true;
    }
    let now = crate::host::now_ms();
    for (bit, act) in DIRECTIONS {
        if pressed & bit != 0 {
            push(act, true);
            NEXT_REPEAT.store(now + REPEAT_AFTER, Relaxed);
        }
    }
    let held = buttons & before & (PAD_UP | PAD_DOWN | PAD_LEFT | PAD_RIGHT);
    if held != 0 && pressed & (PAD_UP | PAD_DOWN | PAD_LEFT | PAD_RIGHT) == 0 && now >= NEXT_REPEAT.load(Relaxed) {
        NEXT_REPEAT.store(now + REPEAT_EVERY, Relaxed);
        if let Some((_, act)) = DIRECTIONS.into_iter().find(|(bit, _)| held & bit != 0) {
            push(act, true);
        }
    }
    for (bit, act) in [(PAD_A, CONFIRM), (PAD_B, BACK), (PAD_X, RESET)] {
        if pressed & bit != 0 {
            push(act, true);
        }
    }
    true
}

/// The keys looked at by the presenting thread while no window message
/// comes through (`super::input::poll`, its fallback): the mod key, and
/// while the panel shows its keys and F1. True when the panel showed at
/// this look, before or after it (the fallback's own keys then wait, so F1
/// taken here to leave the panel for the F1 menu is not taken again there).
pub(crate) fn poll() -> bool {
    static KEYS_DOWN: [AtomicBool; 9] = [const { AtomicBool::new(false) }; 9];
    if cheats().is_none() {
        return false;
    }
    let shown = super::mod_menu_shown();
    let opener = opening_key();
    let keys: [(u16, u32); 9] =
        [(opener, 0), (VK_F1, 0), (VK_UP, UP), (VK_DOWN, DOWN), (VK_LEFT, LEFT), (VK_RIGHT, RIGHT), (VK_RETURN, CONFIRM), (VK_ESCAPE, BACK), (VK_SPACE, RESET)];
    for (i, (vk, act)) in keys.into_iter().enumerate() {
        // SAFETY: a plain query.
        let down = vk != 0 && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
        if KEYS_DOWN[i].swap(down, Relaxed) == down || !down {
            continue;
        }
        match i {
            0 if !modifiers_held(true) => {
                BY_PAD.store(false, Relaxed);
                toggle();
            }
            1 if super::mod_menu_shown() => super::set_mod(false),
            2.. if super::mod_menu_shown() => push(act, false),
            _ => {}
        }
    }
    shown || super::mod_menu_shown()
}

// ---------------------------------------------------------------- the panel

/// The panel's submenus (larp's `Sub`).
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
        t(match self {
            Sub::Main => "modmenu.main.label",
            Sub::Player => "modmenu.player.label",
            Sub::Vehicle => "modmenu.vehicle.label",
            Sub::World => "modmenu.world.label",
            Sub::Teleport => "modmenu.teleport.label",
        })
    }

    fn about(self) -> &'static str {
        match self {
            Sub::Main => "",
            Sub::Player => t("modmenu.player.about"),
            Sub::Vehicle => t("modmenu.vehicle.about"),
            Sub::World => t("modmenu.world.about"),
            Sub::Teleport => t("modmenu.teleport.about"),
        }
    }

    fn index(self) -> usize {
        Sub::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// A row of a submenu (larp's `Line`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Line {
    Go(Sub),
    Cheat(ModCheat),
    /// The position slot the save and the teleport use.
    Slot,
    /// The kind of vehicle the spawn row steps through.
    Kind,
}

/// Where the panel is, the values picked on it, and its picture.
struct Panel {
    sub: Sub,
    /// The row picked in each submenu.
    row: [usize; 5],
    /// The vehicle picked: its index in the game's vehicle list.
    vehicle: u16,
    hour: u8,
    /// The amount of cash (an index into [`CASH_AMOUNTS`]), $100,000 first.
    cash: u8,
    slot: u8,
    /// The kept positions read from the settings.
    loaded: bool,
    /// What the settings hold for each slot (written when it changes).
    written: [Option<String>; POSITION_SLOTS],
    texture: Option<egui::TextureHandle>,
    /// What the texture shows, and at what size.
    shown: Option<(PanelView, [u32; 2])>,
}

impl Panel {
    fn new() -> Self {
        Self {
            sub: Sub::Main,
            row: [0; 5],
            vehicle: 0,
            hour: 0,
            cash: 1,
            slot: 0,
            loaded: false,
            written: Default::default(),
            texture: None,
            shown: None,
        }
    }
}

static PANEL: Mutex<Option<Panel>> = Mutex::new(None);

/// The rows of `sub` as larp has them, before any is left out.
fn all_lines(sub: Sub, p: &Panel) -> Vec<Line> {
    match sub {
        Sub::Main => vec![Line::Go(Sub::Player), Line::Go(Sub::Vehicle), Line::Go(Sub::World), Line::Go(Sub::Teleport)],
        Sub::Player => vec![
            Line::Cheat(ModCheat::GodMode(false)),
            Line::Cheat(ModCheat::NeverWanted(false)),
            Line::Cheat(ModCheat::Noclip(false)),
            Line::Cheat(ModCheat::Heal),
            Line::Cheat(ModCheat::AddCash(p.cash)),
            Line::Cheat(ModCheat::ClearWanted),
            Line::Cheat(ModCheat::WantedUp),
            Line::Cheat(ModCheat::WantedDown),
        ],
        // No seat belt since 2026-12-13 (the user: "remove seatbelt from ... mod
        // menu its bugged"; it was last here since 2026-12-12 evening). Its code
        // stays in `mudskipper_hle::mod_cheats` for a fix, its hook no longer put
        // in, so the game's way out of a seat runs as it is. The same on the
        // CMAC Engine's menu.
        Sub::Vehicle => vec![
            Line::Kind,
            Line::Cheat(ModCheat::SpawnVehicle(p.vehicle)),
            Line::Cheat(ModCheat::RepairVehicle),
            // Menyoo's auto-fix (2026-12-12 evening).
            Line::Cheat(ModCheat::AutoRepair(false)),
        ],
        Sub::World => vec![Line::Cheat(ModCheat::SetHour(p.hour)), Line::Cheat(ModCheat::NextWeather)],
        Sub::Teleport => vec![
            Line::Cheat(ModCheat::TeleportWaypoint),
            Line::Slot,
            Line::Cheat(ModCheat::SavePosition(p.slot)),
            Line::Cheat(ModCheat::Teleport(p.slot)),
        ],
    }
}

/// Whether `cheat` may show: not when the game's code does not offer it
/// (another build). Not known yet (the game not started) it shows, with
/// that said under it.
fn may_show(cheats: &dyn Cheats, cheat: ModCheat) -> bool {
    !matches!(cheats.offered(cheat), Some(Err(_)))
}

fn line_shows(line: Line, p: &Panel, cheats: &dyn Cheats) -> bool {
    match line {
        Line::Cheat(c) => may_show(cheats, c),
        Line::Kind => may_show(cheats, ModCheat::SpawnVehicle(0)),
        Line::Slot => may_show(cheats, ModCheat::SavePosition(0)) || may_show(cheats, ModCheat::Teleport(0)),
        Line::Go(sub) => all_lines(sub, p).into_iter().any(|l| !matches!(l, Line::Go(_)) && line_shows(l, p, cheats)),
    }
}

/// The rows the panel shows in its submenu: larp's, less those that cannot work.
fn lines(p: &Panel, cheats: &dyn Cheats) -> Vec<Line> {
    all_lines(p.sub, p).into_iter().filter(|&l| line_shows(l, p, cheats)).collect()
}

/// What a kind of vehicle is called (larp's `kind_name`, its words in the catalogues).
fn kind_name(kind: u8) -> String {
    let key = match kind {
        0 => "modmenu.kind.car",
        1 => "modmenu.kind.plane",
        2 => "modmenu.kind.trailer",
        5 => "modmenu.kind.helicopter",
        7 => "modmenu.kind.motorbike",
        8 => "modmenu.kind.bicycle",
        9 => "modmenu.kind.boat",
        10 => "modmenu.kind.special",
        12 => "modmenu.kind.train_carriage",
        13 => "modmenu.kind.train_engine",
        k => return tf("modmenu.kind.other", &[&k]),
    };
    t(key).to_owned()
}

/// Which of `kinds` vehicle `i` is.
fn kind_of(kinds: &[(u8, u16, u16)], i: u16) -> usize {
    kinds.iter().position(|k| (k.1..k.1 + k.2).contains(&i)).unwrap_or(0)
}

/// What the panel calls vehicle `i`: its kind and its number in that kind
/// ("Motorbike 3 of 20"; the game keeps no names, larp's way).
fn vehicle_name(kinds: &[(u8, u16, u16)], i: u16) -> String {
    if kinds.is_empty() {
        return t("modmenu.vehicle.unread").to_owned();
    }
    let Some(k) = kinds.iter().find(|k| (k.1..k.1 + k.2).contains(&i)) else { return String::new() };
    tf("modmenu.vehicle.name", &[&kind_name(k.0), &(i - k.1 + 1), &k.2])
}

/// The kept positions read from the settings, once.
fn load(p: &mut Panel, cheats: &dyn Cheats) {
    if p.loaded {
        return;
    }
    p.loaded = true;
    for slot in 0..POSITION_SLOTS as u8 {
        let Some(text) = super::saved(&format!("mod_pos{}", slot + 1)) else { continue };
        let v: Vec<f32> = text.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if let [x, y, z] = v[..] {
            cheats.restore_position(slot, [x, y, z]);
            p.written[usize::from(slot)] = Some(text);
        }
    }
}

/// The kept positions written to the settings when they changed (larp's
/// `keep_positions`; `mod_pos1` to `mod_pos5`, "x,y,z").
fn keep_positions(p: &mut Panel, cheats: &dyn Cheats) {
    for slot in 0..POSITION_SLOTS as u8 {
        let Some(at) = cheats.saved_position(slot) else { continue };
        let text = format!("{:.2},{:.2},{:.2}", at[0], at[1], at[2]);
        let written = &mut p.written[usize::from(slot)];
        if written.as_deref() != Some(text.as_str()) {
            super::save(&format!("mod_pos{}", slot + 1), &text);
            *written = Some(text);
        }
    }
}

/// One action on the panel (larp's `act_on`); false once it closes.
fn act_on(p: &mut Panel, cheats: &dyn Cheats, kinds: &[(u8, u16, u16)], act: u32) -> bool {
    let list = lines(p, cheats);
    let n = list.len().max(1);
    let at_sub = p.sub.index();
    let row = p.row[at_sub].min(list.len().saturating_sub(1));
    p.row[at_sub] = row;
    if act & UP != 0 {
        p.row[at_sub] = (row + n - 1) % n;
        return true;
    }
    if act & DOWN != 0 {
        p.row[at_sub] = (row + 1) % n;
        return true;
    }
    if act & BACK != 0 {
        if p.sub == Sub::Main {
            return false;
        }
        p.sub = Sub::Main;
        return true;
    }
    let Some(&line) = list.get(row) else { return true };
    let (left, right) = (act & LEFT != 0, act & RIGHT != 0);
    let step = |n: usize, now: usize| {
        if n == 0 {
            0
        } else if left {
            (now + n - 1) % n
        } else {
            (now + 1) % n
        }
    };
    match line {
        Line::Go(sub) => {
            if act & (CONFIRM | RIGHT) != 0 {
                p.sub = sub;
            }
        }
        Line::Slot => {
            if left || right || act & CONFIRM != 0 {
                p.slot = step(POSITION_SLOTS, usize::from(p.slot)) as u8;
            }
        }
        // Another kind: its first vehicle picked.
        Line::Kind => {
            if (left || right || act & CONFIRM != 0) && !kinds.is_empty() {
                p.vehicle = kinds[step(kinds.len(), kind_of(kinds, p.vehicle))].1;
            }
        }
        Line::Cheat(cheat) => {
            let switch = act & (CONFIRM | LEFT | RIGHT | RESET) != 0;
            // A switch: turned over, or off with RESET.
            let flip = |on: bool, make: fn(bool) -> ModCheat| {
                if act & RESET == 0 || on {
                    cheats.ask(make(!on));
                }
            };
            match cheat {
                ModCheat::GodMode(_) if switch => flip(cheats.god_mode(), ModCheat::GodMode),
                ModCheat::NeverWanted(_) if switch => flip(cheats.never_wanted(), ModCheat::NeverWanted),
                ModCheat::Noclip(_) if switch => flip(cheats.noclip(), ModCheat::Noclip),
                // (2026-12-12 evening.)
                ModCheat::SeatBelt(_) if switch => flip(cheats.seat_belt(), ModCheat::SeatBelt),
                ModCheat::AutoRepair(_) if switch => flip(cheats.auto_repair(), ModCheat::AutoRepair),
                ModCheat::AddCash(_) if left || right => p.cash = step(CASH_AMOUNTS.len(), usize::from(p.cash)) as u8,
                // Through the vehicles of the kind picked.
                ModCheat::SpawnVehicle(_) if left || right => {
                    if let Some(&(_, first, n)) = kinds.get(kind_of(kinds, p.vehicle)) {
                        p.vehicle = first + step(usize::from(n), usize::from(p.vehicle.saturating_sub(first))) as u16;
                    }
                }
                ModCheat::SetHour(_) if left || right => p.hour = step(24, usize::from(p.hour)) as u8,
                ModCheat::SavePosition(_) | ModCheat::Teleport(_) if left || right => p.slot = step(POSITION_SLOTS, usize::from(p.slot)) as u8,
                ModCheat::GodMode(_) | ModCheat::NeverWanted(_) | ModCheat::Noclip(_) | ModCheat::SeatBelt(_) | ModCheat::AutoRepair(_) => {}
                c if act & CONFIRM != 0 => cheats.ask(c),
                _ => {}
            }
        }
    }
    true
}

fn label_of(cheat: ModCheat) -> String {
    match cheat {
        ModCheat::Heal => t("cheat.heal.label").to_owned(),
        ModCheat::ClearWanted => t("cheat.clear_wanted.label").to_owned(),
        ModCheat::WantedUp => t("cheat.wanted_up.label").to_owned(),
        ModCheat::WantedDown => t("cheat.wanted_down.label").to_owned(),
        ModCheat::RepairVehicle => t("cheat.repair_vehicle.label").to_owned(),
        ModCheat::NextWeather => t("cheat.next_weather.label").to_owned(),
        ModCheat::SetHour(_) => t("cheat.set_hour.label").to_owned(),
        ModCheat::SpawnVehicle(_) => t("modmenu.spawn.label").to_owned(),
        ModCheat::AddCash(_) => t("cheat.add_cash.label").to_owned(),
        ModCheat::GodMode(_) => t("cheat.god_mode.label").to_owned(),
        ModCheat::NeverWanted(_) => t("modmenu.never_wanted.label").to_owned(),
        ModCheat::SavePosition(slot) => tf("modmenu.save.label", &[&(slot + 1)]),
        ModCheat::Teleport(slot) => tf("modmenu.teleport_slot.label", &[&(slot + 1)]),
        ModCheat::Noclip(_) => t("modmenu.noclip.label").to_owned(),
        ModCheat::TeleportWaypoint => t("modmenu.waypoint.label").to_owned(),
        // (2026-12-12 evening.)
        ModCheat::SeatBelt(_) => t("modmenu.seat_belt.label").to_owned(),
        ModCheat::AutoRepair(_) => t("modmenu.auto_repair.label").to_owned(),
    }
}

fn about_of(cheat: ModCheat) -> &'static str {
    t(match cheat {
        ModCheat::Heal => "cheat.heal.about",
        ModCheat::ClearWanted => "cheat.clear_wanted.about",
        ModCheat::WantedUp => "cheat.wanted_up.about",
        ModCheat::WantedDown => "cheat.wanted_down.about",
        ModCheat::RepairVehicle => "cheat.repair_vehicle.about",
        ModCheat::NextWeather => "cheat.next_weather.about",
        ModCheat::SetHour(_) => "cheat.set_hour.about",
        ModCheat::SpawnVehicle(_) => "modmenu.spawn.about",
        ModCheat::AddCash(_) => "modmenu.add_cash.about",
        ModCheat::GodMode(_) => "modmenu.god_mode.about",
        ModCheat::NeverWanted(_) => "modmenu.never_wanted.about",
        ModCheat::SavePosition(_) => "modmenu.save.about",
        ModCheat::Teleport(_) => "modmenu.teleport_slot.about",
        ModCheat::Noclip(_) => "modmenu.noclip.about",
        ModCheat::TeleportWaypoint => "modmenu.waypoint.about",
        ModCheat::SeatBelt(_) => "modmenu.seat_belt.about",
        ModCheat::AutoRepair(_) => "modmenu.auto_repair.about",
    })
}

fn row_of(p: &Panel, cheats: &dyn Cheats, kinds: &[(u8, u16, u16)], line: Line) -> PanelRow {
    match line {
        Line::Go(sub) => PanelRow { label: sub.name().to_owned(), value: String::new(), kind: PanelKind::Sub, dim: false },
        Line::Slot => {
            let kept = t(if cheats.saved_position(p.slot).is_some() { "modmenu.slot.saved" } else { "modmenu.slot.empty" });
            PanelRow {
                label: t("modmenu.slot.label").to_owned(),
                value: tf("modmenu.slot.value", &[&(p.slot + 1), &kept]),
                kind: PanelKind::Choice,
                dim: false,
            }
        }
        Line::Kind => {
            let value = kinds
                .get(kind_of(kinds, p.vehicle))
                .map_or_else(|| t("modmenu.kind.unread").to_owned(), |k| format!("{} ({})", kind_name(k.0), k.2));
            PanelRow { label: t("modmenu.kind.label").to_owned(), value, kind: PanelKind::Choice, dim: kinds.is_empty() }
        }
        Line::Cheat(cheat) => {
            // (Not offered yet: the game has not started; shown dim, with that said.)
            let dim = !matches!(cheats.offered(cheat), Some(Ok(())));
            let (value, kind) = match cheat {
                ModCheat::GodMode(_) => (String::new(), PanelKind::Toggle(cheats.god_mode())),
                ModCheat::NeverWanted(_) => (String::new(), PanelKind::Toggle(cheats.never_wanted())),
                ModCheat::Noclip(_) => (String::new(), PanelKind::Toggle(cheats.noclip())),
                ModCheat::SeatBelt(_) => (String::new(), PanelKind::Toggle(cheats.seat_belt())),
                ModCheat::AutoRepair(_) => (String::new(), PanelKind::Toggle(cheats.auto_repair())),
                ModCheat::AddCash(i) => (dollars(CASH_AMOUNTS[usize::from(i).min(CASH_AMOUNTS.len() - 1)]), PanelKind::Choice),
                // (Its own name once found, 2026-12-12; else kind and number.)
                ModCheat::SpawnVehicle(i) => (cheats.vehicle_label(i).unwrap_or_else(|| vehicle_name(kinds, i)), PanelKind::Choice),
                ModCheat::SetHour(h) => (format!("{h:02}:00"), PanelKind::Choice),
                _ => (String::new(), PanelKind::Action),
            };
            PanelRow { label: label_of(cheat), value, kind, dim }
        }
    }
}

/// The panel as it stands (larp's `view`).
fn view(p: &Panel, cheats: &dyn Cheats, kinds: &[(u8, u16, u16)]) -> PanelView {
    let list = lines(p, cheats);
    let picked = p.row[p.sub.index()].min(list.len().saturating_sub(1));
    let (about, note) = match list.get(picked) {
        Some(Line::Go(sub)) => (sub.about().to_owned(), None),
        Some(Line::Slot) => (t("modmenu.slot.about").to_owned(), None),
        Some(Line::Kind) => {
            let count: u32 = kinds.iter().map(|k| u32::from(k.2)).sum();
            (tf("modmenu.kind.about", &[&count]), None)
        }
        Some(Line::Cheat(cheat)) => {
            let mut note = cheats.last(*cheat);
            match cheats.offered(*cheat) {
                None => note = Some((false, t("modmenu.not_running").to_owned())),
                Some(Err(why)) => note = Some((false, why)),
                Some(Ok(())) => {}
            }
            (about_of(*cheat).to_owned(), note)
        }
        // Nothing left to show: why (the first entry's reason).
        None => {
            let why = match cheats.offered(ModCheat::Heal) {
                Some(Err(why)) => why,
                _ => t("modmenu.not_running").to_owned(),
            };
            (tf("modmenu.nothing", &[&why]), None)
        }
    };
    let (key, chord) = chosen();
    let by_pad = BY_PAD.load(Relaxed);
    let close = if by_pad {
        match PADS[chord] {
            "" => tf("modmenu.hint.close", &[&"B"]),
            name => tf("modmenu.hint.close", &[&t(name)]),
        }
    } else if KEYS[key].0 != 0 {
        tf("modmenu.hint.close", &[&KEYS[key].1])
    } else {
        tf("modmenu.hint.close", &[&"Esc"])
    };
    PanelView {
        chinese: mudskipper_core::i18n::language().starts_with("zh"),
        title: "MUDSKIPPER".to_owned(),
        path: p.sub.name().to_uppercase(),
        rows: list.iter().map(|&l| row_of(p, cheats, kinds, l)).collect(),
        picked,
        about,
        note,
        hint: tf(if by_pad { "modmenu.hint.pad" } else { "modmenu.hint.keys" }, &[&close]),
        text: 1.0,
    }
}

/// The panel for this frame, in place of the F1 menu (`super::ui::menu`);
/// false once closed (Esc or B at its main menu).
pub(crate) fn frame(ctx: &egui::Context) -> bool {
    let Some(cheats) = cheats() else { return false };
    let mut guard = PANEL.lock().unwrap_or_else(|e| e.into_inner());
    let p = guard.get_or_insert_with(Panel::new);
    if OPENED.swap(false, Relaxed) {
        load(p, cheats);
        p.sub = Sub::Main;
    }
    let kinds = cheats.vehicle_kinds();
    let mut open = true;
    let acts = std::mem::take(&mut *ACTS.lock().unwrap_or_else(|e| e.into_inner()));
    for act in acts {
        if !act_on(p, cheats, &kinds, act) {
            open = false;
            break;
        }
    }
    keep_positions(p, cheats);
    let v = view(p, cheats, &kinds);

    // The picture: painted again only when what it shows or its size changed.
    let ppp = ctx.pixels_per_point();
    let screen = ctx.content_rect();
    let size = [(screen.width() * ppp).round().max(64.0) as u32, (screen.height() * ppp).round().max(36.0) as u32];
    let stale = p.shown.as_ref().is_none_or(|(old, at)| *old != v || *at != size);
    if stale && let Some((w, h, px)) = paint_panel(&v, size[0], size[1]) {
        let bytes: Vec<u8> = px.into_iter().flatten().collect();
        let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &bytes);
        match &mut p.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => p.texture = Some(ctx.load_texture("mudskipper mod menu", image, egui::TextureOptions::LINEAR)),
        }
        p.shown = Some((v, size));
    }
    if let Some(t) = &p.texture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("mudskipper mod menu")))
            .image(t.id(), screen, uv, egui::Color32::WHITE);
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `mudskipper_hle::mod_cheats`: every entry offered,
    /// or none, and what was asked for.
    struct Fake {
        offer: bool,
        asked: Mutex<Vec<ModCheat>>,
    }

    impl Cheats for Fake {
        fn offered(&self, _: ModCheat) -> Option<Result<(), String>> {
            Some(if self.offer { Ok(()) } else { Err("another build".to_owned()) })
        }
        fn ask(&self, cheat: ModCheat) {
            self.asked.lock().unwrap().push(cheat);
        }
        fn last(&self, _: ModCheat) -> Option<(bool, String)> {
            None
        }
        fn god_mode(&self) -> bool {
            false
        }
        fn never_wanted(&self) -> bool {
            false
        }
        fn noclip(&self) -> bool {
            true
        }
        fn vehicle_kinds(&self) -> Vec<(u8, u16, u16)> {
            vec![(0, 0, 3), (7, 3, 2)]
        }
        fn saved_position(&self, _: u8) -> Option<[f32; 3]> {
            None
        }
        fn restore_position(&self, _: u8, _: [f32; 3]) {}
    }

    fn fake(offer: bool) -> Fake {
        Fake { offer, asked: Mutex::new(Vec::new()) }
    }

    /// Every submenu is reached from the main menu, and every entry of
    /// larp's mod menu is on the panel when the game offers it (larp's test).
    #[test]
    fn every_cheat_is_on_the_panel() {
        let cheats = fake(true);
        let mut p = Panel::new();
        let main = lines(&p, &cheats);
        for sub in &Sub::ALL[1..] {
            assert!(main.contains(&Line::Go(*sub)), "{sub:?}");
        }
        let mut kinds = Vec::new();
        for sub in Sub::ALL {
            p.sub = sub;
            kinds.extend(lines(&p, &cheats).into_iter().filter_map(|l| match l {
                Line::Cheat(c) => Some(c.kind()),
                _ => None,
            }));
        }
        // All but the seat belt, taken off the menu while it is bugged
        // (2026-12-13, the user: "remove seatbelt from ... mod menu its bugged").
        for cheat in ModCheat::ALL {
            let on_panel = kinds.contains(&cheat.kind());
            if matches!(cheat, ModCheat::SeatBelt(_)) {
                assert!(!on_panel, "the seat belt is off the menu while it is bugged");
            } else {
                assert!(on_panel, "{cheat:?} is not on the panel");
            }
        }
    }

    /// An entry the game's code does not offer is left out, and so is a
    /// submenu left with nothing (the user's rule: no entry that does nothing).
    #[test]
    fn entries_not_offered_are_left_out() {
        let cheats = fake(false);
        let mut p = Panel::new();
        assert!(lines(&p, &cheats).is_empty());
        p.sub = Sub::Player;
        assert!(lines(&p, &cheats).is_empty());
        let v = view(&p, &cheats, &cheats.vehicle_kinds());
        assert!(v.rows.is_empty());
        assert!(v.about.contains("another build"), "{}", v.about);
    }

    /// The keys move, pick, step and go back as larp's panel does.
    #[test]
    fn the_keys_move_pick_and_go_back() {
        let cheats = fake(true);
        let kinds = cheats.vehicle_kinds();
        let mut p = Panel::new();
        assert!(act_on(&mut p, &cheats, &kinds, DOWN));
        assert!(act_on(&mut p, &cheats, &kinds, CONFIRM));
        assert_eq!(p.sub, Sub::Vehicle);
        // The kind row: the motorbikes' first.
        assert!(act_on(&mut p, &cheats, &kinds, RIGHT));
        assert_eq!(p.vehicle, 3);
        assert!(act_on(&mut p, &cheats, &kinds, DOWN));
        assert!(act_on(&mut p, &cheats, &kinds, RIGHT));
        assert_eq!(p.vehicle, 4);
        assert!(act_on(&mut p, &cheats, &kinds, RIGHT));
        assert_eq!(p.vehicle, 3, "within the kind");
        assert!(act_on(&mut p, &cheats, &kinds, CONFIRM));
        assert_eq!(*cheats.asked.lock().unwrap(), [ModCheat::SpawnVehicle(3)]);
        assert_eq!(vehicle_name(&kinds, 4), tf("modmenu.vehicle.name", &[&kind_name(7), &2, &2]));
        assert!(act_on(&mut p, &cheats, &kinds, BACK));
        assert_eq!(p.sub, Sub::Main);
        assert!(!act_on(&mut p, &cheats, &kinds, BACK), "back at the main menu closes");
        // Noclip (on in the fake) is turned off by RESET; god mode (off) is not turned on.
        p.sub = Sub::Player;
        p.row[Sub::Player.index()] = 2;
        assert!(act_on(&mut p, &cheats, &kinds, RESET));
        p.row[Sub::Player.index()] = 0;
        assert!(act_on(&mut p, &cheats, &kinds, RESET));
        assert_eq!(cheats.asked.lock().unwrap()[1..], [ModCheat::Noclip(false)]);
    }

    /// The opening keys: F11 and RB with the d-pad's left by default, each
    /// can be off, and the kept names are larp's (larp's test).
    #[test]
    fn the_opening_keys_default_and_turn_off() {
        assert_eq!(KEYS[0], (0x7A, "F11"));
        assert_eq!(key_index(None), 0);
        assert_eq!(key_index(Some("f8")), 1);
        assert_eq!(KEYS[key_index(Some("off"))].0, 0);
        assert_eq!(key_index(Some("nonsense")), 0);
        assert_eq!(pad_index(None), 0);
        assert_eq!(pad_index(Some("lb_right")), 3);
        assert_eq!(CHORDS.get(pad_index(Some("off"))), None);
        assert_eq!(CHORDS[0], PAD_RB | PAD_LEFT);
        for key in &PADS[..PADS.len() - 1] {
            assert_ne!(t(key), *key, "{key} has no text");
        }
    }

    /// Every word the panel shows is in the English catalogue (and so in
    /// every other: `mudskipper_core::i18n`'s test).
    #[test]
    fn every_key_has_english_text() {
        let mut keys = vec![
            "modmenu.player.about",
            "modmenu.vehicle.about",
            "modmenu.world.about",
            "modmenu.teleport.about",
            "modmenu.kind.label",
            "modmenu.kind.about",
            "modmenu.kind.unread",
            "modmenu.kind.other",
            "modmenu.vehicle.unread",
            "modmenu.vehicle.name",
            "modmenu.slot.label",
            "modmenu.slot.about",
            "modmenu.slot.value",
            "modmenu.slot.empty",
            "modmenu.slot.saved",
            "modmenu.hint.keys",
            "modmenu.hint.pad",
            "modmenu.hint.close",
            "modmenu.not_running",
            "modmenu.nothing",
        ];
        for sub in Sub::ALL {
            keys.push(match sub {
                Sub::Main => "modmenu.main.label",
                Sub::Player => "modmenu.player.label",
                Sub::Vehicle => "modmenu.vehicle.label",
                Sub::World => "modmenu.world.label",
                Sub::Teleport => "modmenu.teleport.label",
            });
        }
        for key in keys {
            assert!(mudskipper_core::i18n::english(key).is_some(), "{key}");
        }
        for cheat in ModCheat::ALL {
            assert_ne!(about_of(cheat), "", "{cheat:?}");
            assert!(!label_of(cheat).starts_with("modmenu.") && !label_of(cheat).starts_with("cheat."), "{cheat:?}");
            assert!(!about_of(cheat).starts_with("modmenu.") && !about_of(cheat).starts_with("cheat."), "{cheat:?}");
        }
        for kind in [0, 1, 2, 5, 7, 8, 9, 10, 12, 13, 3] {
            assert!(!kind_name(kind).starts_with("modmenu."), "{kind}");
        }
    }

    #[test]
    fn dollars_have_separators() {
        assert_eq!(dollars(100_000), "$100,000");
        assert_eq!(dollars(-1_234), "-$1,234");
    }
}
