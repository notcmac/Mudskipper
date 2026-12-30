//! The launcher's skins (2026-12-18, the launcher revamp): five looks for
//! the window's ground (the night, its haze and its two glows, the bars and
//! the panel) and its accent (PLAY's rose-to-orange, the open tab, the
//! switches, the headings), chosen in Settings > Launcher and kept in
//! `launcher-theme.txt` beside the launcher's other choices.
//!
//! The kit keeps its colour names (`kit::ROSE`, `kit::NIGHT`, `shell`'s
//! bars ...) and paints with Dusk's values; the canvas puts each through
//! [`paint`] as it draws, which gives the chosen skin's colour for each of
//! Dusk's that it knows and keeps the alpha. Status colours (teal, amber,
//! red) and white ink stay as they are on every skin, so what a
//! colour means does not change with the look. The logo wears the skin's
//! colours too ([`fish`], `mudskipper_menu::fish`).
//! (In place of the four-accent `hub::tint` of 2026-12-17, which changed the
//! accent alone and left the plum ground under it.)
//!
//! The skin is the painting thread's own: the window's, and each test's,
//! so the pictures of one skin are never painted in another's colours.
//!
//! An accent of the player's own: it takes the place of the skin's five accent colours,
//! whatever the skin, made lighter only where it could not be read on that skin's
//! grounds. Kept in `launcher-colour.txt`; none by default.
//!
//! The skins' colours are `mudskipper_menu::skins`' (2026-12-30), which the menus and panels in
//! the game are painted by too: they read the same two files.

use std::cell::Cell;

use mudskipper_menu::skins::{ACCENTS, FILE, OWN_FILE, SLOTS, colour, of_text, own_colours, whole};

pub(super) use mudskipper_menu::skins::ALL;

use super::kit;

/// Dusk's colours a skin gives its own for, in this order: `ALL`'s first by the names they are
/// painted with here.
const DUSK: [u32; SLOTS] = [
    kit::ROSE,
    kit::ROSE_BRIGHT,
    kit::ROSE_HOT,
    kit::ORANGE,
    kit::ORANGE_HOT,
    kit::NIGHT,
    kit::FIELD,
    super::shell::SIDE_RGB,
    super::shell::BAR_RGB,
    kit::INK_DARK,
    kit::SUBTEXT,
    kit::DIM,
    kit::FAINT,
    // The haze from the top bar down, and the two glows (`shell::backdrop`).
    HAZE,
    GLOW_TOP,
    GLOW_FOOT,
    // A raised ground (a button that waits), the panel handle under the
    // mouse, the question's and the dialogs' cards and their edges, the dim
    // under a question, and the console's ground.
    0x2b1f3f,
    0x2c1d40,
    0x211634,
    0x21172f,
    0x160f22,
    0x0c0714,
    0x060412,
    0x0a0612,
    // The thin border Windows draws around the window.
    0x4a2968,
];

/// The haze from the top bar down, and the two glows behind the pages:
/// Dusk's, the names `shell::backdrop` paints with.
pub(super) const HAZE: u32 = 0x281a3c;
pub(super) const GLOW_TOP: u32 = 0xd8487e;
pub(super) const GLOW_FOOT: u32 = 0x5a2a8a;

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    /// The accent the player typed, where there is one, and the five
    /// colours it gives on the skin in use ([`own_colours`]).
    static OWN: Cell<Option<([u8; 3], [u32; ACCENTS])>> = const { Cell::new(None) };
}

/// The skin in use, by its place in [`ALL`].
pub(super) fn current() -> usize {
    CURRENT.get()
}

/// What is painted with now, for what is kept drawn (the ground, the logo's
/// halo): the skin in use, and the player's own accent where there is one.
/// The skin's place alone where there is none.
pub(super) fn look() -> usize {
    let own = OWN.get().map_or(0, |(wanted, _)| whole(wanted) as usize + 1);
    CURRENT.get() + (own << 8)
}

/// The logo's back, middle and belly in what is painted with now; none where it stays as it is
/// painted (Dusk without an accent of the player's own).
pub(super) fn fish() -> Option<[u32; 3]> {
    mudskipper_menu::skins::fish(current(), own())
}

/// Paints with skin `n` from now on (on this thread), without keeping it.
/// An accent of the player's own stays, fitted to the new skin's grounds.
pub(super) fn set(n: usize) {
    CURRENT.set(n.min(ALL.len() - 1));
    set_own(own());
}

/// The colours that show what skin `n` looks like: its night, and PLAY's two, its own whatever
/// accent the player typed.
pub(super) fn swatch(n: usize) -> [u32; 3] {
    [kit::NIGHT, kit::ROSE_BRIGHT, kit::ORANGE].map(|dusk| DUSK.iter().position(|&c| c == dusk).zip(ALL.get(n)).map_or(dusk, |(slot, skin)| skin.colours[slot]))
}

/// The accent of the player's own, as it was typed; none: the skin's.
pub(super) fn own() -> Option<[u8; 3]> {
    OWN.get().map(|(wanted, _)| wanted)
}

/// The same as it is written: `#F97316`.
pub(super) fn own_text() -> Option<String> {
    own().map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"))
}

/// Paints with the accent `wanted` from now on (on this thread), or with
/// the skin's own again, without keeping it.
pub(super) fn set_own(wanted: Option<[u8; 3]>) {
    OWN.set(wanted.map(|wanted| (wanted, own_colours(wanted, CURRENT.get()))));
}

/// `argb` in the skin in use: one of Dusk's colours the skins know becomes
/// the skin's own, its alpha kept; any other is as it was. An accent colour
/// becomes the player's own where there is one.
pub(super) fn paint(argb: u32) -> u32 {
    let n = CURRENT.get();
    let own = OWN.get();
    if n == 0 && own.is_none() {
        return argb;
    }
    let rgb = argb & 0x00ff_ffff;
    match DUSK.iter().position(|&c| c == rgb) {
        Some(slot) => (argb & 0xff00_0000) | own.filter(|_| slot < ACCENTS).map_or(ALL[n].colours[slot], |(_, own)| own[slot]),
        None => argb,
    }
}

/// The skin's own colour for Dusk's `rgb` (for GDI, which the canvas does
/// not paint: the night around a full-screen launcher, a text box's ground).
pub(super) fn rgb(rgb: u32) -> u32 {
    paint(rgb) & 0x00ff_ffff
}

/// Reads the kept choice (once, as the window opens). The files are in the launcher's folder.
pub(super) fn load() {
    if let Ok(root) = super::super::home() {
        set(std::fs::read_to_string(root.join(FILE)).map(|t| of_text(&t)).unwrap_or(0));
        set_own(std::fs::read_to_string(root.join(OWN_FILE)).ok().and_then(|t| colour(&t)));
    }
}

/// The accent `wanted` chosen in Settings (none: the skin's own again):
/// painted at once and kept for the next start.
pub(super) fn choose_own(wanted: Option<[u8; 3]>) {
    set_own(wanted);
    if cfg!(test) {
        // (The tests press every button: this file is the player's own.)
        return;
    }
    if let Ok(root) = super::super::home() {
        let file = root.join(OWN_FILE);
        match own_text() {
            Some(text) => {
                let _ = std::fs::create_dir_all(&root);
                let _ = std::fs::write(file, format!("{text}\n"));
            }
            None => {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Skin `n` chosen in Settings: painted at once and kept for the next start.
pub(super) fn choose(n: usize) {
    set(n);
    if cfg!(test) {
        // (2026-12-26: a test run set the player's own colours back to Dusk.)
        return;
    }
    if let Ok(root) = super::super::home() {
        let _ = std::fs::create_dir_all(&root);
        let _ = std::fs::write(root.join(FILE), format!("{}\n", ALL[current()].id));
    }
}

#[cfg(test)]
mod tests {
    use mudskipper_menu::skins::{contrast as told_apart, parts};

    use super::*;

    /// Dusk is the look as it was; each other skin gives every one of
    /// Dusk's colours a colour of its own, keeps the alpha, and leaves the
    /// status colours and white alone.
    #[test]
    fn every_skin_changes_the_ground_and_the_accent_and_nothing_else() {
        assert_eq!(ALL[0].colours, DUSK, "the kit's names are the shared table's Dusk");
        set(0);
        assert_eq!(paint(0x80ff72a8), 0x80ff72a8);
        for n in 1..ALL.len() {
            set(n);
            for (slot, &dusk) in DUSK.iter().enumerate() {
                let mine = paint(0x4000_0000 | dusk);
                assert_eq!(mine >> 24, 0x40, "{} {slot}: the alpha is kept", ALL[n].id);
                assert_ne!(mine & 0x00ff_ffff, dusk, "{} {slot}: its own colour", ALL[n].id);
            }
            for kept in [kit::TEAL, kit::AMBER, kit::RED, kit::INK, 0xffffff] {
                assert_eq!(paint(0xff00_0000 | kept), 0xff00_0000 | kept, "{}: {kept:06x} kept", ALL[n].id);
            }
        }
        set(0);
        // (No two of Dusk's colours alike: a slot would hide the next.)
        for (i, a) in DUSK.iter().enumerate() {
            assert!(!DUSK[i + 1..].contains(a), "{a:06x} twice");
        }
    }

    /// An accent of the player's own (2026-12-22): it takes the five accent
    /// colours' place on every skin and nothing else's, can be read on every
    /// skin's grounds whatever was typed, carries the skin's dark ink, stays
    /// when the skin is changed, and is gone again when it is taken back.
    #[test]
    fn an_accent_of_ones_own_takes_the_accents_place_and_stays_readable() {
        let c = |rgb: u32| parts(rgb);
        for wanted in [[0xf9, 0x73, 0x16], [0, 0, 0], [0x10, 0x10, 0x40], [255, 255, 255], [0x0c, 0x0b, 0x0a], [0, 0xff, 0]] {
            for n in 0..ALL.len() {
                set_own(None);
                set(n);
                let before: Vec<u32> = DUSK.iter().map(|&d| paint(0x8000_0000 | d)).collect();
                set_own(Some(wanted));
                assert_eq!((own(), look() & 0xff), (Some(wanted), n), "{}", ALL[n].id);
                for (slot, &dusk) in DUSK.iter().enumerate() {
                    let mine = paint(0x8000_0000 | dusk);
                    assert_eq!(mine >> 24, 0x80, "{} {slot}: the alpha is kept", ALL[n].id);
                    if slot >= ACCENTS {
                        assert_eq!(mine, before[slot], "{} {slot}: not an accent, as the skin has it", ALL[n].id);
                    }
                }
                for ground in [kit::NIGHT, kit::FIELD, super::super::shell::SIDE_RGB] {
                    let ground = c(rgb(ground));
                    assert!(told_apart(c(rgb(kit::ROSE)), ground) >= 4.5, "{} {wanted:?}: words in the accent", ALL[n].id);
                    for accent in [kit::ROSE_BRIGHT, kit::ROSE_HOT, kit::ORANGE, kit::ORANGE_HOT] {
                        assert!(told_apart(c(rgb(accent)), ground) >= 3.0, "{} {wanted:?}: {accent:06x} is seen", ALL[n].id);
                    }
                }
                // (PLAY's words, the open tab's: the skin's dark ink on the accent.)
                for accent in [kit::ROSE, kit::ROSE_BRIGHT, kit::ROSE_HOT, kit::ORANGE, kit::ORANGE_HOT] {
                    assert!(told_apart(c(rgb(kit::INK_DARK)), c(rgb(accent))) >= 4.5, "{} {wanted:?}: ink on {accent:06x}", ALL[n].id);
                }
            }
        }
        // As it was typed where it can be read; kept through a change of
        // skin; a look of its own for what is kept drawn; gone when taken back.
        set(0);
        set_own(Some([0xf9, 0x73, 0x16]));
        assert_eq!((rgb(kit::ROSE), rgb(kit::ROSE_BRIGHT), own_text().as_deref()), (0xf97316, 0xf97316, Some("#F97316")));
        let dusk_look = look();
        set(5);
        assert_eq!(own(), Some([0xf9, 0x73, 0x16]));
        assert!(look() != dusk_look && look() != 5);
        set_own(None);
        assert_eq!((own(), look(), rgb(kit::ROSE)), (None, 5, ALL[5].colours[0]));
        set(0);
        assert_eq!((look(), paint(0x80ff72a8)), (0, 0x80ff72a8));
    }

    /// The text on every skin stands out from its ground: the inks over the
    /// night and the side bars, and the dark ink on the accent (PLAY, the
    /// open tab).
    #[test]
    fn text_is_readable_on_every_skin() {
        fn luminance(rgb: u32) -> f64 {
            let part = |shift: u32| {
                let c = f64::from(rgb >> shift & 0xff) / 255.0;
                if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        }
        fn contrast(a: u32, b: u32) -> f64 {
            let (x, y) = (luminance(a), luminance(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        }
        for (n, skin) in ALL.iter().enumerate() {
            set(n);
            for ground in [kit::NIGHT, kit::FIELD, super::super::shell::SIDE_RGB] {
                let ground = rgb(ground);
                assert!(contrast(rgb(kit::SUBTEXT), ground) >= 7.0, "{}: subtext", skin.id);
                assert!(contrast(rgb(kit::DIM), ground) >= 4.5, "{}: dim", skin.id);
                assert!(contrast(rgb(kit::FAINT), ground) >= 3.0, "{}: faint", skin.id);
                assert!(contrast(rgb(kit::ROSE), ground) >= 4.5, "{}: accent text", skin.id);
            }
            for accent in [kit::ROSE_BRIGHT, kit::ORANGE, kit::ROSE_HOT, kit::ORANGE_HOT] {
                assert!(contrast(rgb(kit::INK_DARK), rgb(accent)) >= 4.5, "{}: dark ink on the accent", skin.id);
            }
        }
        set(0);
    }

    /// A colour on its way to another (a button under the mouse) is between the skin's own two
    /// all along, never between Dusk's.
    #[test]
    fn a_fading_colour_stays_the_skins() {
        for n in 0..ALL.len() {
            set(n);
            for (from, to) in [(kit::ROSE, kit::ROSE_HOT), (kit::ROSE_BRIGHT, kit::ROSE_HOT), (kit::ORANGE, kit::ORANGE_HOT), (kit::SUBTEXT, kit::INK), (kit::DIM, kit::ROSE)] {
                let (a, b) = (parts(rgb(from)), parts(rgb(to)));
                for step in 0..=20 {
                    let now = parts(rgb(kit::mix(0xff00_0000 | from, 0xff00_0000 | to, step as f32 / 20.0)));
                    for part in 0..3 {
                        assert!((a[part].min(b[part])..=a[part].max(b[part])).contains(&now[part]), "{} {from:06x} {step}: {now:?} between {a:?} and {b:?}", ALL[n].id);
                    }
                }
            }
        }
        set(0);
    }

    #[test]
    fn the_kept_choice_is_read_back() {
        assert_eq!(of_text("mangrove\n"), 4);
        assert_eq!(of_text("ember"), 5);
        assert_eq!(of_text("Sunset\n"), 6);
        assert_eq!(of_text("Ocean"), 1);
        assert_eq!(of_text("3"), 3);
        assert_eq!(of_text("1"), 2);
        assert_eq!(of_text(""), 0);
        assert_eq!(of_text("2"), 0);
    }
}
