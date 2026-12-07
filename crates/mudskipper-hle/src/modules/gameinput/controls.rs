//! `controls.ini`: the PC-style keys (`MUD_KBM_PC`) as a file the player
//! can change, after larp's `controls.ini` (larp-github deb2a0d,
//! `crates/larp-hle/src/modules/gameinput/mouse.rs`, GPL-3.0-or-later).
//!
//! The file is beside `mudskipper.exe` (or where `MUD_CONTROLS` says). When
//! it is not there it is written with the keys Mudskipper has built in, so
//! nothing changes until it is edited. Each section is one of the tables
//! the keys follow (`[common]` for every table, then `[foot]`, `[land]`,
//! `[aircraft]`, `[bicycle]`); a section in the file replaces that table's
//! keys whole, a section left out keeps the built-in keys. `[mouse]` names
//! what the left, right and middle buttons do on foot and in a vehicle, and
//! what the wheel does (none by default; `wheel_invert = 1` turns it
//! around). Lines it cannot read are logged and left out.
//!
//! A line is `key = action`, a key on as many lines as it has actions.
//! Keys: letters, digits, `Esc`, `Tab`, `Enter`, `Backspace`, `Space`,
//! `CapsLock`, `LShift`, `RShift`, `LCtrl`, `RCtrl`, `LAlt`, `RAlt`,
//! `ArrowUp`/`Down`/`Left`/`Right`, `Numpad0`-`9`, `F1`-`F12`, `Comma`,
//! `Period` and the other names below, or a virtual-key code (`0x41`).
//! Actions: `A`, `B`, `X`, `Y`, `LB`, `RB`, `L3`, `R3`, `Menu`, `View`,
//! `DpadUp`/`Down`/`Left`/`Right`, `LT`, `RT`, `LeftStickUp`/`Down`/`Left`/
//! `Right`, `RightStickUp`/`Down`/`Left`/`Right`, `none`.

use std::path::PathBuf;
use std::sync::LazyLock;

use super::{
    A, AIRCRAFT, B, BICYCLE, Bind, COMMON_KEYS, Context, DOWN, FOOT, KeyTable, LAND, LEFT, LEFT_SHOULDER, LEFT_STICK,
    MENU, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VEHICLE_MOUSE, VIEW, X, Y,
};

/// The keys and the mouse as the file has them.
pub(super) struct Controls {
    /// On foot, land vehicles, aircraft, bicycles ([`Context`]).
    tables: [KeyTable; 4],
    /// What the wheel turned up and down presses for a poll.
    pub(super) wheel: [Option<Bind>; 2],
    pub(super) wheel_invert: bool,
}

impl Controls {
    pub(super) fn table(&self, context: Context) -> &KeyTable {
        &self.tables[context as usize]
    }
}

/// The controls for this run: the file's, read once (the built-in ones in
/// tests).
pub(super) fn controls() -> &'static Controls {
    static CONTROLS: LazyLock<Controls> = LazyLock::new(|| {
        if cfg!(test) {
            return parse(&default_text()).0;
        }
        load()
    });
    &CONTROLS
}

fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MUD_CONTROLS").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    Some(std::env::current_exe().ok()?.parent()?.join("controls.ini"))
}

fn load() -> Controls {
    let Some(path) = path() else {
        tracing::warn!("controls.ini: no folder for it; the built-in keys");
        return parse(&default_text()).0;
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            let text = default_text();
            match std::fs::write(&path, &text) {
                Ok(()) => tracing::info!(file = %path.display(), "controls.ini: written with the built-in keys"),
                Err(e) => tracing::warn!(file = %path.display(), error = %e, "controls.ini: not written; the built-in keys"),
            }
            text
        }
    };
    let (controls, problems) = parse(&text);
    for p in &problems {
        tracing::warn!(file = %path.display(), "controls.ini: {p}");
    }
    tracing::info!(file = %path.display(), problems = problems.len(), "controls.ini: keys read");
    controls
}

const KEY_NAMES: [(u8, &str); 46] = [
    (0x08, "Backspace"),
    (0x09, "Tab"),
    (0x0D, "Enter"),
    (0x14, "CapsLock"),
    (0x1B, "Esc"),
    (0x20, "Space"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "ArrowLeft"),
    (0x26, "ArrowUp"),
    (0x27, "ArrowRight"),
    (0x28, "ArrowDown"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x60, "Numpad0"),
    (0x61, "Numpad1"),
    (0x62, "Numpad2"),
    (0x63, "Numpad3"),
    (0x64, "Numpad4"),
    (0x65, "Numpad5"),
    (0x66, "Numpad6"),
    (0x67, "Numpad7"),
    (0x68, "Numpad8"),
    (0x69, "Numpad9"),
    (0x6A, "NumpadMultiply"),
    (0x6B, "NumpadAdd"),
    (0x6D, "NumpadSubtract"),
    (0x6E, "NumpadDecimal"),
    (0x6F, "NumpadDivide"),
    (0xA0, "LShift"),
    (0xA1, "RShift"),
    (0xA2, "LCtrl"),
    (0xA3, "RCtrl"),
    (0xA4, "LAlt"),
    (0xA5, "RAlt"),
    (0xBA, "Semicolon"),
    (0xBB, "Equals"),
    (0xBC, "Comma"),
    (0xBD, "Minus"),
    (0xBE, "Period"),
    (0xBF, "Slash"),
    (0xC0, "Backquote"),
    (0xDB, "LBracket"),
    (0xDD, "RBracket"),
];

fn key_name(vk: u8) -> String {
    if vk.is_ascii_uppercase() || vk.is_ascii_digit() {
        return char::from(vk).to_string();
    }
    if (0x70..=0x7B).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    KEY_NAMES.iter().find(|(v, _)| *v == vk).map_or_else(|| format!("0x{vk:02X}"), |(_, n)| (*n).to_owned())
}

fn parse_key(name: &str) -> Option<u8> {
    let name = name.trim();
    if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        return u8::from_str_radix(hex, 16).ok().filter(|&v| v != 0);
    }
    if name.len() == 1 {
        let c = name.as_bytes()[0].to_ascii_uppercase();
        return (c.is_ascii_uppercase() || c.is_ascii_digit()).then_some(c);
    }
    if let Some(n) = name.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u8>().ok())
        && (1..=12).contains(&n)
    {
        return Some(0x6F + n);
    }
    KEY_NAMES.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(v, _)| *v)
}

const BUTTON_NAMES: [(u32, &str); 14] = [
    (A, "A"),
    (B, "B"),
    (X, "X"),
    (Y, "Y"),
    (LEFT_SHOULDER, "LB"),
    (RIGHT_SHOULDER, "RB"),
    (LEFT_STICK, "L3"),
    (RIGHT_STICK, "R3"),
    (MENU, "Menu"),
    (VIEW, "View"),
    (UP, "DpadUp"),
    (DOWN, "DpadDown"),
    (LEFT, "DpadLeft"),
    (RIGHT, "DpadRight"),
];

const DIRECTIONS: [((f32, f32), &str); 4] = [((0.0, 1.0), "Up"), ((0.0, -1.0), "Down"), ((-1.0, 0.0), "Left"), ((1.0, 0.0), "Right")];

fn action_name(b: Option<Bind>) -> String {
    let stick = |side: &str, at: (f32, f32)| {
        DIRECTIONS.iter().find(|(d, _)| *d == at).map_or_else(|| "none".to_owned(), |(_, n)| format!("{side}Stick{n}"))
    };
    match b {
        None => "none".to_owned(),
        Some(Bind::Button(bit)) => BUTTON_NAMES.iter().find(|(b, _)| *b == bit).map_or("none", |(_, n)| n).to_owned(),
        Some(Bind::LeftTrigger) => "LT".to_owned(),
        Some(Bind::RightTrigger) => "RT".to_owned(),
        Some(Bind::Left(x, y)) => stick("Left", (x, y)),
        Some(Bind::Right(x, y)) => stick("Right", (x, y)),
    }
}

/// `Ok(None)`: the action `none`.
fn parse_action(name: &str) -> Result<Option<Bind>, ()> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("none") || name == "-" || name.is_empty() {
        return Ok(None);
    }
    if name.eq_ignore_ascii_case("LT") {
        return Ok(Some(Bind::LeftTrigger));
    }
    if name.eq_ignore_ascii_case("RT") {
        return Ok(Some(Bind::RightTrigger));
    }
    if let Some((bit, _)) = BUTTON_NAMES.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)) {
        return Ok(Some(Bind::Button(*bit)));
    }
    for (side, make) in [("LeftStick", Bind::Left as fn(f32, f32) -> Bind), ("RightStick", Bind::Right as fn(f32, f32) -> Bind)] {
        if name.len() > side.len()
            && name[..side.len()].eq_ignore_ascii_case(side)
            && let Some(((x, y), _)) = DIRECTIONS.iter().find(|(_, n)| n.eq_ignore_ascii_case(&name[side.len()..]))
        {
            return Ok(Some(make(*x, *y)));
        }
    }
    Err(())
}

const SECTIONS: [&str; 5] = ["common", "foot", "land", "aircraft", "bicycle"];

/// The file with the built-in keys.
pub(super) fn default_text() -> String {
    let mut t = String::from(
        "; Mudskipper's keyboard and mouse (MUD_KBM_PC), written with its built-in keys.\n\
         ; Each section replaces that set of keys whole when it is here; delete a section to\n\
         ; get the built-in keys back, or delete this file to have it written again.\n\
         ; A line is: key = action. Actions: A B X Y LB RB L3 R3 Menu View DpadUp DpadDown\n\
         ; DpadLeft DpadRight LT RT LeftStickUp/Down/Left/Right RightStickUp/Down/Left/Right none.\n\
         ; [common] counts in every set; the keys follow the player (on foot, a land or water\n\
         ; vehicle, an aircraft, a bicycle).\n",
    );
    let lists: [&[(u8, Bind)]; 5] =
        [&COMMON_KEYS, FOOT.keys[0], LAND.keys[0], AIRCRAFT.keys[0], BICYCLE.keys[0]];
    for (name, list) in SECTIONS.iter().zip(lists) {
        t.push_str(&format!("\n[{name}]\n"));
        for &(vk, b) in list {
            t.push_str(&format!("{} = {}\n", key_name(vk), action_name(Some(b))));
        }
    }
    let buttons = |m: [Option<Bind>; 3]| m.map(action_name).join(", ");
    t.push_str("\n[mouse]\n; The left, right and middle buttons.\n");
    t.push_str(&format!("foot = {}\nvehicle = {}\n", buttons(FOOT.mouse), buttons(VEHICLE_MOUSE)));
    t.push_str("; What turning the wheel up and down presses (for example DpadLeft and DpadRight).\n");
    t.push_str("wheel_up = none\nwheel_down = none\nwheel_invert = 0\n");
    t
}

fn leak(list: Vec<(u8, Bind)>) -> &'static [(u8, Bind)] {
    Box::leak(list.into_boxed_slice())
}

/// The controls `text` says, and what could not be read in it.
pub(super) fn parse(text: &str) -> (Controls, Vec<String>) {
    let mut problems = Vec::new();
    let mut lists: [Option<Vec<(u8, Bind)>>; 5] = Default::default();
    let mut mouse = [FOOT.mouse, VEHICLE_MOUSE];
    let mut wheel = [None, None];
    let mut wheel_invert = false;
    let mut section: Option<&str> = None;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = name.trim().to_ascii_lowercase();
            section = SECTIONS.iter().chain(&["mouse"]).find(|s| **s == name).copied();
            if section.is_none() {
                problems.push(format!("line {}: no section [{name}]", n + 1));
            } else if let Some(i) = SECTIONS.iter().position(|s| *s == name) {
                lists[i].get_or_insert_with(Vec::new);
            }
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            problems.push(format!("line {}: not key = action", n + 1));
            continue;
        };
        match section {
            None => problems.push(format!("line {}: outside a section", n + 1)),
            Some("mouse") => {
                let key = left.trim().to_ascii_lowercase();
                match key.as_str() {
                    "foot" | "vehicle" => {
                        let parts: Vec<_> = right.split(',').map(parse_action).collect();
                        if parts.len() == 3 && parts.iter().all(Result::is_ok) {
                            let i = usize::from(key == "vehicle");
                            mouse[i] = [0, 1, 2].map(|j| parts[j].unwrap_or(None));
                        } else {
                            problems.push(format!("line {}: {key} needs three actions (left, right, middle)", n + 1));
                        }
                    }
                    "wheel_up" | "wheel_down" => match parse_action(right) {
                        Ok(b) => wheel[usize::from(key == "wheel_down")] = b,
                        Err(()) => problems.push(format!("line {}: no action {:?}", n + 1, right.trim())),
                    },
                    "wheel_invert" => wheel_invert = matches!(right.trim(), "1" | "true" | "on" | "yes"),
                    _ => problems.push(format!("line {}: [mouse] has no {key}", n + 1)),
                }
            }
            Some(name) => {
                let i = SECTIONS.iter().position(|s| *s == name).unwrap_or(0);
                match (parse_key(left), parse_action(right)) {
                    (Some(vk), Ok(Some(b))) => lists[i].get_or_insert_with(Vec::new).push((vk, b)),
                    (Some(_), Ok(None)) => {}
                    (None, _) => problems.push(format!("line {}: no key {:?}", n + 1, left.trim())),
                    (_, Err(())) => problems.push(format!("line {}: no action {:?}", n + 1, right.trim())),
                }
            }
        }
    }
    let defaults: [&'static [(u8, Bind)]; 5] =
        [&COMMON_KEYS, FOOT.keys[0], LAND.keys[0], AIRCRAFT.keys[0], BICYCLE.keys[0]];
    let [common, foot, land, aircraft, bicycle]: [&'static [(u8, Bind)]; 5] =
        std::array::from_fn(|i| lists[i].take().map_or(defaults[i], leak));
    let table = |own: &'static [(u8, Bind)], mouse: [Option<Bind>; 3], ramped: bool| KeyTable {
        keys: Box::leak(vec![own, common].into_boxed_slice()),
        mouse,
        ramped,
    };
    let controls = Controls {
        tables: [
            table(foot, mouse[0], FOOT.ramped),
            table(land, mouse[1], LAND.ramped),
            table(aircraft, mouse[1], AIRCRAFT.ramped),
            table(bicycle, mouse[1], BICYCLE.ramped),
        ],
        wheel,
        wheel_invert,
    };
    (controls, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_written_file_gives_the_built_in_keys() {
        let (c, problems) = parse(&default_text());
        assert!(problems.is_empty(), "{problems:?}");
        for (context, built_in) in
            [(Context::OnFoot, &FOOT), (Context::Land, &LAND), (Context::Aircraft, &AIRCRAFT), (Context::Bicycle, &BICYCLE)]
        {
            let t = c.table(context);
            assert_eq!(t.keys.len(), built_in.keys.len());
            for (a, b) in t.keys.iter().zip(built_in.keys) {
                assert_eq!(*a, *b);
            }
            assert_eq!(t.mouse, built_in.mouse);
            assert_eq!(t.ramped, built_in.ramped);
        }
        assert_eq!(c.wheel, [None, None]);
        assert!(!c.wheel_invert);
    }

    #[test]
    fn a_section_replaces_its_keys_and_bad_lines_are_told() {
        let (c, problems) = parse("[foot]\nW = LeftStickUp\nUp = A\nQ = Jump\n[mouse]\nwheel_up = DpadLeft\nwheel_invert = 1\n");
        let foot = c.table(Context::OnFoot);
        assert_eq!(foot.keys[0], &[(b'W', Bind::Left(0.0, 1.0))]);
        assert_eq!(foot.keys[1], &COMMON_KEYS[..]);
        // Untouched sections keep the built-in keys.
        assert_eq!(c.table(Context::Land).keys[0], LAND.keys[0]);
        assert_eq!(c.wheel, [Some(Bind::Button(LEFT)), None]);
        assert!(c.wheel_invert);
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn keys_and_actions_read_back() {
        for vk in 0x08..=0xFE_u8 {
            if let Some(back) = parse_key(&key_name(vk)) {
                assert_eq!(back, vk, "{}", key_name(vk));
            }
        }
        assert_eq!(parse_key("numpad8"), Some(0x68));
        assert_eq!(parse_key("f7"), Some(0x76));
        assert_eq!(parse_action("rightstickleft"), Ok(Some(Bind::Right(-1.0, 0.0))));
    }
}
