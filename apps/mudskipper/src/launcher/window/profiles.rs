//! 2026-12-17. Settings shared by the two launch paths. Profiles contain
//! graphics values only. A profile can never target a path, load an
//! extension, queue save changes or inject free-form launch overrides.
use super::super::cmac;
use super::super::choices::DRAW;
use super::*;
use kit::{INK, mix, with_alpha};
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
    /// 2026-12-19, vodka 0.8.0's transactional Undo: puts back what the
    /// last preset or console profile changed.
    Undo,
    /// "Trim to fit" under the video memory bar (2026-12-19, vodka 0.8.0).
    Trim,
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
pub(super) const PRO: [(&str, &str); 45] = [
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
pub(super) fn pro_active(c: &Choices) -> bool {
    !c.series_s && cmac::chosen(c) && PRO.iter().filter(|(k, v)| extra(c, &pro_key(k)) == Some(*v)).count() * 2 > PRO.len()
}

/// The Console row's choice `at`: Series X, Series S, or (where cmac plays)
/// PS5 Pro. Leaving the Pro sets back those of its levels still at the
/// Pro's values; any changed by hand stay.
pub(super) fn console(c: &mut Choices, at: usize) {
    let was = pro_active(c);
    c.series_s = at == 1;
    if at == 2 && cmac::chosen(c) {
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
/// defaults ([`crate::launcher::choices::CMAC_EXTRA`]).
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
    // Full textures: a level chosen before goes.
    set(c, "CMAC_TEXTURE_DETAIL", "");
    for part in super::super::choices::CMAC_EXTRA.split("; ") {
        if let Some((k, v)) = part.split_once('=') {
            set(c, k, v);
        }
    }
}

/// The preset `index` of [`CHOICES`]: CMAC first, then vodka's four.
fn preset(c: &mut Choices, index: usize) {
    if index == 0 {
        cmac_profile(c);
    } else {
        vodka_preset(c, index - 1);
    }
}

fn vodka_preset(c: &mut Choices, index: usize) {
    let nv = cmac::chosen(c);
    let index = index.min(3);
    c.fsr = [3, 2, 1, 1][index];
    c.framegen = true;
    c.framegen_times = 2;
    c.dlss = c.maker == Maker::NvidiaRtx;
    if c.dlss {
        c.reflex = 1;
    }
    if nv {
        for (name, values) in [
            ("CMAC_TEXTURE_DETAIL", ["1", "", "", ""]),
            ("CMAC_DRAW_SCALE", ["0.5", "0.7", "0.8", ""]),
            ("CMAC_CROWD_DENSITY", ["0.4", "0.5", "0.75", ""]),
            ("CMAC_TRAFFIC_DENSITY", ["0.4", "0.5", "0.75", ""]),
        ] {
            set(c, name, values[index]);
        }
        // 2026-12-21, the owner: Max FPS, Performance and Balanced take the CMAC profile's
        // lighter levels of the game's own settings ([`lighter`]); Quality the game's own,
        // as vodka's.
        for (key, value) in lighter() {
            set(c, key, if index < 3 { value } else { "" });
        }
    } else if index == 0 {
        c.graphics = 1;
    }
}

/// The CMAC profile's lighter levels of the game's own picture settings (`ini.*` of
/// [`crate::launcher::choices::CMAC_EXTRA`], less the frame pacing's `sync_interval`).
fn lighter() -> impl Iterator<Item = (&'static str, &'static str)> {
    super::super::choices::CMAC_EXTRA
        .split("; ")
        .filter_map(|p| p.split_once('='))
        .filter(|(k, _)| k.starts_with("ini.") && *k != "ini.sync_interval")
}

/// A new profile (2026-12-21, the owner: "every new custom profile"): each of [`lighter`]'s
/// settings at its lighter level where `c` has none chosen, where cmac plays. Whether any
/// was set.
fn with_lighter(c: &mut Choices) -> bool {
    if !cmac::chosen(c) {
        return false;
    }
    let mut any = false;
    for (key, value) in lighter() {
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
        "CMAC_DLSS_PRESET" => &["", "K", "L", "M", "J", "E", "D", "C", "B", "A"],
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
            ini: cmac::chosen(c).then(|| {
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
        if cmac::chosen(c) {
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
        let bounds = [
            2,
            PROFILES.len(),
            2,
            2,
            2,
            5,
            REFLEX.len(),
            OUTPUTS.len(),
            SHARPEN.len(),
            2,
            2,
            RT_LEVELS.len(),
            GRAPHICS.len(),
            2,
        ];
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
    /// The profile in use before it ([`List::base`]).
    base: Option<String>,
}

impl Undo {
    fn capture(c: &Choices) -> Undo {
        Undo {
            picture: Picture::capture(c),
            pro: PRO.iter().map(|(k, _)| extra(c, &pro_key(k)).unwrap_or("").to_owned()).collect(),
            base: None,
        }
    }

    fn apply(&self, c: &mut Choices) {
        self.picture.apply(c);
        for ((k, _), v) in PRO.iter().zip(&self.pro) {
            set(c, &pro_key(k), v);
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
/// can be used now (Rename and Delete only for a saved profile).
pub(super) fn menu_items(c: &Choices) -> [(&'static str, Action, bool); 6] {
    let index = LIST.with_borrow(|l| selected(l, c));
    let saved = index > CUSTOM;
    [
        (t("launcher.profile.make_cmac"), Action::MakeCmac, index != 0),
        (t("launcher.hub.create"), Action::Create, true),
        (t("launcher.hub.rename"), Action::Rename, saved),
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
            if cmac::chosen(&c)
                && whole(Path::new(&c.exe))
                && yes(window, t("launcher.hub.rebuild"))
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
            status(window, &tf("launcher.profile.saved", &[&name]));
            return Ok(());
        }
        Action::ResetProfile => {
            let index = LIST.with_borrow(|l| selected(l, &c));
            if index >= CUSTOM || !yes(window, t("launcher.profile.reset_confirm")) {
                return Ok(());
            }
            fs::remove_file(preset_file(&profiles, index))?;
            keep_for_undo(&c);
            refresh();
            preset(&mut c, index);
        }
        Action::Trim => {
            let card = mudskipper_hle::maker::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20);
            let Some(trimmed) = card.and_then(|card| super::super::memory::trim(&c, card)) else { return Ok(()) };
            keep_for_undo(&c);
            c = trimmed;
        }
        Action::Undo => {
            let Some(undo) = LIST.with_borrow_mut(|l| l.undo.take()) else { return Ok(()) };
            undo.apply(&mut c);
            keep_base(&root, undo.base.as_deref());
            LIST.with_borrow_mut(|l| l.base = undo.base);
        }
        Action::Create => {
            let Some(name) = hub::name(window, t("launcher.hub.name")) else { return Ok(()) };
            // (With the lighter levels where none is chosen, 2026-12-21: [`with_lighter`].)
            let before = c.clone();
            if with_lighter(&mut c) {
                keep_for_undo(&before);
            }
            let path = create(&profiles, &name, &Picture::capture(&c))?;
            keep_base(&root, path.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            refresh();
            status(window, &tf("launcher.profile.saved", &[&name]));
        }
        // (Its name alone since 2026-12-21: Save changes keeps the settings.)
        Action::Rename => {
            let Some(path) = LIST.with_borrow(|l| saved_of(l, &c).map(|p| p.path.clone())) else { return Ok(()) };
            let Some((was, picture)) = read_profile(&path) else { return Ok(()) };
            let Some(name) = hub::name_from(window, t("launcher.hub.name"), &was) else { return Ok(()) };
            fs::write(path, picture.encode(&name))?;
            refresh();
            return Ok(());
        }
        Action::Delete => {
            let Some((path, name)) = LIST.with_borrow(|l| saved_of(l, &c).map(|p| (p.path.clone(), p.name.clone()))) else {
                return Ok(());
            };
            if !yes(window, &format!("{}\n\n{name}", t("launcher.hub.delete_confirm"))) {
                return Ok(());
            }
            delete(&profiles, &path)?;
            // The settings stay as they are: no longer a saved profile's,
            // they are a preset's where they match one, else Custom's.
            keep_base(&root, None);
            refresh();
            status(window, &format!("{}: {name}", t("launcher.hub.delete")));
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
                anyhow::bail!("{}", t("launcher.hub.invalid"))
            };
            if !yes(
                window,
                &format!("{}\n\n{}", t("look.share.import.label"), name),
            ) {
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
                status(window, &file.display().to_string());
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
            if !yes(window, "Set every setting back to its default?") {
                return Ok(());
            }
            settings::reset(&mut c, None)?;
        }
        Action::Shortcut => {
            let file = settings::window_place::shortcut()?;
            status(window, &format!("Shortcut made: {}", file.display()));
            return Ok(());
        }
        // (The page's own, `act`.)
        Action::Open(_) | Action::Changed | Action::Menu => return Ok(()),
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
        say(window, &format!("{e:#}"))
    }
    // (A skin chosen in Settings > Launcher: Windows' border follows it.)
    super::frame_border(window);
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
        // The CMAC profile's lighter levels on Max FPS, Performance and Balanced; the game's
        // own on Quality (2026-12-21).
        assert!(lighter().count() >= 10);
        for n in 1..=4 {
            let mut p = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            preset(&mut p, n);
            for (key, value) in lighter() {
                assert_eq!(extra(&p, key), (n < 4).then_some(value), "preset {n}: {key}");
            }
            assert_eq!(extra(&p, "ini.sync_interval"), Some("1"), "preset {n}: left as it was");
        }
        // A new profile: the lighter levels where none is chosen, a choice kept.
        let mut q = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut q, 4);
        set(&mut q, "ini.mirror_quality", "high");
        assert!(with_lighter(&mut q));
        assert_eq!(extra(&q, "ini.mirror_quality"), Some("high"));
        assert_eq!(extra(&q, "ini.water_simulation_quality"), Some("medium"));
        assert!(!with_lighter(&mut q), "all set: nothing more");
        // 2026-12-22. An AMD card plays cmac too (one engine for both makers).
        let mut amd = Choices { maker: Maker::Amd, extra: String::new(), ..Choices::default() };
        assert!(with_lighter(&mut amd), "cmac's lighter levels on an AMD card too");
        // The CMAC profile's are full, a level down of before taken out (2026-12-21).
        let mut full = c.clone();
        preset(&mut full, 0);
        assert_eq!(extra(&full, "CMAC_TEXTURE_DETAIL"), None);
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

    /// 2026-12-21. The profile picked stays the one in use while its settings
    /// are changed, and says so; the CMAC one can be saved over and given back;
    /// a profile carries the Experimental levels, and an old file still reads
    /// and leaves them alone.
    #[test]
    fn profiles_are_edited_in_place_and_carry_the_experimental_levels() {
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "SECRET=test; ini.rain_fix=on".into(), ..Choices::default() };
        if !cmac::chosen(&c) {
            return;
        }
        let mut list = List::default();
        put(&list, &mut c, 0);
        assert_eq!(in_use(&list, &c), (0, false));
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("medium"));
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
        set(&mut c, "ini.mirror_quality", "high");
        assert_eq!(in_use(&list, &c), (CUSTOM + 1, false));
        // Its file gone: whatever the settings are, never a wrong name.
        list.saved.clear();
        assert_eq!(in_use(&list, &c), (CUSTOM, false));
        // Undo puts the experimental levels back too.
        let before = Undo::capture(&c);
        list.over[0] = None;
        put(&list, &mut c, 0);
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("medium"));
        before.apply(&mut c);
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("high"));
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
        if !cmac::chosen(&c) {
            return;
        }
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
}
