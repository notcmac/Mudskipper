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
//! red), white ink and the logo stay as they are on every skin, so what a
//! colour means does not change with the look.
//! (In place of the four-accent `hub::tint` of 2026-12-17, which changed the
//! accent alone and left the plum ground under it.)
//!
//! The skin is the painting thread's own: the window's, and each test's,
//! so the pictures of one skin are never painted in another's colours.

use std::cell::Cell;

use super::kit;

/// Dusk's colours a skin gives its own for, in this order.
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
const SLOTS: usize = 25;

/// The haze from the top bar down, and the two glows behind the pages:
/// Dusk's, the names `shell::backdrop` paints with.
pub(super) const HAZE: u32 = 0x281a3c;
pub(super) const GLOW_TOP: u32 = 0xd8487e;
pub(super) const GLOW_FOOT: u32 = 0x5a2a8a;

/// One skin: its name (a catalog key) and its colours, slot for slot with
/// [`DUSK`].
pub(super) struct Skin {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    colours: [u32; SLOTS],
}

/// The seven, Dusk first (the launcher's look until now, and the default).
/// Ember and Sunset since 2026-12-19, after two of vodka 0.8.0's six themes
/// (its charcoal-and-orange and its warm plum, `launcher/src/theme.css`,
/// skuza-oss/vodka, GPL-3.0-or-later), in our own names.
pub(super) const ALL: [Skin; 7] = [
    Skin { id: "dusk", name: "launcher.skin.dusk", colours: DUSK },
    // Deep ocean night: navy with a sky-to-aqua accent.
    Skin {
        id: "ocean",
        name: "launcher.skin.ocean",
        colours: [
            0x6cc4ff, 0x45b3ff, 0x7dd0ff, 0x4fe6cf, 0x7cf0dc, // accent
            0x0b1524, 0x14243a, 0x08101c, 0x060c16, 0x061220, // grounds, dark ink
            0xbfd0e4, 0x93a8c2, 0x7389a4, // inks
            0x10304e, 0x1f7fc8, 0x214a9c, // haze, glows
            0x192c45, 0x1a3150, 0x12243a, 0x13253c, 0x0b1728, 0x040a12, 0x030710, 0x050b15, 0x1d4a78,
        ],
    },
    // Miami neon: deep violet with a hot-pink-to-electric-cyan accent.
    Skin {
        id: "neon",
        name: "launcher.skin.neon",
        colours: [
            0xff6fc0, 0xff4fae, 0xff82c9, 0x4fd8ff, 0x7ee4ff, // accent
            0x140b24, 0x241440, 0x0f081b, 0x0c0616, 0x16082a, // grounds, dark ink
            0xd4c6ea, 0xab9cc8, 0x8b7daa, // inks
            0x33124f, 0xe0329a, 0x1c6fc0, // haze, glows
            0x2a1a46, 0x2e1b4c, 0x211438, 0x22143a, 0x150b28, 0x0a0514, 0x060310, 0x090514, 0x6a2a8a,
        ],
    },
    // Graphite: neutral greys with a white-to-silver accent.
    Skin {
        id: "graphite",
        name: "launcher.skin.graphite",
        colours: [
            0xe3e5ea, 0xf0f1f4, 0xffffff, 0xaeb4bf, 0xc6cad2, // accent
            0x131417, 0x1f2126, 0x0e0f11, 0x0b0c0e, 0x121316, // grounds, dark ink
            0xc9ccd3, 0xa1a5ae, 0x81858f, // inks
            0x24272d, 0x5d6370, 0x353944, // haze, glows
            0x26292f, 0x2b2e35, 0x1d1f24, 0x1e2025, 0x131417, 0x060708, 0x040405, 0x08090b, 0x3a3d45,
        ],
    },
    // Mangrove: deep green with a leaf-to-lime accent.
    Skin {
        id: "mangrove",
        name: "launcher.skin.mangrove",
        colours: [
            0x86dfa9, 0x62d592, 0x92e8b6, 0xd3e06a, 0xe1ea8e, // accent
            0x0c1612, 0x16261f, 0x08110d, 0x070d0b, 0x08140f, // grounds, dark ink
            0xc5d7cd, 0x9cb2a6, 0x7c9286, // inks
            0x15342a, 0x2a9a6c, 0x1f5a48, // haze, glows
            0x1b2e26, 0x1e342b, 0x15251f, 0x162720, 0x0d1814, 0x040a08, 0x030806, 0x050c09, 0x1f5a42,
        ],
    },
    // Ember: volcanic charcoal with an orange-to-amber accent.
    Skin {
        id: "ember",
        name: "launcher.skin.ember",
        colours: [
            0xfb8a3c, 0xf97316, 0xff9a52, 0xffb347, 0xffc670, // accent
            0x0c0b0a, 0x1c1917, 0x141210, 0x100e0d, 0x140900, // grounds, dark ink
            0xd6cfc7, 0xa89f96, 0x857b72, // inks
            0x221a14, 0xc2521a, 0x5a2e14, // haze, glows
            0x26221f, 0x2a2522, 0x1d1916, 0x1e1a17, 0x141210, 0x070605, 0x050403, 0x080706, 0x433b35,
        ],
    },
    // Sunset: warm plum night with a pink-to-peach accent (pinker since
    // 2026-12-19, as vodka 0.8.0's Sunset: pink first, peach second).
    Skin {
        id: "sunset",
        name: "launcher.skin.sunset",
        colours: [
            0xff7fae, 0xff6fa2, 0xff9cc2, 0xffa477, 0xffbb94, // accent
            0x130a10, 0x2a1724, 0x1d1019, 0x170c13, 0x1a0610, // grounds, dark ink
            0xf0d4e2, 0xc093aa, 0x9e6e87, // inks
            0x34142a, 0xf0609a, 0x8a2a62, // haze, glows
            0x362029, 0x3a2230, 0x24141b, 0x26151c, 0x180d12, 0x080406, 0x060304, 0x0a0507, 0x754356,
        ],
    },
];

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}

/// The skin in use, by its place in [`ALL`].
pub(super) fn current() -> usize {
    CURRENT.get()
}

/// Paints with skin `n` from now on (on this thread), without keeping it.
pub(super) fn set(n: usize) {
    CURRENT.set(n.min(ALL.len() - 1));
}

/// `argb` in the skin in use: one of Dusk's colours the skins know becomes
/// the skin's own, its alpha kept; any other is as it was.
pub(super) fn paint(argb: u32) -> u32 {
    let n = CURRENT.get();
    if n == 0 {
        return argb;
    }
    let rgb = argb & 0x00ff_ffff;
    match DUSK.iter().position(|&c| c == rgb) {
        Some(slot) => (argb & 0xff00_0000) | ALL[n].colours[slot],
        None => argb,
    }
}

/// The skin's own colour for Dusk's `rgb` (for GDI, which the canvas does
/// not paint: the night around a full-screen launcher, a text box's ground).
pub(super) fn rgb(rgb: u32) -> u32 {
    paint(rgb) & 0x00ff_ffff
}

/// The file the choice is kept in, in the launcher's folder (the one the
/// 2026-12-17 themes used; their numbers are read too).
const FILE: &str = "launcher-theme.txt";

/// The skin a kept `text` names: its id, or one of the 2026-12-17 themes'
/// numbers (Neon Night is Miami neon's nearest, Mono is Graphite's); Dusk
/// for anything else.
fn of_text(text: &str) -> usize {
    let text = text.trim();
    ALL.iter().position(|s| s.id.eq_ignore_ascii_case(text)).unwrap_or(match text {
        "1" => 2,
        "3" => 3,
        _ => 0,
    })
}

/// Reads the kept choice (once, as the window opens).
pub(super) fn load() {
    if let Ok(root) = super::super::home() {
        set(std::fs::read_to_string(root.join(FILE)).map(|t| of_text(&t)).unwrap_or(0));
    }
}

/// Skin `n` chosen in Settings: painted at once and kept for the next start.
pub(super) fn choose(n: usize) {
    set(n);
    if let Ok(root) = super::super::home() {
        let _ = std::fs::create_dir_all(&root);
        let _ = std::fs::write(root.join(FILE), format!("{}\n", ALL[current()].id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dusk is the look as it was; each other skin gives every one of
    /// Dusk's colours a colour of its own, keeps the alpha, and leaves the
    /// status colours and white alone.
    #[test]
    fn every_skin_changes_the_ground_and_the_accent_and_nothing_else() {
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
