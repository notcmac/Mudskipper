//! The launcher's skins, one table for the launcher and for what the engine draws in the game
//! (2026-12-30: a theme picked in the launcher is the theme of every menu in the game). The
//! launcher paints its window with [`ALL`]; the engine's menus and panels put each colour of
//! theirs through [`themed`] as they draw it.
//!
//! With Dusk, the launcher's default, and no accent of the player's own, every colour in the game
//! stays as it is. White, the greens, ambers and reds of a state and the medals stay on every
//! skin, so that what a colour means does not change with the look.

use std::path::Path;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub const SLOTS: usize = 25;
/// The accent colours are the first five slots: the accent, its brighter and its hot one, the
/// second colour of PLAY's sweep and that one hot.
pub const ACCENTS: usize = 5;

/// One skin: its name (a catalog key) and its colours: the accents, five grounds and the dark ink
/// (the night, a field, the side and top bars, the ink), three inks, the haze and the two glows,
/// and the launcher's raised grounds, cards and edges.
pub struct Skin {
    pub id: &'static str,
    pub name: &'static str,
    pub colours: [u32; SLOTS],
}

/// All of them, Dusk first (the default). A new one goes to the end: the themes kept as a number
/// ([`of_text`]) and the tests name some by their place.
pub const ALL: [Skin; 20] = [
    Skin {
        id: "dusk",
        name: "launcher.skin.dusk",
        colours: [
            0xf68ab2, 0xff72a8, 0xff8bbd, 0xff9e5c, 0xffb77d, // accent
            0x161022, 0x231736, 0x110b1b, 0x0e0916, 0x1a1022, // grounds, dark ink
            0xcfc3de, 0xab9ec0, 0x8d80a3, // inks
            0x281a3c, 0xd8487e, 0x5a2a8a, // haze, glows
            0x2b1f3f, 0x2c1d40, 0x211634, 0x21172f, 0x160f22, 0x0c0714, 0x060412, 0x0a0612, 0x4a2968,
        ],
    },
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
    // Overdrive: a night city in blue-black, acid yellow running into electric cyan.
    Skin {
        id: "overdrive",
        name: "launcher.skin.overdrive",
        colours: [
            0xf3e24b, 0xffe81f, 0xfff06a, 0x37dcff, 0x79eaff, // accent
            0x0f131e, 0x171e2f, 0x0b0f17, 0x090c12, 0x0b0e15, // grounds, dark ink
            0xcad2dd, 0x9baabf, 0x788ca8, // inks
            0x1b2742, 0xbdad00, 0x0d7fa8, // haze, glows
            0x1b2538, 0x212b43, 0x181f30, 0x192133, 0x101520, 0x07090e, 0x05070a, 0x080a10, 0x2d3e67,
        ],
    },
    // Vaporwave: deep indigo with an aqua-to-bubblegum accent.
    Skin {
        id: "vaporwave",
        name: "launcher.skin.vaporwave",
        colours: [
            0x7de8f2, 0x5fe0ee, 0x9df1f8, 0xff8fe2, 0xffb0ec, // accent
            0x110d27, 0x1c1642, 0x0d0a1e, 0x0a0818, 0x0c091c, // grounds, dark ink
            0xc6c6ea, 0x9a9ada, 0x7f7fd0, // inks
            0x1e1459, 0xd24fc4, 0x2b7fd0, // haze, glows
            0x211a4f, 0x251d58, 0x1b153f, 0x1c1643, 0x120e2b, 0x080612, 0x06050e, 0x090715, 0x2b1f74,
        ],
    },
    // Aurora: a polar night with a mint-to-violet accent.
    Skin {
        id: "aurora",
        name: "launcher.skin.aurora",
        colours: [
            0x7ef0c6, 0x55e8b0, 0x98f6d6, 0xb69cff, 0xcdbbff, // accent
            0x0a1721, 0x102433, 0x081219, 0x060e14, 0x071118, // grounds, dark ink
            0xc8dce0, 0x97bdc4, 0x71a5af, // inks
            0x10324b, 0x1da07b, 0x6a48c8, // haze, glows
            0x132b3d, 0x173549, 0x112635, 0x122838, 0x0b1924, 0x050b0f, 0x04080b, 0x060d12, 0x1e5176,
        ],
    },
    // Coral reef: deep teal water with coral running into sand.
    Skin {
        id: "reef",
        name: "launcher.skin.reef",
        colours: [
            0xff9c86, 0xff8a70, 0xffb3a1, 0xffd58e, 0xffe3b0, // accent
            0x0b2225, 0x0e2d32, 0x081a1d, 0x061416, 0x08181b, // grounds, dark ink
            0xc8dddf, 0x98c0c3, 0x73a9ad, // inks
            0x0f4b55, 0x127278, 0xb04a3c, // haze, glows
            0x11363d, 0x184c54, 0x11363c, 0x123a40, 0x0b2529, 0x051011, 0x040c0d, 0x061214, 0x1a6d7a,
        ],
    },
    // Toxic swamp: purple mud with slime green running into yellow.
    Skin {
        id: "toxic",
        name: "launcher.skin.toxic",
        colours: [
            0xb4f542, 0xa2f01c, 0xc6fa6c, 0xf2f04a, 0xf8f67e, // accent
            0x1b0e1f, 0x26152c, 0x150b18, 0x100912, 0x130a16, // grounds, dark ink
            0xd7c8df, 0xb498c3, 0x9a73ad, // inks
            0x3a1a44, 0x5f960f, 0x6a2a94, // haze, glows
            0x2e1934, 0x3c2045, 0x2b1731, 0x2d1934, 0x1d1021, 0x0c070e, 0x09050b, 0x0e0811, 0x592b69,
        ],
    },
    // Redline: carbon with racing red running into white heat.
    Skin {
        id: "redline",
        name: "launcher.skin.redline",
        colours: [
            0xff7a5e, 0xff6344, 0xff9179, 0xffd9cb, 0xffeae2, // accent
            0x151312, 0x231f1e, 0x100f0e, 0x0d0b0b, 0x0f0e0d, // grounds, dark ink
            0xd8d1cf, 0xb6a9a5, 0x9b8b85, // inks
            0x2d2726, 0xd02a12, 0x55201a, // haze, glows
            0x2a2625, 0x2f2a29, 0x221e1d, 0x24201f, 0x171514, 0x0a0909, 0x070706, 0x0b0a0a, 0x504644,
        ],
    },
    // Gold rush: warm black with old gold and champagne.
    Skin {
        id: "gold",
        name: "launcher.skin.gold",
        colours: [
            0xe6c36a, 0xe0b84c, 0xf0d283, 0xf6e3b4, 0xfdf0d2, // accent
            0x171511, 0x26221b, 0x12100d, 0x0e0d0a, 0x110f0c, // grounds, dark ink
            0xdcd7cb, 0xbeb49d, 0xa6997a, // inks
            0x332d22, 0xa67a21, 0x4c3a18, // haze, glows
            0x2e2a21, 0x343026, 0x26221b, 0x28241d, 0x191712, 0x0b0a08, 0x080706, 0x0d0c09, 0x584e3c,
        ],
    },
    // Ultraviolet: near black with electric violet running into blue.
    Skin {
        id: "ultraviolet",
        name: "launcher.skin.ultraviolet",
        colours: [
            0xb9a0ff, 0xa98bff, 0xc9b6ff, 0x74a9ff, 0x97c0ff, // accent
            0x100b1c, 0x181029, 0x0c0815, 0x090611, 0x0b0814, // grounds, dark ink
            0xd2cae8, 0xa99bd2, 0x8573c0, // inks
            0x20123f, 0x6d34ea, 0x2446b8, // haze, glows
            0x1c1330, 0x23183e, 0x1a112d, 0x1b122f, 0x110c1e, 0x07050d, 0x06040a, 0x09060f, 0x3b256f,
        ],
    },
    // Glacier: cold slate with ice white and pale blue.
    Skin {
        id: "glacier",
        name: "launcher.skin.glacier",
        colours: [
            0xcdeaff, 0xbfe4ff, 0xe4f5ff, 0x8fc7ff, 0xaed7ff, // accent
            0x151c22, 0x1b252c, 0x10161a, 0x0d1115, 0x0f1419, // grounds, dark ink
            0xc8d6df, 0x98b1c3, 0x7395ad, // inks
            0x283a4a, 0x5784a7, 0x35597c, // haze, glows
            0x212c36, 0x2f3f4d, 0x222d37, 0x24303b, 0x171f25, 0x0a0d10, 0x070a0c, 0x0b0f13, 0x364b5e,
        ],
    },
    // Sakura: soft charcoal with cherry blossom and cream.
    Skin {
        id: "sakura",
        name: "launcher.skin.sakura",
        colours: [
            0xffc3d6, 0xffafc8, 0xffd3e1, 0xffe2c4, 0xffeed9, // accent
            0x1a1617, 0x252022, 0x141112, 0x0f0d0e, 0x131011, // grounds, dark ink
            0xdbcdd0, 0xbaa0a7, 0xa27e87, // inks
            0x372d30, 0xbb778f, 0x5f4a58, // haze, glows
            0x2d2628, 0x3a3134, 0x2a2325, 0x2c2628, 0x1c1819, 0x0c0a0b, 0x090808, 0x0e0c0d, 0x514348,
        ],
    },
    // Espresso: dark roast with caramel and milk foam.
    Skin {
        id: "espresso",
        name: "launcher.skin.espresso",
        colours: [
            0xe3b98c, 0xdcab77, 0xeecaa4, 0xf4e0c6, 0xfbeedd, // accent
            0x1f1611, 0x33241b, 0x18110d, 0x130d0a, 0x16100c, // grounds, dark ink
            0xdfd3c8, 0xc3ac98, 0xad8e73, // inks
            0x452e1f, 0x976033, 0x54331f, // haze, glows
            0x3d2c21, 0x463226, 0x32241b, 0x35261d, 0x221812, 0x0f0b08, 0x0b0806, 0x110c09, 0x634530,
        ],
    },
    // Terminal: the black of an old screen with phosphor green.
    Skin {
        id: "terminal",
        name: "launcher.skin.terminal",
        colours: [
            0x74f58c, 0x4df06c, 0x95fba8, 0xb8ff9a, 0xd0ffba, // accent
            0x0b120c, 0x121e14, 0x080e09, 0x060b07, 0x080d09, // grounds, dark ink
            0xc9decc, 0x9ac19f, 0x75ab7d, // inks
            0x152a19, 0x1c8a38, 0x0f4a22, // haze, glows
            0x162518, 0x18291b, 0x111d13, 0x121f15, 0x0c140d, 0x050906, 0x040604, 0x060a07, 0x34603b,
        ],
    },
    // Cyberpunk: everything yellow on a blue that is almost black, cyan beside it. (The launcher
    // draws its angular lines over it: `window/cyber.rs`.)
    Skin {
        id: "cyberpunk",
        name: "launcher.skin.cyberpunk",
        colours: [
            0xfcee0a, 0xf9e900, 0xfff65a, 0xfff200, 0xfffa7d, // accent
            0x050a1a, 0x0b1531, 0x040815, 0x03060f, 0x070a12, // grounds, dark ink
            0xf0e98e, 0x74cfdd, 0x4aa3b4, // inks
            0x0a1f52, 0x8f8600, 0x00a9c4, // haze, glows
            0x101d42, 0x13214a, 0x0b1531, 0x0c1735, 0x080f24, 0x030611, 0x02040c, 0x040713, 0x6e680f,
        ],
    },
];

/// The launcher's mudskipper in each theme, in [`ALL`]'s order: the colours of its back, its middle
/// and its belly, chosen by eye. (Dusk's are for an accent of the player's own alone: without one
/// the picture stays as it is painted.)
const FISH: [[u32; 3]; ALL.len()] = [
    [0x3f35c8, 0xff3f98, 0xff9e5c], // dusk
    [0x2340b0, 0x2fa4ff, 0x4fe6cf], // ocean
    [0x4a1fb8, 0xff3fa8, 0x4fd8ff], // neon
    [0x3a3f4b, 0x979eac, 0xf0f1f4], // graphite
    [0x14614a, 0x43c07c, 0xd3e06a], // mangrove
    [0x8a2410, 0xf97316, 0xffc04d], // ember
    [0x8a2a72, 0xff5f95, 0xffb27f], // sunset
    [0x1b4fa0, 0x22c8e8, 0xffe81f], // overdrive
    [0x4436c0, 0x4fd6ee, 0xff8fe2], // vaporwave
    [0x6236c4, 0x1fc4ae, 0x98f6c4], // aurora
    [0x8a2a5e, 0xff7a60, 0xffd58e], // reef
    [0x1f6b3a, 0xa2f01c, 0xf2f04a], // toxic
    [0x6a1410, 0xf03a1e, 0xffc9b5], // redline
    [0x6e4a12, 0xdca838, 0xfaeac0], // gold
    [0x2f28b0, 0x9468ff, 0x74b4ff], // ultraviolet
    [0x245382, 0x7dbcf8, 0xe4f5ff], // glacier
    [0x8a4468, 0xff9dbd, 0xffe6cc], // sakura
    [0x5c3519, 0xc98d55, 0xf4e0c6], // espresso
    [0x0f5c28, 0x38d85a, 0xc8ff9a], // terminal
    [0x6e5a08, 0xf7e41c, 0xfffbb4], // cyberpunk
];

/// The mudskipper's back, middle and belly on skin `skin`; an accent of the player's own takes the
/// middle's place and its lighter one the belly's. Nothing where the picture stays as it is
/// painted: on Dusk without such an accent.
pub fn fish(skin: usize, own: Option<[u8; 3]>) -> Option<[u32; 3]> {
    let skin = skin.min(ALL.len() - 1);
    match own {
        Some(own) => {
            let own = own_colours(own, skin);
            Some([FISH[skin][0], own[ACCENT], own[SECOND]])
        }
        None => (skin != 0).then_some(FISH[skin]),
    }
}

/// The files the launcher keeps the choice in, in its own folder: the skin's id, and an accent of
/// the player's own (`#rrggbb`; no file where there is none).
pub const FILE: &str = "launcher-theme.txt";
pub const OWN_FILE: &str = "launcher-colour.txt";

/// The skin a kept `text` names: its id, or one of the 2026-12-17 themes' numbers (Neon Night is
/// Miami neon's nearest, Mono is Graphite's); Dusk for anything else.
pub fn of_text(text: &str) -> usize {
    let text = text.trim();
    ALL.iter().position(|s| s.id.eq_ignore_ascii_case(text)).unwrap_or(match text {
        "1" => 2,
        "3" => 3,
        _ => 0,
    })
}

/// A colour as the player types it: `#f97316`, `f97316` or `#f71`.
pub fn colour(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    let digits: Vec<u8> = digits.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    match digits[..] {
        [r, g, b] => Some([r * 17, g * 17, b * 17]),
        [a, b, c, d, e, f] => Some([a * 16 + b, c * 16 + d, e * 16 + f]),
        _ => None,
    }
}

/// How well two colours are told apart (WCAG's contrast, 1 to 21).
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let light = |c: [u8; 3]| {
        let part = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(c[0]) + 0.7152 * part(c[1]) + 0.0722 * part(c[2])
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `wanted` made lighter or darker until it is seen on `ground` (a contrast of 3, what WCAG asks
/// of a control), and the colour of text on it. A colour that is seen already stays as it was
/// typed.
pub fn accent_on(wanted: [u8; 3], ground: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    const BLACK: [u8; 3] = [0; 3];
    const WHITE: [u8; 3] = [255; 3];
    let better = |on: [u8; 3]| if contrast(on, WHITE) > contrast(on, BLACK) { WHITE } else { BLACK };
    let to = better(ground);
    let mixed = |n: u16| -> [u8; 3] { std::array::from_fn(|i| ((u16::from(wanted[i]) * (20 - n) + u16::from(to[i]) * n) / 20) as u8) };
    let accent = (0..=20).map(mixed).find(|&c| contrast(c, ground) >= 3.0).unwrap_or(to);
    (accent, better(accent))
}

pub fn parts(rgb: u32) -> [u8; 3] {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

pub fn whole([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// `colour` with `twentieths` of white in it.
fn lighter(colour: [u8; 3], twentieths: u16) -> [u8; 3] {
    std::array::from_fn(|i| ((u16::from(colour[i]) * (20 - twentieths) + 255 * twentieths) / 20) as u8)
}

/// The five accent colours `wanted` gives on skin `skin`. The accent is the colour as typed where
/// words in it can be read on the skin's grounds (the night, a field, the side bar: a contrast of
/// 4.5, as every skin's own accent has), else with as much white in it as that takes, from where
/// it can be seen there at all ([`accent_on`]); the brighter one is the same, and the others are
/// the accent with more white. The ink written on the accent stays the skin's dark one: it is
/// darker than these grounds, so an accent that can be read on them can be written on.
pub fn own_colours(wanted: [u8; 3], skin: usize) -> [u32; ACCENTS] {
    let grounds = [NIGHT, FIELD, SIDE].map(|slot| parts(ALL[skin.min(ALL.len() - 1)].colours[slot]));
    let read = |c: [u8; 3]| grounds.iter().all(|g| contrast(c, *g) >= 4.5);
    let (seen, _) = accent_on(wanted, grounds[0]);
    let accent = (0..=20).map(|n| lighter(seen, n)).find(|c| read(*c)).unwrap_or([255; 3]);
    [accent, accent, lighter(accent, 4), lighter(accent, 6), lighter(accent, 9)].map(whole)
}

// ---------------------------------------------------------------- in the game

// (Slots by name, for the table below.)
const ACCENT: usize = 0;
const BRIGHT: usize = 1;
const SECOND: usize = 3;
const SECOND_HOT: usize = 4;
const NIGHT: usize = 5;
const FIELD: usize = 6;
const SIDE: usize = 7;
const BAR: usize = 8;
const INK_DARK: usize = 9;
const SUBTEXT: usize = 10;
const DIM: usize = 11;
const FAINT: usize = 12;
const GLOW: usize = 14;
const RAISED: usize = 16;
const DEEP: usize = 22;
const BORDER: usize = 24;

/// What a colour of the game's panels is on another skin: one of its colours, or one between two
/// (how much of the second). Dusk's own colours give nearly the panel's by the same rule.
enum Is {
    Slot(usize),
    Between(usize, usize, f32),
}
use Is::{Between, Slot};

/// The colours the menus and panels in the game are painted with (`cmac-hle` `settings\sheet`,
/// `cmac-gpu` `overlay`, this crate's `paint` and `side`) that a skin has its own for.
const IN_GAME: [([u8; 3], Is); 32] = [
    // The accents: the focus and the figures, PLAY's rose and orange, the headings.
    ([246, 138, 178], Slot(ACCENT)),
    ([255, 112, 166], Slot(BRIGHT)),
    ([253, 116, 175], Slot(BRIGHT)),
    ([255, 154, 82], Slot(SECOND)),
    ([255, 188, 157], Slot(SECOND_HOT)),
    // Words: plain, dimmed, fainter, and what is switched off.
    ([222, 198, 228], Slot(SUBTEXT)),
    ([208, 196, 222], Slot(SUBTEXT)),
    ([213, 162, 212], Between(SUBTEXT, ACCENT, 0.4)),
    ([176, 162, 194], Between(DIM, SUBTEXT, 0.2)),
    ([164, 150, 184], Slot(DIM)),
    ([150, 138, 166], Slot(FAINT)),
    ([144, 130, 164], Slot(FAINT)),
    ([112, 96, 130], Between(FAINT, FIELD, 0.2)),
    // Ink on an accent.
    ([24, 16, 32], Slot(INK_DARK)),
    // The F1 menu's grounds.
    ([35, 22, 48], Slot(FIELD)),
    ([67, 33, 70], Between(FIELD, GLOW, 0.12)),
    ([25, 16, 36], Slot(NIGHT)),
    // The loading picture's.
    ([34, 19, 52], Slot(FIELD)),
    ([8, 5, 14], Slot(DEEP)),
    // The panels' cards at their corners, and the line round them.
    ([40, 22, 58], Between(FIELD, RAISED, 0.5)),
    ([68, 32, 78], Between(FIELD, GLOW, 0.12)),
    ([20, 11, 32], Slot(SIDE)),
    ([36, 17, 48], Slot(FIELD)),
    ([132, 96, 156], Between(BORDER, SUBTEXT, 0.45)),
    // The plain panels' ground, edge and bands.
    ([28, 16, 44], Slot(NIGHT)),
    ([46, 26, 66], Slot(RAISED)),
    ([102, 46, 90], Between(FIELD, GLOW, 0.37)),
    ([86, 40, 82], Between(FIELD, GLOW, 0.28)),
    ([70, 32, 68], Between(FIELD, GLOW, 0.19)),
    ([14, 8, 24], Slot(BAR)),
    ([22, 13, 36], Slot(NIGHT)),
    ([62, 55, 74], Between(FIELD, FAINT, 0.25)),
];

/// [`IN_GAME`]'s colours on skin `skin` with the player's own accent `own`, in the same order.
fn table(skin: usize, own: Option<[u8; 3]>) -> [[u8; 3]; IN_GAME.len()] {
    let mut colours = ALL[skin.min(ALL.len() - 1)].colours;
    let between = |a: u32, b: u32, much: f32| -> [u8; 3] {
        let (a, b) = (parts(a), parts(b));
        std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * much).round() as u8)
    };
    if let Some(own) = own {
        // The launcher's, with as much more white in it as it takes to be seen on F1's glass
        // (its brightest ground, a fifth of the game through it) with nothing but white behind.
        let glass = between(whole(between(colours[FIELD], colours[GLOW], 0.17)), 0xff_ffff, 0.2);
        let launchers = parts(own_colours(own, skin)[0]);
        let seen = (0..=20).map(|n| lighter(launchers, n)).find(|&c| contrast(c, glass) >= 3.1).unwrap_or([255; 3]);
        colours[..ACCENTS].copy_from_slice(&own_colours(seen, skin));
    }
    std::array::from_fn(|i| {
        let (rgb, is) = &IN_GAME[i];
        let (a, b, much) = match *is {
            Slot(a) => (a, a, 0.0),
            Between(a, b, much) => (a, b, much),
        };
        // (On Dusk only an accent of the player's own changes anything.)
        if skin == 0 && (own.is_none() || a.min(b) >= ACCENTS) {
            return *rgb;
        }
        between(colours[a], colours[b], much)
    })
}

/// The look in use in the game: nothing for Dusk without an accent of one's own, else a number
/// of its own for each skin and accent.
static LOOK: AtomicU64 = AtomicU64::new(0);
static TABLE: RwLock<[[u8; 3]; IN_GAME.len()]> = RwLock::new([[0; 3]; IN_GAME.len()]);

/// The look in use, for what is kept drawn: another number, another look.
pub fn look() -> u64 {
    LOOK.load(Ordering::Acquire)
}

/// Everything in the game is painted with skin `skin` and the accent `own` from now on.
pub fn wear(skin: usize, own: Option<[u8; 3]>) {
    let look = number(skin, own);
    if look != self::look() {
        *TABLE.write().unwrap_or_else(|e| e.into_inner()) = table(skin, own);
        LOOK.store(look, Ordering::Release);
    }
}

/// [`fish`] on the look in use.
pub fn worn_fish() -> Option<[u32; 3]> {
    fish_of(look())
}

/// The number of a look ([`look`]): the skin, and over it the accent of the player's own.
fn number(skin: usize, own: Option<[u8; 3]>) -> u64 {
    skin.min(ALL.len() - 1) as u64 | own.map_or(0, |c| (u64::from(whole(c)) + 1) << 8)
}

fn fish_of(look: u64) -> Option<[u32; 3]> {
    fish((look & 0xff) as usize, (look >> 8).checked_sub(1).map(|own| parts(own as u32)))
}

/// Reads the launcher's choice from its folder `home` and [`wear`]s it. A file that is missing or
/// says nothing known gives the default.
pub fn wear_kept(home: &Path) {
    let read = |name| std::fs::read_to_string(home.join(name)).unwrap_or_default();
    wear(of_text(&read(FILE)), colour(&read(OWN_FILE)));
}

/// `rgb` in the look in use: a colour of the game's panels that the skins know becomes the
/// skin's own; any other is as it was.
pub fn themed(rgb: [u8; 3]) -> [u8; 3] {
    if look() == 0 {
        return rgb;
    }
    match IN_GAME.iter().position(|(c, _)| *c == rgb) {
        Some(i) => TABLE.read().unwrap_or_else(|e| e.into_inner())[i],
        None => rgb,
    }
}

/// The same for a colour as the painters of `paint` and `side` have it.
pub fn themed_rgb((r, g, b): (u8, u8, u8)) -> (u8, u8, u8) {
    let [r, g, b] = themed([r, g, b]);
    (r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: [Option<[u8; 3]>; 5] = [None, Some([0xf9, 0x73, 0x16]), Some([0, 0, 0]), Some([255, 255, 255]), Some([0x20, 0x40, 0xff])];

    fn on(rgb: [u8; 3], skin: usize, own: Option<[u8; 3]>) -> [u8; 3] {
        IN_GAME.iter().position(|(c, _)| *c == rgb).map_or(rgb, |i| table(skin, own)[i])
    }

    /// The game's fish has the colours the launcher's has, whatever the skin and the accent.
    #[test]
    fn the_games_fish_is_the_launchers() {
        for n in 0..ALL.len() {
            for own in OWN {
                assert_eq!(fish_of(number(n, own)), fish(n, own), "{} {own:?}", ALL[n].id);
            }
        }
        assert_eq!(fish_of(0), None, "the default stays as it is painted");
    }

    /// With the launcher's default the game's menus and panels look exactly as before. An accent
    /// of one's own on Dusk changes the accents alone; every other skin gives each colour one of
    /// its own.
    #[test]
    fn the_default_changes_no_colour() {
        for (i, (rgb, is)) in IN_GAME.iter().enumerate() {
            assert_eq!(table(0, None)[i], *rgb, "{rgb:?} on Dusk");
            let accent = matches!(is, Slot(a) if *a < ACCENTS) || matches!(is, Between(a, b, _) if *a.min(b) < ACCENTS);
            assert_eq!(table(0, Some([0x20, 0xc0, 0x40]))[i] != *rgb, accent, "{rgb:?} with an accent of one's own");
            for (n, skin) in ALL.iter().enumerate().skip(1) {
                assert_ne!(table(n, None)[i], *rgb, "{rgb:?} on {}", skin.id);
            }
            assert!(!IN_GAME[i + 1..].iter().any(|(c, _)| c == rgb), "{rgb:?} twice");
            // Dusk's own colours by the same rule are the panel's, or all but: the rule is right.
            let colours = ALL[0].colours;
            let (a, b, much) = match *is { Slot(a) => (a, a, 0.0), Between(a, b, much) => (a, b, much) };
            let (a, b) = (parts(colours[a]), parts(colours[b]));
            for c in 0..3 {
                let would = f32::from(a[c]) + (f32::from(b[c]) - f32::from(a[c])) * much;
                assert!((would - f32::from(rgb[c])).abs() <= 40.0, "{rgb:?} is {would} in {c} by its rule");
            }
        }
        for kept in [[255, 255, 255], [246, 242, 250], [143, 226, 202], [255, 198, 96], [255, 110, 118], [68, 218, 202], [160, 190, 255], [0, 0, 0]] {
            assert!(!IN_GAME.iter().any(|(c, _)| *c == kept), "{kept:?} stays on every skin");
        }
    }

    /// A painted colour is never taken for one to be painted: a painter that puts a colour
    /// through twice gets the same one.
    #[test]
    fn no_skins_colour_is_one_of_the_panels() {
        for n in 0..ALL.len() {
            for own in OWN {
                for c in table(n, own) {
                    assert_eq!(on(c, n, own), c, "{} {own:?}: {c:?}", ALL[n].id);
                }
            }
        }
    }

    /// What the launcher keeps is what the game wears; anything unknown, or nothing, is Dusk.
    #[test]
    fn a_kept_choice_is_read_and_an_unknown_one_is_the_default() {
        assert_eq!((of_text("ocean\n"), of_text("Ember"), of_text("3")), (1, 5, 3));
        assert_eq!((of_text(""), of_text("a skin of tomorrow"), of_text("99")), (0, 0, 0));
        assert_eq!((colour("#F97316\n"), colour("f71"), colour(""), colour("#12345"), colour("red")), (Some([0xf9, 0x73, 0x16]), Some([255, 119, 17]), None, None, None));
    }

    /// Every skin, and accents of one's own on it, can be read in the game over a bright picture
    /// and a dark one: words, dimmed words, the picked row's outline, headings and warnings on
    /// the glass of F1 (a fifth of the game through it) and on F3's and F5's cards. At least as
    /// well as with Dusk, or as well as WCAG asks of text (4.5; 3 for the large letters of a
    /// heading, for the dimmed and for the outline).
    #[test]
    fn every_skin_can_be_read_over_a_bright_and_a_dark_picture() {
        const WARNING: [u8; 3] = [255, 198, 96];
        const OFF: [u8; 3] = [112, 96, 130];
        let mut hard = Vec::new();
        let words: [([u8; 3], f32); 9] = [
            ([246, 242, 250], 4.5), ([222, 198, 228], 4.5), ([208, 196, 222], 4.5), ([255, 188, 157], 3.0), (WARNING, 4.5),
            ([143, 226, 202], 4.5), ([246, 138, 178], 3.0), ([176, 162, 194], 3.0), (OFF, 1.5),
        ];
        let grounds = [[35, 22, 48], [67, 33, 70], [25, 16, 36], [40, 22, 58], [68, 32, 78], [20, 11, 32], [36, 17, 48]];
        for n in 0..ALL.len() {
            for own in OWN {
                for ground in grounds {
                    for behind in [0.0, 255.0f32] {
                        // (F1's glass blurs and dims what is behind it; a fifth is the most by default.)
                        let glass = |c: [u8; 3]| -> [u8; 3] { c.map(|v| (f32::from(v) * 0.8 + behind * 0.2).round() as u8) };
                        for (word, least) in words {
                            let (was, is) = (contrast(word, glass(ground)), contrast(on(word, n, own), glass(on(ground, n, own))));
                            if is < least && is < was * 0.97 {
                                hard.push(format!("{} {own:?}: {word:?} on {ground:?} over {behind}: {is:.2}, Dusk {was:.2}", ALL[n].id));
                            }
                        }
                    }
                }
                // Dark ink on the accents (the tags of F3, the keys of F1).
                for accent in [[246, 138, 178], [255, 112, 166], [255, 154, 82]] {
                    let is = contrast(on([24, 16, 32], n, own), on(accent, n, own));
                    if is < 4.5 {
                        hard.push(format!("{} {own:?}: ink on {accent:?}: {is:.2}", ALL[n].id));
                    }
                }
            }
        }
        assert!(hard.is_empty(), "hard to read:\n{}", hard.join("\n"));
    }
}
