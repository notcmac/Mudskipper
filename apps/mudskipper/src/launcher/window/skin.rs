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
//!
//! An accent of the player's own: it takes the place of the skin's five accent colours,
//! whatever the skin, made lighter only where it could not be read on that skin's
//! grounds. Kept in `launcher-colour.txt`; none by default.

use std::cell::Cell;

use super::super::comfort;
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
    // Sunset: warm plum night with a pink-to-peach accent.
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
    /// The accent the player typed, where there is one, and the five
    /// colours it gives on the skin in use ([`own_colours`]).
    static OWN: Cell<Option<([u8; 3], [u32; ACCENTS])>> = const { Cell::new(None) };
}

/// The accent colours are Dusk's first five slots: the accent, its brighter
/// and its hot one, the second colour of PLAY's sweep and that one hot.
const ACCENTS: usize = 5;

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

/// Paints with skin `n` from now on (on this thread), without keeping it.
/// An accent of the player's own stays, fitted to the new skin's grounds.
pub(super) fn set(n: usize) {
    CURRENT.set(n.min(ALL.len() - 1));
    set_own(own());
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

fn parts(rgb: u32) -> [u8; 3] {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

fn whole([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// `colour` with `twentieths` of white in it.
fn lighter(colour: [u8; 3], twentieths: u16) -> [u8; 3] {
    std::array::from_fn(|i| ((u16::from(colour[i]) * (20 - twentieths) + 255 * twentieths) / 20) as u8)
}

/// The five accent colours `wanted` gives on skin `skin`. The accent is the
/// colour as typed where words in it can be read on the skin's grounds (the
/// night, a field, the side bar: a contrast of 4.5, as every skin's own
/// accent has), else with as much white in it as that takes, from where it
/// can be seen there at all (`comfort::accent_on`); the brighter one is the
/// same, and the others are the accent with more white. The ink written on
/// the accent stays the skin's dark one: it is darker than these grounds,
/// so an accent that can be read on them can be written on.
fn own_colours(wanted: [u8; 3], skin: usize) -> [u32; ACCENTS] {
    // (Dusk's slots 5 to 7: `kit::NIGHT`, `kit::FIELD`, the side bar.)
    let grounds = [5, 6, 7].map(|slot| parts(ALL[skin.min(ALL.len() - 1)].colours[slot]));
    let read = |c: [u8; 3]| grounds.iter().all(|g| comfort::contrast(c, *g) >= 4.5);
    let (seen, _) = comfort::accent_on(wanted, grounds[0]);
    let accent = (0..=20).map(|n| lighter(seen, n)).find(|c| read(*c)).unwrap_or([255; 3]);
    [accent, accent, lighter(accent, 4), lighter(accent, 6), lighter(accent, 9)].map(whole)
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

/// The file an accent of the player's own is kept in, in the launcher's
/// folder: `#rrggbb`. No file: the skin's own accent.
const OWN_FILE: &str = "launcher-colour.txt";

/// Reads the kept choice (once, as the window opens).
pub(super) fn load() {
    if let Ok(root) = super::super::home() {
        set(std::fs::read_to_string(root.join(FILE)).map(|t| of_text(&t)).unwrap_or(0));
        set_own(std::fs::read_to_string(root.join(OWN_FILE)).ok().and_then(|t| comfort::colour(&t)));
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
                    assert!(comfort::contrast(c(rgb(kit::ROSE)), ground) >= 4.5, "{} {wanted:?}: words in the accent", ALL[n].id);
                    for accent in [kit::ROSE_BRIGHT, kit::ROSE_HOT, kit::ORANGE, kit::ORANGE_HOT] {
                        assert!(comfort::contrast(c(rgb(accent)), ground) >= 3.0, "{} {wanted:?}: {accent:06x} is seen", ALL[n].id);
                    }
                }
                // (PLAY's words, the open tab's: the skin's dark ink on the accent.)
                for accent in [kit::ROSE, kit::ROSE_BRIGHT, kit::ROSE_HOT, kit::ORANGE, kit::ORANGE_HOT] {
                    assert!(comfort::contrast(c(rgb(kit::INK_DARK)), c(rgb(accent))) >= 4.5, "{} {wanted:?}: ink on {accent:06x}", ALL[n].id);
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
