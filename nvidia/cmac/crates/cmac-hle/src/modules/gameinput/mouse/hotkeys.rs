//! The layer's own keys and controller chords, each changeable in `controls.ini`
//! (`hotkey_menu = F10`, `pad_menu = View+Menu`). Their names, their defaults and what may be one
//! are `mudskipper_menu::keys::bind`'s, by which the launcher's Info page changes them too.
//!
//! Without a line everything is as it was. A key set in the file is taken from the hotkey that
//! had it by default, and the title is not given it ([`own`]); the buttons of a chord are kept
//! from the title by `viewchord`. The profile (Classic PC, Modern PC) says nothing about these.
//!
//! F11 and Alt+Enter (the full screen) are fixed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub(crate) use mudskipper_menu::keys::bind::{Hotkey, PadAction};
use mudskipper_menu::keys::bind::{self, Chords, Keys, LINES, PAD_LINES};

use super::vk_name;

static NOW: [AtomicU32; LINES.len()] = {
    let mut now = [const { AtomicU32::new(0) }; LINES.len()];
    let mut i = 0;
    while i < LINES.len() {
        now[i] = AtomicU32::new(u32::from_le_bytes(LINES[i].1));
        i += 1;
    }
    now
};
/// The hotkeys with a line in the file, by their bit.
static SET: AtomicU32 = AtomicU32::new(0);

/// Each action's two chords.
type NowChords = [[AtomicU32; 2]; PAD_LINES.len()];
static CHORDS: NowChords = {
    let mut now = [const { [const { AtomicU32::new(0) }; 2] }; PAD_LINES.len()];
    let mut i = 0;
    while i < PAD_LINES.len() {
        now[i] = [AtomicU32::new(PAD_LINES[i].1[0]), AtomicU32::new(PAD_LINES[i].1[1])];
        i += 1;
    }
    now
};

/// Reads them from the file's entries.
pub(super) fn sync(entries: &HashMap<String, String>) {
    let found = bind::resolve(entries);
    for bad in found.bad {
        let (name, _) = LINES[bad as usize];
        tracing::warn!(hotkey = name, value = %entries[name], "hotkeys: no key that can be used, the default stays (controls.ini)");
    }
    let mut changed = SET.swap(found.set, Relaxed) != found.set;
    for (now, keys) in NOW.iter().zip(found.keys) {
        changed |= now.swap(u32::from_le_bytes(keys), Relaxed) != u32::from_le_bytes(keys);
    }
    cmac_gpu::overlay::perf::set_keys(found.keys[Hotkey::Panel as usize]);
    if changed {
        let list: Vec<String> = LINES.iter().zip(found.keys).map(|((name, _), keys)| format!("{name} = {}", text(keys))).collect();
        tracing::info!("hotkeys: {} (controls.ini)", list.join(", "));
    }
    sync_chords(&CHORDS, entries);
}

fn sync_chords(to: &NowChords, entries: &HashMap<String, String>) {
    let found = bind::resolve_pads(entries);
    for bad in found.bad {
        let (name, _) = PAD_LINES[bad as usize];
        tracing::warn!(chord = name, value = %entries[name], "hotkeys: no two or three buttons that can be used, the default stays (controls.ini)");
    }
    let mut changed = false;
    for (now, chords) in to.iter().flatten().zip(found.chords.into_iter().flatten()) {
        changed |= now.swap(chords, Relaxed) != chords;
    }
    if changed {
        let list: Vec<String> = PAD_LINES
            .iter()
            .zip(found.chords)
            .map(|((name, _), chords)| {
                let chords: Vec<String> = chords.into_iter().filter(|&c| c != 0).map(bind::chord_name).collect();
                format!("{name} = {}", if chords.is_empty() { "none".to_owned() } else { chords.join(", ") })
            })
            .collect();
        tracing::info!("hotkeys: {} (controls.ini)", list.join("; "));
    }
}

fn text(keys: Keys) -> String {
    let names: Vec<String> = keys.into_iter().filter(|&k| k != 0).map(vk_name).collect();
    if names.is_empty() { "none".to_owned() } else { names.join("/") }
}

/// Whether `key` is one of `hotkey`'s.
pub(crate) fn is(hotkey: Hotkey, key: u8) -> bool {
    key != 0 && NOW[hotkey as usize].load(Relaxed).to_le_bytes().contains(&key)
}

/// Whether `hotkey` has a line of its own in the file.
pub(crate) fn is_set(hotkey: Hotkey) -> bool {
    SET.load(Relaxed) & 1 << hotkey as u32 != 0
}

/// Whether a key of `hotkey` is among those `held`, with no Shift, Ctrl or Alt beside it (Alt+F4
/// stays the window's).
pub(crate) fn pressed(hotkey: Hotkey, held: &[u8]) -> bool {
    mudskipper_menu::keys::mods(held) == Default::default() && held.iter().any(|&k| is(hotkey, k))
}

/// Whether the player gave `key` to a hotkey: the title is not given it then. The default keys
/// reach it as they always did.
pub(crate) fn own(key: u8) -> bool {
    let set = SET.load(Relaxed);
    set != 0 && (0..LINES.len()).any(|i| set & 1 << i != 0 && key != 0 && NOW[i].load(Relaxed).to_le_bytes().contains(&key))
}

/// The chords as they are now, in [`PadAction`]'s order.
pub(crate) fn chords() -> [Chords; PAD_LINES.len()] {
    chords_in(&CHORDS)
}

fn chords_in(now: &NowChords) -> [Chords; PAD_LINES.len()] {
    now.each_ref().map(|pair| pair.each_ref().map(|c| c.load(Relaxed)))
}

/// Whether one of `action`'s chords is held among the pad's `buttons`.
pub(crate) fn pad_pressed(action: PadAction, buttons: u32) -> bool {
    chords()[action as usize].into_iter().any(|c| c != 0 && buttons & c == c)
}

/// `hotkey`'s keys as the player reads them, the first to be named where one is enough (F1 of
/// the menu's two). Empty where it has none.
pub(crate) fn names(hotkey: Hotkey) -> Vec<String> {
    let mut keys: Vec<u8> = NOW[hotkey as usize].load(Relaxed).to_le_bytes().into_iter().filter(|&k| k != 0).collect();
    if !is_set(hotkey) {
        keys.sort_unstable();
    }
    keys.into_iter().map(bind::cap).collect()
}

/// The first of [`names`].
pub(crate) fn named(hotkey: Hotkey) -> Option<String> {
    names(hotkey).into_iter().next()
}

/// `text` about first person with its key put in for `{0}`, and for `{1}` and `{2}` its chord on
/// an Xbox controller and on a PlayStation one; a dash for what it does not have.
pub(crate) fn first_person_text(text: &str) -> String {
    first_person_words(text, named(Hotkey::FirstPerson), chords()[PadAction::FirstPerson as usize][0])
}

fn first_person_words(text: &str, key: Option<String>, chord: u32) -> String {
    let shown = |playstation| {
        if chord == 0 { "-".to_owned() } else { bind::chord_shown(chord, playstation, ["\u{2191}", "\u{2193}", "\u{2190}", "\u{2192}"]) }
    };
    text.replace("{0}", key.as_deref().unwrap_or("-")).replace("{1}", &shown(false)).replace("{2}", &shown(true))
}

#[cfg(test)]
mod tests {
    use super::super::super::{LEFT_SHOULDER, LEFT_STICK, MENU, RIGHT_SHOULDER, RIGHT_STICK, VIEW};
    use super::*;
    use mudskipper_menu::keys::{bind::Found, vk};

    fn of(text: &str) -> Found {
        bind::resolve(&super::super::parse_ini_text(text))
    }

    fn keys(found: &Found, hotkey: Hotkey) -> Vec<u8> {
        found.keys[hotkey as usize].into_iter().filter(|&k| k != 0).collect()
    }

    #[test]
    fn without_a_line_every_key_is_where_it_was() {
        let found = of("sensitivity = 1.5\n");
        assert_eq!(found.set, 0);
        assert_eq!(found.keys, LINES.map(|(_, keys)| keys));
        assert_eq!((keys(&found, Hotkey::MouseSlower), keys(&found, Hotkey::MouseFaster)), (vec![0xDB], vec![0xDD]));
        // The defaults are the shared table's (`mudskipper_menu::keys`).
        use mudskipper_menu::keys::{Action, pressed};
        for (hotkey, action) in [
            (Hotkey::Menu, Action::Menu),
            (Hotkey::Panel, Action::Panel),
            (Hotkey::Recording, Action::Recording),
            (Hotkey::Mark, Action::Mark),
            (Hotkey::Specs, Action::Specs),
            (Hotkey::FirstPerson, Action::FirstPerson),
        ] {
            assert!(keys(&found, hotkey).into_iter().all(|k| pressed(action, &[k])), "{hotkey:?}");
        }
    }

    #[test]
    fn a_line_changes_one_and_takes_the_key_from_its_default() {
        let found = of("hotkey_panel = F2, P, P\nhotkey_auto_center = none\nhotkey_on_foot = F12\nhotkey_mouse_faster = PageUp\n");
        assert_eq!(keys(&found, Hotkey::Panel), [vk::F2, b'P']);
        assert_eq!(keys(&found, Hotkey::Recording), [0u8; 0], "F2 is the panel's now");
        assert_eq!(keys(&found, Hotkey::AutoCenter), [0u8; 0], "left free");
        assert_eq!(keys(&found, Hotkey::OnFoot), [0x7B]);
        assert_eq!(keys(&found, Hotkey::Menu), [vk::F10, vk::F1]);
        assert_eq!((keys(&found, Hotkey::MouseSlower), keys(&found, Hotkey::MouseFaster)), (vec![0xDB], vec![0x21]));
        assert_eq!(found.set, 1 << 1 | 1 << 7 | 1 << 8 | 1 << 10);
    }

    /// Live: what the poll and the window's messages ask. (F1 stays the menu's first and F7 first
    /// person's: other tests read texts that name them.)
    #[test]
    fn a_changed_key_acts_and_is_no_longer_the_title_s() {
        let _store = super::super::isolate_store_for_test("hotkeys");
        sync(&HashMap::new());
        assert!(is(Hotkey::Menu, vk::F10) && !own(vk::F10) && !is_set(Hotkey::OnFoot));
        assert_eq!((named(Hotkey::Menu).as_deref(), named(Hotkey::Panel).as_deref()), (Some("F1"), Some("F3")));
        assert_eq!(first_person_text("{0}, {1}, {2}"), "F7, View + R3, Create + R3");
        assert_eq!(names(Hotkey::Menu), ["F1", "F10"]);
        sync(&super::super::parse_ini_text("hotkey_menu = F1, Home\nhotkey_mark = K\nhotkey_on_foot = F12\nhotkey_auto_center = none\n"));
        assert!(is(Hotkey::Menu, 0x24) && own(0x24));
        assert!(!is(Hotkey::Menu, vk::F10) && !own(vk::F10));
        assert!(is_set(Hotkey::OnFoot) && is(Hotkey::OnFoot, 0x7B));
        assert!(pressed(Hotkey::Mark, b"K") && !pressed(Hotkey::Mark, &[vk::LALT, b'K']));
        assert!(!is(Hotkey::Specs, 0), "an empty place is no key");
        assert_eq!((names(Hotkey::Menu), named(Hotkey::AutoCenter)), (vec!["F1".to_owned(), "Home".to_owned()], None));
        assert_eq!(first_person_words("{0}, {1}, {2}", None, LEFT_SHOULDER | MENU), "-, LB + Menu, L1 + Options");
    }

    /// (Not the live ones: other tests poll pads meanwhile.)
    #[test]
    fn the_chords_are_read_with_the_keys() {
        assert!(pad_pressed(PadAction::Menu, VIEW | MENU) && pad_pressed(PadAction::Menu, LEFT_SHOULDER | RIGHT_SHOULDER | VIEW));
        assert!(pad_pressed(PadAction::FirstPerson, VIEW | RIGHT_STICK) && !pad_pressed(PadAction::Menu, LEFT_STICK | RIGHT_STICK));
        assert!(!pad_pressed(PadAction::FirstPerson, 0));
        let now: NowChords = Default::default();
        let read = |text: &str| {
            sync_chords(&now, &super::super::parse_ini_text(text));
            chords_in(&now)
        };
        assert_eq!(read(""), chords());
        assert_eq!(read("pad_menu = L3+R3\npad_first_person = L1+Options\n"), [[LEFT_STICK | RIGHT_STICK, 0], [LEFT_SHOULDER | MENU, 0]]);
        assert_eq!(read("pad_menu = View\n"), chords(), "one button is no chord");
    }

    #[test]
    fn the_menu_always_has_a_key_and_nobody_takes_it() {
        for text in ["hotkey_menu = none\n", "hotkey_menu = Enter, Esc, Shift, Mouse4\n", "hotkey_menu = nonsense\n"] {
            let found = of(text);
            assert_eq!((keys(&found, Hotkey::Menu), found.set), (vec![vk::F10, vk::F1], 0), "{text}");
        }
        // F1 is the menu's: the panel keeps its own.
        assert_eq!(keys(&of("hotkey_panel = F1\n"), Hotkey::Panel), [vk::F9, vk::F3]);
        // Once the menu has another key, F1 is free.
        let found = of("hotkey_menu = Home\nhotkey_panel = F1\n");
        assert_eq!(keys(&found, Hotkey::Menu), [0x24]);
        assert_eq!(keys(&found, Hotkey::Panel), [vk::F1]);
    }

    /// The buttons have one set of bits on both sides.
    #[test]
    fn the_shared_buttons_are_the_titles() {
        use super::super::super as pads;
        use mudskipper_menu::keys::bind::pad;
        assert_eq!(
            [pad::MENU, pad::VIEW, pad::A, pad::B, pad::X, pad::Y, pad::UP, pad::DOWN, pad::LEFT, pad::RIGHT, pad::LB, pad::RB, pad::L3, pad::R3],
            [
                pads::MENU, pads::VIEW, pads::A, pads::B, pads::X, pads::Y, pads::UP, pads::DOWN, pads::LEFT, pads::RIGHT,
                pads::LEFT_SHOULDER, pads::RIGHT_SHOULDER, pads::LEFT_STICK, pads::RIGHT_STICK
            ]
        );
    }
}
