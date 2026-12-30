//! The keys and the controller chords a player can change, as lines of the engine's
//! `controls.ini`: their names, their defaults, what may be one, and what a change writes.
//! The engine reads its keys by this ([`resolve`], [`resolve_pads`]) and the launcher's Info
//! page changes them by it, so that both say the same.
//!
//! ```text
//! hotkey_menu = F10            ; the settings menu (F1 and F10)
//! hotkey_panel = F3            ; the performance panel (F3 and F9)
//! hotkey_recording = F2        ; a recording, hotkey_mark marks it (F4)
//! hotkey_specs = none          ; the PC's specs (F5); `none` leaves the key free for a mod
//! hotkey_first_person = F7
//! hotkey_mouse_capture = F6
//! hotkey_auto_center = F8
//! hotkey_on_foot = F12         ; Ctrl+F5 until set
//! hotkey_mouse_slower = [      ; the mouse's speed while it steers the camera
//! hotkey_mouse_faster = ]
//! pad_menu = View+Menu, LB+RB+View
//! pad_first_person = View+R3   ; `none` for no chord
//! ```
//!
//! Up to four keys each, with commas. Without a line everything is as it always was. A key set
//! here is taken from the hotkey that had it by default; a line without a usable key leaves the
//! default, and the menu always has a key. Mouse buttons, Shift, Ctrl, Alt, Esc and F11 are not
//! taken, nor for the menu the keys it is steered with.
//!
//! A chord is two or three buttons held together, by their Xbox or PlayStation names: a single
//! button would be lost to the game. The menu has up to two, and always one; first person has one.

use std::collections::HashMap;

use super::vk;

// ---- keys -------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Hotkey {
    Menu,
    Panel,
    Recording,
    Mark,
    Specs,
    FirstPerson,
    MouseCapture,
    AutoCenter,
    /// Ctrl+F5 until it has a key of its own.
    OnFoot,
    MouseSlower,
    MouseFaster,
}

/// A hotkey's keys, packed: 0 is none.
pub type Keys = [u8; 4];

/// In [`Hotkey`]'s order: the name in `controls.ini` and the keys without a line there.
pub const LINES: [(&str, Keys); 11] = [
    ("hotkey_menu", [vk::F10, vk::F1, 0, 0]),
    ("hotkey_panel", [vk::F9, vk::F3, 0, 0]),
    ("hotkey_recording", [vk::F2, 0, 0, 0]),
    ("hotkey_mark", [vk::F4, 0, 0, 0]),
    ("hotkey_specs", [vk::F5, 0, 0, 0]),
    ("hotkey_first_person", [vk::F7, 0, 0, 0]),
    ("hotkey_mouse_capture", [vk::F6, 0, 0, 0]),
    ("hotkey_auto_center", [vk::F8, 0, 0, 0]),
    ("hotkey_on_foot", [0; 4]),
    ("hotkey_mouse_slower", [vk::LEFT_BRACKET, 0, 0, 0]),
    ("hotkey_mouse_faster", [vk::RIGHT_BRACKET, 0, 0, 0]),
];

/// The hotkeys in [`LINES`]' order.
pub const HOTKEYS: [Hotkey; LINES.len()] = [
    Hotkey::Menu,
    Hotkey::Panel,
    Hotkey::Recording,
    Hotkey::Mark,
    Hotkey::Specs,
    Hotkey::FirstPerson,
    Hotkey::MouseCapture,
    Hotkey::AutoCenter,
    Hotkey::OnFoot,
    Hotkey::MouseSlower,
    Hotkey::MouseFaster,
];

/// What steers the menu: the arrows, Enter, Tab, Page Up and Down, Q, E, Space and F.
const STEERS: [u8; 12] = [0x25, 0x26, 0x27, 0x28, 0x0D, 0x09, 0x21, 0x22, b'Q', b'E', 0x20, b'F'];

/// Why a key cannot be a hotkey's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    Mouse,
    /// Shift, Ctrl and Alt.
    Modifier,
    Escape,
    /// F11 is the full screen's.
    FullScreen,
    /// The menu is steered with it.
    Steers,
}

/// Why `key` cannot be `hotkey`'s; none where it can.
pub fn refused(hotkey: Hotkey, key: u8) -> Option<No> {
    match key {
        0..=0x07 => Some(No::Mouse),
        0x10..=0x12 | 0xA0..=0xA5 => Some(No::Modifier),
        0x1B => Some(No::Escape),
        0x7A => Some(No::FullScreen),
        _ => (hotkey == Hotkey::Menu && STEERS.contains(&key)).then_some(No::Steers),
    }
}

/// Every hotkey's keys by a file's entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub keys: [Keys; LINES.len()],
    /// The hotkeys with a line that counts, by their bit.
    pub set: u32,
    /// The hotkeys whose line has no key that can be used: the default stays.
    pub bad: Vec<Hotkey>,
}

/// Whether `text` says that there is to be none.
fn says_none(mut names: impl Iterator<Item = impl AsRef<str>>) -> bool {
    names.all(|t| t.as_ref().eq_ignore_ascii_case("none") || t.as_ref().eq_ignore_ascii_case("unbound"))
}

/// Every hotkey's keys by the file's entries.
pub fn resolve(entries: &HashMap<String, String>) -> Found {
    let mut found = Found { keys: Default::default(), set: 0, bad: Vec::new() };
    let mut taken = Vec::new();
    // The ones with a line first, the menu before all.
    for (hotkey, (name, default)) in HOTKEYS.into_iter().zip(&LINES) {
        let i = hotkey as usize;
        if let Some(text) = entries.get(*name) {
            let names = || text.split(',').map(str::trim).filter(|t| !t.is_empty());
            let none = says_none(names());
            let mut keys: Vec<u8> = Vec::new();
            for key in names().filter_map(parse_vk) {
                if refused(hotkey, key).is_none() && !taken.contains(&key) && !keys.contains(&key) {
                    keys.push(key);
                }
            }
            keys.truncate(4);
            if !keys.is_empty() || none && hotkey != Hotkey::Menu {
                found.keys[i][..keys.len()].copy_from_slice(&keys);
                taken.append(&mut keys);
                found.set |= 1 << i;
                continue;
            }
            found.bad.push(hotkey);
        }
        if hotkey == Hotkey::Menu {
            taken.extend(default.iter().filter(|&&k| k != 0));
        }
    }
    for (i, (_, default)) in LINES.iter().enumerate() {
        if found.set & 1 << i == 0 {
            found.keys[i] = default.map(|k| if i != Hotkey::Menu as usize && taken.contains(&k) { 0 } else { k });
        }
    }
    found
}

impl Default for Found {
    /// The keys without a line.
    fn default() -> Found {
        resolve(&HashMap::new())
    }
}

/// `keys` without the empty places, as they are written.
fn list(keys: Keys) -> Vec<u8> {
    keys.into_iter().filter(|&k| k != 0).collect()
}

/// `keys` as the line in `controls.ini` has them.
fn line_of(keys: &[u8]) -> String {
    if keys.is_empty() { "none".to_owned() } else { keys.iter().map(|&k| vk_name(k)).collect::<Vec<_>>().join(", ") }
}

/// What a change writes: each line's name, and its value or none where the line goes.
pub type Edits = Vec<(&'static str, Option<String>)>;

/// A key given to a hotkey: what is written, and who had it before (with whether it has none
/// now).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change<Who> {
    pub edits: Edits,
    pub from: Vec<(Who, bool)>,
}

/// Why a key is not given to a hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Key(No),
    /// It is the settings menu's only one, and the menu always has one.
    MenusLast,
}

impl Found {
    pub fn is_set(&self, hotkey: Hotkey) -> bool {
        self.set & 1 << hotkey as u32 != 0
    }

    /// `hotkey`'s keys as they are shown: in the line's order, the defaults F1 before F10.
    pub fn shown(&self, hotkey: Hotkey) -> Vec<u8> {
        let mut keys = list(self.keys[hotkey as usize]);
        if !self.is_set(hotkey) {
            keys.sort_unstable();
        }
        keys
    }

    /// Whether `hotkey` has other keys than its default ones.
    pub fn changed(&self, hotkey: Hotkey) -> bool {
        let sorted = |keys: Keys| {
            let mut keys = list(keys);
            keys.sort_unstable();
            keys
        };
        sorted(self.keys[hotkey as usize]) != sorted(LINES[hotkey as usize].1)
    }

    /// Takes `key` from every hotkey but `but`; `all`: with a line also where the default gives
    /// way by itself (for a key that goes to somebody the file does not know).
    pub fn without(&self, key: u8, but: Option<Hotkey>, all: bool) -> Result<Change<Hotkey>, Refusal> {
        let mut change = Change { edits: Vec::new(), from: Vec::new() };
        for other in HOTKEYS.into_iter().filter(|&h| Some(h) != but) {
            let mut rest = self.shown(other);
            if !rest.contains(&key) {
                continue;
            }
            rest.retain(|&k| k != key);
            if rest.is_empty() && other == Hotkey::Menu {
                return Err(Refusal::MenusLast);
            }
            if all || other == Hotkey::Menu || self.is_set(other) {
                change.edits.push((LINES[other as usize].0, Some(line_of(&rest))));
            }
            change.from.push((other, rest.is_empty()));
        }
        Ok(change)
    }

    /// `key` as the `at`th of [`Found::shown`]'s keys of `hotkey` (one more where there is none
    /// there). Whoever had the key loses it.
    pub fn rebind(&self, hotkey: Hotkey, at: usize, key: u8) -> Result<Change<Hotkey>, Refusal> {
        if let Some(no) = refused(hotkey, key) {
            return Err(Refusal::Key(no));
        }
        let before = self.shown(hotkey);
        if before.get(at) == Some(&key) {
            return Ok(Change { edits: Vec::new(), from: Vec::new() });
        }
        let mut keys: Vec<u8> = before.iter().enumerate().filter(|&(n, &k)| n == at || k != key).map(|(n, &k)| if n == at { key } else { k }).collect();
        if at >= before.len() {
            keys.push(key);
        }
        let mut change = self.without(key, Some(hotkey), false)?;
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        let mut default = list(LINES[hotkey as usize].1);
        default.sort_unstable();
        // (The default again: no line, as if it had never been changed.)
        let value = (sorted != default).then(|| line_of(&keys));
        if value.is_some() || self.is_set(hotkey) {
            change.edits.insert(0, (LINES[hotkey as usize].0, value));
        }
        Ok(change)
    }

    /// `hotkey` as it always was: its line goes, and whoever has one of its default keys gives
    /// it back.
    pub fn reset(&self, hotkey: Hotkey) -> Edits {
        let mut default = list(LINES[hotkey as usize].1);
        // (Were they all the menu had, it goes back to its own too, and those are given back.)
        if self.shown(Hotkey::Menu).iter().all(|k| default.contains(k)) {
            default.extend(list(LINES[Hotkey::Menu as usize].1));
        }
        let mut edits: Edits = vec![(LINES[hotkey as usize].0, None)];
        for other in HOTKEYS.into_iter().filter(|&h| h != hotkey && self.is_set(h)) {
            let have = self.shown(other);
            let rest: Vec<u8> = have.iter().copied().filter(|k| !default.contains(k)).collect();
            if rest.len() < have.len() {
                edits.push((LINES[other as usize].0, (!rest.is_empty()).then(|| line_of(&rest))));
            }
        }
        edits
    }
}

// ---- controller chords --------------------------------------------------

/// A pad's buttons, with the engine's bits (the title's own input interface has these).
pub mod pad {
    pub const MENU: u32 = 0x1;
    pub const VIEW: u32 = 0x2;
    pub const A: u32 = 0x4;
    pub const B: u32 = 0x8;
    pub const X: u32 = 0x10;
    pub const Y: u32 = 0x20;
    pub const UP: u32 = 0x40;
    pub const DOWN: u32 = 0x80;
    pub const LEFT: u32 = 0x100;
    pub const RIGHT: u32 = 0x200;
    pub const LB: u32 = 0x400;
    pub const RB: u32 = 0x800;
    pub const L3: u32 = 0x1000;
    pub const R3: u32 = 0x2000;
}

/// A button: its bit, its name in the file (Xbox, then PlayStation), how the two are shown, and
/// the other names taken. In the order a chord is written.
struct Button {
    bit: u32,
    names: [&'static str; 2],
    shown: [&'static str; 2],
    also: &'static [&'static str],
}

const fn button(bit: u32, xbox: &'static str, playstation: &'static str, also: &'static [&'static str]) -> Button {
    Button { bit, names: [xbox, playstation], shown: [xbox, playstation], also }
}

/// (The triggers are no buttons: how far one is pulled is the game's own matter.)
const BUTTONS: [Button; 14] = [
    button(pad::LB, "LB", "L1", &[]),
    button(pad::RB, "RB", "R1", &[]),
    button(pad::VIEW, "View", "Create", &["Share", "Back", "Select"]),
    button(pad::MENU, "Menu", "Options", &["Start"]),
    button(pad::L3, "L3", "L3", &["LS", "LeftStick"]),
    button(pad::R3, "R3", "R3", &["RS", "RightStick"]),
    Button { shown: ["A", "\u{d7}"], ..button(pad::A, "A", "Cross", &[]) },
    Button { shown: ["B", "\u{25cb}"], ..button(pad::B, "B", "Circle", &[]) },
    Button { shown: ["X", "\u{25a1}"], ..button(pad::X, "X", "Square", &[]) },
    Button { shown: ["Y", "\u{25b3}"], ..button(pad::Y, "Y", "Triangle", &[]) },
    button(pad::UP, "DpadUp", "DpadUp", &["Up"]),
    button(pad::DOWN, "DpadDown", "DpadDown", &["Down"]),
    button(pad::LEFT, "DpadLeft", "DpadLeft", &["Left"]),
    button(pad::RIGHT, "DpadRight", "DpadRight", &["Right"]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum PadAction {
    Menu,
    FirstPerson,
}

/// An action's chords: 0 is none.
pub type Chords = [u32; 2];

/// In [`PadAction`]'s order: the name in `controls.ini` and the chords without a line there.
pub const PAD_LINES: [(&str, Chords); 2] = [
    ("pad_menu", [pad::VIEW | pad::MENU, pad::LB | pad::RB | pad::VIEW]),
    ("pad_first_person", [pad::VIEW | pad::R3, 0]),
];
const PAD_ACTIONS: [PadAction; 2] = [PadAction::Menu, PadAction::FirstPerson];

impl PadAction {
    /// How many chords it may have.
    const fn most(self) -> usize {
        match self {
            PadAction::Menu => 2,
            PadAction::FirstPerson => 1,
        }
    }
}

/// Whether `chord` is two or three buttons.
fn is_chord(chord: u32) -> bool {
    (2..=3).contains(&chord.count_ones())
}

/// Whether pressing one of two chords is pressing the other too.
pub fn clash(a: u32, b: u32) -> bool {
    a != 0 && b != 0 && (a & b == a || a & b == b)
}

/// The chord written as `text` ("View+Menu", "L1 + R1 + Create").
fn parse_chord(text: &str) -> Option<u32> {
    let mut chord = 0;
    for name in text.split('+') {
        let name: String = name.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).collect();
        let button = BUTTONS.iter().find(|b| b.names.iter().chain(b.also).any(|n| n.eq_ignore_ascii_case(&name)))?;
        chord |= button.bit;
    }
    is_chord(chord).then_some(chord)
}

/// `chord` as the file has it, in Xbox names.
pub fn chord_name(chord: u32) -> String {
    BUTTONS.iter().filter(|b| chord & b.bit != 0).map(|b| b.names[0]).collect::<Vec<_>>().join("+")
}

/// `chord` for a player with an Xbox controller or a PlayStation one: "View + Menu",
/// "Create + Options". The d-pad's four in `ways`: up, down, left and right.
pub fn chord_shown(chord: u32, playstation: bool, ways: [&str; 4]) -> String {
    let name = |b: &Button| match b.bit {
        pad::UP => ways[0],
        pad::DOWN => ways[1],
        pad::LEFT => ways[2],
        pad::RIGHT => ways[3],
        _ => b.shown[usize::from(playstation)],
    };
    BUTTONS.iter().filter(|b| chord & b.bit != 0).map(name).collect::<Vec<_>>().join(" + ")
}

/// Both actions' chords by a file's entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PadFound {
    pub chords: [Chords; PAD_LINES.len()],
    /// The actions with a line that counts, by their bit.
    pub set: u32,
    pub bad: Vec<PadAction>,
}

/// Both actions' chords by the file's entries, the menu's first.
pub fn resolve_pads(entries: &HashMap<String, String>) -> PadFound {
    let mut found = PadFound { chords: [[0; 2]; PAD_LINES.len()], set: 0, bad: Vec::new() };
    let mut taken: Vec<u32> = Vec::new();
    for (action, (name, default)) in PAD_ACTIONS.into_iter().zip(PAD_LINES) {
        let i = action as usize;
        let free = |chord: u32, taken: &[u32]| !taken.iter().any(|&t| clash(chord, t));
        let line = entries.get(name).and_then(|text| {
            let names = || text.split(',').map(str::trim).filter(|t| !t.is_empty());
            let mut chords: Vec<u32> = Vec::new();
            for chord in names().filter_map(parse_chord) {
                if chords.len() < action.most() && free(chord, &taken) && free(chord, &chords) {
                    chords.push(chord);
                }
            }
            let counts = !chords.is_empty() || says_none(names()) && action != PadAction::Menu;
            if !counts {
                found.bad.push(action);
            }
            counts.then_some(chords)
        });
        let chords = match line {
            Some(chords) => {
                found.set |= 1 << i;
                chords
            }
            None => default.into_iter().filter(|&c| c != 0 && free(c, &taken)).collect(),
        };
        found.chords[i][..chords.len()].copy_from_slice(&chords);
        taken.extend(chords);
    }
    found
}

impl Default for PadFound {
    /// The chords without a line.
    fn default() -> PadFound {
        resolve_pads(&HashMap::new())
    }
}

/// Why buttons are not given to an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadRefusal {
    TooFew,
    TooMany,
    /// They are the settings menu's only ones, and the menu always has a chord.
    MenusLast,
}

impl PadFound {
    pub fn is_set(&self, action: PadAction) -> bool {
        self.set & 1 << action as u32 != 0
    }

    pub fn shown(&self, action: PadAction) -> Vec<u32> {
        self.chords[action as usize].into_iter().filter(|&c| c != 0).collect()
    }

    pub fn changed(&self, action: PadAction) -> bool {
        self.chords[action as usize] != PAD_LINES[action as usize].1
    }

    /// Whether one of `action`'s chords is held among `buttons`.
    pub fn pressed(&self, action: PadAction, buttons: u32) -> bool {
        self.chords[action as usize].iter().any(|&c| c != 0 && buttons & c == c)
    }

    /// `chord` as the `at`th of `action`'s chords; the other action loses one that is, or is in,
    /// the same.
    pub fn rebind(&self, action: PadAction, at: usize, chord: u32) -> Result<Change<PadAction>, PadRefusal> {
        if chord.count_ones() < 2 {
            return Err(PadRefusal::TooFew);
        }
        if !is_chord(chord) {
            return Err(PadRefusal::TooMany);
        }
        let mut change = Change { edits: Vec::new(), from: Vec::new() };
        let before = self.shown(action);
        if before.get(at) == Some(&chord) {
            return Ok(change);
        }
        let mut chords: Vec<u32> = before.iter().enumerate().map(|(n, &c)| if n == at { chord } else { c }).collect();
        if at >= before.len() {
            chords.push(chord);
        }
        chords.retain(|&c| c == chord || !clash(c, chord));
        chords.truncate(action.most());
        for other in PAD_ACTIONS.into_iter().filter(|&a| a != action) {
            let mut rest = self.shown(other);
            let had = rest.len();
            rest.retain(|&c| !clash(c, chord));
            if rest.len() == had {
                continue;
            }
            if rest.is_empty() && other == PadAction::Menu {
                return Err(PadRefusal::MenusLast);
            }
            if other == PadAction::Menu || self.is_set(other) {
                change.edits.push((PAD_LINES[other as usize].0, Some(chords_line(&rest))));
            }
            change.from.push((other, rest.is_empty()));
        }
        let (name, default) = PAD_LINES[action as usize];
        let default: Vec<u32> = default.into_iter().filter(|&c| c != 0).collect();
        let value = (chords != default).then(|| chords_line(&chords));
        if value.is_some() || self.is_set(action) {
            change.edits.insert(0, (name, value));
        }
        Ok(change)
    }

    /// `action` as it always was; the other one goes back too where it is in the way.
    pub fn reset(&self, action: PadAction) -> Edits {
        let (name, default) = PAD_LINES[action as usize];
        let mut edits: Edits = vec![(name, None)];
        for other in PAD_ACTIONS.into_iter().filter(|&a| a != action && self.is_set(a)) {
            let have = self.shown(other);
            let rest: Vec<u32> = have.iter().copied().filter(|&c| !default.iter().any(|&d| clash(c, d))).collect();
            if rest.len() < have.len() {
                edits.push((PAD_LINES[other as usize].0, (!rest.is_empty()).then(|| chords_line(&rest))));
            }
        }
        edits
    }
}

fn chords_line(chords: &[u32]) -> String {
    if chords.is_empty() { "none".to_owned() } else { chords.iter().map(|&c| chord_name(c)).collect::<Vec<_>>().join(", ") }
}

// ---- the file -------------------------------------------------------------

/// The entries of a `controls.ini`: its names in small letters, each with its value.
pub fn entries(text: &str) -> HashMap<String, String> {
    let mut custom = HashMap::new();
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        if let Some((key, val)) = entry(line)
            && !val.is_empty()
        {
            custom.insert(key, val.to_owned());
        }
    }
    custom
}

/// A line's name in small letters and its value, without a comment behind it.
fn entry(line: &str) -> Option<(String, &str)> {
    let t = line.split([';', '#']).next().unwrap_or("").trim();
    if t.starts_with('[') {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    let key = k.trim().trim_start_matches('\u{FEFF}').trim().to_ascii_lowercase();
    (!key.is_empty()).then_some((key, v.trim()))
}

/// The bytes of a `controls.ini` with `edits` made: only their lines change. What is written by
/// hand around them stays byte for byte, in whatever the file is written (UTF-8, a code page, or
/// UTF-16 with its mark).
pub fn edit_file(bytes: &[u8], edits: &Edits) -> Vec<u8> {
    let wide = |rest: &[u8], big: bool| -> Vec<u8> {
        let unit = |c: &[u8]| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) };
        let units: Vec<u16> = rest.chunks_exact(2).map(unit).collect();
        let text = edit(&String::from_utf16_lossy(&units), edits);
        let bytes = |u: u16| if big { u.to_be_bytes() } else { u.to_le_bytes() };
        bytes_of_mark(big).into_iter().chain(text.encode_utf16().flat_map(bytes)).collect()
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => edit(text, edits).into_bytes(),
            // (A code page: each byte a letter of its own, there and back. The edits are ASCII.)
            Err(_) => edit(&bytes.iter().map(|&b| char::from(b)).collect::<String>(), edits).chars().map(|c| c as u8).collect(),
        },
    }
}

const fn bytes_of_mark(big: bool) -> [u8; 2] {
    if big { [0xFE, 0xFF] } else { [0xFF, 0xFE] }
}

/// `text` with `edits` made. A name that stands there more than once stands there once after it;
/// a comment behind a value stays.
fn edit(text: &str, edits: &Edits) -> String {
    let eol = if text.contains("\r\n") || !text.contains('\n') { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + 64);
    let mut done = vec![false; edits.len()];
    for line in text.split_inclusive('\n') {
        let n = entry(line).and_then(|(key, _)| edits.iter().position(|(name, _)| name.eq_ignore_ascii_case(&key)));
        let Some(n) = n else {
            out.push_str(line);
            continue;
        };
        if line.starts_with('\u{FEFF}') {
            out.push('\u{FEFF}');
        }
        let body = line.trim_end_matches(['\r', '\n']);
        let end = &line[body.len()..];
        let comment = body.find([';', '#']).map(|at| &body[at..]);
        let value = edits[n].1.as_ref().filter(|_| !std::mem::replace(&mut done[n], true));
        match (value, comment) {
            (Some(value), Some(comment)) => out.push_str(&format!("{} = {value} {comment}{end}", edits[n].0)),
            (Some(value), None) => out.push_str(&format!("{} = {value}{end}", edits[n].0)),
            (None, Some(comment)) => out.push_str(&format!("{comment}{end}")),
            (None, None) => {}
        }
    }
    for (n, (name, value)) in edits.iter().enumerate() {
        if let (Some(value), false) = (value, done[n]) {
            if !out.is_empty() && !out.ends_with('\n') && out != "\u{FEFF}" {
                out.push_str(eol);
            }
            out.push_str(&format!("{name} = {value}{eol}"));
        }
    }
    out
}

// ---- names ------------------------------------------------------------------

/// The key a name in `controls.ini` or `settings.ini` stands for.
pub fn parse_vk(name: &str) -> Option<u8> {
    let s = name.trim().to_ascii_uppercase();
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b);
        }
    }
    // Two `if`s in one (clippy's own fix, the same behaviour; 2026-12-08).
    if let Some(hex) = s.strip_prefix("0X")
        && let Ok(v) = u8::from_str_radix(hex, 16) {
            return Some(v);
        }
    match s.as_str() {
        "MOUSE1" | "LMB" | "LEFTMOUSE" => Some(0x01),
        "MOUSE2" | "RMB" | "RIGHTMOUSE" => Some(0x02),
        "MOUSE3" | "MMB" => Some(0x04),
        "MOUSE4" | "MB4" | "XBUTTON1" => Some(0x05),
        "MOUSE5" | "MB5" | "XBUTTON2" => Some(0x06),
        "SPACE" | "SPACEBAR" => Some(0x20),
        "SHIFT" => Some(0x10),
        "LSHIFT" | "LEFT_SHIFT" | "LEFTSHIFT" => Some(0xA0),
        "RSHIFT" | "RIGHT_SHIFT" | "RIGHTSHIFT" => Some(0xA1),
        "CTRL" | "CNTRL" | "CONTROL" => Some(0x11),
        "LCTRL" | "LCONTROL" | "LEFT_CTRL" | "LEFTCTRL" => Some(0xA2),
        "RCTRL" | "RCONTROL" | "RIGHT_CTRL" | "RIGHTCTRL" => Some(0xA3),
        "ALT" | "MENU" => Some(0x12),
        "LALT" | "LMENU" | "LEFT_ALT" | "LEFTALT" => Some(0xA4),
        "RALT" | "RMENU" | "RIGHT_ALT" | "RIGHTALT" => Some(0xA5),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" | "BKSP" | "BACK" => Some(0x08),
        "UP" | "ARROW_UP" => Some(0x26),
        "DOWN" | "ARROW_DOWN" => Some(0x28),
        "LEFT" | "ARROW_LEFT" => Some(0x25),
        "RIGHT" | "ARROW_RIGHT" => Some(0x27),
        "CAPSLOCK" | "CAPS" => Some(0x14),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "NUM0" | "NUMPAD0" => Some(0x60),
        "NUM1" | "NUMPAD1" => Some(0x61),
        "NUM2" | "NUMPAD2" => Some(0x62),
        "NUM3" | "NUMPAD3" => Some(0x63),
        "NUM4" | "NUMPAD4" => Some(0x64),
        "NUM5" | "NUMPAD5" => Some(0x65),
        "NUM6" | "NUMPAD6" => Some(0x66),
        "NUM7" | "NUMPAD7" => Some(0x67),
        "NUM8" | "NUMPAD8" => Some(0x68),
        "NUM9" | "NUMPAD9" => Some(0x69),
        "NUMMULTIPLY" | "NUMPADMULTIPLY" | "NUM*" => Some(0x6A),
        "NUMADD" | "NUMPADADD" | "NUMPLUS" | "NUM+" => Some(0x6B),
        "NUMSUBTRACT" | "NUMPADSUBTRACT" | "NUMMINUS" | "NUM-" => Some(0x6D),
        "NUMDECIMAL" | "NUMPADDECIMAL" | "NUM." => Some(0x6E),
        "NUMDIVIDE" | "NUMPADDIVIDE" | "NUM/" => Some(0x6F),
        "MINUS" | "-" => Some(0xBD),
        "EQUALS" | "PLUS" | "=" => Some(0xBB),
        "COMMA" | "," => Some(0xBC),
        "PERIOD" | "DOT" | "." => Some(0xBE),
        "SLASH" | "/" => Some(0xBF),
        "SEMICOLON" | ";" => Some(0xBA),
        "LBRACKET" | "[" => Some(0xDB),
        "RBRACKET" | "]" => Some(0xDD),
        "BACKSLASH" | "\\" => Some(0xDC),
        "GRAVE" | "TILDE" | "`" => Some(0xC0),
        "QUOTE" | "'" => Some(0xDE),
        _ => None,
    }
}

/// A key's name as `controls.ini` has it.
pub fn vk_name(vk: u8) -> String {
    if vk.is_ascii_uppercase() || vk.is_ascii_digit() {
        return (vk as char).to_string();
    }
    match vk {
        0x01 => "Mouse1".to_owned(),
        0x02 => "Mouse2".to_owned(),
        0x04 => "Mouse3".to_owned(),
        0x05 => "Mouse4".to_owned(),
        0x06 => "Mouse5".to_owned(),
        0x20 => "Space".to_owned(),
        0x10 => "Shift".to_owned(),
        0xA0 => "LShift".to_owned(),
        0xA1 => "RShift".to_owned(),
        0x11 => "Ctrl".to_owned(),
        0xA2 => "LCtrl".to_owned(),
        0xA3 => "RCtrl".to_owned(),
        0x12 => "Alt".to_owned(),
        0xA4 => "LAlt".to_owned(),
        0xA5 => "RAlt".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x1B => "Esc".to_owned(),
        0x08 => "Backspace".to_owned(),
        0x26 => "Up".to_owned(),
        0x28 => "Down".to_owned(),
        0x25 => "Left".to_owned(),
        0x27 => "Right".to_owned(),
        0x14 => "CapsLock".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x24 => "Home".to_owned(),
        0x23 => "End".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "NumMultiply".to_owned(),
        0x6B => "NumAdd".to_owned(),
        0x6D => "NumSubtract".to_owned(),
        0x6E => "NumDecimal".to_owned(),
        0x6F => "NumDivide".to_owned(),
        0xBD => "Minus".to_owned(),
        0xBB => "Equals".to_owned(),
        0xBC => "Comma".to_owned(),
        0xBE => "Period".to_owned(),
        0xBF => "Slash".to_owned(),
        0xBA => "Semicolon".to_owned(),
        0xDB => "LBracket".to_owned(),
        0xDD => "RBracket".to_owned(),
        0xDC => "Backslash".to_owned(),
        0xC0 => "Grave".to_owned(),
        0xDE => "Quote".to_owned(),
        other => format!("0x{other:02X}"),
    }
}

/// Whether `key` has a name of its own in the file, and not its number alone.
pub fn has_name(key: u8) -> bool {
    !vk_name(key).starts_with("0x")
}

/// A key as a player reads it on its cap: "[", "Num 4", "Page Up".
pub fn cap(key: u8) -> String {
    match key {
        0x21 => "Page Up".to_owned(),
        0x22 => "Page Down".to_owned(),
        0x14 => "Caps Lock".to_owned(),
        0x60..=0x69 => format!("Num {}", key - 0x60),
        0x6A => "Num *".to_owned(),
        0x6B => "Num +".to_owned(),
        0x6D => "Num -".to_owned(),
        0x6E => "Num .".to_owned(),
        0x6F => "Num /".to_owned(),
        0xBD => "-".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xBA => ";".to_owned(),
        0xDB => "[".to_owned(),
        0xDD => "]".to_owned(),
        0xDC => "\\".to_owned(),
        0xC0 => "`".to_owned(),
        0xDE => "'".to_owned(),
        _ => vk_name(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Found {
        resolve(&entries(text))
    }

    fn pads(text: &str) -> PadFound {
        resolve_pads(&entries(text))
    }

    /// `text` with `edits` made, read again.
    fn after(text: &str, edits: &Edits) -> String {
        String::from_utf8(edit_file(text.as_bytes(), edits)).unwrap()
    }

    /// What holds whatever was changed: the menu has a key, and no key is two hotkeys'.
    fn sound(found: &Found) {
        assert!(!found.shown(Hotkey::Menu).is_empty(), "{found:?}");
        let mut all: Vec<u8> = HOTKEYS.iter().flat_map(|&h| found.shown(h)).collect();
        let many = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), many, "{found:?}");
    }

    #[test]
    fn the_keys_that_cannot_be_a_hotkeys() {
        for (key, why) in [
            (0x01, No::Mouse),
            (0x05, No::Mouse),
            (0x10, No::Modifier),
            (0xA2, No::Modifier),
            (0xA5, No::Modifier),
            (0x1B, No::Escape),
            (0x7A, No::FullScreen),
        ] {
            for hotkey in HOTKEYS {
                assert_eq!(refused(hotkey, key), Some(why), "{key:#x}");
                assert_eq!(Found::default().rebind(hotkey, 0, key), Err(Refusal::Key(why)));
            }
        }
        for key in STEERS {
            assert_eq!(refused(Hotkey::Menu, key), Some(No::Steers));
            assert_eq!(refused(Hotkey::Panel, key), None);
        }
        for (_, keys) in LINES {
            assert!(list(keys).iter().all(|&k| HOTKEYS.iter().all(|&h| refused(h, k).is_none())));
        }
    }

    #[test]
    fn every_name_is_read_back() {
        for key in 0..=255u8 {
            assert_eq!(parse_vk(&vk_name(key)), Some(key), "{key:#x}");
            assert!(!vk_name(key).contains([',', ';', '#', '=']), "{key:#x}: its name breaks no line");
        }
        assert!(has_name(0x2D) && !has_name(0x13));
        assert_eq!((cap(0xDB), cap(0x64), cap(vk::F1)), ("[".into(), "Num 4".into(), "F1".into()));
    }

    #[test]
    fn one_key_of_two_changes_alone() {
        let found = Found::default();
        assert_eq!(found.shown(Hotkey::Menu), [vk::F1, vk::F10]);
        assert_eq!(found.shown(Hotkey::Panel), [vk::F3, vk::F9]);
        assert!(HOTKEYS.iter().all(|&h| !found.changed(h)));
        let change = found.rebind(Hotkey::Menu, 0, 0x24).unwrap();
        assert_eq!(change, Change { edits: vec![("hotkey_menu", Some("Home, F10".into()))], from: vec![] });
        let found = of(&after("", &change.edits));
        assert_eq!(found.shown(Hotkey::Menu), [0x24, vk::F10]);
        assert!(found.changed(Hotkey::Menu) && !found.changed(Hotkey::Panel));
        // The same key again changes nothing; its other key at this place leaves one.
        assert_eq!(found.rebind(Hotkey::Menu, 0, 0x24).unwrap().edits, []);
        assert_eq!(found.rebind(Hotkey::Menu, 0, vk::F10).unwrap().edits, [("hotkey_menu", Some("F10".into()))]);
        // Back to the default by hand: no line.
        assert_eq!(found.rebind(Hotkey::Menu, 0, vk::F1).unwrap().edits, [("hotkey_menu", None)]);
    }

    #[test]
    fn a_key_somebody_has_moves_over() {
        // F2 to the panel in F9's place: the recording has none, by its default giving way.
        let change = Found::default().rebind(Hotkey::Panel, 1, vk::F2).unwrap();
        assert_eq!(change.edits, [("hotkey_panel", Some("F3, F2".into()))]);
        assert_eq!(change.from, [(Hotkey::Recording, true)]);
        let text = after("", &change.edits);
        let found = of(&text);
        assert!(found.shown(Hotkey::Recording).is_empty() && found.changed(Hotkey::Recording));
        // The recording takes F1 at its empty place: the menu keeps F10, by a line of its own.
        let change = found.rebind(Hotkey::Recording, 0, vk::F1).unwrap();
        assert_eq!(change.edits, [("hotkey_recording", Some("F1".into())), ("hotkey_menu", Some("F10".into()))]);
        assert_eq!(change.from, [(Hotkey::Menu, false)]);
        let text = after(&text, &change.edits);
        let found = of(&text);
        assert_eq!((found.shown(Hotkey::Recording), found.shown(Hotkey::Menu)), (vec![vk::F1], vec![vk::F10]));
        // Its last one stays.
        assert_eq!(found.rebind(Hotkey::Specs, 0, vk::F10), Err(Refusal::MenusLast));
        assert_eq!(found.without(vk::F10, None, true), Err(Refusal::MenusLast));
        // The menu's reset takes F1 back, and the recording is its default again as far as that is free.
        let found = of(&after(&text, &found.reset(Hotkey::Menu)));
        assert_eq!(found.shown(Hotkey::Menu), [vk::F1, vk::F10]);
        assert!(found.shown(Hotkey::Recording).is_empty(), "F2 is still the panel's");
        // A key for somebody outside of the file is taken with a line.
        let change = Found::default().without(vk::F5, None, true).unwrap();
        assert_eq!(change.edits, [("hotkey_specs", Some("none".into()))]);
    }

    #[test]
    fn whatever_is_changed_the_menu_has_a_key_and_no_key_has_two_uses() {
        let mut text = "; mine\nhotkey_panel = F4, P\nhotkey_menu = F2\n".to_owned();
        // (A plain sequence that goes everywhere.)
        let mut n: usize = 7;
        for _ in 0..600 {
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            let (hotkey, at) = (HOTKEYS[n / 7 % HOTKEYS.len()], n / 91 % 3);
            let key = [vk::F1, vk::F2, vk::F3, vk::F4, vk::F7, vk::F9, vk::F10, b'P', 0xDB][n / 1013 % 9];
            let found = of(&text);
            if (n / 17).is_multiple_of(6) {
                text = after(&text, &found.reset(hotkey));
                let found = of(&text);
                sound(&found);
                assert!(!found.changed(hotkey), "{hotkey:?} reset: {text}");
            } else if let Ok(change) = found.rebind(hotkey, at, key) {
                text = after(&text, &change.edits);
                let now = of(&text);
                sound(&now);
                assert!(now.shown(hotkey).contains(&key), "{hotkey:?} {key:#x}: {text}");
                assert!(now.bad.is_empty(), "{text}");
                for (from, none) in change.from {
                    assert_eq!(now.shown(from).is_empty(), none, "{from:?}: {text}");
                }
            }
            assert!(text.starts_with("; mine\n"));
        }
    }

    #[test]
    fn a_chord_is_read_in_both_makers_names() {
        for (text, chord) in [
            ("View+Menu", pad::VIEW | pad::MENU),
            ("create + options", pad::VIEW | pad::MENU),
            ("Share+Start", pad::VIEW | pad::MENU),
            ("L1+R1+Create", pad::LB | pad::RB | pad::VIEW),
            ("LB + RB + View", pad::LB | pad::RB | pad::VIEW),
            ("R3+L3", pad::L3 | pad::R3),
            ("RB+D-pad left", pad::RB | pad::LEFT),
            ("Cross+Triangle", pad::A | pad::Y),
        ] {
            assert_eq!(parse_chord(text), Some(chord), "{text}");
            assert_eq!(parse_chord(&chord_name(chord)), Some(chord), "{text}: written and read again");
        }
        // One button, the same twice, four, a trigger, nothing.
        for text in ["View", "View+View", "View+Create", "A+B+X+Y", "LT+RT", "View+", "", "+"] {
            assert_eq!(parse_chord(text), None, "{text}");
        }
        let ways = ["up", "down", "left", "right"];
        assert_eq!(chord_shown(pad::RB | pad::LEFT, true, ways), "R1 + left");
        assert_eq!(chord_shown(pad::VIEW | pad::LB | pad::RB, false, ways), "LB + RB + View");
        assert_eq!(chord_shown(pad::VIEW | pad::R3, true, ways), "Create + R3");
    }

    #[test]
    fn the_chords_without_a_line_are_the_ones_there_always_were() {
        let found = pads("jump = B\n");
        assert_eq!((found.chords, found.set), (PAD_LINES.map(|(_, c)| c), 0));
        assert!(found.pressed(PadAction::Menu, pad::VIEW | pad::MENU | pad::A));
        assert!(found.pressed(PadAction::Menu, pad::VIEW | pad::LB | pad::RB));
        assert!(!found.pressed(PadAction::Menu, pad::LB | pad::RB));
        assert!(found.pressed(PadAction::FirstPerson, pad::VIEW | pad::R3));
        assert!(!pads("pad_first_person = none\n").pressed(PadAction::FirstPerson, 0), "none is never held");
    }

    #[test]
    fn the_menu_always_has_a_chord() {
        for text in ["none", "View", "nonsense", "View+LT", "A+B+X+Y"] {
            let found = pads(&format!("pad_menu = {text}\n"));
            assert_eq!((found.chords[0], found.set), (PAD_LINES[0].1, 0), "{text}");
            assert_eq!(found.bad, [PadAction::Menu], "{text}");
        }
        // Two at most; one inside another is the same press.
        let found = pads("pad_menu = L3+R3, A+B, X+Y\n");
        assert_eq!(found.shown(PadAction::Menu), [pad::L3 | pad::R3, pad::A | pad::B]);
        assert_eq!(pads("pad_menu = L3+R3, L3+R3+A\n").shown(PadAction::Menu), [pad::L3 | pad::R3]);
        // Nobody takes the menu's; the default of first person gives way to the menu's line.
        assert_eq!(pads("pad_first_person = Create+Options\n").chords, PAD_LINES.map(|(_, c)| c));
        let found = pads("pad_menu = View+R3\n");
        assert_eq!(found.shown(PadAction::FirstPerson), [0u32; 0]);
        assert!(pads("pad_first_person = none\n").changed(PadAction::FirstPerson));
    }

    #[test]
    fn a_chord_changes_moves_over_and_comes_back() {
        use PadAction::{FirstPerson, Menu};
        let found = PadFound::default();
        assert_eq!(found.rebind(Menu, 0, pad::VIEW), Err(PadRefusal::TooFew));
        assert_eq!(found.rebind(Menu, 0, pad::A | pad::B | pad::X | pad::Y), Err(PadRefusal::TooMany));
        assert_eq!(found.rebind(Menu, 0, pad::VIEW | pad::MENU).unwrap().edits, []);
        let change = found.rebind(Menu, 1, pad::L3 | pad::R3).unwrap();
        assert_eq!(change.edits, [("pad_menu", Some("View+Menu, L3+R3".into()))]);
        // First person's own: it has none then.
        let change = found.rebind(Menu, 0, pad::VIEW | pad::R3).unwrap();
        assert_eq!(change.from, [(FirstPerson, true)]);
        let text = after("", &change.edits);
        let now = pads(&text);
        assert!(now.shown(FirstPerson).is_empty() && now.shown(Menu).len() == 2);
        // One of the menu's two, and then its last.
        let change = now.rebind(FirstPerson, 0, pad::VIEW | pad::R3).unwrap();
        assert_eq!(change.edits, [("pad_menu", Some("LB+RB+View".into()))], "first person has its default again");
        assert_eq!(change.from, [(Menu, false)]);
        let now = pads(&after(&text, &change.edits));
        assert_eq!(now.shown(FirstPerson), [pad::VIEW | pad::R3]);
        assert_eq!(now.rebind(FirstPerson, 0, pad::LB | pad::RB), Err(PadRefusal::MenusLast), "part of the menu's last");
        // Reset: the lines go.
        let text = "pad_menu = L3+R3\npad_first_person = View+Menu\n";
        assert_eq!(pads(text).shown(FirstPerson), [pad::VIEW | pad::MENU]);
        let text = after(text, &pads(text).reset(Menu));
        assert_eq!((text.as_str(), pads(&text)), ("", PadFound::default()));
    }

    #[test]
    fn only_the_lines_concerned_change() {
        let file = "\u{FEFF}; my keys\r\n\r\nprofile = modern\n[section]\r\n  hotkey_panel=F3 ; both\r\nsprint = SPACE\r\nfoo bar\r\nHOTKEY_PANEL = F9\r\nlast = 1";
        let edits: Edits = vec![("hotkey_panel", Some("P".into())), ("hotkey_menu", Some("Home".into())), ("hotkey_mark", None)];
        assert_eq!(
            after(file, &edits),
            "\u{FEFF}; my keys\r\n\r\nprofile = modern\n[section]\r\nhotkey_panel = P ; both\r\nsprint = SPACE\r\nfoo bar\r\nlast = 1\r\nhotkey_menu = Home\r\n"
        );
        // And back: what is left is the player's.
        let back = after(&after(file, &edits), &vec![("hotkey_panel", None), ("hotkey_menu", None)]);
        assert_eq!(back, "\u{FEFF}; my keys\r\n\r\nprofile = modern\n[section]\r\n; both\r\nsprint = SPACE\r\nfoo bar\r\nlast = 1\r\n");
        assert_eq!(after("a = 1\n", &vec![("pad_menu", Some("L3+R3".into()))]), "a = 1\npad_menu = L3+R3\n");
        assert_eq!(after("", &vec![("pad_menu", Some("L3+R3".into()))]), "pad_menu = L3+R3\r\n");
        // Nothing to do, nothing changed.
        assert_eq!(after(file, &vec![("hotkey_mark", None)]), file);
        assert_eq!(after(file, &Edits::new()), file);
    }

    #[test]
    fn the_files_letters_stay_what_they_are() {
        let edits: Edits = vec![("hotkey_mark", Some("K".into()))];
        // A code page's letter.
        assert_eq!(edit_file(b"; T\xe4sten\nhotkey_mark = F4\n", &edits), b"; T\xe4sten\nhotkey_mark = K\n");
        for big in [false, true] {
            let wide = |text: &str| -> Vec<u8> {
                let bytes = |u: u16| if big { u.to_be_bytes() } else { u.to_le_bytes() };
                bytes_of_mark(big).into_iter().chain(text.encode_utf16().flat_map(bytes)).collect()
            };
            assert_eq!(edit_file(&wide("; T\u{e4}sten\r\nhotkey_mark = F4\r\n"), &edits), wide("; T\u{e4}sten\r\nhotkey_mark = K\r\n"));
        }
    }
}
