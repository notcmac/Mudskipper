//! Ready Check's "Recommended settings for your card" (2026-12-19, the
//! owner: "it needs to be based on a card by card basis ... recommend
//! proper settings without destroying graphical fidelity completely. I
//! don't want some 30 series guy running a PS2 game").
//!
//! Until 2026-12-19 this was vodka 0.7.7's "Settings for your VRAM"
//! (skuza-oss/vodka, GPL-3.0-or-later, `pcsetup.rs` `recommended_preset`):
//! only lower settings by the card's memory, the Series S profile on every
//! card under 11 GB. Series S is the console's lower profile: shorter
//! detail distances (trees, cars and props popping in), coarser shadows and
//! water. An RTX 4070 player saw exactly that.
//!
//! Now every card gets a whole set, by its maker, its generation, whether it
//! is a slower card of its generation (an xx50 or xx60) and its memory:
//! the console profile, the output, the upscaler, ray tracing, frame
//! generation, the detail distance, the streaming budget and the textures.
//! 10 to 13 GB cards keep Series X with the game's own streaming budget, as
//! vodka 0.7.7 runs them (it lowers nothing on a card of 10 GiB or more).
//! (A budget of 3000 MB was given here for a few hours on 2026-12-19. The
//! Series X profile's 6236 MB is the title's total pool, its bookkeeping of
//! the arena; what it streams is held by its ten category budgets, 2618 MB
//! together, and 3000 MB scaled those to 48%, the textures' from 1855 to
//! 892 MB: coarser textures where a 12 GB card has the room. Measured on
//! the rig as a 12 GB card, Series X at 1440p, DLSS Quality, rays Low and
//! the detail distance High: 8.5 GB of the card in use, vodka 8.3 GB.)
//! Only 8 GB cards and less keep Series S, with full textures and the
//! detail distance at High. Textures go down only under 7 GB (vodka's fix
//! for black textures there).
//!
//! Since 2026-12-23 it agrees with the CMAC profile on a card of 10 GB or more: the
//! console's detail distances (they pay for Ray Reconstruction with raw reflections, as in
//! LARP More Better's presets) and Ray Reconstruction where the card is quick enough for it
//! ([`ray_reconstruction_suits`]). Frame generation is no longer recommended to anyone: the
//! owner's word of that day, "best fps no frame gen"; whoever has it on keeps it.
//!
//! Nothing changes until the player presses Apply.

use mudskipper_core::i18n::{format as tf, text as t};

use super::choices::{Choices, DRAW, GRAPHICS, Maker, OUTPUTS, PROFILES, RT_LEVELS};

/// cmac's texture detail switch.
const TEXTURE_DETAIL: &str = "CMAC_TEXTURE_DETAIL";
/// cmac's streaming budget, a start option kept in Extra (`cmac::experimental`).
const STREAM_BUDGET: &str = "start.stream_budget";

const GB: u64 = 1 << 30;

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
    /// DLSS Ray Reconstruction with Crisp ray tracing.
    RayReconstruction(bool),
    Draw(usize),
    /// MB, `None`: the game's own.
    Stream(Option<u32>),
    /// Texture detail levels down (0: full).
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
    /// The engine that plays has no such setting: told, never set.
    pub(super) unmapped: bool,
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
        self.lines.iter().filter(|l| !l.matches && !l.unmapped).count()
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
            let slow = number("RX").is_some_and(|n| matches!(n % 1000 / 100, 5 | 6));
            Card { rtx: 0, slow, gb, amd }
        }
    }
}

/// The settings the table gives `card` on a screen of `screen_h` lines.
pub(super) fn table(card: Card, screen_h: Option<u32>) -> Vec<Set> {
    let tall = screen_h.is_none_or(|h| h >= 1440);
    let at_1440 = |yes: bool| Set::Output(if yes && tall { 2 } else { 1 });
    let console = GRAPHICS.iter().position(|g| g.0 == "console").unwrap_or(2);
    let mut out = vec![Set::Graphics(console)];
    if card.amd || card.rtx == 0 {
        // Mudskipper's engine (AMD): its whole need, 8.5 GB at 1080p, 10 at
        // 1440p, and 0.8 more with rays (`memory::mudskipper_need`).
        match card.gb {
            ..=9 => out.extend([Set::Console(true), Set::Output(1), Set::Upscaler(2), Set::RayTracing(0)]),
            10..=13 => out.extend([Set::Console(false), Set::Output(1), Set::Upscaler(1), Set::RayTracing(0)]),
            _ => out.extend([Set::Console(false), at_1440(true), Set::Upscaler(1), Set::RayTracing(if card.slow { 0 } else { 3 })]),
        }
        out.push(Set::Textures(if card.gb < 7 { 2 } else { 0 }));
        return out;
    }
    match card.gb {
        // Under the 8 GB the game needs: Series S at 1080p, textures down.
        ..=6 => out.extend([
            Set::Console(true),
            Set::Output(1),
            Set::Upscaler(3),
            Set::RayTracing(0),
            Set::Draw(1),
            Set::Stream(None),
            Set::Textures(2),
        ]),
        // 8 GB: Series S keeps the render targets small (Series X gave 2 to
        // 12 fps in 10 reports); everything else at its best. Rays stay Off
        // here: as an 8 GB card on the rig (Series S, 1080p) the engine held
        // 7.0 to 7.3 GB of a 7.2 GB budget without them (vodka 0.7.7 5.9 GB
        // with them; the difference is mostly the alias pool's host copies,
        // 1392 MB here against vodka's 435 MB of tiles).
        7..=9 => out.extend([
            Set::Console(true),
            Set::Output(1),
            Set::Upscaler(if card.slow { 3 } else { 2 }),
            Set::RayTracing(0),
            Set::Draw(1),
            Set::Stream(None),
            Set::Textures(0),
        ]),
        // 10 to 13 GB: Series X with the game's own streaming budget (it
        // fits: module comment), rays at Low on every RTX card, as vodka
        // 0.7.7 always runs them: with Off every ray misses, and shop
        // windows lose their reflections and lit signs their glow
        // (2026-12-19, the rig as a 12 GB card: Low cost about 3 of 57 fps
        // and fit, 8.5 GB of the card at 1440p).
        10..=13 => out.extend([
            Set::Console(false),
            at_1440(!card.slow),
            // (DLSS Balanced pays for Ray Reconstruction at 1440p, 2026-12-23, as in LARP More
            // Better's own two presets with it: the Balanced profile, [`profile_for`].)
            Set::Upscaler(if card.slow || card.runs_ray_reconstruction() && tall { 2 } else { 1 }),
            Set::RayTracing(1),
            Set::RayReconstruction(card.runs_ray_reconstruction()),
            Set::Draw(0),
            Set::Stream(None),
            Set::Textures(0),
        ]),
        // 16 GB and more: Series X with the game's own budget, rays Medium (Low on a
        // slower card, never Off: above; High before 2026-12-21, the owner: it would cost
        // players too much of their frame rate) and the console's detail distances (High
        // until 2026-12-23, Ultra before).
        _ => out.extend([
            Set::Console(false),
            at_1440(true),
            Set::Upscaler(if card.slow { 2 } else { 1 }),
            Set::RayTracing(if card.slow { 1 } else { 2 }),
            Set::RayReconstruction(card.runs_ray_reconstruction()),
            Set::Draw(0),
            Set::Stream(None),
            Set::Textures(0),
        ]),
    }
    out
}

impl Card {
    /// Whether Ray Reconstruction is worth its time on this card: an RTX 40 or 50 that is
    /// none of the slower ones, with the memory for it. (Its model takes an older card far
    /// longer; it can be turned on there by hand.)
    fn runs_ray_reconstruction(self) -> bool {
        self.rtx >= 40 && !self.slow && self.gb >= 10
    }
}

/// The preset a card starts from on a screen of `screen_h` lines, by its name in the profile
/// bar's files (`window::profiles`). The recommended settings for the card go on top
/// ([`apply`]), which know its generation and memory; this is the rest: the crowds, the traffic
/// and the distances. (The first setup's since 2026-12-22, Home's choice of the picture too
/// since 2026-12-23. An RTX 40 or 50 with 10 to 13 GB has Balanced at 1440p since that day: the
/// CMAC profile's reflections, drawn smaller.)
pub(super) fn profile_for(card: Card, screen_h: Option<u32>) -> &'static str {
    match card.gb {
        ..=6 => "max_fps",
        7..=9 => "performance",
        _ if card.slow => "performance",
        10..=13 if card.runs_ray_reconstruction() && screen_h.is_none_or(|h| h >= 1440) => "balanced",
        _ => "cmac",
    }
}

/// [`profile_for`] this PC's card and screen; `None` where the card is not known, and in the
/// tests. (Asked at every paint of Home: worked out once.)
pub(super) fn profile_now() -> Option<&'static str> {
    static NOW: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    if cfg!(test) {
        return None;
    }
    *NOW.get_or_init(|| {
        let (_, name, bytes) = mudskipper_hle::maker::pc().card.as_ref()?;
        (*bytes > 0).then(|| profile_for(card(name, *bytes), super::choices::screen().map(|(_, h, _)| h)))
    })
}

/// Whether the CMAC profile has Ray Reconstruction on this PC's card. Yes where the card is
/// not known, and in the tests. (Asked at every paint of the page: worked out once.)
pub(super) fn ray_reconstruction_suits() -> bool {
    static SUITS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(test) || *SUITS.get_or_init(|| mudskipper_hle::maker::pc().card.as_ref().is_none_or(|(_, name, bytes)| card(name, *bytes).runs_ray_reconstruction()))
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
    let cmac = super::cmac::chosen(c);
    let rtx = c.maker == Maker::NvidiaRtx;
    let on_off = |on: bool| t(if on { "launcher.lowend.on" } else { "launcher.lowend.off" }).to_owned();
    let upscaler = |fsr: usize| -> String {
        let name = PROFILES.get(fsr).map_or("", |p| p.1);
        if rtx && fsr != 0 { name.replacen("FSR", "DLSS", 1) } else { name.to_owned() }
    };
    let rt_now = if c.ray_tracing { c.rt_level.clamp(1, RT_LEVELS.len() - 1) } else { 0 };
    let stream_now = typed(&c.extra, STREAM_BUDGET).and_then(|v| v.parse::<u32>().ok());
    let tex_now: u8 = typed(&c.extra, TEXTURE_DETAIL).and_then(|v| v.parse().ok()).unwrap_or(0);
    let textures = |n: u8| match n {
        0 => t("launcher.lowend.textures_full").to_owned(),
        1 => t("launcher.lowend.textures_one").to_owned(),
        _ => t("launcher.lowend.textures_two").to_owned(),
    };
    let stream = |mb: Option<u32>| mb.map_or_else(|| t("launcher.lowend.game_own").to_owned(), |mb| format!("{mb} MB"));
    let screen_h = screen_h.or_else(|| super::choices::screen().map(|(_, h, _)| h));
    let lines = table(card(name, bytes), screen_h)
        .into_iter()
        .filter_map(|set| {
            let (name, now, wanted, matches, unmapped) = match set {
                Set::Graphics(g) => (t("launcher.graphics.label"), GRAPHICS.get(c.graphics).map_or("", |x| x.1).to_owned(), GRAPHICS[g].1.to_owned(), c.graphics == g, false),
                Set::Console(s) => (t("launcher.lowend.series_s"), on_off(c.series_s), on_off(s), c.series_s == s, false),
                Set::Output(o) => (t("launcher.output.label"), OUTPUTS.get(c.output).map_or("", |x| x.1).to_owned(), OUTPUTS[o].1.to_owned(), c.output == o, false),
                Set::Upscaler(p) => (t("launcher.fsr.label"), upscaler(c.fsr), upscaler(p), c.fsr == p && (!rtx || c.dlss), false),
                Set::RayTracing(r) => (t("launcher.ray_tracing.label"), RT_LEVELS[rt_now].1.to_owned(), RT_LEVELS[r].1.to_owned(), rt_now == r, false),
                Set::RayReconstruction(on) if cmac => {
                    let now = super::more_better::ray_reconstruction_on(c);
                    ("Ray Reconstruction", on_off(now), on_off(on), now == on, false)
                }
                Set::Draw(d) if cmac => (t("launcher.draw.label"), DRAW[c.draw.min(DRAW.len() - 1)].1.to_owned(), DRAW[d].1.to_owned(), c.draw == d, false),
                Set::Stream(mb) if cmac => (t("launcher.lowend.stream"), stream(stream_now), stream(mb), stream_now == mb, false),
                Set::Textures(n) => {
                    if !cmac && n == 0 {
                        return None;
                    }
                    let now = if cmac { textures(tex_now) } else { t("launcher.lowend.no_setting").to_owned() };
                    (t("launcher.lowend.textures"), now, textures(n), cmac && tex_now == n, !cmac)
                }
                Set::Draw(_) | Set::Stream(_) | Set::RayReconstruction(_) => return None,
            };
            Some(Line { name, now, wanted, matches, unmapped, set })
        })
        .collect();
    Advice { vram_gb, card: name.to_owned(), lines }
}

/// Puts the recommendation into `c`; how many settings changed.
pub(super) fn apply(c: &mut Choices, advice: &Advice) -> usize {
    let mut changed = 0;
    for line in advice.lines.iter().filter(|l| !l.matches && !l.unmapped) {
        match line.set {
            // (One of LARP More Better's presets left takes its rows back first.)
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
            Set::RayReconstruction(on) => super::more_better::set_ray_reconstruction_whole(c, on),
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
    }

    /// No card of 10 GB or more is sent to the Series S profile, and none of
    /// 7 GB or more gets lower textures; an 8 GB one, with no rays, the longer distances.
    #[test]
    fn mid_range_cards_keep_their_fidelity() {
        for (name, gb) in [("RTX 4070", 12), ("RTX 4070 Ti", 12), ("RTX 3080", 10), ("RTX 3060", 12), ("RTX 5070", 12), ("RTX 4080", 16)] {
            let s = sets(name, gb);
            assert!(s.contains(&Set::Console(false)), "{name}");
            assert!(s.contains(&Set::Draw(0)), "{name}: the console's, as the CMAC profile");
        }
        for (name, gb) in [("RTX 3070", 8), ("RTX 4060", 8), ("RTX 3060 Ti", 8), ("RTX 4070", 12), ("RTX 4090", 24)] {
            let s = sets(name, gb);
            assert!(s.contains(&Set::Textures(0)), "{name}");
            assert_eq!(s.contains(&Set::Draw(1)), gb < 10, "{name}");
        }
        // 10 GB and more: the game's own streaming budget, as vodka 0.7.7
        // (a lower one scales the title's texture budgets down).
        for (name, gb) in [("RTX 4070", 12), ("RTX 3080", 10), ("RTX 3060", 12), ("RTX 5070", 12), ("RTX 4080", 16)] {
            assert!(sets(name, gb).contains(&Set::Stream(None)), "{name}");
        }
        assert!(sets("RTX 4070", 12).contains(&Set::Output(2)));
        // Ray Reconstruction on the cards that have the time and the memory for it; nothing
        // said of it where there are no rays.
        for (name, gb, wanted) in [
            ("RTX 4070", 12, Some(true)),
            ("RTX 5070 Ti", 16, Some(true)),
            ("RTX 4060 Ti", 16, Some(false)),
            ("RTX 3080", 10, Some(false)),
            ("RTX 3090", 24, Some(false)),
            ("RTX 4060", 8, None),
            ("RTX 2060", 6, None),
        ] {
            let said = sets(name, gb).into_iter().find_map(|s| if let Set::RayReconstruction(on) = s { Some(on) } else { None });
            assert_eq!(said, wanted, "{name}");
        }
        // Ray Reconstruction at 1440p on 10 to 13 GB: DLSS Balanced pays for it, and the preset is
        // Balanced; at 1080p, and with more memory, DLSS Quality and the CMAC profile.
        for (name, gb, lines, upscaler, preset) in [
            ("RTX 4070 Ti", 12, 1440, 2, "balanced"),
            ("RTX 5070", 12, 2160, 2, "balanced"),
            ("RTX 4070 Ti", 12, 1080, 1, "cmac"),
            ("RTX 3080", 10, 1440, 1, "cmac"),
            ("RTX 5070 Ti", 16, 1440, 1, "cmac"),
            ("RTX 4060 Ti", 16, 1440, 2, "performance"),
            ("RTX 4060", 8, 1440, 3, "performance"),
            ("RTX 2060", 6, 1080, 3, "max_fps"),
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
        for (name, gb) in [("RTX 3080", 10), ("RTX 2080 Ti", 11), ("RTX 3060", 12), ("RTX 4070", 12), ("RTX 4060 Ti", 16), ("RTX 5060 Ti", 16)] {
            assert!(!sets(name, gb).contains(&Set::RayTracing(0)), "{name}");
        }
        assert!(sets("RTX 5070 Ti", 16).contains(&Set::Stream(None)));
        // Under 7 GB: textures down (vodka's fix for black textures there).
        assert!(sets("RTX 2060", 6).contains(&Set::Textures(2)));
    }

    /// Apply sets each line, Extra's other settings kept; a second Apply has
    /// nothing left.
    #[test]
    fn apply_sets_every_line_and_then_matches() {
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: true, extra: "MUD_X=1; CMAC_TEXTURE_DETAIL=2; start.stream_budget=3000".into(), ..Choices::default() };
        let a = advice(&c, "NVIDIA GeForce RTX 4070", Some(12 * GB), Some(1440));
        assert!(a.to_apply() > 0);
        assert!(!a.summary().contains("launcher."));
        if super::super::cmac::chosen(&c) {
            apply(&mut c, &a);
            assert!(!c.series_s && super::super::more_better::ray_reconstruction_on(&c) && c.extra.contains("CMAC_RT_QUALITY=crisp"));
            assert!(c.extra.contains("MUD_X=1") && !c.extra.contains("start.stream_budget") && !c.extra.contains("CMAC_TEXTURE_DETAIL"), "{}", c.extra);
            assert_eq!(advice(&c, "NVIDIA GeForce RTX 4070", Some(12 * GB), Some(1440)).to_apply(), 0);
        }
    }

    /// Where Mudskipper's engine plays (AMD), textures are told, not set.
    #[test]
    fn mudskippers_engine_has_no_texture_detail() {
        // (Nothing typed in Extra: the CMAC profile's default types textures, 2026-12-20.)
        let mut c = Choices { maker: Maker::Amd, extra: String::new(), ..Choices::default() };
        let a = advice(&c, "AMD Radeon RX 6600", Some(6 * GB), Some(1080));
        assert!(a.lines.iter().any(|l| l.unmapped));
        apply(&mut c, &a);
        assert!(c.series_s && c.extra.is_empty());
        assert!(!advice(&c, "AMD Radeon RX 7900 XTX", Some(24 * GB), Some(1080)).lines.iter().any(|l| l.set == Set::Console(true)));
    }
}
