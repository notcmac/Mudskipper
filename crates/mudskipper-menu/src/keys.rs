//! One hotkey table for both engines (plan UI-9, made 2026-12-07): which
//! key with which modifiers does what, so that the same key does the same
//! thing in Mudskipper and in cmac. Each engine's input code asks
//! [`pressed`] with the keys held, and keeps its own action for each entry.
//!
//! The plan's table: F1 and F10 the menu; F2 recording only; F3 and F9 the
//! performance panel (Shift+F9 resets the lighting on Mudskipper); F4 a mark
//! (not Alt+F4, the window's); F5 the specs; F6 / Shift+F6 the indirect light
//! (Mudskipper); F7 first person; F8 the crease shading (Mudskipper); the
//! diagnostics' frame capture on Ctrl+F7 and pass recording on Ctrl+F8 (cmac
//! had them on F7 and F8, which first person and the crease shading take);
//! `[` and `]` the timed test, behind its switch.

/// The keys and controller chords a player can change (`controls.ini`), for the engine and the
/// launcher (2026-12-30).
pub mod bind;

/// Windows' virtual-key codes the table uses.
pub mod vk {
    pub const SHIFT: u8 = 0x10;
    pub const CONTROL: u8 = 0x11;
    pub const ALT: u8 = 0x12;
    pub const LSHIFT: u8 = 0xA0;
    pub const RSHIFT: u8 = 0xA1;
    pub const LCONTROL: u8 = 0xA2;
    pub const RCONTROL: u8 = 0xA3;
    pub const LALT: u8 = 0xA4;
    pub const RALT: u8 = 0xA5;
    pub const F1: u8 = 0x70;
    pub const F2: u8 = 0x71;
    pub const F3: u8 = 0x72;
    pub const F4: u8 = 0x73;
    pub const F5: u8 = 0x74;
    pub const F6: u8 = 0x75;
    pub const F7: u8 = 0x76;
    pub const F8: u8 = 0x77;
    pub const F9: u8 = 0x78;
    pub const F10: u8 = 0x79;
    pub const LEFT_BRACKET: u8 = 0xDB;
    pub const RIGHT_BRACKET: u8 = 0xDD;
}

/// What a hotkey does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Menu,
    Recording,
    Panel,
    /// Shift+F9: the lighting back to its start (Mudskipper).
    ResetLighting,
    Mark,
    Specs,
    LightDown,
    LightUp,
    FirstPerson,
    Crease,
    /// Diagnostics: the next frame with its targets.
    Capture,
    /// Diagnostics: the pass recorder's continuous recording.
    PassRecording,
    /// The timed test (behind its switch).
    TimedTest,
    /// A test key (behind its switch).
    TestKey,
}

/// Which modifiers a hotkey wants: exactly these, the others up.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };
const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };

/// The table: key, modifiers, what it does.
pub const HOTKEYS: &[(u8, Mods, Action)] = &[
    (vk::F1, NONE, Action::Menu),
    (vk::F10, NONE, Action::Menu),
    (vk::F2, NONE, Action::Recording),
    (vk::F3, NONE, Action::Panel),
    (vk::F9, NONE, Action::Panel),
    (vk::F9, SHIFT, Action::ResetLighting),
    (vk::F4, NONE, Action::Mark),
    (vk::F5, NONE, Action::Specs),
    (vk::F6, NONE, Action::LightDown),
    (vk::F6, SHIFT, Action::LightUp),
    (vk::F7, NONE, Action::FirstPerson),
    (vk::F8, NONE, Action::Crease),
    (vk::F7, CTRL, Action::Capture),
    (vk::F8, CTRL, Action::PassRecording),
    (vk::RIGHT_BRACKET, NONE, Action::TimedTest),
    (vk::LEFT_BRACKET, NONE, Action::TestKey),
];

/// The modifiers held among the keys `held`.
pub fn mods(held: &[u8]) -> Mods {
    let any = |keys: &[u8]| held.iter().any(|k| keys.contains(k));
    Mods {
        shift: any(&[vk::SHIFT, vk::LSHIFT, vk::RSHIFT]),
        ctrl: any(&[vk::CONTROL, vk::LCONTROL, vk::RCONTROL]),
        alt: any(&[vk::ALT, vk::LALT, vk::RALT]),
    }
}

/// The action of the keys `held`, for the key `key` going down: the table's
/// entry with exactly the modifiers held, if any.
pub fn action(key: u8, held: &[u8]) -> Option<Action> {
    let m = mods(held);
    HOTKEYS.iter().find(|(k, want, _)| *k == key && *want == m).map(|&(_, _, a)| a)
}

/// Whether the key of `act` is held with its modifiers among `held` (an
/// engine that polls keys asks this for each action it has, and acts when
/// it turns true).
pub fn pressed(act: Action, held: &[u8]) -> bool {
    let m = mods(held);
    HOTKEYS.iter().any(|&(k, want, a)| a == act && want == m && held.contains(&k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_key_does_one_thing_with_each_set_of_modifiers() {
        for (i, a) in HOTKEYS.iter().enumerate() {
            for b in &HOTKEYS[i + 1..] {
                assert!(!(a.0 == b.0 && a.1 == b.1), "{:?} and {:?} share a key", a.2, b.2);
            }
        }
    }

    #[test]
    fn modifiers_choose_the_action() {
        assert_eq!(action(vk::F7, &[vk::F7]), Some(Action::FirstPerson));
        assert_eq!(action(vk::F7, &[vk::LCONTROL, vk::F7]), Some(Action::Capture));
        assert_eq!(action(vk::F9, &[vk::RSHIFT, vk::F9]), Some(Action::ResetLighting));
        assert_eq!(action(vk::F4, &[vk::LALT, vk::F4]), None);
        assert!(pressed(Action::PassRecording, &[vk::CONTROL, vk::F8]));
        assert!(!pressed(Action::Crease, &[vk::CONTROL, vk::F8]));
        assert!(pressed(Action::Panel, &[vk::F3]));
    }
}
