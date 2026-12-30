//! The layer's own keys, each changeable in `controls.ini`:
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
//! ```
//!
//! Up to four keys each, with commas. Without a line everything is as it was. A key set here is
//! taken from the hotkey that had it by default, and the title is not given it ([`own`]); a line
//! without a usable key leaves the default, and the menu always has a key. Mouse buttons, Shift,
//! Ctrl, Alt, Esc and F11 are not taken, nor for the menu the keys it is steered with. The
//! profile (Classic PC, Modern PC) says nothing about these keys.
//!
//! F11 and Alt+Enter (the full screen) and `[` / `]` (the mouse's speed) are fixed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use mudskipper_menu::keys::vk;

use super::{parse_vk, vk_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Hotkey {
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
}

/// A hotkey's keys, packed: 0 is none.
type Keys = [u8; 4];

/// In [`Hotkey`]'s order: the name in `controls.ini` and the keys without a line there.
const ALL: [(&str, Keys); 9] = [
    ("hotkey_menu", [vk::F10, vk::F1, 0, 0]),
    ("hotkey_panel", [vk::F9, vk::F3, 0, 0]),
    ("hotkey_recording", [vk::F2, 0, 0, 0]),
    ("hotkey_mark", [vk::F4, 0, 0, 0]),
    ("hotkey_specs", [vk::F5, 0, 0, 0]),
    ("hotkey_first_person", [vk::F7, 0, 0, 0]),
    ("hotkey_mouse_capture", [vk::F6, 0, 0, 0]),
    ("hotkey_auto_center", [vk::F8, 0, 0, 0]),
    ("hotkey_on_foot", [0; 4]),
];

/// What steers the menu: the arrows, Enter, Tab, Page Up and Down, Q, E, Space and F.
const STEERS: [u8; 12] = [0x25, 0x26, 0x27, 0x28, 0x0D, 0x09, 0x21, 0x22, b'Q', b'E', 0x20, b'F'];

static NOW: [AtomicU32; ALL.len()] = {
    let mut now = [const { AtomicU32::new(0) }; ALL.len()];
    let mut i = 0;
    while i < ALL.len() {
        now[i] = AtomicU32::new(u32::from_le_bytes(ALL[i].1));
        i += 1;
    }
    now
};
/// The hotkeys with a line in the file, by their bit.
static SET: AtomicU32 = AtomicU32::new(0);

/// Whether `key` may be `hotkey`'s.
fn usable(hotkey: usize, key: u8) -> bool {
    // (0x7A: F11, the full screen's.)
    !matches!(key, 0..=0x07 | 0x10..=0x12 | 0x1B | 0x7A | 0xA0..=0xA5) && (hotkey != Hotkey::Menu as usize || !STEERS.contains(&key))
}

/// Every hotkey's keys by the file's entries, and which of them have a line that counts.
fn resolve(entries: &HashMap<String, String>) -> ([Keys; ALL.len()], u32) {
    let mut keys = [Keys::default(); ALL.len()];
    let (mut set, mut taken) = (0u32, Vec::new());
    // The ones with a line first, the menu before all.
    for (i, (name, default)) in ALL.iter().enumerate() {
        if let Some(text) = entries.get(*name) {
            let names = || text.split(',').map(str::trim).filter(|t| !t.is_empty());
            let none = names().all(|t| t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("unbound"));
            let mut found: Vec<u8> = names().filter_map(parse_vk).filter(|&k| usable(i, k) && !taken.contains(&k)).collect();
            found.dedup();
            found.truncate(4);
            if !found.is_empty() || none && i != Hotkey::Menu as usize {
                keys[i][..found.len()].copy_from_slice(&found);
                taken.append(&mut found);
                set |= 1 << i;
                continue;
            }
            tracing::warn!(hotkey = name, value = %text, "hotkeys: no key that can be used, the default stays (controls.ini)");
        }
        if i == Hotkey::Menu as usize {
            taken.extend(default.iter().filter(|&&k| k != 0));
        }
    }
    for (i, (_, default)) in ALL.iter().enumerate() {
        if set & 1 << i == 0 {
            keys[i] = default.map(|k| if i != Hotkey::Menu as usize && taken.contains(&k) { 0 } else { k });
        }
    }
    (keys, set)
}

/// Reads them from the file's entries.
pub(super) fn sync(entries: &HashMap<String, String>) {
    let (keys, set) = resolve(entries);
    let mut changed = SET.swap(set, Relaxed) != set;
    for (now, keys) in NOW.iter().zip(keys) {
        changed |= now.swap(u32::from_le_bytes(keys), Relaxed) != u32::from_le_bytes(keys);
    }
    cmac_gpu::overlay::perf::set_keys(keys[Hotkey::Panel as usize]);
    if changed {
        let list: Vec<String> = ALL.iter().zip(keys).map(|((name, _), keys)| format!("{name} = {}", text(keys))).collect();
        tracing::info!("hotkeys: {} (controls.ini)", list.join(", "));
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
    set != 0 && (0..ALL.len()).any(|i| set & 1 << i != 0 && key != 0 && NOW[i].load(Relaxed).to_le_bytes().contains(&key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> ([Keys; ALL.len()], u32) {
        resolve(&super::super::parse_ini_text(text))
    }

    fn keys(found: &([Keys; ALL.len()], u32), hotkey: Hotkey) -> Vec<u8> {
        found.0[hotkey as usize].into_iter().filter(|&k| k != 0).collect()
    }

    #[test]
    fn without_a_line_every_key_is_where_it_was() {
        let found = of("sensitivity = 1.5\n");
        assert_eq!(found.1, 0);
        assert_eq!(found.0, ALL.map(|(_, keys)| keys));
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
        let found = of("hotkey_panel = F2, P, P\nhotkey_auto_center = none\nhotkey_on_foot = F12\n");
        assert_eq!(keys(&found, Hotkey::Panel), [vk::F2, b'P']);
        assert_eq!(keys(&found, Hotkey::Recording), [0u8; 0], "F2 is the panel's now");
        assert_eq!(keys(&found, Hotkey::AutoCenter), [0u8; 0], "left free");
        assert_eq!(keys(&found, Hotkey::OnFoot), [0x7B]);
        assert_eq!(keys(&found, Hotkey::Menu), [vk::F10, vk::F1]);
        assert_eq!(found.1, 1 << 1 | 1 << 7 | 1 << 8);
    }

    /// Live: what the poll and the window's messages ask.
    #[test]
    fn a_changed_key_acts_and_is_no_longer_the_title_s() {
        let _store = super::super::isolate_store_for_test("hotkeys");
        sync(&HashMap::new());
        assert!(is(Hotkey::Menu, vk::F10) && !own(vk::F10) && !is_set(Hotkey::OnFoot));
        sync(&super::super::parse_ini_text("hotkey_menu = Home\nhotkey_mark = K\nhotkey_on_foot = F12\n"));
        assert!(is(Hotkey::Menu, 0x24) && own(0x24));
        assert!(!is(Hotkey::Menu, vk::F10) && !own(vk::F10));
        assert!(is_set(Hotkey::OnFoot) && is(Hotkey::OnFoot, 0x7B));
        assert!(pressed(Hotkey::Mark, b"K") && !pressed(Hotkey::Mark, &[vk::LALT, b'K']));
        assert!(!is(Hotkey::Specs, 0), "an empty place is no key");
    }

    #[test]
    fn the_menu_always_has_a_key_and_nobody_takes_it() {
        for text in ["hotkey_menu = none\n", "hotkey_menu = Enter, Esc, Shift, Mouse4\n", "hotkey_menu = nonsense\n"] {
            let found = of(text);
            assert_eq!((keys(&found, Hotkey::Menu), found.1), (vec![vk::F10, vk::F1], 0), "{text}");
        }
        // F1 is the menu's: the panel keeps its own.
        assert_eq!(keys(&of("hotkey_panel = F1\n"), Hotkey::Panel), [vk::F9, vk::F3]);
        // Once the menu has another key, F1 is free.
        let found = of("hotkey_menu = Home\nhotkey_panel = F1\n");
        assert_eq!(keys(&found, Hotkey::Menu), [0x24]);
        assert_eq!(keys(&found, Hotkey::Panel), [vk::F1]);
    }
}
