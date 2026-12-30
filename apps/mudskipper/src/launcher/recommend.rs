//! Ready Check's "Recommended settings for your card" (2026-12-19):
//! card by card, without giving up the picture on an older card.
//!
//! Series S is the console's lower profile: shorter detail distances (trees, cars and
//! props popping in), coarser shadows and water. An RTX 4070 player saw exactly that.
//!
//! Now every card gets a whole set, by its maker, its generation, whether it is a slower
//! card of its generation (an xx50 or xx60) and its memory: the console profile, the
//! output, the upscaler, ray tracing, frame generation, the detail distance, the
//! streaming budget and the textures. Cards of 10 GB and more have the game's own
//! streaming budget, as another port runs them (it lowers nothing on a card of 10 GiB or
//! more). (A budget of 3000 MB was given here for a few hours on 2026-12-19. The Series X
//! profile's 6236 MB is the title's total pool, its bookkeeping of the arena; what it
//! streams is held by its ten category budgets, 2618 MB together, and 3000 MB scaled
//! those to 48%, the textures' from 1855 to 892 MB: coarser textures where a 12 GB card
//! has the room. Measured on the rig as a 12 GB card, Series X at 1440p, DLSS Quality,
//! rays Low and the detail distance High: 8.5 GB of the card in use, another port GB.)
//!
//! 2026-12-30: every card gets what the preset the first setup marks for it ([`profile_for`])
//! sets, so that a player of that preset is told to change nothing: Series S and textures a
//! level down with Performance also on an xx50, xx60 or x600 of 10 GB and more. The output is
//! no preset's. Two limits of the memory stay below the preset: rays Low, not Medium, with
//! Balanced on 11 to 13 GB, and textures a level down with an AMD card's Potato. One line is
//! above it: rays Low, not Off, on a card of 10 GB that is no slower one. With rays Off shop
//! windows lose their reflections, and a flight as a 10 GB card used 6.5 GB at 1440p with
//! rays Low.
//!
//! 2026-12-24, an RTX 5070 Ti taken for smaller cards (`CMAC_CARD_LIKE_MB`),
//! Series S at 1080p, a city flight: as an RTX 4060 (7,188 MB for the game)
//! 4,894 MB in use without rays and 5,124 MB with rays Low, 73.6 and 74.6
//! fps; as a 6 GB card (5,187 MB) 4,760 MB without rays and with full
//! textures. So rays Low fit an RTX card of 8 GB, and the table gave them to it until
//! 2026-12-30; its preset traces none. No real card of that size has been measured, and no
//! AMD one.
//!
//! Since 2026-12-23 it agrees with the presets on a card of 10 GB or more: the console's
//! detail distances and Ray Reconstruction where the card is quick enough for it
//! ([`ray_reconstruction_suits`]). Frame generation is no longer recommended to anyone;
//! whoever has it on keeps it.
//!
//! The same day: Balanced on every card of 10 GB or
//! more that is none of the slower ones, the CMAC profile on the fastest ([`profile_for`]);
//! and one table for every maker, since one engine plays on them all. AMD's was that of the
//! engine it had: High rays on a 16 GB card, none on a 12 GB one.
//!
//! Nothing changes until the player presses Apply.

use mudskipper_core::i18n::{format as tf, text as t};

use super::choices::{Choices, DRAW, GRAPHICS, Maker, OUTPUTS, PROFILES, RT_LEVELS, rt_level_on, shown};

/// cmac's texture detail switch.
const TEXTURE_DETAIL: &str = "CMAC_TEXTURE_DETAIL";
/// cmac's streaming budget, a start option kept in Extra (`cmac::experimental`).
const STREAM_BUDGET: &str = "start.stream_budget";

const GB: u64 = 1 << 30;
/// The least memory, in whole GB, with which textures a level or two up are left as the player
/// has them (2026-12-30). Under it the memory is the limit (the module comment: 11 to 13 GB).
const TEXTURES_UP_GB: u64 = 14;

/// What a line sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Set {
    /// The Series S profile.
    Console(bool),
    Output(usize),
    /// A profile of [`PROFILES`], DLSS on an RTX card.
    Upscaler(usize),
    /// A level of [`RT_LEVELS`] (0: off).
    RayTracing(usize),
    /// DLSS Ray Reconstruction, with the raw reflections that come on by themselves with it. (Not
    /// Crisp since 2026-12-26: it is for the best picture, "Balanced" has none either.)
    RayReconstruction(bool),
    Draw(usize),
    /// MB, `None`: the game's own.
    Stream(Option<u32>),
    /// Texture detail levels down (0: the default). Never up: a level up is the player's own.
    Textures(u8),
    Graphics(usize),
}

/// One recommended setting: what it is, as set now, as recommended, and
/// whether this launcher can set it for the engine that plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub(super) name: &'static str,
    pub(super) now: String,
    pub(super) wanted: String,
    /// Already as recommended.
    pub(super) matches: bool,
    pub(super) set: Set,
}

/// The recommendation for a card and the choices `c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Advice {
    /// The card's memory in whole GB (`None`: not known).
    pub(super) vram_gb: Option<u64>,
    /// The card's name as Windows has it.
    pub(super) card: String,
    pub(super) lines: Vec<Line>,
}

impl Advice {
    /// The lines Apply would change.
    pub(super) fn to_apply(&self) -> usize {
        self.lines.iter().filter(|l| !l.matches).count()
    }

    /// One sentence for the card's state.
    pub(super) fn summary(&self) -> String {
        match self.vram_gb {
            None => t("launcher.lowend.unknown").to_owned(),
            Some(gb) if self.to_apply() == 0 => tf("launcher.lowend.card_matches", &[&self.card, &gb]),
            Some(gb) => tf("launcher.lowend.for_card", &[&self.card, &gb]),
        }
    }
}

/// The card's kind, as the table groups it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Card {
    /// RTX generation (20, 30, 40, 50); 0 for any other card.
    pub(super) rtx: u32,
    /// An xx50 or xx60: slower than its memory suggests.
    pub(super) slow: bool,
    /// Memory in whole GB.
    pub(super) gb: u64,
    pub(super) amd: bool,
}

/// The card `name` of `bytes` of memory, as the table groups it.
pub(super) fn card(name: &str, bytes: u64) -> Card {
    let upper = name.to_ascii_uppercase();
    let number = |tag: &str| -> Option<u32> {
        let rest = &upper[upper.find(tag)? + tag.len()..];
        let digits: String = rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    let gb = (bytes + GB / 2) / GB;
    let amd = upper.contains("RADEON") || upper.contains("AMD");
    match number("RTX") {
        Some(n) if (2000..6000).contains(&n) => Card { rtx: n / 1000 * 10, slow: matches!(n % 1000 / 10, 5 | 6), gb, amd: false },
        _ => {
            // (An RX 9060 is named as NVIDIA's are; an RX 7600 is not.)
            let rx = number("RX").unwrap_or(0);
            let class = if rx >= 9000 { rx % 100 / 10 } else { rx % 1000 / 100 };
            Card { rtx: 0, slow: matches!(class, 5 | 6), gb, amd }
        }
    }
}

/// The settings the table gives `card` on a screen of `screen_h` lines.
pub(super) fn table(card: Card, screen_h: Option<u32>) -> Vec<Set> {
    let tall = screen_h.is_none_or(|h| h >= 1440);
    // The output is no preset's: 1080p under 10 GB and on a slower card under 14 GB.
    let output = if tall && (card.gb >= 14 || card.gb >= 10 && !card.slow) { 2 } else { 1 };
    let preset = profile_for(card, screen_h);
    let potato = preset == "potato";
    let series_s = potato || preset == "low";
    let graphics = GRAPHICS.iter().position(|g| g.0 == if potato { "low" } else { "console" }).unwrap_or(2);
    let upscaler = match preset {
        "potato" => 6,
        "low" => 3,
        "medium" => 2,
        _ => 1,
    };
    let rays = match card.gb {
        // As the presets on a card under 10.5 GB (`window::profiles::small_card`).
        ..=9 => 0,
        10 if card.slow => 0,
        _ if series_s => 1,
        // On 10 GB more than Balanced has, for the reflections in shop windows (module comment).
        // From 11 GB on less than Balanced has: the memory's limit (2026-12-19, the rig as a
        // 12 GB card: Low cost about 3 of 57 fps and fit, 8.5 GB of the card at 1440p).
        10..=13 => 1,
        // (High before 2026-12-21: it would cost players too much of their frame rate.)
        _ => 2,
    };
    let textures = match preset {
        // (An AMD card's Potato has them full; on so small a card one level down stays.)
        "potato" if !card.amd => 2,
        "potato" | "low" => 1,
        _ => 0,
    };
    let mut out = vec![
        Set::Graphics(graphics),
        Set::Console(series_s),
        Set::Output(output),
        Set::Upscaler(upscaler),
        Set::RayTracing(rays),
        Set::RayReconstruction(rays > 0 && card.runs_ray_reconstruction()),
        Set::Draw(0),
        Set::Stream(None),
        Set::Textures(textures),
    ];
    // (NVIDIA RTX's alone: no line of it on another card.)
    out.retain(|set| card.rtx > 0 || !matches!(set, Set::RayReconstruction(_)));
    out
}

impl Card {
    /// Whether Ray Reconstruction is worth its time on this card: an RTX 40 or 50 that is
    /// none of the slower ones, with the memory for it. (Its model takes an older card far
    /// longer; it can be turned on there by hand.)
    pub(super) fn runs_ray_reconstruction(self) -> bool {
        self.rtx >= 40 && !self.slow && self.gb >= 10
    }
}

/// The preset for a card (2026-12-24, the consoles' presets): Potato for 4 GB or less, Low (the
/// Series S) to 9 GB and on a slow card, High (the PS5 Pro) on 23 GB and more but an RTX 30's,
/// else Medium (the Series X).
pub(super) fn profile_for(card: Card, _screen_h: Option<u32>) -> &'static str {
    match card.gb {
        ..=4 => "potato",
        5..=9 => "low",
        _ if card.slow => "low",
        23.. if card.rtx != 30 => "high",
        _ => "medium",
    }
}

/// Whether the CMAC profile has Ray Reconstruction on this PC's card. Yes where the card is
/// not known, and in the tests. (Asked at every paint of the page: worked out once.)
pub(super) fn ray_reconstruction_suits() -> bool {
    static SUITS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(test) || *SUITS.get_or_init(|| crate::launcher::pc::pc().card.as_ref().is_none_or(|(_, name, bytes)| card(name, *bytes).runs_ray_reconstruction()))
}

/// The value of `key` in Extra settings' text, where typed (the last one, as
/// cmac's own reading of Extra, `cmac::typed`, keeps it).
fn typed(extra: &str, key: &str) -> Option<String> {
    extra.split([';', '\n']).filter_map(|p| p.split_once('=')).rfind(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim().to_owned())
}

/// The recommendation for the choices `c` on the card `name` of `vram`
/// bytes, on a screen of `screen_h` lines (`None`: this PC's own screen).
pub(super) fn advice(c: &Choices, name: &str, vram: Option<u64>, screen_h: Option<u32>) -> Advice {
    let vram_gb = vram.filter(|&v| v > 0).map(|v| (v + GB / 2) / GB);
    let Some(bytes) = vram.filter(|&v| v > 0) else {
        return Advice { vram_gb, card: name.to_owned(), lines: Vec::new() };
    };
    let rtx = c.maker == Maker::NvidiaRtx;
    let on_off = |on: bool| t(if on { "launcher.lowend.on" } else { "launcher.lowend.off" }).to_owned();
    let upscaler = |fsr: usize| -> String {
        let name = PROFILES.get(fsr).map_or("", |p| shown(p.1));
        if rtx && fsr != 0 { name.replacen("FSR", "DLSS", 1) } else { name.to_owned() }
    };
    let rt_now = if c.ray_tracing { rt_level_on(c.maker, c.rt_level.max(1)) } else { 0 };
    let stream_now = typed(&c.extra, STREAM_BUDGET).and_then(|v| v.parse::<u32>().ok());
    // (Levels down; under 0, the levels up of `up1` and `up2`.)
    let tex_now: i8 = typed(&c.extra, TEXTURE_DETAIL).map_or(0, |v| match v.to_ascii_lowercase().as_str() {
        "up1" => -1,
        "up2" => -2,
        v => v.parse::<u8>().map_or(0, |n| n.min(2) as i8),
    });
    // A level up stays on a card with the memory for it, where the table has the default.
    let tex_fits = |n: u8| tex_now == n as i8 || tex_now < 0 && n == 0 && vram_gb.is_some_and(|gb| gb >= TEXTURES_UP_GB);
    let textures = |n: i8| {
        t(match n {
            ..=-2 => "menu.choice.2_levels_up",
            -1 => "menu.choice.1_level_up",
            0 => "menu.value.default",
            1 => "launcher.lowend.textures_one",
            _ => "launcher.lowend.textures_two",
        })
        .to_owned()
    };
    let stream = |mb: Option<u32>| mb.map_or_else(|| t("launcher.lowend.game_own").to_owned(), |mb| format!("{mb} MB"));
    let screen_h = screen_h.or_else(|| super::choices::screen().map(|(_, h, _)| h));
    let lines = table(card(name, bytes), screen_h)
        .into_iter()
        // (Medium is High on an RTX card, 2026-12-29: `choices::rt_offered`.)
        .map(|set| if let Set::RayTracing(r) = set { Set::RayTracing(rt_level_on(c.maker, r)) } else { set })
        .map(|set| {
            let (name, now, wanted, matches) = match set {
                Set::Graphics(g) => (t("launcher.graphics.label"), GRAPHICS.get(c.graphics).map_or("", |x| shown(x.1)).to_owned(), shown(GRAPHICS[g].1).to_owned(), c.graphics == g),
                Set::Console(s) => (t("launcher.lowend.series_s"), on_off(c.series_s), on_off(s), c.series_s == s),
                Set::Output(o) => (t("launcher.output.label"), OUTPUTS.get(c.output).map_or("", |x| shown(x.1)).to_owned(), shown(OUTPUTS[o].1).to_owned(), c.output == o),
                Set::Upscaler(p) => (t("launcher.fsr.label"), upscaler(c.fsr), upscaler(p), c.fsr == p && (!rtx || c.dlss)),
                Set::RayTracing(r) => (t("launcher.ray_tracing.label"), shown(RT_LEVELS[rt_now].1).to_owned(), shown(RT_LEVELS[r].1).to_owned(), rt_now == r),
                Set::RayReconstruction(on) => {
                    let now = super::more_better::ray_reconstruction_on(c);
                    (t("setting.ray_reconstruction.label"), on_off(now), on_off(on), now == on)
                }
                Set::Draw(d) => (t("launcher.draw.label"), shown(DRAW[c.draw.min(DRAW.len() - 1)].1).to_owned(), shown(DRAW[d].1).to_owned(), c.draw == d),
                Set::Stream(mb) => (t("launcher.lowend.stream"), stream(stream_now), stream(mb), stream_now == mb),
                Set::Textures(n) => (t("launcher.lowend.textures"), textures(tex_now), textures(n as i8), tex_fits(n)),
            };
            Line { name, now, wanted, matches, set }
        })
        .collect();
    Advice { vram_gb, card: name.to_owned(), lines }
}

/// Puts the recommendation into `c`; how many settings changed.
pub(super) fn apply(c: &mut Choices, advice: &Advice) -> usize {
    let mut changed = 0;
    for line in advice.lines.iter().filter(|l| !l.matches) {
        match line.set {
            Set::Graphics(g) => super::more_better::choose(c, g),
            Set::Console(s) => c.series_s = s,
            Set::Output(o) => c.output = o,
            Set::Upscaler(p) => {
                c.fsr = p;
                if c.maker == Maker::NvidiaRtx {
                    c.dlss = true;
                }
            }
            Set::RayTracing(r) => {
                c.ray_tracing = r > 0;
                if r > 0 {
                    c.rt_level = r;
                }
            }
            // (A ray tracing quality the player chose stays with it, and goes with it.)
            Set::RayReconstruction(true) => super::more_better::set_ray_reconstruction(c, true),
            Set::RayReconstruction(false) => super::more_better::set_ray_reconstruction_whole(c, false),
            Set::Draw(d) => c.draw = d,
            Set::Stream(mb) => c.extra = with_typed(&c.extra, STREAM_BUDGET, mb.map(|mb| mb.to_string()).as_deref()),
            Set::Textures(n) => c.extra = with_typed(&c.extra, TEXTURE_DETAIL, (n > 0).then(|| n.to_string()).as_deref()),
        }
        changed += 1;
    }
    changed
}

/// Extra settings' text with `key=value` in place of any `key` typed before
/// (`None`: `key` taken out), everything else as it was.
pub(super) fn with_typed(extra: &str, key: &str, value: Option<&str>) -> String {
    let mut parts: Vec<String> = extra
        .split([';', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .filter(|p| p.split_once('=').is_none_or(|(k, _)| !k.trim().eq_ignore_ascii_case(key)))
        .map(str::to_owned)
        .collect();
    if let Some(value) = value {
        parts.push(format!("{key}={value}"));
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sets(name: &str, gb: u64) -> Vec<Set> {
        table(card(name, gb * GB), Some(1440))
    }

    #[test]
    fn cards_are_told_apart_by_generation_speed_and_memory() {
        assert_eq!(card("NVIDIA GeForce RTX 4070", 12 * GB), Card { rtx: 40, slow: false, gb: 12, amd: false });
        assert_eq!(card("NVIDIA GeForce RTX 3060 Ti", 8 * GB), Card { rtx: 30, slow: true, gb: 8, amd: false });
        assert_eq!(card("NVIDIA GeForce RTX 5070 Ti", 16 * GB), Card { rtx: 50, slow: false, gb: 16, amd: false });
        assert!(card("AMD Radeon RX 7600", 8 * GB).slow);
        assert!(card("AMD Radeon RX 9060 XT", 16 * GB).slow && !card("AMD Radeon RX 9070 XT", 16 * GB).slow && !card("AMD Radeon RX 7900 XTX", 24 * GB).slow);
    }

    /// No card of 10 GB or more but the slower ones, whose preset is Performance, is sent to the
    /// Series S profile or gets lower textures.
    #[test]
    fn mid_range_cards_keep_their_fidelity() {
        for (name, gb) in [("RTX 4070", 12), ("RTX 4070 Ti", 12), ("RTX 3080", 10), ("RTX 5070", 12), ("RTX 4080", 16)] {
            let s = sets(name, gb);
            assert!(s.contains(&Set::Console(false)), "{name}");
            assert!(s.contains(&Set::Draw(0)), "{name}: the console's, as the CMAC profile");
        }
        for (name, gb) in [("RTX 3070", 8), ("RTX 4060", 8), ("RTX 3060 Ti", 8), ("RTX 4070", 12), ("RTX 4090", 24)] {
            let s = sets(name, gb);
            assert_eq!(s.contains(&Set::Textures(0)), gb >= 10, "{name}");
            assert!(s.contains(&Set::Draw(0)), "{name}");
        }
        // 10 GB and more: the game's own streaming budget, as another port (a lower one
        // scales the title's texture budgets down).
        for (name, gb) in [("RTX 4070", 12), ("RTX 3080", 10), ("RTX 3060", 12), ("RTX 5070", 12), ("RTX 4080", 16)] {
            assert!(sets(name, gb).contains(&Set::Stream(None)), "{name}");
        }
        assert!(sets("RTX 4070", 12).contains(&Set::Output(2)));
        // Ray Reconstruction on the cards that have the time and the memory for it.
        for (name, gb, wanted) in [
            ("RTX 4070", 12, Some(true)),
            ("RTX 5070 Ti", 16, Some(true)),
            ("RTX 4060 Ti", 16, Some(false)),
            ("RTX 3080", 10, Some(false)),
            ("RTX 3090", 24, Some(false)),
            ("RTX 4060", 8, Some(false)),
            ("RTX 2060", 6, Some(false)),
        ] {
            let said = sets(name, gb).into_iter().find_map(|s| if let Set::RayReconstruction(on) = s { Some(on) } else { None });
            assert_eq!(said, wanted, "{name}");
        }
        // Medium (the Series X) on every card of 10 GB or more that is none of the slower ones,
        // High (the PS5 Pro) on the fastest; the upscaler's mode is the preset's on every screen.
        for (name, gb, lines, upscaler, preset) in [
            ("RTX 4070 Ti", 12, 1440, 2, "medium"),
            ("RTX 5070", 12, 2160, 2, "medium"),
            ("RTX 4070 Ti", 12, 1080, 2, "medium"),
            ("RTX 3080", 10, 1440, 2, "medium"),
            ("RTX 5070 Ti", 16, 1440, 2, "medium"),
            ("RTX 5080", 16, 2160, 2, "medium"),
            ("RTX 3090", 24, 1440, 2, "medium"),
            ("RTX 4090", 24, 2160, 1, "high"),
            ("RX 6700 XT", 12, 1440, 2, "medium"),
            ("RX 9070 XT", 16, 1440, 2, "medium"),
            ("RX 7800 XT", 16, 1080, 2, "medium"),
            ("RX 7900 XTX", 24, 1440, 1, "high"),
            ("RX 9060 XT", 16, 1440, 3, "low"),
            ("RX 7600", 8, 1080, 3, "low"),
            ("RTX 4060 Ti", 16, 1440, 3, "low"),
            ("RTX 4060", 8, 1440, 3, "low"),
            ("RTX 2060", 6, 1080, 3, "low"),
        ] {
            let card = card(name, gb * GB);
            assert!(table(card, Some(lines)).contains(&Set::Upscaler(upscaler)), "{name} at {lines}");
            assert_eq!(profile_for(card, Some(lines)), preset, "{name} at {lines}");
        }
        // 16 GB: rays Medium (2026-12-21) and the console's detail distances (2026-12-23).
        for (name, gb) in [("RTX 5070 Ti", 16), ("RTX 4080", 16), ("RTX 4090", 24), ("RTX 5090", 32)] {
            let s = sets(name, gb);
            assert!(s.contains(&Set::RayTracing(2)) && s.contains(&Set::Draw(0)), "{name}");
            assert!(!s.contains(&Set::RayTracing(3)), "{name}");
        }
        // No RTX card of 10 GB or more is told to turn rays Off (every ray
        // misses then: no reflections in windows).
        for (name, gb) in [("RTX 3080", 10), ("RX 6700", 10)] {
            assert!(sets(name, gb).contains(&Set::RayTracing(1)), "{name}");
        }
        for (name, gb) in [("RTX 2080 Ti", 11), ("RTX 3060", 12), ("RTX 4070", 12), ("RTX 4060 Ti", 16), ("RTX 5060 Ti", 16)] {
            assert!(!sets(name, gb).contains(&Set::RayTracing(0)), "{name}");
        }
        assert!(sets("RTX 5070 Ti", 16).contains(&Set::Stream(None)));
        // 2026-12-23. An AMD card by the same table: rays Low on 12 GB and on an x600, Medium
        // from 16 GB on, never High or Off; nothing said of Ray Reconstruction, which it has not.
        for (name, gb, rays, series_s) in [
            ("RX 6700 XT", 12, 1, false),
            ("RX 6800 XT", 16, 2, false),
            ("RX 9060 XT", 16, 1, true),
            ("RX 7800 XT", 16, 2, false),
            ("RX 9070", 16, 2, false),
            ("RX 7900 XTX", 24, 2, false),
        ] {
            let s = sets(name, gb);
            assert!(s.contains(&Set::RayTracing(rays)) && s.contains(&Set::Console(series_s)) && s.contains(&Set::Draw(0)), "{name}");
            assert!(!s.iter().any(|x| matches!(x, Set::RayReconstruction(_))), "{name}");
        }
        // 8 GB: as "Performance" there, on a quick card and a slow one alike (2026-12-30).
        for name in ["RTX 4060", "RTX 3070", "RTX 2080", "RX 7600"] {
            let s = sets(name, 8);
            assert!([Set::Console(true), Set::Upscaler(3), Set::RayTracing(0), Set::Textures(1)].iter().all(|x| s.contains(x)), "{name}");
        }
        // Under 7 GB: textures down.
        assert!(sets("RTX 2060", 6).contains(&Set::Textures(1)) && sets("RTX 2060", 6).contains(&Set::RayTracing(0)));
    }

    /// Apply sets each line, Extra's other settings kept; a second Apply has
    /// nothing left.
    #[test]
    fn apply_sets_every_line_and_then_matches() {
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: true, extra: "MUD_X=1; CMAC_TEXTURE_DETAIL=2; start.stream_budget=3000".into(), ..Choices::default() };
        let a = advice(&c, "NVIDIA GeForce RTX 4070", Some(12 * GB), Some(1440));
        assert!(a.to_apply() > 0);
        assert!(!a.summary().contains("launcher."));
        {
            apply(&mut c, &a);
            assert!(!c.series_s && super::super::more_better::ray_reconstruction_on(&c) && !c.extra.contains("CMAC_RT_QUALITY"));
            assert!(c.extra.contains("MUD_X=1") && !c.extra.contains("start.stream_budget") && !c.extra.contains("CMAC_TEXTURE_DETAIL"), "{}", c.extra);
            assert_eq!(advice(&c, "NVIDIA GeForce RTX 4070", Some(12 * GB), Some(1440)).to_apply(), 0);
        }
    }

    /// 2026-12-30: a card short of memory with textures a level or two up is told the table's
    /// again, one with room keeps them, and none is ever told a level up.
    #[test]
    fn finer_textures_are_advised_back_where_the_memory_is_short() {
        for (name, gb, kept, then) in [
            ("NVIDIA GeForce RTX 4060", 8, false, Some("1")),
            ("NVIDIA GeForce RTX 3080", 10, false, None),
            ("NVIDIA GeForce RTX 4070", 12, false, None),
            ("NVIDIA GeForce RTX 5070 Ti", 16, true, None),
            ("NVIDIA GeForce RTX 4090", 24, true, None),
        ] {
            for up in ["up1", "up2"] {
                let mut c = Choices { maker: Maker::NvidiaRtx, extra: format!("CMAC_TEXTURE_DETAIL={up}"), ..Choices::default() };
                let a = advice(&c, name, Some(gb * GB), Some(1440));
                let line = a.lines.iter().find(|l| matches!(l.set, Set::Textures(_))).unwrap();
                assert_eq!(line.matches, kept, "{name} {up}");
                assert_eq!(line.now, t(if up == "up1" { "menu.choice.1_level_up" } else { "menu.choice.2_levels_up" }), "{name}");
                apply(&mut c, &a);
                let now = typed(&c.extra, TEXTURE_DETAIL);
                assert_eq!(now.as_deref(), if kept { Some(up) } else { then }, "{name} {up}");
                assert_eq!(advice(&c, name, Some(gb * GB), Some(1440)).to_apply(), 0, "{name} {up}");
            }
        }
    }

    /// 2026-12-29: an RTX card has no Medium rays: the advice says and sets High (3) there, and one
    /// kept at Medium is at the advice already. A Radeon keeps Medium (2).
    #[test]
    fn medium_rays_are_high_on_an_rtx_card() {
        for (maker, name, level) in [(Maker::NvidiaRtx, "NVIDIA GeForce RTX 5070 Ti", 3), (Maker::Amd, "AMD Radeon RX 9070", 2)] {
            let mut c = Choices { maker, ray_tracing: false, rt_level: 0, ..Choices::default() };
            let a = advice(&c, name, Some(16 * GB), Some(1440));
            let rays: Vec<_> = a.lines.iter().filter(|l| matches!(l.set, Set::RayTracing(_))).collect();
            assert_eq!((rays.len(), &rays[0].set, rays[0].wanted.as_str()), (1, &Set::RayTracing(level), RT_LEVELS[level].1), "{name}");
            apply(&mut c, &a);
            assert_eq!((c.ray_tracing, c.rt_level), (true, level), "{name}");
            c.rt_level = 2;
            assert!(advice(&c, name, Some(16 * GB), Some(1440)).lines.iter().all(|l| l.matches), "{name}: Medium kept by an older launcher");
        }
    }

    /// 2026-12-22. An AMD card plays cmac (one engine for both makers):
    /// textures and the rest are set, as on any card cmac plays. (Where
    /// Mudskipper's engine played, textures were told, not set.)
    #[test]
    fn an_amd_card_gets_cmacs_texture_detail() {
        // (Nothing typed in Extra: the CMAC profile's default types textures, 2026-12-20.)
        let mut c = Choices { maker: Maker::Amd, extra: String::new(), ..Choices::default() };
        let a = advice(&c, "AMD Radeon RX 6600", Some(6 * GB), Some(1080));
        apply(&mut c, &a);
        assert!(c.series_s);
        assert_eq!(advice(&c, "AMD Radeon RX 6600", Some(6 * GB), Some(1080)).to_apply(), 0);
        assert!(!advice(&c, "AMD Radeon RX 7900 XTX", Some(24 * GB), Some(1080)).lines.iter().any(|l| l.set == Set::Console(true)));
    }
}
