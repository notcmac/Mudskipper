//! 2026-12-17. Settings shared by the two launch paths. Profiles contain
//! graphics values only. A profile can never target a path, load an
//! extension, queue save changes or inject free-form launch overrides.
use super::super::cmac;
use super::super::choices::{DRAW, LIGHTER};
use super::super::more_better;
use super::*;
use kit::{INK, Icon, mix, with_alpha};
use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::result::Result::Ok;
use std::sync::atomic::AtomicBool;

pub(super) static MINIMISE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Action {
    Pick(usize),
    /// The settings shown saved into the profile in use, or into the CMAC one;
    /// a preset saved over set back to the launcher's own (2026-12-21).
    Save,
    MakeCmac,
    ResetProfile,
    Create,
    Rename,
    /// A saved profile's file deleted, after a yes (2026-12-20).
    Delete,
    /// Copy (2026-12-22): a saved profile's settings in a second file, under
    /// a name of its own.
    Duplicate,
    Import,
    Export,
    Rebuild,
    /// 2026-12-18, the Settings page's own (`settings::page_act`): a group
    /// opened or closed, a value chosen, set back to its default (one, a
    /// group's, all), the "changed" filter, the profile menu, the desktop
    /// shortcut.
    Open(settings::Group),
    Choose(settings::Id, u16),
    Reset(settings::Id),
    ResetGroup(settings::Group),
    ResetAll,
    Changed,
    Menu,
    Shortcut,
    /// 2026-12-22, Settings > Launcher > Steam library: this launcher added
    /// to the player's Steam library (`launcher::steam`).
    Steam,
    /// 2026-12-22, Settings > Launcher > First setup: run again (`setup`).
    Setup,
    /// 2026-12-22, Settings > Launcher > Earlier version
    /// (`super::earlier_pressed`).
    Earlier,
    /// 2026-12-22, Settings > Launcher > Your colour ([`colour_asked`]).
    Colour,
    /// 2026-12-22, Settings > Advanced: the cache saved into one file, and
    /// such a file read into it (`cmac::cachepack`).
    PackSave,
    PackUse,
    /// 2026-12-23, "Tune my PC" beside "Adaptive Engine" ([`tune_now`]), and Settings >
    /// Advanced's two learning resets (`cmac::learning`).
    TuneNow,
    LibraryReset,
    TuneReset,
    /// 2026-12-19, vodka 0.8.0's transactional Undo: puts back what the
    /// last preset or console profile changed.
    Undo,
    /// "Trim to fit" under the video memory bar (2026-12-19, vodka 0.8.0).
    Trim,
    /// The shape of the output sizes shown (2026-12-22, `settings::output_sizes`).
    Shape(u8),
}

/// The presets, then Custom ([`CUSTOM`]); saved profiles follow.
/// Max FPS first since 2026-12-19 (vodka 0.8.0's four presets).
const CHOICES: [&str; 6] = [
    "CMAC",
    "launcher.preset.max_fps",
    "launcher.settings.tab.performance",
    "menu.choice.balanced",
    "look.tab.quality",
    "menu.choice.custom",
];
/// The place of Custom in [`CHOICES`]: the presets are before it, the
/// saved profiles after it.
const CUSTOM: usize = CHOICES.len() - 1;

/// The PS5 Pro console profile (2026-12-19, vodka 0.8.0's `proDetail`,
/// launcher/src/graphics-presets.ts, adapted from recompdev/tequila v0.3.0
/// and LMB v0.6.3, skuza-oss/vodka, GPL-3.0-or-later): the Series X with
/// these of the title's own levels, handed to cmac's `settings.ini` as the
/// Experimental group's are (`ini.<key>`). By cmac's names for vodka's keys;
/// where cmac plays only.
pub(in crate::launcher) const PRO: [(&str, &str); 45] = [
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "high"),
    ("shadow_soft_shadows", "high"),
    ("directional_screen_space_shadow_quality", "2"),
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "medium"),
    ("water_quality", "high"),
    ("async_compute_enabled", "on"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("texture_streaming_quality", "medium"),
    ("people_texture_limit", "high"),
    ("people_props_texture_limit", "high"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("tree_tessellation_enabled", "off"),
    ("vehicle_texture_limit", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_texture_limit", "medium"),
    ("map_msaa", "on"),
    ("vrs_enabled", "on"),
];

fn pro_key(key: &str) -> String {
    format!("{}{key}", cmac::experimental::PREFIX)
}

/// Whether the PS5 Pro profile is in use: the Series X where cmac plays
/// with most of [`PRO`]'s levels (vodka's majority: a Pro with a level or
/// two changed by hand is still the Pro).
pub(in crate::launcher) fn pro_active(c: &Choices) -> bool {
    !c.series_s && PRO.iter().filter(|(k, v)| extra(c, &pro_key(k)) == Some(*v)).count() * 2 > PRO.len()
}

/// The Console row's choice `at`: Series X, Series S, or (where cmac plays)
/// PS5 Pro. Leaving the Pro sets back those of its levels still at the
/// Pro's values; any changed by hand stay.
pub(super) fn console(c: &mut Choices, at: usize) {
    let was = pro_active(c);
    c.series_s = at == 1;
    if at == 2 {
        for (k, v) in PRO {
            set(c, &pro_key(k), v);
        }
    } else if was {
        for (k, v) in PRO {
            if extra(c, &pro_key(k)) == Some(v) {
                set(c, &pro_key(k), shipped(&pro_key(k)));
            }
        }
    }
}

// 2026-12-17. Typed entries have the same precedence as the Advanced box.
// Preserve everything unrelated, even entries this launcher cannot parse.
pub(super) fn extra<'a>(c: &'a Choices, key: &str) -> Option<&'a str> {
    c.extra
        .split([';', '\n'])
        .rev()
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim())
}
pub(super) fn set(c: &mut Choices, key: &str, value: &str) {
    let mut parts: Vec<String> = c
        .extra
        .split([';', '\n'])
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && !s
                    .split_once('=')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        })
        .map(str::to_owned)
        .collect();
    if !value.is_empty() {
        parts.push(format!("{key}={value}"))
    }
    c.extra = parts.join("; ");
}

// The four presets as vodka v0.8.1 has them (launcher/src/graphics-presets.ts
// `profiles` and `graphicsPresets`, skuza-oss/vodka, GPL-3.0-or-later; the
// owner, 2026-12-19: "everything that they have, I want you to make sure it's
// copied over"): Max FPS, Performance, Balanced and Quality set the upscaler's
// mode (Performance, Balanced, Quality, Quality), the draw distance (50, 70,
// 80, 100%), crowds and traffic (40, 50, 75, 100%), textures a level down on
// Max FPS alone, and frame generation 2x. Like vodka's, they leave the console
// profile to its own row. On Mudskipper's engine, which has no draw distance or
// densities, Max FPS takes the game's Medium levels.
/// The CMAC profile (2026-12-20, the owner: "the current settings that are in my
/// launcher, make them default and make it a default profile called CMAC"): the
/// owner's settings of that evening, first of the presets and the launcher's
/// defaults ([`crate::launcher::choices::CMAC_EXTRA`]). Since 2026-12-23 the picture of
/// LARP More Better's presets, without frame generation (that constant says how).
pub(super) fn cmac_profile(c: &mut Choices) {
    c.fsr = 1;
    c.framegen = false;
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    c.reflex = 1;
    c.ray_tracing = true;
    c.rt_level = 2;
    c.draw = 0;
    c.graphics = super::super::choices::CONSOLE_GRAPHICS;
    // Full textures and the whole draw distance: a level chosen before goes.
    set(c, "CMAC_TEXTURE_DETAIL", "");
    set(c, "CMAC_DRAW_SCALE", "");
    for part in super::super::choices::CMAC_EXTRA.split("; ") {
        if let Some((k, v)) = part.split_once('=') {
            set(c, k, v);
        }
    }
    if !super::super::recommend::ray_reconstruction_suits() {
        more_better::set_ray_reconstruction_whole(c, false);
    }
}

/// The preset `index` of [`CHOICES`]: CMAC first, then vodka's four.
fn preset(c: &mut Choices, index: usize) {
    // (One of LARP More Better's graphics presets takes its rows back first, 2026-12-22.)
    more_better::leave(c);
    if index == 0 {
        cmac_profile(c);
    } else {
        vodka_preset(c, index - 1);
    }
}

fn vodka_preset(c: &mut Choices, index: usize) {
    let index = index.min(3);
    // 2026-12-23, the owner: "the same reflections ... while keeping the same amount of FPS".
    // Balanced is the CMAC profile's picture with DLSS Balanced to pay for its reflections, as
    // LARP More Better's own two presets with Ray Reconstruction pair them, and frame generation
    // as the player has it. On an AMD card the same with FSR Balanced (an RTX card's alone for a
    // few hours; one engine plays on both, and Home recommends this one): there is no Ray
    // Reconstruction there, so all of it is frame rate.
    let balanced = index == 2;
    c.fsr = if balanced { 2 } else { [3, 2, 1, 1][index] };
    if !balanced {
        c.framegen = true;
    }
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    if c.dlss {
        c.reflex = 1;
    }
    for (name, values) in [
        ("CMAC_TEXTURE_DETAIL", ["1", "", "", ""]),
        ("CMAC_DRAW_SCALE", ["0.5", "0.7", "0.8", ""]),
        ("CMAC_CROWD_DENSITY", ["0.4", "0.5", "0.75", ""]),
        ("CMAC_TRAFFIC_DENSITY", ["0.4", "0.5", "0.75", ""]),
    ] {
        set(c, name, values[index]);
    }
    // 2026-12-21, the owner: Max FPS and Performance take lighter levels of the game's own
    // settings ([`LIGHTER`]); Quality the game's own, as vodka's. The CMAC profile's go in
    // each of them ([`levels`]) and are Balanced's too (2026-12-23; the lighter ones before).
    for (key, value) in levels() {
        set(c, key, if balanced { value } else { "" });
    }
    for (key, value) in LIGHTER.into_iter().filter(|_| !balanced) {
        set(c, key, if index < 2 { value } else { "" });
    }
    // (2026-12-23: Ray Reconstruction is the CMAC profile's, and costs the frame rate the
    // first two are chosen for. NVIDIA RTX's alone.)
    let reflections = index >= 2 && c.maker == Maker::NvidiaRtx && super::super::recommend::ray_reconstruction_suits();
    more_better::set_ray_reconstruction_whole(c, reflections);
    // (Without ray tracing there is none.)
    if balanced && reflections && !c.ray_tracing {
        c.ray_tracing = true;
        c.rt_level = c.rt_level.max(1);
    }
}

/// The CMAC profile's levels of the game's own picture settings (`ini.*` of
/// [`crate::launcher::choices::CMAC_EXTRA`], less the frame pacing's `sync_interval` and Ray
/// Reconstruction, which no profile carries).
fn levels() -> impl Iterator<Item = (&'static str, &'static str)> {
    super::super::choices::CMAC_EXTRA
        .split("; ")
        .filter_map(|p| p.split_once('='))
        .filter(|(k, _)| k.starts_with("ini.") && *k != "ini.sync_interval" && !more_better::is_ray_reconstructions(k))
}

/// A new profile (2026-12-21, the owner: "every new custom profile"): each of [`levels`]'
/// settings at the CMAC profile's level where `c` has none chosen. Whether any was set.
fn with_levels(c: &mut Choices) -> bool {
    let mut any = false;
    for (key, value) in levels() {
        if extra(c, key).is_none() {
            set(c, key, value);
            any = true;
        }
    }
    any
}

fn options(key: &str) -> &'static [&'static str] {
    match key {
        "CMAC_TEXTURE_DETAIL" => &["", "0", "1", "2"],
        // (Max FPS's values last, 2026-12-19: a saved profile keeps the
        // place of each value it has.)
        // (Settings' added steps after those, 2026-12-19, for the same reason.)
        "CMAC_DRAW_SCALE" => &["", "0.8", "1", "1.25", "0.5", "0.7", "0.2", "0.3", "0.4", "0.6", "0.9", "1.5"],
        "CMAC_TRAFFIC_DENSITY" | "CMAC_CROWD_DENSITY" => &["", "0.65", "1", "0.4", "0.5", "0.75", "0", "0.1", "0.25", "0.85", "1.25", "1.5"],
        "CMAC_MOTION_BLUR" => &["", "0", "1", "default"],
        // (The CMAC profile's `auto` last, 2026-12-22, for the same reason.)
        "CMAC_DLSS_PRESET" => &["", "K", "L", "M", "J", "E", "D", "C", "B", "A", "auto"],
        "CMAC_DS_LIGHTBAR" => &["", "off", "blue", "red", "amber", "magenta", "white", "dynamic"],
        "MUD_DS_LIGHTBAR" => &["", "000000", "0000ff", "red", "amber", "magenta", "white"],
        "CMAC_DS_TRIGGER_STRENGTH" => &["", "strong", "medium", "weak", "off"],
        "MUD_PROMPTS" => &["", "playstation", "xbox"],
        "CMAC_PROMPTS" => &["", "playstation", "xbox", "keys"],
        "CMAC_GAME_LANGUAGE" => &[
            "", "en", "de", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW", "it", "ru",
        ],
        _ => &["", "0", "1"],
    }
}

const KEYS: [&str; 9] = [
    "CMAC_TEXTURE_DETAIL",
    "CMAC_DRAW_SCALE",
    "CMAC_CROWD_DENSITY",
    "CMAC_TRAFFIC_DENSITY",
    "CMAC_MOTION_BLUR",
    "CMAC_DEPTH_OF_FIELD",
    "CMAC_DLSS_PRESET",
    "CMAC_VSYNC",
    "CMAC_AIM_VIGNETTE",
];

fn index(c: &Choices, key: &str) -> usize {
    options(key)
        .iter()
        .position(|v| Some(*v) == extra(c, key))
        .unwrap_or_default()
}

#[derive(Clone, Eq, PartialEq, Debug)]
struct Picture {
    fields: [usize; 14],
    overrides: [usize; 9],
    cap: String,
    /// How far the detail is drawn (2026-12-21; `None` from a file saved
    /// before, which leaves it as it is).
    draw: Option<usize>,
    /// The Experimental group's values (2026-12-21), where cmac plays: only
    /// the game's own picture settings, never the player's (the sticks, the
    /// views). `None` from a file saved before, or on Mudskipper's engine:
    /// left as they are.
    ini: Option<Vec<(&'static str, String)>>,
}

/// The game's own picture settings a profile carries.
fn carried() -> impl Iterator<Item = &'static cmac::experimental::Field> {
    cmac::experimental::ALL.iter().chain(cmac::experimental::PICTURE)
}

/// The CMAC profile's own value of `key`, or none.
fn shipped(key: &str) -> &'static str {
    super::super::choices::CMAC_EXTRA.split("; ").filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map_or("", |(_, v)| v)
}

impl Picture {
    fn capture(c: &Choices) -> Picture {
        Picture {
            fields: [
                c.series_s as _,
                c.fsr,
                // (Each as this card has it, or a profile would never match itself.)
                (c.fsr4 && c.maker == Maker::Amd) as _,
                (c.dlss && c.maker == Maker::NvidiaRtx) as _,
                c.framegen as _,
                c.framegen_times as _,
                c.reflex,
                c.output,
                c.sharpen,
                c.borderless as _,
                c.ray_tracing as _,
                c.rt_level,
                c.graphics,
                c.antilag as _,
            ],
            overrides: KEYS.map(|k| index(c, k)),
            cap: c.cap.clone(),
            draw: Some(c.draw),
            ini: Some({
                cmac::experimental::chosen(&c.extra).into_iter().filter(|(k, _)| carried().any(|f| f.key == *k)).collect()
            }),
        }
    }

    fn apply(&self, c: &mut Choices) {
        let [
            series,
            fsr,
            fsr4,
            dlss,
            fg,
            times,
            reflex,
            output,
            sharp,
            borderless,
            rt,
            level,
            graphics,
            anti,
        ] = self.fields;
        // One of LARP More Better's graphics presets (2026-12-22) sets rows a
        // profile does not carry: they are taken back with it, or set with it.
        let graphics = if graphics < more_better::offered(c) { graphics } else { super::super::choices::CONSOLE_GRAPHICS };
        let theirs = more_better::named(graphics).map(|_| match more_better::of(c) {
            Some(_) => c.before_preset.clone(),
            None => more_better::before(c),
        });
        if theirs.is_none() {
            more_better::leave(c);
        }
        c.series_s = series != 0;
        c.fsr = if fsr < profiles_for(c) { fsr } else { 1 };
        c.fsr4 = fsr4 != 0 && c.maker == Maker::Amd;
        c.dlss = dlss != 0 && c.maker == Maker::NvidiaRtx;
        c.framegen = fg != 0;
        c.framegen_times = times as u8;
        c.reflex = reflex;
        c.output = output;
        c.sharpen = sharp;
        c.borderless = borderless != 0;
        c.ray_tracing = rt != 0;
        c.rt_level = level;
        c.graphics = graphics;
        c.antilag = anti != 0;
        c.cap.clone_from(&self.cap);
        c.draw = self.draw.unwrap_or(c.draw);
        for (key, n) in KEYS.into_iter().zip(self.overrides) {
            // (A value typed by hand that no row offers has no place of its
            // own: it stays while the profile has the same.)
            if index(c, key) != n {
                set(c, key, options(key)[n]);
            }
        }
        if let Some(ini) = &self.ini {
            for f in carried() {
                let kept = ini.iter().find(|(k, _)| *k == f.key).map_or("", |(_, v)| v);
                if extra(c, &pro_key(f.key)).unwrap_or("") != kept {
                    set(c, &pro_key(f.key), kept);
                }
            }
        }
        if let Some(before) = theirs {
            more_better::fill(c, before);
        }
    }
    /// The file: the first layout's numbers and cap, then a `key=value` line
    /// each for what came since (2026-12-21).
    fn encode(&self, name: &str) -> String {
        let numbers = self
            .fields
            .iter()
            .chain(&self.overrides)
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let mut out = format!("Mudskipper graphics 2\n{name}\n{numbers}\n{}\n", self.cap);
        if let Some(draw) = self.draw {
            out.push_str(&format!("draw={draw}\n"));
        }
        if let Some(ini) = &self.ini {
            out.push_str("experimental=1\n");
            for (k, v) in ini {
                out.push_str(&format!("{}{k}={v}\n", cmac::experimental::PREFIX));
            }
        }
        out
    }

    /// A file of either layout; none where anything in it is not a graphics
    /// value the launcher offers.
    fn decode(text: &str) -> Option<(String, Self)> {
        let mut lines = text.lines();
        let later = match lines.next()? {
            "Mudskipper graphics 1" => false,
            "Mudskipper graphics 2" => true,
            _ => return None,
        };
        let name = lines.next()?.trim();
        if name.is_empty() || name.chars().count() > 32 || name.chars().any(char::is_control) {
            return None;
        }
        let numbers = lines
            .next()?
            .split_ascii_whitespace()
            .map(str::parse::<usize>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()?;
        let cap = lines.next()?;
        if cap.len() > 16
            || !cap.chars().all(|c| c.is_ascii_digit() || c == '.')
            || !(0.0..=1000.).contains(&cap.parse::<f64>().ok()?)
        {
            return None;
        }
        let (mut draw, mut ini) = (None, None);
        for line in lines {
            let (key, value) = line.split_once('=').filter(|_| later)?;
            match key {
                "draw" if draw.is_none() => draw = Some(value.parse::<usize>().ok().filter(|&n| n < DRAW.len())?),
                "experimental" if value == "1" && ini.is_none() => ini = Some(Vec::new()),
                _ => {
                    let key = key.strip_prefix(cmac::experimental::PREFIX)?;
                    let field = carried().find(|f| f.key == key && f.values.contains(&value))?;
                    let ini = ini.as_mut()?;
                    if ini.iter().any(|(k, _)| *k == field.key) {
                        return None;
                    }
                    ini.push((field.key, value.to_owned()));
                }
            }
        }
        let bounds = bounds();
        if numbers.len() != bounds.len() + KEYS.len()
            || numbers[5] < 2
            || numbers
                .iter()
                .zip(bounds.into_iter().chain(KEYS.map(|k| options(k).len())))
                .any(|(n, max)| *n >= max)
        {
            return None;
        }
        Some((
            name.to_owned(),
            Self {
                fields: numbers[..14].try_into().ok()?,
                overrides: numbers[14..].try_into().ok()?,
                cap: cap.to_owned(),
                draw,
                ini,
            },
        ))
    }
}

/// How many choices each of [`Picture::fields`] has, in their order. (The
/// sixth, the frames shown for each drawn one, begins at 2: `decode`; up to
/// 6x since cmac's row has 5x and 6x, 2026-12-22.)
fn bounds() -> [usize; 14] {
    [2, PROFILES.len(), 2, 2, 2, 7, REFLEX.len(), OUTPUTS.len(), SHARPEN.len(), 2, 2, RT_LEVELS.len(), GRAPHICS.len(), 2]
}

/// What a profile's file may hold, as [`Picture::decode`] reads it, each
/// place with its name: for the reason a refused file is given
/// (2026-12-22, `profile_check`, from vodka v0.9.0's import, which names the
/// setting and what is wrong with it).
fn layout(experimental: &dyn Fn(&str) -> Option<(&'static str, &'static [&'static str])>) -> super::super::profile_check::Layout<'_> {
    use super::super::profile_check::{Layout, Place};
    const FIELDS: [&str; 14] = [
        "Console",
        "Upscaler quality",
        "FSR version",
        "DLSS",
        "Frame generation",
        "Frames shown for each drawn one",
        "Reflex",
        "Output size",
        "Sharpening",
        "Borderless window",
        "Ray tracing",
        "Ray tracing level",
        "Graphics preset",
        "Anti-Lag 2",
    ];
    // ([`KEYS`], in their order.)
    const OWN: [&str; 9] = ["Texture detail", "Draw scale", "Crowd density", "Traffic density", "Motion blur", "Depth of field", "DLSS preset", "VSync", "Aim vignette"];
    let fields = FIELDS.into_iter().zip(bounds()).enumerate().map(|(n, (name, choices))| Place { name, least: if n == 5 { 2 } else { 0 }, choices });
    let own = OWN.into_iter().zip(KEYS).map(|(name, key)| Place { name, least: 0, choices: options(key).len() });
    Layout { numbers: fields.chain(own).collect(), draws: DRAW.len(), prefix: cmac::experimental::PREFIX, experimental }
}

/// Why the file `path` is no profile, in plain words: the first thing wrong
/// with it. `None` where nothing more is known than that it was refused.
fn why_not(path: &Path) -> Option<String> {
    let experimental = |key: &str| carried().find(|f| f.key == key).map(|f| (f.label, f.values));
    super::super::profile_check::why_not_file(path, &layout(&experimental))
}

struct Named {
    path: PathBuf,
    name: String,
    picture: Picture,
}
/// What a preset or the console profile changed, as it was before: the
/// picture's fields and the PS5 Pro's levels (vodka 0.8.0's `presetUndo`:
/// only what that action owns).
struct Undo {
    picture: Picture,
    pro: Vec<String>,
    /// What was there before one of LARP More Better's graphics presets, where
    /// one was chosen (2026-12-22, `Choices::before_preset`).
    before: String,
    /// The profile in use before it ([`List::base`]).
    base: Option<String>,
    /// DLSS 5 as it was, where the action turned it off: Trim to fit's alone
    /// (2026-12-22; it is no part of a profile's picture, whose file stays as
    /// it is). `None` after every other action, which leaves DLSS 5 as the
    /// player has it.
    neural: Option<usize>,
}

impl Undo {
    fn capture(c: &Choices) -> Undo {
        Undo {
            picture: Picture::capture(c),
            pro: PRO.iter().map(|(k, _)| extra(c, &pro_key(k)).unwrap_or("").to_owned()).collect(),
            before: c.before_preset.clone(),
            base: None,
            neural: None,
        }
    }

    /// What Trim to fit takes back: `before` it, where it made `after`.
    fn of_trim(before: &Choices, after: &Choices) -> Undo {
        Undo { neural: (after.neural != before.neural).then_some(before.neural), ..Undo::capture(before) }
    }

    fn apply(&self, c: &mut Choices) {
        self.picture.apply(c);
        c.before_preset.clone_from(&self.before);
        for ((k, _), v) in PRO.iter().zip(&self.pro) {
            set(c, &pro_key(k), v);
        }
        if let Some(neural) = self.neural {
            c.neural = neural;
        }
    }
}

#[derive(Default)]
struct List {
    saved: Vec<Named>,
    /// A preset the player saved their own settings over (2026-12-21), by its
    /// place in [`CHOICES`]; Reset profile gives the launcher's own back.
    over: [Option<Picture>; CUSTOM],
    custom: Option<Picture>,
    /// The profile in use, by [`key_at`]'s names: it stays the one in use
    /// while its settings are changed, until another is picked (2026-12-21).
    base: Option<String>,
    undo: Option<Undo>,
}

/// The presets' names in files ([`BASE_FILE`], [`preset_file`]).
const IDS: [&str; CUSTOM] = ["cmac", "max_fps", "performance", "balanced", "quality"];
/// Which profile is in use, in the launcher's folder.
const BASE_FILE: &str = "profile-in-use.txt";
/// What Custom holds, in the launcher's folder.
const CUSTOM_FILE: &str = "custom.mudprofile";

/// The file of the player's own settings saved over the preset `index`.
fn preset_file(profiles: &Path, index: usize) -> PathBuf {
    profiles.join("presets").join(format!("{}.mudprofile", IDS[index]))
}

/// The name kept for the profile `index`: a preset's, Custom's or a saved
/// profile's file.
fn key_at(l: &List, index: usize) -> Option<String> {
    match index {
        n if n < CUSTOM => Some(IDS[n].to_owned()),
        CUSTOM => Some("custom".to_owned()),
        n => Some(format!("saved:{}", l.saved.get(n - CUSTOM - 1)?.path.file_name()?.to_str()?)),
    }
}

/// The place of the profile kept as `key`, while there is one.
fn at_key(l: &List, key: &str) -> Option<usize> {
    (0..=CUSTOM + l.saved.len()).find(|&n| key_at(l, n).as_deref() == Some(key))
}

/// The profile `index` put into `c`; Custom as it was left.
fn put(l: &List, c: &mut Choices, index: usize) {
    match index {
        n if n < CUSTOM => match &l.over[n] {
            Some(own) => own.apply(c),
            None => preset(c, n),
        },
        CUSTOM => {
            if let Some(custom) = &l.custom {
                custom.apply(c);
            }
        }
        n => {
            if let Some(saved) = l.saved.get(n - CUSTOM - 1) {
                saved.picture.apply(c);
            }
        }
    }
}

/// Whether `c` is the profile `index` to the letter.
fn is_at(l: &List, c: &Choices, index: usize) -> bool {
    let mut copy = c.clone();
    put(l, &mut copy, index);
    Picture::capture(&copy) == Picture::capture(c)
}

/// Keeps which profile is in use, for the next start too.
fn keep_base(root: &Path, base: Option<&str>) {
    let _ = match base {
        Some(base) => fs::write(root.join(BASE_FILE), base),
        None => fs::remove_file(root.join(BASE_FILE)),
    };
}

/// Keeps what `c` is now, for Undo, before a preset or the console profile
/// changes it.
pub(super) fn keep_for_undo(c: &Choices) {
    LIST.with_borrow_mut(|l| l.undo = Some(Undo { base: l.base.clone(), ..Undo::capture(c) }));
}
/// The CMAC profile in use, saved over with `c`, or a saved one named
/// `name`; neither for the pictures after (`None`).
#[cfg(test)]
pub(super) fn use_for_test(c: Option<&Choices>, name: Option<&str>) {
    LIST.with_borrow_mut(|l| {
        l.over[0] = None;
        l.saved.clear();
        l.base = None;
        let Some(c) = c else { return };
        let picture = Picture::capture(c);
        if let Some(name) = name {
            l.saved.push(Named { path: PathBuf::from("test.mudprofile"), name: name.to_owned(), picture });
        } else {
            l.over[0] = Some(picture);
        }
        l.base = key_at(l, if name.is_some() { CUSTOM + 1 } else { 0 });
    });
}

/// Nothing to take back (the pictures after Undo's own).
#[cfg(test)]
pub(super) fn forget_undo() {
    LIST.with_borrow_mut(|l| l.undo = None);
}
thread_local! {static LIST:RefCell<List>=RefCell::new(List::default());}

fn read_profile(path: &Path) -> Option<(String, Picture)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 16384 {
        return None;
    }
    Picture::decode(&fs::read_to_string(path).ok()?)
}

pub(super) fn refresh() {
    let Ok(h) = home() else { return };
    MINIMISE.store(h.join("minimise-on-play").is_file(), Ordering::Release);
    let mut saved = vec![];
    for e in fs::read_dir(h.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = e.path();
        if path.extension().is_some_and(|x| x == "mudprofile")
            && let Some((name, picture)) = read_profile(&path)
        {
            saved.push(Named {
                path,
                name,
                picture,
            });
        }
    }
    saved.sort_by(|a, b| a.path.cmp(&b.path));
    let over = std::array::from_fn(|n| read_profile(&preset_file(&h.join("profiles"), n)).map(|(_, p)| p));
    let custom = read_profile(&h.join(CUSTOM_FILE)).map(|(_, p)| p);
    let base = fs::read_to_string(h.join(BASE_FILE)).ok().map(|s| s.trim().to_owned());
    LIST.with_borrow_mut(|l| {
        l.saved = saved;
        l.over = over;
        l.custom = custom.or_else(|| l.custom.take());
        l.base = base.filter(|b| at_key(l, b).is_some());
    });
}

/// The profile in use, and whether its settings were changed since it was
/// picked or saved. One picked stays the one in use while its settings are
/// changed (2026-12-21, the owner: "make the CMAC template editable"); with
/// none picked, the one the settings are, else Custom.
fn in_use(l: &List, c: &Choices) -> (usize, bool) {
    if let Some(index) = l.base.as_deref().and_then(|b| at_key(l, b)) {
        return (index, index != CUSTOM && !is_at(l, c, index));
    }
    let saved = (CUSTOM + 1..=CUSTOM + l.saved.len()).find(|&n| is_at(l, c, n));
    (saved.or_else(|| (0..CUSTOM).find(|&n| is_at(l, c, n))).unwrap_or(CUSTOM), false)
}

fn selected(l: &List, c: &Choices) -> usize {
    in_use(l, c).0
}

/// The name shown of the profile `index`.
fn title(l: &List, index: usize) -> String {
    match index.checked_sub(CUSTOM + 1).and_then(|n| l.saved.get(n)) {
        Some(saved) => saved.name.clone(),
        None => t(CHOICES[index.min(CUSTOM)]).to_owned(),
    }
}

/// A preset as the first setup offers it (2026-12-22, `setup`): its place for
/// [`Action::Pick`], its name in files, its name shown, and the choices it
/// makes of the ones it was asked for.
pub(super) struct Start {
    pub(super) index: usize,
    pub(super) id: &'static str,
    pub(super) title: String,
    pub(super) choices: Choices,
}

/// The presets put into `c`, each into a copy.
pub(super) fn starts(c: &Choices) -> Vec<Start> {
    LIST.with_borrow(|l| {
        let start = |index: usize| {
            let mut choices = c.clone();
            put(l, &mut choices, index);
            Start { index, id: IDS[index], title: title(l, index), choices }
        };
        (0..CUSTOM).map(start).collect()
    })
}

/// Home's one choice of the picture (2026-12-23, the owner: "have like an easy option"): these
/// presets' places for [`Action::Pick`], the fastest first. Performance, Balanced and CMAC.
pub(super) const LOOKS: [usize; 3] = [2, 3, 0];

/// Which of [`LOOKS`] the preset kept as `id` is; `max_fps` is the fastest too.
pub(super) fn look_named(id: &str) -> Option<usize> {
    if id == "max_fps" {
        return Some(0);
    }
    LOOKS.iter().position(|&n| IDS[n] == id)
}

/// Which of [`LOOKS`] is in use, if one is; its name, or that of the profile in use; and
/// whether its settings were changed since. Safe in `draw`.
pub(super) fn look_in_use(c: &Choices) -> (Option<usize>, String, bool) {
    LIST.with_borrow(|l| {
        let (index, changed) = in_use(l, c);
        (LOOKS.iter().position(|&n| n == index), title(l, index), changed)
    })
}

/// Which of [`LOOKS`] `c` is to the letter, for a play's log: `performance`, `balanced`,
/// `cmac`, else `own`. By the launcher's own presets alone, so that any thread can ask; no name
/// of a player's own profile is ever said.
pub(super) fn look_word(c: &Choices) -> &'static str {
    let is = |n: usize| {
        let mut copy = c.clone();
        preset(&mut copy, n);
        Picture::capture(&copy) == Picture::capture(c)
    };
    LOOKS.into_iter().find(|&n| is(n)).map_or("own", |n| IDS[n])
}

/// The name of the profile in use, and whether its settings were changed
/// since.
pub(super) fn in_use_now(c: &Choices) -> (String, bool) {
    LIST.with_borrow(|l| {
        let (index, changed) = in_use(l, c);
        (title(l, index), changed)
    })
}

pub(super) fn own(action: Action) -> Own {
    Own::Hub(hub::Action::Profile(action))
}

/// 2026-12-18, the launcher revamp. The presets and profiles in one slim
/// row (vodka 0.7.7's settings header, `settings-shell.ts`): Performance,
/// Balanced, Quality and Custom side by side, the profile in use between
/// two arrows beside them, and New profile, Rename, Delete, Import and Export in
/// the menu behind the last button ([`menu_items`]). Returns that button's
/// place, for the menu to open under it.
pub(super) fn bar(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> Rect {
    const H: i32 = 34;
    let more = [x + w - H, y, H, H];
    LIST.with_borrow(|list| {
        let i = selected(list, c);
        let count = list.saved.len() + CUSTOM + 1;
        let title = if i <= CUSTOM { t(CHOICES[i]) } else { &list.saved[i - CUSTOM - 1].name };
        let labels = CHOICES.map(t);
        // Undo beside the menu button while a preset or the console
        // profile can be taken back (2026-12-19, vodka 0.8.0).
        let undo = kit::Button::quiet(t("launcher.preset.undo")).icon(kit::Icon::Left).enabled(enabled);
        let undo_w = if list.undo.is_some() { ui.button_w(&undo) + 8 } else { 0 };
        let seg_w = ui.segmented_w(&labels).max(w * 55 / 100).min(w - H - 220 - undo_w);
        ui.segmented([x, y, seg_w, H], &labels, i, enabled, |n| Hit::Own(own(Action::Pick(n))));
        let step = [x + seg_w + 10, y, w - seg_w - 10 - H - 8 - undo_w, H];
        ui.stepper(step, title, enabled, own(Action::Pick((i + count - 1) % count)), own(Action::Pick((i + 1) % count)));
        if undo_w > 0 {
            ui.button([more[0] - undo_w, y, undo_w - 8, H], &undo, Hit::Own(own(Action::Undo)));
        }
    });
    let hover = ui.hit(more, own(Action::Menu));
    ui.c.round_argb(more, 10, mix(0x12ffffff, 0x2affffff, hover));
    ui.c.stroke_round_argb(more, 10, 1.0, 0x22ffffff);
    for n in -1..=1 {
        ui.c.circle_f((more[0] + H / 2 + n * 6) as f32, (y + H / 2) as f32, 1.8, with_alpha(INK, 0.85));
    }
    more
}

/// The height of [`tools`]' row.
pub(super) const TOOLS_H: i32 = 34;

/// 2026-12-21 (the owner: "make that easier to do. You know, to edit, delete,
/// add profiles"). Under the presets: the profile in use and whether it was
/// changed, and what can be done with it, in plain sight: Save changes (into
/// the presets too, the CMAC one with them), New profile, and Rename and
/// Delete for a saved profile or Reset profile for a preset saved over.
pub(super) fn tools(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) {
    let (index, changed, name, over) = LIST.with_borrow(|l| {
        let (index, changed) = in_use(l, c);
        (index, changed, title(l, index), l.over.get(index).is_some_and(Option::is_some))
    });
    let mut right = x + w;
    let mut button = |label: &'static str, icon: Option<kit::Icon>, action: Action, main: bool| {
        let mut b = if main { kit::Button::primary(t(label)) } else { kit::Button::quiet(t(label)) }.enabled(enabled);
        if let Some(icon) = icon {
            b = b.icon(icon);
        }
        let bw = ui.button_w(&b);
        ui.button([right - bw, y, bw, TOOLS_H], &b, Hit::Own(own(action)));
        right -= bw + 6;
    };
    if index > CUSTOM {
        button("launcher.hub.delete", None, Action::Delete, false);
        button("launcher.hub.rename", None, Action::Rename, false);
        // (Copy while nothing waits to be saved, 2026-12-22: it copies the
        // profile as it is saved, and the row never holds more buttons than
        // it did.)
        if !changed {
            button("launcher.profile.copy", None, Action::Duplicate, false);
        }
    } else if over {
        button("launcher.profile.reset", Some(kit::Icon::Refresh), Action::ResetProfile, false);
    }
    button("launcher.hub.create", None, Action::Create, index == CUSTOM);
    if changed {
        // (Picked again: as it was saved, and Undo has the changes.)
        button("launcher.profile.discard", None, Action::Pick(index), false);
        button("launcher.profile.save", None, Action::Save, true);
    }
    let text = if changed {
        tf("launcher.profile.changed", &[&name])
    } else if index == CUSTOM {
        t("launcher.profile.custom").to_owned()
    } else {
        tf("launcher.profile.in_use", &[&name])
    };
    let colour = if changed { kit::AMBER } else { kit::SUBTEXT };
    ui.c.text(&text, [x + 4, y, (right - x - 12).max(0), TOOLS_H], 13, 600, colour, kit::LINE);
}

/// The profile menu's entries: their names, what they do, and whether they
/// can be used now (Rename and Delete only for a saved profile; Copy,
/// 2026-12-22, for one with nothing waiting to be saved, as in [`tools`]).
pub(super) fn menu_items(c: &Choices) -> [(&'static str, Action, bool); 7] {
    let (index, changed) = LIST.with_borrow(|l| in_use(l, c));
    let saved = index > CUSTOM;
    [
        (t("launcher.profile.make_cmac"), Action::MakeCmac, index != 0),
        (t("launcher.hub.create"), Action::Create, true),
        (t("launcher.hub.rename"), Action::Rename, saved),
        (t("launcher.profile.copy"), Action::Duplicate, saved && !changed),
        (t("launcher.hub.delete"), Action::Delete, saved),
        (t("look.share.import.label"), Action::Import, true),
        (t("look.share.export.label"), Action::Export, true),
    ]
}
/// The saved profile `c` is now, if it is one.
fn saved_of<'l>(l: &'l List, c: &Choices) -> Option<&'l Named> {
    selected(l, c).checked_sub(CUSTOM + 1).and_then(|i| l.saved.get(i))
}

/// Deletes the saved profile at `path`: only a profile file of `dir`'s own
/// (the launcher's profiles folder), never anything else.
fn delete(dir: &Path, path: &Path) -> Result<()> {
    anyhow::ensure!(
        path.parent() == Some(dir) && path.extension().is_some_and(|x| x == "mudprofile") && read_profile(path).is_some(),
        "{}",
        t("launcher.hub.invalid")
    );
    fs::remove_file(path)?;
    Ok(())
}

/// The saved profile in use, or in words why there is none to rename, copy
/// or delete (2026-12-22): a preset and Custom are the launcher's own. Their
/// buttons are not offered; where one is asked for all the same, this is
/// said instead of nothing.
fn saved_or_why<'l>(l: &'l List, c: &Choices) -> std::result::Result<&'l Named, String> {
    saved_of(l, c).ok_or_else(|| tf("launcher.profile.built_in", &[&title(l, selected(l, c)), &t("launcher.hub.create")]))
}

/// The name of the profile in use once the saved profile at `gone` is
/// deleted (2026-12-22, the owner: a clear answer to "what is used now").
/// The settings stay as they are, so it is another saved profile or a
/// preset where they are one to the letter, else Custom: what [`in_use`]
/// finds with none picked.
fn title_after_delete(l: &List, c: &Choices, gone: &Path) -> String {
    let saved = (CUSTOM + 1..=CUSTOM + l.saved.len()).find(|&n| l.saved[n - CUSTOM - 1].path != gone && is_at(l, c, n));
    title(l, saved.or_else(|| (0..CUSTOM).find(|&n| is_at(l, c, n))).unwrap_or(CUSTOM))
}

/// The most characters a profile's name has: what its file reads back with
/// ([`Picture::decode`]) and the name box takes (`hub::key`).
const NAME_MOST: usize = 32;
/// The characters Windows lets no file's name hold. A profile's file has a
/// name of the launcher's own making ([`create`]), so its name is a caption
/// only; they are refused all the same (2026-12-22, the owner's list for
/// Rename and Copy), so that a profile's name can always be a file's too.
const NAME_NOT: &str = "\\ / : * ? \" < > |";

/// Whether a profile is named `name` already, whatever the case of its
/// letters: one of the launcher's own six, or a saved one other than the
/// one at `except` (the profile being renamed may keep its name).
fn taken(l: &List, name: &str, except: Option<&Path>) -> bool {
    let same = |other: &str| other.to_lowercase() == name.to_lowercase();
    CHOICES.iter().any(|&key| same(t(key))) || l.saved.iter().any(|s| Some(s.path.as_path()) != except && same(&s.name))
}

/// What is wrong with `name` as a profile's name, in plain words, or nothing
/// (2026-12-22): it is empty, longer than [`NAME_MOST`], holds a character of
/// [`NAME_NOT`] or one that cannot be seen, or is [`taken`] (`except` as
/// there).
fn name_fault(l: &List, name: &str, except: Option<&Path>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        Some(t("launcher.profile.name_empty").to_owned())
    } else if name.chars().count() > NAME_MOST {
        Some(tf("launcher.profile.name_long", &[&NAME_MOST]))
    } else if name.chars().any(|ch| ch.is_control() || ch != ' ' && NAME_NOT.contains(ch)) {
        Some(tf("launcher.profile.name_chars", &[&NAME_NOT]))
    } else if taken(l, name, except) {
        Some(tf("launcher.profile.name_taken", &[&name]))
    } else {
        None
    }
}

/// A free name for a copy of the profile named `of`: "of (2)", then "(3)"
/// and so on; `of` cut short where the whole would be longer than
/// [`NAME_MOST`], and without what [`name_fault`] refuses (the name of a
/// profile saved before 2026-12-22 may hold it).
fn copy_name(l: &List, of: &str) -> String {
    let clean: String = of.chars().filter(|&ch| !ch.is_control() && (ch == ' ' || !NAME_NOT.contains(ch))).collect();
    let numbered = |n: usize| {
        let tail = format!(" ({n})");
        let head: String = clean.trim().chars().take(NAME_MOST - tail.chars().count()).collect();
        format!("{}{tail}", head.trim_end()).trim().to_owned()
    };
    (2..100).map(&numbered).find(|free| !taken(l, free, None)).unwrap_or_else(|| numbered(2))
}

/// The saved profile at `path`: its name and settings, where it is a profile
/// file of `dir`'s own (the launcher's profiles folder) that reads, as
/// [`delete`] asks; never anything else.
fn own_profile(dir: &Path, path: &Path) -> Result<(String, Picture)> {
    anyhow::ensure!(path.parent() == Some(dir) && path.extension().is_some_and(|x| x == "mudprofile"), "{}", t("launcher.hub.invalid"));
    read_profile(path).ok_or_else(|| anyhow::anyhow!("{}", t("launcher.hub.invalid")))
}

/// The saved profile at `path` named `name` from now on (2026-12-22): its
/// own file written again with its settings as they are.
fn rename(dir: &Path, path: &Path, name: &str) -> Result<()> {
    let (_, picture) = own_profile(dir, path)?;
    fs::write(path, picture.encode(name))?;
    Ok(())
}

/// A copy of the saved profile at `path` named `name` (2026-12-22): a new
/// file of `dir`'s with the same settings. The first stays as it is.
fn duplicate(dir: &Path, path: &Path, name: &str) -> Result<PathBuf> {
    let (_, picture) = own_profile(dir, path)?;
    create(dir, name, &picture)
}

/// Asks for a profile's name in `popup`, `start` in its line, until it is one
/// that can be used ([`name_fault`]; `except` as there) or the box is left.
/// What is wrong stands under the line in words, and what was typed stays in
/// it (2026-12-22: an empty name closed the box without a word, and a name
/// another profile had was taken).
fn ask_name(window: HWND, popup: ask::Popup, start: &str, except: Option<&Path>) -> Option<String> {
    ask::ask_text(window, popup, start, &|typed| LIST.with_borrow(|l| name_fault(l, typed, except)))
}

/// The boxes for a name: a new profile, another name for one (`was`), and a
/// copy of one (`of`).
pub(super) fn save_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.name.save_title")).icon(Icon::Edit).text(tf("launcher.pop.name.save_text", &[&NAME_MOST])).ok(t("launcher.pop.name.save_go")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn rename_box(was: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.pop.name.rename_title", &[&was])).icon(Icon::Edit).ok(t("launcher.hub.rename")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn copy_box(of: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.pop.name.copy_title", &[&of])).icon(Icon::Copy).ok(t("launcher.pop.name.copy_go")).cancel(t("launcher.pop.cancel"))
}

/// Delete (2026-12-22, the owner: never a silent loss, and a clear answer to
/// "what is used now"): the profile by its name, that it cannot be brought
/// back, that the settings stay, and which profile is in use afterwards
/// (`then`). Enter and the controller start on Keep it.
pub(super) fn delete_box(name: &str, then: &str) -> ask::Popup {
    ask::Popup::danger(tf("launcher.pop.delete.title", &[&name]))
        .icon(Icon::Delete)
        .text(tf("launcher.profile.delete_stays", &[&then]))
        .yes_danger(t("launcher.pop.delete.go"))
        .cancel(t("launcher.pop.delete.back"))
}

/// A built-in profile (`name`) back to how it came.
pub(super) fn reset_box(name: &str) -> ask::Popup {
    ask::Popup::danger(tf("launcher.pop.reset.title", &[&name])).text(t("launcher.pop.reset.text")).yes_danger(t("launcher.profile.reset")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn reset_all_box() -> ask::Popup {
    ask::Popup::danger(t("launcher.pop.reset_all.title")).text(t("launcher.pop.reset_all.text")).yes_danger(t("launcher.pop.reset_all.go")).cancel(t("launcher.pop.cancel"))
}

/// Every shader and pipeline prepared again: it only takes time.
pub(super) fn rebuild_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.rebuild.title")).text(t("launcher.pop.rebuild.text")).yes(t("launcher.pop.rebuild.go")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn import_box(name: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.pop.import.title", &[&name])).icon(Icon::Folder).text(t("launcher.pop.import.text")).yes(t("launcher.pop.import.go")).cancel(t("launcher.pop.cancel"))
}

/// Not added to Steam: `why`, and where that names a technical reason (after an
/// empty line) that one under Details.
pub(super) fn steam_box(why: &str) -> ask::Popup {
    let (text, details) = why.split_once("\n\n").unwrap_or((why, ""));
    ask::Popup::warning(t("launcher.pop.failed.steam")).text(text).details(details).ok(t("launcher.pop.close"))
}

/// What did not work says so as its title.
fn failed_title(a: Action) -> &'static str {
    t(match a {
        Action::Shortcut => "launcher.pop.failed.shortcut",
        Action::Choose(..) | Action::Reset(_) | Action::ResetGroup(_) | Action::ResetAll | Action::Trim => "launcher.pop.failed.setting",
        _ => "launcher.pop.failed.profile",
    })
}

// 2026-12-17. Use generated file names, including exports. A profile name
// is just a caption. Imports are validated before creating a local copy.
fn create(dir: &Path, name: &str, picture: &Picture) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let path = dir.join(format!("Mudskipper-{id}.mudprofile"));
    let mut file = fs::File::create_new(&path)?;
    file.write_all(picture.encode(name).as_bytes())?;
    Ok(path)
}

fn perform(window: HWND, a: Action) -> Result<()> {
    let mut c = chosen(window);
    let root = home()?;
    let profiles = root.join("profiles");
    match a {
        Action::Rebuild => {
            if whole(Path::new(&c.exe))
                && ask::yes(window, rebuild_box())
            {
                cmac::request_reprepare();
                start(window, vec![Job::WarmAll], c);
            }
            return Ok(());
        }
        Action::Pick(n) => {
            LIST.with_borrow_mut(|l| {
                let (index, changed) = in_use(l, &c);
                // What is left behind and saved nowhere is Custom's: always from
                // Custom itself, and from a changed profile while Custom holds
                // nothing (Undo has it either way).
                if n != CUSTOM && index == CUSTOM || changed && l.custom.is_none() {
                    let left = Picture::capture(&c);
                    let _ = fs::write(root.join(CUSTOM_FILE), left.encode("Custom"));
                    l.custom = Some(left);
                }
                l.undo = Some(Undo { base: l.base.clone(), ..Undo::capture(&c) });
                put(l, &mut c, n);
                l.base = key_at(l, n);
                keep_base(&root, l.base.as_deref());
            });
        }
        // The settings shown saved into the profile in use, or into CMAC's.
        Action::Save | Action::MakeCmac => {
            let picture = Picture::capture(&c);
            let index = if a == Action::MakeCmac { 0 } else { LIST.with_borrow(|l| selected(l, &c)) };
            let (path, name) = LIST.with_borrow(|l| match index.checked_sub(CUSTOM + 1).and_then(|n| l.saved.get(n)) {
                Some(saved) => (saved.path.clone(), saved.name.clone()),
                None => (preset_file(&profiles, index.min(CUSTOM - 1)), title(l, index)),
            });
            if index == CUSTOM {
                return Ok(());
            }
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(&path, picture.encode(if index < CUSTOM { IDS[index] } else { &name }))?;
            keep_base(&root, LIST.with_borrow(|l| key_at(l, index)).as_deref());
            refresh();
            ask::toast(window, Tone::Good, &tf("launcher.profile.saved", &[&name]));
            return Ok(());
        }
        Action::ResetProfile => {
            let index = LIST.with_borrow(|l| selected(l, &c));
            if index >= CUSTOM || !ask::yes(window, reset_box(&LIST.with_borrow(|l| title(l, index)))) {
                return Ok(());
            }
            fs::remove_file(preset_file(&profiles, index))?;
            keep_for_undo(&c);
            refresh();
            preset(&mut c, index);
        }
        Action::Trim => {
            let card = crate::launcher::pc::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20);
            let Some(trimmed) = card.and_then(|card| super::super::memory::trim(&c, card)) else { return Ok(()) };
            // (With DLSS 5, which Trim turns off first since 2026-12-22: Undo
            // gives it back too.)
            LIST.with_borrow_mut(|l| l.undo = Some(Undo { base: l.base.clone(), ..Undo::of_trim(&c, &trimmed) }));
            c = trimmed;
        }
        Action::Undo => {
            let Some(undo) = LIST.with_borrow_mut(|l| l.undo.take()) else { return Ok(()) };
            undo.apply(&mut c);
            keep_base(&root, undo.base.as_deref());
            LIST.with_borrow_mut(|l| l.base = undo.base);
        }
        Action::Create => {
            // (Its name checked like a renamed one's, 2026-12-22: [`ask_name`].)
            let Some(name) = ask_name(window, save_box(), "", None) else { return Ok(()) };
            // (With the CMAC profile's levels where none is chosen, 2026-12-21: [`with_levels`].)
            let before = c.clone();
            if with_levels(&mut c) {
                keep_for_undo(&before);
            }
            let path = create(&profiles, &name, &Picture::capture(&c))?;
            keep_base(&root, path.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            refresh();
            ask::toast(window, Tone::Good, &tf("launcher.profile.saved", &[&name]));
        }
        // (Its name alone since 2026-12-21: Save changes keeps the settings.)
        // (A preset or Custom refused in words, the name checked, and what
        // was done said, 2026-12-22: [`saved_or_why`], [`ask_name`].)
        Action::Rename => {
            let (path, was) = LIST.with_borrow(|l| saved_or_why(l, &c).map(|p| (p.path.clone(), p.name.clone()))).map_err(anyhow::Error::msg)?;
            let Some(name) = ask_name(window, rename_box(&was), &was, Some(path.as_path())) else { return Ok(()) };
            if name != was {
                rename(&profiles, &path, &name)?;
                refresh();
                ask::toast(window, Tone::Good, &tf("launcher.profile.renamed", &[&was, &name]));
            }
            return Ok(());
        }
        // 2026-12-22. The saved profile in use a second time, under a name
        // of its own (one that is free is in the box to start from). The
        // copy is the one in use from then on, so that it can be changed
        // and saved at once; the settings are the same, and the first stays
        // as it is.
        Action::Duplicate => {
            let (path, of) = LIST.with_borrow(|l| saved_or_why(l, &c).map(|p| (p.path.clone(), p.name.clone()))).map_err(anyhow::Error::msg)?;
            let start = LIST.with_borrow(|l| copy_name(l, &of));
            let Some(name) = ask_name(window, copy_box(&of), &start, None) else { return Ok(()) };
            let made = duplicate(&profiles, &path, &name)?;
            keep_base(&root, made.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            refresh();
            ask::toast(window, Tone::Good, &tf("launcher.profile.copied", &[&of, &name]));
            return Ok(());
        }
        Action::Delete => {
            let (path, name, then) = LIST
                .with_borrow(|l| saved_or_why(l, &c).map(|p| (p.path.clone(), p.name.clone(), title_after_delete(l, &c, &p.path))))
                .map_err(anyhow::Error::msg)?;
            if !ask::yes(window, delete_box(&name, &then)) {
                return Ok(());
            }
            delete(&profiles, &path)?;
            // The settings stay as they are: no longer a saved profile's,
            // they are a preset's where they match one, else Custom's.
            keep_base(&root, None);
            refresh();
            let now = LIST.with_borrow(|l| title(l, selected(l, &c)));
            ask::toast(window, Tone::Good, &tf("launcher.profile.deleted", &[&name, &now]));
            return Ok(());
        }
        Action::Import => {
            let Some(path) = pick_file(
                window,
                "Mudskipper\0*.mudprofile\0",
                t("look.share.import.label"),
            ) else {
                return Ok(());
            };
            let Some((name, picture)) = read_profile(Path::new(&path)) else {
                // (2026-12-22: with what is wrong with it, where that is known.
                // The reason is English in every language for now.)
                match why_not(Path::new(&path)) {
                    Some(why) => anyhow::bail!("{}\n\n{why}", t("launcher.hub.invalid")),
                    None => anyhow::bail!("{}", t("launcher.hub.invalid")),
                }
            };
            if !ask::yes(window, import_box(&name)) {
                return Ok(());
            }
            let path = create(&profiles, &name, &picture)?;
            keep_for_undo(&c);
            picture.apply(&mut c);
            keep_base(&root, path.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            refresh();
        }
        Action::Export => {
            if let Some(dir) = pick_folder(window, t("look.share.export.label")) {
                let name = LIST.with_borrow(|l| title(l, selected(l, &c)));
                let file = create(Path::new(&dir), &name, &Picture::capture(&c))?;
                let named = file.file_name().unwrap_or(file.as_os_str());
                ask::toast(window, Tone::Good, &tf("launcher.pop.toast.exported", &[&named.to_string_lossy()]));
            }
            return Ok(());
        }
        Action::Choose(id, n) => {
            let n = usize::from(n);
            // (The console profile is one of Undo's, as in vodka 0.8.0.)
            if id == settings::Id::Row(What::Console) {
                keep_for_undo(&c);
            }
            match id {
                settings::Id::Mine(m) if settings::outside(m) => return settings::set_mine(m, n),
                _ => settings::catalog::set(id, n, &mut c),
            }
        }
        Action::Reset(id) => {
            let d = settings::catalog::defaults(&c);
            match id {
                settings::Id::Mine(m) if settings::outside(m) => return settings::set_mine(m, 0),
                _ => settings::catalog::set(id, settings::catalog::default_of(id, &d), &mut c),
            }
        }
        Action::ResetGroup(group) => settings::reset(&mut c, Some(group))?,
        Action::ResetAll => {
            if !ask::yes(window, reset_all_box()) {
                return Ok(());
            }
            settings::reset(&mut c, None)?;
        }
        Action::Shortcut => {
            settings::window_place::shortcut()?;
            ask::toast(window, Tone::Good, t("launcher.pop.toast.shortcut"));
            return Ok(());
        }
        // 2026-12-22. Done, it is said for a few seconds (with a box where an
        // older entry is worth reading about); not done, a box says why.
        Action::Steam => {
            match super::super::steam::add_this_launcher() {
                std::result::Result::Ok(done) => match done.split_once("\n\n") {
                    Some((done, older)) => ask::tell(window, ask::Popup::info(done.trim_end_matches(['.', '\u{3002}'])).text(older).ok(t("launcher.pop.close"))),
                    None => ask::toast(window, Tone::Good, &done),
                },
                Err(why) => ask::tell(window, steam_box(&why)),
            }
            return Ok(());
        }
        Action::Setup => {
            setup::run_again(window);
            return Ok(());
        }
        Action::Earlier => {
            super::earlier_pressed(window);
            return Ok(());
        }
        Action::Colour => {
            colour_asked(window);
            return Ok(());
        }
        Action::PackSave => {
            if let Some(dir) = pick_folder(window, t("launcher.pack.where")) {
                cmac::cachepack::choose(cmac::cachepack::new_in(Path::new(&dir)));
                start(window, vec![Job::PackSave], c);
            }
            return Ok(());
        }
        Action::PackUse => {
            if let Some(file) = pick_file(window, "Mudskipper\0*.cmacpack\0", t("launcher.pack.use.label")) {
                cmac::cachepack::choose(PathBuf::from(file));
                start(window, vec![Job::PackUse], c);
            }
            return Ok(());
        }
        // 2026-12-23, the learning plan's A5.
        Action::TuneNow => {
            tune_now(window, &c);
            return Ok(());
        }
        Action::LibraryReset => {
            use super::super::cmac::learning;
            let Some(cache) = learning::cache_dir(&c) else { return Ok(()) };
            if learning::game_running() {
                ask::toast(window, Tone::Warn, t("launcher.learning.close_game"));
                return Ok(());
            }
            let held = learning::gb(learning::library_bytes(&cache));
            let sure = ask::yes(
                window,
                ask::Popup::danger(t("launcher.library.reset.ask_title"))
                    .text(tf("launcher.library.reset.ask_text", &[&held]))
                    .yes_danger(t("launcher.library.reset.button"))
                    .no(t("launcher.pop.cancel")),
            );
            if sure && learning::reset_library_soon(cache) {
                ask::toast(window, Tone::Good, t("launcher.library.reset.done"));
            }
            return Ok(());
        }
        Action::TuneReset => {
            use super::super::cmac::learning;
            let Some(cache) = learning::cache_dir(&c) else { return Ok(()) };
            if learning::game_running() {
                ask::toast(window, Tone::Warn, t("launcher.learning.close_game"));
                return Ok(());
            }
            learning::reset_tuning(&cache)?;
            ask::toast(window, Tone::Good, t("launcher.tune.reset.done"));
            return Ok(());
        }
        // (The page's own, `act`.)
        Action::Open(_) | Action::Changed | Action::Menu | Action::Shape(_) => return Ok(()),
    }
    show(window, c);
    saved(window);
    if matches!(
        a,
        Action::Choose(settings::Id::Mine(_), _) | Action::Pick(_) | Action::ResetProfile | Action::Undo | Action::Trim | Action::Import | Action::ResetAll | Action::ResetGroup(_)
    ) {
        refresh_cache(window);
    }
    Ok(())
}

/// "Tune my PC" (2026-12-23, the learning plan's A5 and B6): the Benchmark page's first track
/// twice, unattended, with the engine's tuning in its session mode (`CMAC_TUNE=session`). Not
/// while the game or a job runs; without the scene tool the page's own install is offered,
/// and nothing is fetched without that press. Its results are kept apart from measuring runs
/// (`benchmark::Entry::how`, `tune <track>`).
fn tune_now(window: HWND, c: &Choices) {
    use super::super::benchmark::{self, How, Plan, tool};
    use super::super::cmac::learning;
    if c.exe.trim().is_empty() {
        ask::toast(window, Tone::Warn, t("launcher.bench.no_game"));
        return;
    }
    if learning::game_running() || super::super::update::installing() {
        ask::toast(window, Tone::Warn, t("launcher.tune.now.busy"));
        return;
    }
    if !tool::view().installed {
        let get = ask::yes(window, ask::Popup::question(t("launcher.tune.now.label")).text(t("launcher.tune.now.needs_tool")).yes(t("launcher.tune.now.install")).no(t("launcher.pop.cancel")));
        if get {
            tool::install(window);
        }
        return;
    }
    let minutes = learning::tune_minutes();
    let sure = ask::yes(
        window,
        ask::Popup::question(t("launcher.tune.now.ask_title")).text(tf("launcher.tune.now.ask_text", &[&minutes])).yes(t("launcher.tune.now.go")).no(t("launcher.pop.cancel")),
    );
    if !sure {
        return;
    }
    let mut tuned = c.clone();
    tuned.extra = benchmark::with_switches(&c.extra, learning::TUNE_SESSION);
    let plan = Plan {
        how: How::Track(learning::TUNE_TRACK),
        repeats: learning::TUNE_REPEATS,
        seconds: benchmark::SECONDS[0],
        warm: false,
        uncapped: true,
        variants: Vec::new(),
    };
    tracing::info!("learning: Tune my PC, {minutes} min on track {}", learning::TUNE_TRACK);
    learning::forget();
    if benchmark::start(window, tuned, plan) {
        switch_page(window, Page::Benchmark);
    } else {
        ask::toast(window, Tone::Warn, t("launcher.tune.now.busy"));
    }
}

/// Settings > Launcher > Your colour (2026-12-22; `comfort::colour`, vodka
/// v0.9.0's own accent colour): asks for the colour as hex digits, what is
/// chosen now in the box's line, until it is one or the box is left. Nothing
/// typed gives the theme's own accent back. What is wrong with what was
/// typed stands under the line, and it stays in it (`ask::ask_text`, as a
/// profile's name is asked).
fn colour_asked(window: HWND) {
    let start = skin::own_text().unwrap_or_default();
    let wrong = |typed: &str| (!typed.is_empty() && super::super::comfort::colour(typed).is_none()).then(|| t("launcher.colour.bad").to_owned());
    let Some(answer) = ask::ask_text(window, colour_box(), &start, &wrong) else { return };
    skin::choose_own(super::super::comfort::colour(&answer));
}

/// The box for a colour of one's own.
pub(super) fn colour_box() -> ask::Popup {
    ask::Popup::question(t("launcher.colour.label")).icon(Icon::Edit).text(t("launcher.colour.ask")).ok(t("launcher.colour.go")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn act(window: HWND, a: Action) {
    // (The Settings page's own: open while something runs too.)
    if settings::page_act(a) {
        again(window);
        return;
    }
    if BUSY.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = perform(window, a) {
        ask::tell(window, ask::failed(failed_title(a), &e))
    }
    // (A skin chosen in Settings > Launcher: Windows' border follows it.)
    super::frame_border(window);
    // (An interface size chosen there: the window takes it, 2026-12-22.)
    super::fit_size(window);
    again(window)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_only_carry_graphics_fields() {
        let mut c = Choices {
            maker: Maker::NvidiaRtx,
            extra: "SECRET=test; cmac_draw_scale = 1".into(),
            ..Choices::default()
        };
        // (Indexes past CMAC, the first preset since 2026-12-20: 2 is Performance.)
        preset(&mut c, 2);
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.7"));
        assert_eq!(extra(&c, "SECRET"), Some("test"));
        assert_eq!(c.fsr, 2);
        let p = Picture::capture(&c);
        let text = p.encode("one");
        assert!(!text.contains("SECRET"));
        assert_eq!(Picture::decode(&text), Some(("one".into(), p)));
        assert!(Picture::decode(&format!("{text}exe=other\n")).is_none());
        preset(&mut c, 3);
        assert_eq!(extra(&c, "CMAC_TRAFFIC_DENSITY"), Some("0.75"));
        assert_eq!(extra(&c, "CMAC_DEPTH_OF_FIELD"), None);
        preset(&mut c, 4);
        // (Quality's 100% is the engine's own: not set, 2026-12-20.)
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), None);
        assert_eq!(c.fsr, 1);
    }

    /// Max FPS as vodka 0.8.1 has it: Performance upscaling, half the draw
    /// distance, 40% crowds and traffic and textures a level down where cmac
    /// plays, the game's Medium levels where Mudskipper's engine does; the
    /// console left alone; each preset told apart from the others.
    #[test]
    fn max_fps_is_lighter_than_performance() {
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: false, ..Choices::default() };
        // (Max FPS is 1 since CMAC went first, 2026-12-20.)
        preset(&mut c, 1);
        assert_eq!(c.fsr, 3);
        assert!(!c.series_s, "a preset leaves the console alone");
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.5"));
        assert_eq!(extra(&c, "CMAC_CROWD_DENSITY"), Some("0.4"));
        assert_eq!(extra(&c, "CMAC_TEXTURE_DETAIL"), Some("1"));
        // The lighter levels on Max FPS and Performance; the CMAC profile's on Balanced
        // (2026-12-23); the game's own on Quality (2026-12-21).
        assert!(LIGHTER.iter().all(|(k, _)| levels().any(|(l, _)| l == *k)));
        for n in 1..=4 {
            let mut p = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            preset(&mut p, n);
            for (key, own) in levels() {
                let light = LIGHTER.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
                assert_eq!(extra(&p, key), [light, light, Some(own), None][n - 1], "preset {n}: {key}");
            }
            assert_eq!(more_better::ray_reconstruction_on(&p), n >= 3, "preset {n}");
            assert_eq!(extra(&p, "CMAC_RT_QUALITY"), (n >= 3).then_some("crisp"), "preset {n}");
            assert_eq!(extra(&p, "ini.sync_interval"), Some("1"), "preset {n}: left as it was");
        }
        // A new profile: the CMAC profile's levels where none is chosen, a choice kept.
        let mut q = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut q, 4);
        set(&mut q, "ini.mirror_quality", "low");
        assert!(with_levels(&mut q));
        assert_eq!(extra(&q, "ini.mirror_quality"), Some("low"));
        assert_eq!(extra(&q, "ini.water_simulation_quality"), Some("high"));
        assert!(!with_levels(&mut q), "all set: nothing more");
        // 2026-12-22. An AMD card plays cmac too (one engine for both makers).
        let mut amd = Choices { maker: Maker::Amd, extra: String::new(), ..Choices::default() };
        assert!(with_levels(&mut amd), "cmac's levels on an AMD card too");
        // The CMAC profile's are full, a level down of before taken out (2026-12-21).
        let mut full = c.clone();
        preset(&mut full, 0);
        assert_eq!((extra(&full, "CMAC_TEXTURE_DETAIL"), extra(&full, "CMAC_DRAW_SCALE")), (None, None));
        assert!(more_better::beer_on(&full) && !full.framegen, "Ray Reconstruction with raw reflections, no frame generation");
        assert_eq!(extra(&Choices::default(), "CMAC_TEXTURE_DETAIL"), None);
        let p = Picture::capture(&c);
        assert_eq!(Picture::decode(&p.encode("max")), Some(("max".into(), p)));
        let list = List::default();
        for n in 0..CUSTOM {
            preset(&mut c, n);
            assert_eq!(selected(&list, &c), n, "preset {n}");
        }
        // 2026-12-22. Max FPS on an AMD card is cmac's, as on any other (the
        // game's Medium levels were Mudskipper's engine's).
        let mut amd = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut amd, 1);
        assert_eq!(extra(&amd, "CMAC_DRAW_SCALE"), Some("0.5"));
        assert!(!amd.dlss);
        assert_eq!(selected(&list, &amd), 1);
    }

    /// Home's three (2026-12-23): Balanced has the reflections and every level of the CMAC
    /// profile, drawn with DLSS Balanced, ray tracing on for them, and frame generation as the
    /// player has it; each is told by its settings, and settings of one's own are no preset.
    #[test]
    fn the_looks_are_told_apart_and_balanced_keeps_the_reflections() {
        for framegen in [false, true] {
            let mut c = Choices { maker: Maker::NvidiaRtx, framegen, ray_tracing: false, rt_level: 0, ..Choices::default() };
            preset(&mut c, LOOKS[1]);
            assert_eq!((c.fsr, c.framegen, c.dlss), (2, framegen, true));
            assert!(more_better::beer_on(&c) && c.ray_tracing && c.rt_level > 0, "raw reflections, and rays for them");
            let mut best = c.clone();
            preset(&mut best, LOOKS[2]);
            assert!(levels().all(|(k, v)| extra(&c, k) == Some(v) && extra(&best, k) == Some(v)));
            assert_eq!((best.fsr, best.framegen), (1, false));
            assert_eq!((look_word(&c), look_word(&best)), ("balanced", "cmac"));
            c.fsr = 3;
            assert_eq!(look_word(&c), "own");
            preset(&mut c, LOOKS[0]);
            assert_eq!((look_word(&c), more_better::ray_reconstruction_on(&c)), ("performance", false));
        }
        assert_eq!(["max_fps", "performance", "balanced", "cmac", "quality", "own"].map(look_named), [Some(0), Some(0), Some(1), Some(2), None, None]);
        // On an AMD card the same: FSR Balanced, the CMAC profile's levels, frame generation as
        // it was; no Ray Reconstruction; and each of the three told apart.
        for framegen in [false, true] {
            let mut amd = Choices { maker: Maker::Amd, framegen, ..Choices::default() };
            preset(&mut amd, LOOKS[1]);
            assert_eq!((amd.fsr, amd.framegen, amd.dlss), (2, framegen, false));
            assert!(levels().all(|(k, v)| extra(&amd, k) == Some(v)) && !more_better::ray_reconstruction_on(&amd));
            assert_eq!(look_word(&amd), "balanced");
            for (at, word) in [(0, "performance"), (2, "cmac")] {
                preset(&mut amd, LOOKS[at]);
                assert_eq!(look_word(&amd), word);
            }
        }
    }

    /// Delete removes a saved profile's own file, and nothing that is not
    /// one in the profiles folder; the menu offers it.
    #[test]
    fn delete_removes_only_a_saved_profile() {
        let root = std::env::temp_dir().join(format!("mudskipper-delete-{}", std::process::id()));
        let dir = root.join("profiles");
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let p = Picture::capture(&c);
        assert!(Picture::decode(&p.encode("gone")).is_some());
        let path = create(&dir, "gone", &p).unwrap();
        let other = root.join("elsewhere.mudprofile");
        fs::write(&other, p.encode("kept")).unwrap();
        let stray = dir.join("notes.txt");
        fs::write(&stray, "kept").unwrap();
        assert!(delete(&dir, &other).is_err() && other.is_file(), "outside the profiles folder");
        assert!(delete(&dir, &stray).is_err() && stray.is_file(), "not a profile");
        delete(&dir, &path).unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&root);
        assert!(menu_items(&Choices::default()).iter().any(|(_, a, _)| *a == Action::Delete));
    }

    /// 2026-12-22. Rename writes the saved profile's own file again under
    /// the new name, its settings as they were; Copy makes a second file
    /// with the same settings and leaves the first alone. Neither touches a
    /// file outside the profiles folder, one that is no profile, or one that
    /// is gone, and a refusal makes no file.
    #[test]
    fn rename_and_copy_keep_the_settings_and_touch_only_saved_profiles() {
        let root = std::env::temp_dir().join(format!("mudskipper-manage-{}", std::process::id()));
        let dir = root.join("profiles");
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let p = Picture::capture(&c);
        let path = create(&dir, "first", &p).unwrap();
        rename(&dir, &path, "second").unwrap();
        assert_eq!(read_profile(&path), Some(("second".to_owned(), p.clone())), "its name alone");
        let made = duplicate(&dir, &path, "second (2)").unwrap();
        assert!(made != path && made.parent() == Some(dir.as_path()), "{}", made.display());
        assert_eq!(read_profile(&made), Some(("second (2)".to_owned(), p.clone())), "the same settings");
        assert_eq!(read_profile(&path), Some(("second".to_owned(), p.clone())), "the first as it was");
        // Refused, and nothing made or changed.
        let other = root.join("elsewhere.mudprofile");
        fs::write(&other, p.encode("kept")).unwrap();
        let stray = dir.join("notes.txt");
        fs::write(&stray, "kept").unwrap();
        delete(&dir, &made).unwrap();
        let files = || fs::read_dir(&dir).unwrap().count();
        let before = files();
        for (refused, why) in [(&other, "outside the profiles folder"), (&stray, "not a profile"), (&made, "gone")] {
            assert!(rename(&dir, refused, "new").is_err() && duplicate(&dir, refused, "new").is_err(), "{why}");
        }
        assert_eq!(read_profile(&other).map(|(name, _)| name).as_deref(), Some("kept"));
        assert_eq!(fs::read_to_string(&stray).unwrap(), "kept");
        assert!(!made.exists() && files() == before, "a refusal makes no file");
        let _ = fs::remove_dir_all(&root);
    }

    /// 2026-12-22. A profile's name is refused in words where it is empty,
    /// too long, holds a character a file name cannot hold, or is another
    /// profile's (one of the launcher's own too, whatever the case of its
    /// letters); the profile being renamed may keep its own. A copy is
    /// offered a name that is free and passes all of that.
    #[test]
    fn a_profiles_name_is_checked_and_a_copy_is_offered_a_free_one() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let picture = Picture::capture(&c);
        let mut list = List::default();
        for (file, name) in [("a.mudprofile", "Rainy night"), ("b.mudprofile", "Rainy night (2)")] {
            list.saved.push(Named { path: PathBuf::from(file), name: name.to_owned(), picture: picture.clone() });
        }
        let fault = |name: &str| name_fault(&list, name, None);
        assert_eq!(fault("Sunny day"), None);
        assert_eq!(fault("   ").as_deref(), Some(t("launcher.profile.name_empty")));
        assert_eq!(fault(""), fault("   "));
        let long = "x".repeat(NAME_MOST + 1);
        assert!(fault(&long).is_some_and(|why| why.contains("32")), "one letter too many");
        assert_eq!(fault(&long[1..]), None, "as long as it may be");
        for bad in ['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\t'] {
            let why = fault(&format!("4K{bad}60")).unwrap_or_else(|| panic!("{bad:?} was let in"));
            assert!(why.contains(NAME_NOT), "{bad:?}: {why}");
        }
        assert_eq!(fault("4K 60 (new) - v2.1"), None, "spaces, brackets, dashes and dots are a name's");
        let (quality, custom) = (title(&list, 4), title(&list, CUSTOM));
        for other in ["Rainy night", "rainy NIGHT", "cmac", quality.as_str(), custom.as_str()] {
            let why = fault(other).unwrap_or_else(|| panic!("{other} was let in twice"));
            assert!(why.contains(other), "{why}");
        }
        // The profile being renamed: its own name, not another's.
        assert_eq!(name_fault(&list, "Rainy night", Some(Path::new("a.mudprofile"))), None);
        assert!(name_fault(&list, "Rainy night (2)", Some(Path::new("a.mudprofile"))).is_some());
        // Each reason in words of its own.
        let reasons = [fault(""), fault(&long), fault("a/b"), fault("Rainy night")];
        for (n, reason) in reasons.iter().enumerate() {
            assert!(reason.is_some() && !reasons[..n].contains(reason), "{reasons:?}");
        }
        // A copy's name: the next number that is free, never too long, and
        // without what an older name may hold.
        assert_eq!(copy_name(&list, "Rainy night"), "Rainy night (3)");
        assert_eq!(copy_name(&list, "Sunny day"), "Sunny day (2)");
        let longest = "y".repeat(NAME_MOST);
        let cut = copy_name(&list, &longest);
        assert_eq!((cut.chars().count(), cut.ends_with(" (2)")), (NAME_MOST, true), "{cut}");
        assert_eq!(copy_name(&list, "4K/60: night?"), "4K60 night (2)");
        for of in ["Rainy night", "4K/60: night?", "???", longest.as_str()] {
            assert_eq!(fault(&copy_name(&list, of)), None, "{of}");
        }
    }

    /// 2026-12-22. Only a saved profile is renamed, copied or deleted: a
    /// preset and Custom are refused in words that name them, and the menu
    /// offers none of the three for them (Copy for a saved profile only
    /// while nothing waits to be saved). Before a delete, the profile said
    /// to be in use afterwards is the one that is, once the file is gone: a
    /// preset or another saved profile where the settings are one to the
    /// letter, else Custom.
    #[test]
    fn built_in_profiles_are_refused_and_a_delete_says_what_is_in_use_after() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 3);
        // (Settings no preset has: the presets all make two frames of one.)
        let mut own = c.clone();
        own.framegen_times = 3;
        let mut list = List::default();
        assert_eq!((selected(&list, &c), selected(&list, &own)), (3, CUSTOM));
        // A preset in use, then Custom: refused, by name.
        for index in [3, CUSTOM] {
            list.base = key_at(&list, index);
            let Err(why) = saved_or_why(&list, &c) else { panic!("{index} is not a saved profile") };
            assert!(why.contains(&title(&list, index)) && why.contains(t("launcher.hub.create")), "{why}");
        }
        let add = |list: &mut List, file: &str, name: &str, of: &Choices| {
            list.saved.push(Named { path: PathBuf::from(file), name: name.to_owned(), picture: Picture::capture(of) });
            list.base = key_at(list, CUSTOM + 1);
        };
        // What is said before, and what is in use once the file is gone
        // (`perform` and `refresh` leave the list so).
        let delete_first = |list: &mut List, c: &Choices| {
            let gone = saved_or_why(list, c).map(|p| p.path.clone()).expect("a saved profile is in use");
            let said = title_after_delete(list, c, &gone);
            list.saved.retain(|s| s.path != gone);
            list.base = None;
            (said, title(list, selected(list, c)))
        };
        // A saved profile with a preset's settings: that preset.
        add(&mut list, "a.mudprofile", "Mine", &c);
        assert_eq!(saved_or_why(&list, &c).map(|p| p.name.as_str()).ok(), Some("Mine"));
        let balanced = title(&list, 3);
        assert_eq!(delete_first(&mut list, &c), (balanced.clone(), balanced));
        // Its settings changed and saved nowhere else: Custom.
        add(&mut list, "a.mudprofile", "Mine", &c);
        let custom = title(&list, CUSTOM);
        assert_eq!(delete_first(&mut list, &own), (custom.clone(), custom));
        // A copy of it with the same settings: the copy.
        add(&mut list, "a.mudprofile", "Mine", &own);
        list.saved.push(Named { path: PathBuf::from("b.mudprofile"), name: "Mine (2)".to_owned(), picture: Picture::capture(&own) });
        assert_eq!(delete_first(&mut list, &own), ("Mine (2)".to_owned(), "Mine (2)".to_owned()));
        // The menu.
        let offers = |c: &Choices| [Action::Rename, Action::Duplicate, Action::Delete].map(|a| menu_items(c).iter().any(|&(_, b, on)| b == a && on));
        assert_eq!(offers(&c), [false; 3], "a preset");
        assert_eq!(offers(&own), [false; 3], "Custom");
        use_for_test(Some(&c), Some("Mine"));
        assert_eq!(offers(&c), [true; 3], "a saved profile");
        assert_eq!(offers(&own), [true, false, true], "changed: saved first, then copied");
        use_for_test(None, None);
        assert_eq!(menu_items(&c).len(), 7);
    }

    /// 2026-12-21. The profile picked stays the one in use while its settings
    /// are changed, and says so; the CMAC one can be saved over and given back;
    /// a profile carries the Experimental levels, and an old file still reads
    /// and leaves them alone.
    #[test]
    fn profiles_are_edited_in_place_and_carry_the_experimental_levels() {
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "SECRET=test; ini.rain_fix=on".into(), ..Choices::default() };
        let mut list = List::default();
        put(&list, &mut c, 0);
        assert_eq!(in_use(&list, &c), (0, false));
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("high"));
        list.base = key_at(&list, 0);
        set(&mut c, "ini.mirror_quality", "low");
        c.fsr = 2;
        assert_eq!(in_use(&list, &c), (0, true), "changed, and still CMAC");
        // Saved over: no longer changed, and what CMAC gives from now on.
        list.over[0] = Some(Picture::capture(&c));
        assert_eq!(in_use(&list, &c), (0, false));
        put(&list, &mut c, 4);
        list.base = key_at(&list, 4);
        assert_eq!((in_use(&list, &c), c.fsr), ((4, false), 1));
        put(&list, &mut c, 0);
        assert_eq!((extra(&c, "ini.mirror_quality"), c.fsr), (Some("low"), 2));
        assert_eq!((extra(&c, "SECRET"), extra(&c, "ini.rain_fix")), (Some("test"), Some("on")), "never a profile's");
        // The file: read back whole, and nothing in it but graphics values.
        let p = Picture::capture(&c);
        let text = p.encode("mine");
        assert!(!text.contains("SECRET") && !text.contains("rain_fix"), "{text}");
        assert_eq!(Picture::decode(&text), Some(("mine".into(), p.clone())));
        for bad in ["ini.rain_fix=on", "ini.mirror_quality=low", "ini.water_quality=best", "ini.nothing=1", "draw=99", "SECRET=x", "word"] {
            assert!(Picture::decode(&format!("{text}{bad}\n")).is_none(), "{bad}");
        }
        // The first layout, as saved before: it matches whatever they are.
        let first = text.lines().take(4).collect::<Vec<_>>().join("\n").replace("graphics 2", "graphics 1") + "\n";
        let (name, old) = Picture::decode(&first).unwrap();
        assert_eq!((name.as_str(), &old.ini, old.draw), ("mine", &None, None));
        list.saved.push(Named { path: PathBuf::from("a.mudprofile"), name, picture: old });
        list.base = key_at(&list, CUSTOM + 1);
        assert_eq!(list.base.as_deref(), Some("saved:a.mudprofile"));
        set(&mut c, "ini.mirror_quality", "ultra");
        assert_eq!(in_use(&list, &c), (CUSTOM + 1, false));
        // Its file gone: whatever the settings are, never a wrong name.
        list.saved.clear();
        assert_eq!(in_use(&list, &c), (CUSTOM, false));
        // Undo puts the experimental levels back too.
        let before = Undo::capture(&c);
        list.over[0] = None;
        put(&list, &mut c, 0);
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("high"));
        before.apply(&mut c);
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("ultra"));
    }

    /// The PS5 Pro is the Series X with the Pro's levels, each one cmac
    /// offers; leaving it takes back those still at the Pro's values, and
    /// Undo puts back what the console row or a preset changed.
    #[test]
    fn ps5_pro_profile_and_undo() {
        for (k, v) in PRO {
            let f = cmac::experimental::field(k).unwrap_or_else(|| panic!("{k}: no such field"));
            assert!(f.values.contains(&v), "{k}={v}");
        }
        let mut c = Choices { maker: Maker::NvidiaRtx, series_s: true, extra: "CMAC_VSYNC=1".into(), ..Choices::default() };
        let before = Undo::capture(&c);
        console(&mut c, 2);
        assert!(!c.series_s && pro_active(&c));
        assert_eq!(extra(&c, "ini.bvh_quality"), Some("ultra"));
        set(&mut c, "ini.water_quality", "low");
        assert!(pro_active(&c), "one level changed by hand: still the Pro");
        console(&mut c, 0);
        assert!(!c.series_s && !pro_active(&c));
        assert_eq!(extra(&c, "ini.bvh_quality"), None);
        assert_eq!(extra(&c, "ini.water_quality"), Some("low"), "changed by hand: kept");
        before.apply(&mut c);
        assert!(c.series_s);
        assert_eq!(extra(&c, "ini.water_quality"), None);
        assert_eq!(extra(&c, "CMAC_VSYNC"), Some("1"));
    }

    /// 2026-12-22. A refused file is told with what is wrong with it. The
    /// reason's places are the ones `decode` reads ([`bounds`], [`KEYS`]): a
    /// file `decode` takes has no reason, and each value past its choices is
    /// refused and named with its place.
    #[test]
    fn a_refused_profile_is_told_with_its_reason() {
        let experimental = |key: &str| carried().find(|f| f.key == key).map(|f| (f.label, f.values));
        let layout = layout(&experimental);
        assert_eq!(layout.numbers.len(), bounds().len() + KEYS.len());
        let why = |text: &str| super::super::super::profile_check::why_not(text, &layout);
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let good = Picture::capture(&c).encode("one");
        assert!(Picture::decode(&good).is_some());
        assert_eq!(why(&good), None, "{good}");

        let lines: Vec<&str> = good.lines().collect();
        let numbers: Vec<usize> = lines[2].split(' ').map(|n| n.parse().unwrap()).collect();
        let with = |numbers: &[usize]| {
            let numbers = numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(" ");
            format!("{}\n{}\n{numbers}\n{}\n", lines[0], lines[1], lines[3..].join("\n"))
        };
        assert_eq!(with(&numbers), good);
        for (n, place) in layout.numbers.iter().enumerate() {
            let mut wrong = numbers.clone();
            wrong[n] = place.choices;
            let text = with(&wrong);
            assert!(Picture::decode(&text).is_none(), "{n}");
            let said = why(&text).expect("a reason");
            assert!(said.contains(place.name) && said.contains(&format!("value {},", n + 1)), "{n}: {said}");
        }
        // The frames shown for each drawn one begin at 2.
        let mut wrong = numbers.clone();
        wrong[5] = 1;
        assert!(Picture::decode(&with(&wrong)).is_none());
        assert!(why(&with(&wrong)).is_some_and(|said| said.contains("Frames shown for each drawn one")));
        // One number too few: which is missing.
        assert!(why(&with(&numbers[..numbers.len() - 1])).is_some_and(|said| said.contains("Aim vignette")));

        // From a file, as Import asks: what is no profile at all, a good one, none.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.mudprofile");
        fs::write(&file, "hello").unwrap();
        assert!(read_profile(&file).is_none());
        assert!(why_not(&file).is_some_and(|said| said.contains("not a Mudskipper graphics profile")));
        fs::write(&file, &good).unwrap();
        assert!(read_profile(&file).is_some() && why_not(&file).is_none());
        assert!(read_profile(&dir.path().join("none.mudprofile")).is_none() && why_not(&dir.path().join("none.mudprofile")).is_some());
    }

    /// 2026-12-22. Undo after Trim to fit gives DLSS 5 back, which Trim turns
    /// off first; a trim that left it alone, and every other action's Undo,
    /// leave DLSS 5 as the player has it by then.
    #[test]
    fn undo_after_trim_gives_dlss_5_back() {
        let before = Choices { maker: Maker::NvidiaRtx, dlss: true, neural: 2, ray_tracing: true, rt_level: 1, ..Choices::default() };
        let after = Choices { neural: 0, ray_tracing: false, rt_level: 0, ..before.clone() };
        let undo = Undo::of_trim(&before, &after);
        assert_eq!(undo.neural, Some(2));
        let mut c = after.clone();
        undo.apply(&mut c);
        assert!(c.neural == 2 && c.ray_tracing && c.rt_level == 1, "{c:?}");

        assert_eq!(Undo::of_trim(&before, &Choices { ray_tracing: false, ..before.clone() }).neural, None);
        let mut later = Choices { neural: 1, ..after };
        Undo::capture(&before).apply(&mut later);
        assert!(later.neural == 1 && later.ray_tracing, "{later:?}");
    }
}
