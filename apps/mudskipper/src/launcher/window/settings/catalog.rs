//! 2026-12-18, the launcher revamp. Every setting the Settings page shows, by group, with
//! what each can be, which is its default, what it says for its value, and how a search
//! finds it.
//!
//! A setting is one of four sorts ([`Id`]): one of the window's own rows
//! ([`What`]: its values, choice and switch as before); a `NAME=value` of
//! the launcher's Extra settings, which reaches the engine as its
//! environment (`CMAC_*` where cmac plays, `MUD_*` where Mudskipper's
//! engine does); one of the title's own settings handed to cmac's
//! settings file (`ini.<key>`, [`experimental`]) or a start option handed
//! to its menu file (`start.<key>`); or the launcher's own behaviour.

use mudskipper_core::i18n::text as t;

use super::super::super::choices::{Choices, GRAPHICS, MUD_VISION, Maker, PROFILE_SCALES, RT_LEVELS};
use super::super::super::cmac::experimental::{self, Sub};
use super::super::super::cmac::test_build;
use super::super::super as launcher;
use super::super::super::more_better;
use super::super::profiles;
use super::super::{What, choose, switch_of, values};
use super::{Kind, kind_of};

/// The groups, top to bottom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in super::super) enum Group {
    /// "Adaptive Engine" (2026-12-23, the learning plan's A5): the master toggle of the learning
    /// library and the self-tuning shaders, and "Tune my card" beside it; first on the page. On
    /// a Radeon card alone.
    Adaptive,
    Upscaling,
    Display,
    Quality,
    Game,
    Controller,
    Launcher,
    Advanced,
    Experimental,
    // (The four switches for whole groups of new engine work had a group here on 2026-12-22
    // and 23: the features stay, with no switch for them.)
}

impl Group {
    pub(in super::super) const ALL: [Group; 9] = [
        Group::Adaptive,
        Group::Upscaling,
        Group::Display,
        Group::Quality,
        Group::Game,
        Group::Controller,
        Group::Launcher,
        Group::Advanced,
        Group::Experimental,
    ];

    /// Its name (the catalog's where it has one; the rest in English).
    pub(in super::super) fn name(self) -> &'static str {
        match self {
            Group::Adaptive => t("launcher.adaptive.label"),
            Group::Upscaling => t("launcher.heading.upscaling"),
            Group::Display => t("launcher.heading.display"),
            Group::Quality => t("look.tab.quality"),
            Group::Game => t("launcher.ready.game"),
            Group::Controller => t("look.section.pad"),
            Group::Launcher => t("launcher.hub.launcher"),
            Group::Advanced => t("launcher.hub.advanced"),
            Group::Experimental => t("look.section.untested"),
        }
    }
}

/// The heading a setting stands under on its tab, and the heading's place
/// there from the top (2026-12-23, easier to skim): the settings that belong together stand
/// together, whatever their order in [`entries`]. (A catalog key, or a
/// product's own name.)
pub(in super::super) fn heading(e: &Entry) -> (u8, &'static str) {
    if let Some(sub) = e.sub {
        return (10 + Sub::ALL.iter().position(|&s| s == sub).unwrap_or(0) as u8, sub.name());
    }
    match e.group {
        // ("Adaptive Engine" and "Tune my card", first on the Advanced tab, 2026-12-23.)
        Group::Adaptive => (0, "launcher.adaptive.label"),
        Group::Upscaling => match e.id {
            Id::Row(What::Fsr | What::FsrVersion | What::Sharpen | What::Int8) | Id::Key("CMAC_SHARPENER") => (0, "look.section.upscaler"),
            Id::Row(What::Reflex | What::AntiLag) | Id::Ini("frame_warp" | "frame_warp_reach") => (2, "look.section.latency"),
            Id::Row(what) if what == What::Neural || super::super::neural_row(what).is_some() => (3, "DLSS 5"),
            _ => (1, "look.section.generation"),
        },
        Group::Quality => match e.id {
            Id::Row(What::MediumGraphics) => (0, "look.section.preset"),
            // (All of it, Beer RR and Crisp too, 2026-12-26.)
            Id::Row(What::RayTracing | What::RtParts) | Id::Start("full_reflections") | Id::Mine(Mine::BeerRr) | Id::Key(BEER) => (1, "look.section.ray_tracing"),
            Id::Ini(key) if is_ray_tracing(key) => (1, "look.section.ray_tracing"),
            Id::Key(key) if key.starts_with("CMAC_RT_") || key == "CMAC_RR_DENOISER" => (1, "look.section.ray_tracing"),
            Id::Row(What::Draw) | Id::Key("CMAC_DRAW_SCALE" | "CMAC_CROWD_DENSITY" | "CMAC_TRAFFIC_DENSITY") => (3, "look.section.world_detail"),
            Id::Key("CMAC_MOTION_BLUR" | "CMAC_DEPTH_OF_FIELD" | "CMAC_AIM_VIGNETTE" | "CMAC_DARK_EDGES" | "CMAC_HEAT_HAZE") | Id::Ini("vignette") | Id::Start("yellow_cast") => {
                (4, "look.section.effects")
            }
            _ => (2, "look.section.detail"),
        },
        Group::Display => match e.id {
            Id::Key("CMAC_NO_LETTERBOX") | Id::Ini("gamma") => (1, "look.section.image"),
            Id::Key("CMAC_UNFOCUSED_FPS") => (2, "look.tab.frames"),
            Id::Row(What::PerfOverlay) | Id::Ini("perf_alerts") | Id::Key("CMAC_HIDE_PIPELINE_BANNER") => (3, "look.section.indicators"),
            _ => (0, "look.section.output"),
        },
        Group::Game => match e.id {
            Id::Mine(Mine::Engine) => (0, "launcher.engine.label"),
            Id::Ini("first_person" | "fov_first_on_foot" | "fov_first_vehicle") => (2, "look.section.camera"),
            Id::Key("CMAC_WEATHER_FIX" | "CMAC_VARIED_WEATHER") | Id::Ini("rain_fix") => (3, "look.section.weather"),
            Id::Start("achievement_popup" | "achievement_sound" | "achievement_notes") => (4, "launcher.nav.achievements"),
            _ => (1, "launcher.ready.game"),
        },
        Group::Controller => match e.id {
            Id::Key("CMAC_DS_TRIGGER_STRENGTH" | "CMAC_DS_TRIGGER_PULL" | "CMAC_DS_TRIGGER_RUMBLE" | "CMAC_DS_HAPTICS") | Id::Start("ds_ps5_feel" | "ds_rumble_hum" | "ds_bt_haptics") => {
                (1, "look.section.feedback")
            }
            Id::Start("ds_speaker" | "ds_speaker_gain" | "ds_police_radio") => (2, "launcher.heading.sound"),
            _ => (0, "look.section.pad"),
        },
        Group::Launcher => match e.id {
            Id::Mine(Mine::Skin | Mine::Colour | Mine::Size) => (0, "launcher.heading.look"),
            _ => (1, "launcher.hub.launcher"),
        },
        Group::Advanced => match e.id {
            Id::Mine(Mine::Mode | Mine::Lazy | Mine::PackSave | Mine::PackUse) | Id::Row(What::CompileFirst) => (0, "launcher.heading.before"),
            Id::Key("CMAC_KEPT_MIPS_MB" | "CMAC_DSTORAGE_CACHE_GB") | Id::Start("stream_budget" | "card_budget") | Id::Mine(Mine::LibrarySize | Mine::LibraryReset) => {
                (1, "look.section.memory")
            }
            Id::Ini(_) => (3, "look.section.image"),
            Id::Key("CMAC_CRASH_DUMP" | "CMAC_D3D12_DRED") | Id::Row(What::Log) => (4, "launcher.heading.diagnostics"),
            Id::Row(What::Overrides) => (5, "launcher.heading.overrides"),
            _ => (2, "look.tab.engine"),
        },
        Group::Experimental => (0, "look.section.untested"),
    }
}

/// Whether the game's own setting `key` is one of ray tracing: its section on the Quality tab,
/// with Show all too.
fn is_ray_tracing(key: &str) -> bool {
    key.starts_with("rt_") || matches!(key, "ray_reconstruction" | "global_illumination_quality" | "reflection_quality" | "bvh_quality")
}

/// The page's main settings (2026-12-24; for every preset since 2026-12-25): the settings a game's own graphics
/// menu has, by section, from the rows there already are. "Show all" shows every setting there
/// is ([`entries`]). Each with its section's place and name; a row this card has not is left out
/// by [`entries`].
const CUSTOM_MENU: &[(Id, u8, &str)] = &[
    // The screen.
    (Id::Row(What::Output), 0, "look.section.output"),
    (Id::Row(What::Borderless), 0, "look.section.output"),
    (Id::Key("CMAC_VSYNC"), 0, "look.section.output"),
    (Id::Row(What::Cap), 0, "look.section.output"),
    (Id::Ini("gamma"), 0, "look.section.output"),
    (Id::Row(What::PerfOverlay), 0, "look.section.output"),
    // The upscaler.
    (Id::Row(What::Fsr), 1, "look.section.upscaler"),
    (Id::Row(What::FsrVersion), 1, "look.section.upscaler"),
    (Id::Row(What::Sharpen), 1, "look.section.upscaler"),
    // Frame generation, then what holds the input delay down.
    (Id::Row(What::FramegenLevel), 2, "look.section.generation"),
    // (Mud-Vision, an AMD card's only: `entries`.)
    (Id::Key(MUD_VISION), 2, "look.section.generation"),
    (Id::Row(What::Reflex), 3, "look.section.latency"),
    (Id::Row(What::AntiLag), 3, "look.section.latency"),
    // Ray tracing.
    (Id::Row(What::RayTracing), 4, "look.section.ray_tracing"),
    (Id::Mine(Mine::BeerRr), 4, "look.section.ray_tracing"),
    (Id::Ini("ray_reconstruction"), 4, "look.section.ray_tracing"),
    (Id::Key(BEER), 4, "look.section.ray_tracing"),
    (Id::Key("CMAC_RT_QUALITY"), 4, "look.section.ray_tracing"),
    (Id::Start("full_reflections"), 4, "look.section.ray_tracing"),
    (Id::Ini("global_illumination_quality"), 4, "look.section.ray_tracing"),
    (Id::Ini("reflection_quality"), 4, "look.section.ray_tracing"),
    // The picture's quality.
    (Id::Row(What::MediumGraphics), 5, "launcher.custom.quality"),
    (Id::Row(What::Console), 5, "launcher.custom.quality"),
    (Id::Ini("lighting_quality"), 5, "launcher.custom.quality"),
    (Id::Ini("volumetrics_quality"), 5, "launcher.custom.quality"),
    (Id::Ini("particle_quality"), 5, "launcher.custom.quality"),
    (Id::Ini("water_quality"), 5, "launcher.custom.quality"),
    (Id::Ini("tessellation"), 5, "launcher.custom.quality"),
    (Id::Ini("hair_quality"), 5, "launcher.custom.quality"),
    // Textures.
    (Id::Key("CMAC_TEXTURE_DETAIL"), 6, "look.tab.textures"),
    (Id::Start("texture_sharpness"), 6, "look.tab.textures"),
    (Id::Start("aniso16"), 6, "look.tab.textures"),
    (Id::Ini("texture_streaming_quality"), 6, "look.tab.textures"),
    // Shadows.
    (Id::Ini("directional_shadow_quality"), 7, "look.tab.shadows"),
    (Id::Ini("local_shadow_quality"), 7, "look.tab.shadows"),
    (Id::Ini("shadow_soft_shadows"), 7, "look.tab.shadows"),
    (Id::Ini("shadow_grass_shadows"), 7, "look.tab.shadows"),
    // Screen effects.
    (Id::Key("CMAC_MOTION_BLUR"), 8, "look.section.effects"),
    (Id::Key("CMAC_DEPTH_OF_FIELD"), 8, "look.section.effects"),
    (Id::Ini("vignette"), 8, "look.section.effects"),
    (Id::Key("CMAC_HEAT_HAZE"), 8, "look.section.effects"),
    (Id::Key("CMAC_AIM_VIGNETTE"), 8, "look.section.effects"),
    // How far the detail goes, and who is about.
    (Id::Row(What::Draw), 9, "look.section.world_detail"),
    (Id::Key("CMAC_DRAW_SCALE"), 9, "look.section.world_detail"),
    (Id::Ini("object_detail_distance"), 9, "look.section.world_detail"),
    (Id::Ini("grass_lod"), 9, "look.section.world_detail"),
    (Id::Ini("tree_quality"), 9, "look.section.world_detail"),
    (Id::Key("CMAC_CROWD_DENSITY"), 9, "look.section.world_detail"),
    (Id::Key("CMAC_TRAFFIC_DENSITY"), 9, "look.section.world_detail"),
];

/// Custom's own menu, whole, for the tests.
#[cfg(test)]
pub(in super::super) fn custom_menu() -> &'static [(Id, u8, &'static str)] {
    CUSTOM_MENU
}

/// Where `id` stands in Custom's own menu: its place there (its section's, then its own) and
/// its section's name; `None` where it is one for Advanced alone.
pub(in super::super) fn custom_place(id: Id) -> Option<((u8, usize), &'static str)> {
    CUSTOM_MENU.iter().enumerate().find(|(_, (at, ..))| *at == id).map(|(n, &(_, section, name))| ((section, n), name))
}

/// The group whose tab holds a section of the main settings: the screen's; the upscaler, frame
/// generation and latency; the picture's.
pub(in super::super) fn custom_group(section: u8) -> Group {
    match section {
        0 => Group::Display,
        1..=3 => Group::Upscaling,
        _ => Group::Quality,
    }
}

/// What a setting does to the frame rate, roughly, for the main ones: how much there is to
/// gain or lose with it. Rough on purpose: it differs by card and by place.
pub(in super::super) fn cost(id: Id) -> Option<&'static str> {
    Some(match id {
        Id::Row(What::Output | What::Fsr | What::FramegenLevel | What::RayTracing) => "launcher.cost.much",
        Id::Row(What::Draw | What::Console | What::MediumGraphics)
        | Id::Key("CMAC_RT_QUALITY" | "CMAC_DRAW_SCALE" | "CMAC_CROWD_DENSITY" | "CMAC_TRAFFIC_DENSITY")
        | Id::Ini(
            "ray_reconstruction" | "global_illumination_quality" | "reflection_quality" | "volumetrics_quality" | "directional_shadow_quality" | "local_shadow_quality" | "object_detail_distance",
        ) => "launcher.cost.some",
        Id::Key("CMAC_TEXTURE_DETAIL") | Id::Ini("texture_streaming_quality") => "launcher.cost.memory",
        Id::Row(What::Sharpen | What::PerfOverlay | What::Borderless | What::Reflex | What::AntiLag)
        | Id::Key("CMAC_MOTION_BLUR" | "CMAC_DEPTH_OF_FIELD" | "CMAC_HEAT_HAZE" | "CMAC_AIM_VIGNETTE")
        | Id::Ini("gamma" | "vignette")
        | Id::Start("texture_sharpness" | "aniso16") => "launcher.cost.little",
        _ => return None,
    })
}

/// The groups whose settings are no graphics settings: shown whatever is picked.
pub(in super::super) const NOT_GRAPHICS: [Group; 3] = [Group::Game, Group::Controller, Group::Launcher];

/// The launcher's own behaviours that are settings.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in super::super) enum Mine {
    /// The window minimises while the game plays (`minimise-on-play`).
    Minimise,
    /// The launcher's colours (`hub::skin`): the place of the Skin row.
    Skin,
    /// The window comes back maximised and where it was (2026-12-18).
    Remember,
    /// A shortcut to the launcher on the desktop (a button).
    Shortcut,
    /// The launcher added to the player's Steam library (a button;
    /// 2026-12-22, `launcher::steam`).
    Steam,
    /// The first setup run again (a button; 2026-12-22, `window::setup`).
    Setup,
    /// An earlier version of the launcher put back (a button; 2026-12-22,
    /// `update::history`). Only where updates are on.
    Earlier,
    /// How large the launcher is drawn (2026-12-22, `window::SIZE`): by
    /// itself, or one of `comfort::SIZES`.
    Size,
    /// An accent colour of the player's own in place of the theme's (a
    /// button that asks for it; 2026-12-22, `skin::choose_own`).
    Colour,
    /// Shader preparation: Full, Balanced, Fast (`Choices::prepare_mode`).
    Mode,
    /// Pipelines built on demand (`Choices::lazy_pipelines`).
    Lazy,
    /// One-click Beer RR (2026-12-22, `launcher::more_better`).
    BeerRr,
    /// The prepared shaders saved into one file, and such a file read (two
    /// buttons; 2026-12-22, `cmac::cachepack`). Only where cmac has packs.
    PackSave,
    PackUse,
    /// "Adaptive Engine" (2026-12-23): `CMAC_ADAPTIVE` in Extra where it differs from the card's
    /// own (on on Radeon, off elsewhere; `cmac::test_build::adaptive_on`).
    Adaptive,
    /// "Tune my card" (a button; `cmac::learning`): the Benchmark track twice with the tuning on,
    /// or the Benchmark page's search ([`tuned_by_search`]).
    TuneNow,
    /// The learning library's size (`CMAC_DSTORAGE_CACHE_GB`, the load cache's row until then).
    LibrarySize,
    /// The library deleted (a button, after a yes).
    LibraryReset,
    /// The tuner's saved choices deleted (a button).
    TuneReset,
    /// The engine that plays (2026-12-26, `cmac::native`): CMAC, or CMAC Native.
    Engine,
}

/// The library's sizes (GB); "" is the engine's own (2026-12-23, the learning plan's A5 and Q6).
const LIBRARY_GB: [&str; 6] = ["", "8", "20", "80", "160", "256"];

/// The learning rows of Settings > Advanced, in order (`cmac::test_build::LEARNING`, the size and
/// the resets between them; "Tune my card" stands beside "Adaptive Engine").
const LEARNING_ROWS: [Id; 8] = [
    Id::Start("library"),
    Id::Start("library_prefetch"),
    Id::Mine(Mine::LibrarySize),
    Id::Mine(Mine::LibraryReset),
    Id::Start("shader_tuning"),
    Id::Mine(Mine::TuneReset),
    Id::Start("const_learn"),
    Id::Start("lds_auto_trim"),
];

/// The rows of [`LEARNING_ROWS`] every card has, elsewhere than on a Radeon card under Memory.
const LIBRARY_ROWS: [Id; 2] = [Id::Mine(Mine::LibrarySize), Id::Mine(Mine::LibraryReset)];

/// Whether `key` is a learning row (shown by the card of the choices, not of this PC).
fn learning_row(key: &str) -> bool {
    test_build::LEARNING.contains(&key)
}

/// A setting.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in super::super) enum Id {
    Row(What),
    /// A `NAME=value` of the Extra settings ([`KEYS`]).
    Key(&'static str),
    /// One of the title's settings for cmac's `settings.ini`.
    Ini(&'static str),
    /// One of cmac's menu-file start options.
    Start(&'static str),
    Mine(Mine),
}

/// A `NAME=value` setting: its name, label, one line of what it does, and
/// its values as kept and as shown (the first: not set, the engine's own).
pub(in super::super) struct KeyRow {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

// On or off, no Auto (2026-12-20): not set shows as what the engine does then.
const OFF_ON: &[(&str, &str)] = &[("", "launcher.value.off"), ("1", "launcher.value.on")];
const ON_OFF: &[(&str, &str)] = &[("", "launcher.value.on"), ("0", "launcher.value.off")];
// (Motion blur's On is written out, 2026-12-31: F1's file may hold the Off of before, and no
// preset takes that away any more. Not set shows as F1's file has it, else as On.)
const BLUR: &[(&str, &str)] = &[("1", "launcher.value.on"), ("0", "launcher.value.off")];
const DENSITY: &[(&str, &str)] = &[
    ("0", "0%"),
    ("0.1", "10%"),
    ("0.25", "25%"),
    ("0.4", "40%"),
    ("0.5", "50%"),
    ("0.65", "65%"),
    ("0.75", "75%"),
    ("0.85", "85%"),
    ("", "100%"),
    ("1.25", "125%"),
    ("1.5", "150%"),
];
const LIGHTBAR: [&str; 6] = ["look.lightbar.blue", "look.lightbar.red", "look.lightbar.amber", "look.lightbar.magenta", "look.lightbar.white", "launcher.value.off"];

/// Every `NAME=value` setting.
pub(in super::super) const KEYS: &[KeyRow] = &[
    KeyRow { key: "CMAC_VSYNC", label: "look.start.vsync.label", help: "look.start.vsync.about", values: OFF_ON },
    KeyRow { key: "CMAC_ULTRAWIDE", label: "look.start.ultrawide.label", help: "launcher.rows.ultrawide.help", values: OFF_ON },
    // 2026-12-22: the black bars of cutscenes and the idle camera left out (cmac's
    // `hooks::letterbox`).
    KeyRow { key: "CMAC_NO_LETTERBOX", label: "look.start.no_letterbox.label", help: "look.start.no_letterbox.about", values: OFF_ON },
    // (Its 16x filtering and hair shadows are start rows, as all of `cmac::test_build`.)
    KeyRow {
        key: "CMAC_UNFOCUSED_FPS",
        label: "look.start.background_fps.label",
        help: "look.start.background_fps.about",
        values: &[("", "launcher.value.off"), ("15", "15"), ("30", "30"), ("60", "60"), ("120", "120")],
    },
    KeyRow {
        key: "CMAC_FG_CAMERA",
        label: "look.start.fg_camera.label",
        help: "look.start.fg_camera.about",
        values: &[("", "look.fg_camera.real"), ("projection", "look.fg_camera.projection")],
    },
    KeyRow {
        key: "CMAC_TEXTURE_DETAIL",
        label: "setting.texture_detail.label",
        help: "launcher.texture_detail.help",
        // (From the coarsest to the finest, what is not set in the middle: 2026-12-30.)
        values: &[("2", "\u{2212}2"), ("1", "\u{2212}1"), ("", "menu.value.default"), ("up1", "+1"), ("up2", "+2")],
    },
    KeyRow {
        key: "CMAC_DRAW_SCALE",
        label: "setting.draw_scale.label",
        help: "launcher.rows.draw_scale.help",
        values: &[
            ("0.2", "20%"),
            ("0.3", "30%"),
            ("0.4", "40%"),
            ("0.5", "50%"),
            ("0.6", "60%"),
            ("0.7", "70%"),
            ("0.8", "80%"),
            ("0.9", "90%"),
            ("", "100%"),
            ("1.25", "125%"),
            ("1.5", "150%"),
        ],
    },
    KeyRow { key: "CMAC_CROWD_DENSITY", label: "setting.crowd_density.label", help: "launcher.rows.crowd.help", values: DENSITY },
    KeyRow { key: "CMAC_TRAFFIC_DENSITY", label: "setting.traffic_density.label", help: "launcher.rows.traffic.help", values: DENSITY },
    KeyRow { key: "CMAC_MOTION_BLUR", label: "setting.motion_blur.label", help: "setting.motion_blur.about", values: BLUR },
    KeyRow { key: "CMAC_DEPTH_OF_FIELD", label: "setting.depth_of_field.label", help: "setting.depth_of_field.about", values: ON_OFF },
    KeyRow { key: "CMAC_AIM_VIGNETTE", label: "setting.aim_vignette.label", help: "setting.aim_vignette.about", values: ON_OFF },
    // 2026-12-19, another port's Effects rows (cmac's switches since 2026-12-10).
    KeyRow { key: "CMAC_DARK_EDGES", label: "setting.dark_edges.label", help: "setting.dark_edges.about", values: ON_OFF },
    KeyRow { key: "CMAC_HEAT_HAZE", label: "setting.heat_haze.label", help: "setting.heat_haze.about", values: ON_OFF },
    // 2026-12-22: the game's own ray tracing tuned (cmac's `cmac_hle::rtguards`). Not set
    // is Off or the source's default, nothing changed. In no preset: what they cost is not
    // measured here.
    KeyRow {
        key: "CMAC_RT_QUALITY",
        label: "look.start.rt_quality.label",
        help: "look.start.rt_quality.about",
        values: &[("", "launcher.value.off"), ("auto", "menu.choice.auto"), ("crisp", "Crisp"), ("max", "Max"), ("raw", "Raw"), ("rr", "RR")],
    },
    KeyRow {
        key: "CMAC_RT_GI_ULTRA",
        label: "look.start.rt_gi_ultra.label",
        help: "look.short.rt_gi_ultra",
        values: OFF_ON,
    },
    KeyRow {
        key: "CMAC_RT_EXPERIMENTAL",
        label: "look.start.rt_experimental.label",
        help: "look.start.rt_experimental.about",
        values: OFF_ON,
    },
    KeyRow {
        key: "CMAC_RT_Q3_PROBES",
        label: "look.start.rt_q3_probes.label",
        help: "look.start.rt_q3_probes.about",
        values: &[("", "32"), ("16", "16"), ("8", "8")],
    },
    KeyRow {
        key: "CMAC_RT_PROBE_ATLAS_32",
        label: "look.start.rt_probe_atlas_32.label",
        help: "look.start.rt_probe_atlas_32.about",
        values: OFF_ON,
    },
    KeyRow {
        key: "CMAC_RR_DENOISER",
        label: "look.start.rr_denoiser.label",
        help: "look.start.rr_denoiser.about",
        values: &[("", "launcher.value.game_own"), ("light", "Light"), ("raw", "Raw")],
    },
    KeyRow {
        key: "CMAC_RT_GI_ULTRA_HOLD",
        label: "look.start.rt_gi_ultra_hold.label",
        help: "look.start.rt_gi_ultra_hold.about",
        values: OFF_ON,
    },
    // On by default (off there), as F1's row.
    KeyRow { key: "CMAC_RR_RAW", label: "look.start.rr_raw.label", help: "launcher.beer_rr.help", values: ON_OFF },
    // 2026-12-19, another port's Overlays, Controller and Advanced switches that cmac
    // has: not set is the engine's own.
    KeyRow { key: "CMAC_HIDE_PIPELINE_BANNER", label: "launcher.rows.progress.label", help: "launcher.rows.progress.help", values: &[("", "launcher.value.off"), ("1", "launcher.value.on")] },
    KeyRow { key: "CMAC_NO_TEARING", label: "launcher.rows.tearing.label", help: "launcher.rows.tearing.help", values: &[("", "launcher.value.on"), ("1", "launcher.value.off")] },
    KeyRow { key: "CMAC_D3D12_DRED", label: "launcher.rows.card_crash.label", help: "launcher.rows.card_crash.help", values: &[("", "launcher.value.off"), ("1", "launcher.value.on")] },
    KeyRow { key: "CMAC_DUALSENSE", label: "launcher.rows.ps_input.label", help: "launcher.rows.ps_input.help", values: &[("", "DualSense"), ("0", "SDL")] },
    KeyRow {
        key: "CMAC_GAME_LANGUAGE",
        label: "launcher.hub.game_language",
        help: "launcher.hub.game_language.help",
        values: &[
            ("", "Windows"),
            ("en", "English"),
            ("de", "Deutsch"),
            ("es", "Espa\u{f1}ol"),
            ("fr", "Fran\u{e7}ais"),
            ("pl", "Polski"),
            ("pt-BR", "Portugu\u{ea}s"),
            ("tr", "T\u{fc}rk\u{e7}e"),
            ("zh-CN", "\u{7b80}\u{4f53}\u{4e2d}\u{6587}"),
            ("zh-TW", "\u{7e41}\u{9ad4}\u{4e2d}\u{6587}"),
            ("it", "Italiano"),
            ("ru", "\u{420}\u{443}\u{441}\u{441}\u{43a}\u{438}\u{439}"),
        ],
    },
    KeyRow { key: "CMAC_SKIP_INTRO", label: "launcher.hub.skip", help: "launcher.hub.skip.help", values: OFF_ON },
    KeyRow { key: "MUD_SKIP_INTRO", label: "launcher.hub.skip", help: "launcher.hub.skip.help", values: OFF_ON },
    KeyRow { key: "CMAC_WEATHER_FIX", label: "setting.weather_fix.label", help: "launcher.rows.weather_fix.help", values: OFF_ON },
    // 2026-12-22: varied weather (cmac's `cmac_hle::weather::varied`). In no preset.
    KeyRow {
        key: "CMAC_VARIED_WEATHER",
        label: "setting.varied_weather.label",
        help: "setting.varied_weather.about",
        values: &[
            ("off", "launcher.value.off"),
            ("low", "menu.choice.low"),
            ("medium", "menu.choice.medium"),
            ("", "menu.choice.high"),
            ("extreme", "menu.choice.extreme"),
        ],
    },
    KeyRow {
        key: "CMAC_PROMPTS",
        label: "launcher.hub.prompts",
        help: "launcher.hub.prompts.help",
        values: &[("", "launcher.hub.prompts.yours"), ("keys", "look.prompts.keys"), ("xbox", "Xbox"), ("playstation", "PlayStation")],
    },
    KeyRow { key: "MUD_PROMPTS", label: "launcher.hub.prompts", help: "launcher.hub.prompts.help", values: &[("", "launcher.hub.prompts.yours"), ("playstation", "PlayStation"), ("xbox", "Xbox")] },
    KeyRow {
        key: "CMAC_DS_TRIGGER_STRENGTH",
        label: "look.start.ds_trigger_strength.label",
        help: "look.short.ds_trigger_strength",
        values: &[("", "look.intensity.strong"), ("medium", "look.intensity.medium"), ("weak", "look.intensity.weak"), ("off", "launcher.value.off")],
    },
    // 2026-12-22: the two parts of a DualSense's trigger feedback that are not the game's own
    // PS5 effects (cmac's `gameinput/playstation.rs`). The pull is cmac's own curve, which the
    // default RTX mode turns on: its row stands only there, where not set is On
    // (`launcher::cmac::trial_pad_pull`); F1 has the row on every card.
    KeyRow { key: "CMAC_DS_TRIGGER_PULL", label: "look.start.ds_trigger_pull.label", help: "launcher.rows.trigger_pull.help", values: ON_OFF },
    KeyRow { key: "CMAC_DS_TRIGGER_RUMBLE", label: "look.start.ds_trigger_rumble.label", help: "look.start.ds_trigger_rumble.about", values: ON_OFF },
    KeyRow { key: "MUD_DS_TRIGGERS", label: "look.start.ds_triggers.label", help: "look.start.ds_triggers.about", values: ON_OFF },
    KeyRow {
        key: "CMAC_DS_LIGHTBAR",
        label: "look.start.ds_lightbar.label",
        help: "look.start.ds_lightbar.about",
        values: &[
            ("", "look.lightbar.dynamic"),
            ("off", LIGHTBAR[5]),
            ("blue", LIGHTBAR[0]),
            ("red", LIGHTBAR[1]),
            ("amber", LIGHTBAR[2]),
            ("magenta", LIGHTBAR[3]),
            ("white", LIGHTBAR[4]),
        ],
    },
    KeyRow {
        key: "MUD_DS_LIGHTBAR",
        label: "look.start.ds_lightbar.label",
        help: "look.start.ds_lightbar.about",
        values: &[("", "look.lightbar.dynamic"), ("000000", LIGHTBAR[5]), ("0000ff", LIGHTBAR[0]), ("red", LIGHTBAR[1]), ("amber", LIGHTBAR[2]), ("magenta", LIGHTBAR[3]), ("white", LIGHTBAR[4])],
    },
    KeyRow { key: "CMAC_DS_HAPTICS", label: "look.start.ds_haptics.label", help: "look.short.ds_haptics", values: ON_OFF },
    KeyRow { key: "CMAC_CRASH_DUMP", label: "launcher.hub.crash", help: "launcher.hub.crash.help", values: ON_OFF },
    KeyRow {
        key: "CMAC_DLSS_PRESET",
        label: "look.start.dlss_preset.label",
        help: "launcher.rows.dlss_preset.help",
        // (Not set, or `auto` as the CMAC profile types it: by the mode and the card, 2026-12-22.)
        values: &[("", "look.start.dlss_preset.auto"), ("M", "M"), ("L", "L"), ("K", "K"), ("J", "J"), ("E", "E"), ("D", "D"), ("C", "C"), ("B", "B"), ("A", "A")],
    },
    // Not set is the default mode's own, another port's.
    KeyRow {
        key: "CMAC_SHADER_TRANSLATOR",
        label: "look.start.shader_translator.label",
        help: "look.start.shader_translator.about",
        values: &[("", "look.start.shader_translator.standard"), ("lmb081", "LARP More Better 0.8.1")],
    },
    // 2026-12-29: Mud-Vision, GDFG with its extrapolation, as the frame generator on an AMD card
    // only (`entries`). Since 2026-12-30 it stands in GDFG's place, as in F1: the
    // default, not set, is GDFG under F1's name for it, Default. Handed to the engine only
    // where GDFG generates (`cmac::cmac_env`, as F1's `frame_generator = mud-vision`).
    KeyRow {
        key: MUD_VISION,
        label: "setting.frame_generator.label",
        help: "menu.choice.mud_vision.about",
        values: &[("", "menu.value.default"), ("1", "Mud-Vision")],
    },
    KeyRow { key: "CMAC_SHARPENER", label: "look.start.upscaler_sharpener.label", help: "look.start.upscaler_sharpener.about", values: &[("", "RCAS"), ("cas", "CAS"), ("nis", "NIS")] },
    // 2026-12-22: F1's twin. Not set is the engine's own count (half the processors, 8 at most); another port
    // keeps to 4 on 16 processors.
    KeyRow {
        key: "CMAC_THIN_THREADS",
        label: "look.start.thin_threads.label",
        help: "look.start.thin_threads.about",
        values: &[("", "launcher.rows.by_processor"), ("3", "3"), ("4", "4"), ("5", "5"), ("6", "6")],
    },
    KeyRow { key: "CMAC_SUBRENDER_WORKERS", label: "launcher.rows.recording.label", help: "launcher.rows.recording.help", values: &[("", "launcher.rows.by_processor"), ("5", "5"), ("6", "6"), ("7", "7"), ("8", "8")] },
    KeyRow { key: "CMAC_KEPT_MIPS_MB", label: "launcher.rows.kept_textures.label", help: "launcher.rows.kept_textures.help", values: &[("", "launcher.rows.by_card"), ("512", "512 MB"), ("1024", "1024 MB"), ("2048", "2048 MB")] },
    // (`CMAC_DSTORAGE_CACHE_GB`'s row became the learning library's size on 2026-12-23,
    // `Mine::LibrarySize`: a value an older launcher kept still reaches the engine as typed.)
    // (`CMAC_MFG_UNLOCKER`'s typed row left on 2026-12-19 for the unlocker's
    // own row, `What::MfgUnlocker`: CMAC looked only for `mfg\winmm.dll`, so
    // Ready Check's copy was never loaded.)
];

/// The row of `key`.
pub(in super::super) fn key_row(key: &str) -> Option<&'static KeyRow> {
    KEYS.iter().find(|k| k.key == key)
}

/// Labels of the start options ([`experimental::STARTS`]).
fn start_label(key: &str) -> (&'static str, &'static str) {
    if let Some(row) = test_build::row(key) {
        return (t(row.label), t(row.about));
    }
    match key {
        "stream_budget" => (t("look.start.stream_budget.label"), t("look.start.stream_budget.about")),
        "achievement_popup" => (t("launcher.achievements.popup"), t("achievements.options.popup.about")),
        "achievement_sound" => (t("launcher.achievements.sound"), t("achievements.options.sound.about")),
        "achievement_notes" => (t("launcher.achievements.notes"), t("achievements.options.notes.about")),
        _ => (t("look.start.card_budget.label"), t("launcher.rows.card_budget.help")),
    }
}

/// One setting where it stands: its group, and its heading inside the
/// group (Experimental's parts).
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct Entry {
    pub id: Id,
    pub group: Group,
    pub sub: Option<Sub>,
}

/// Every setting the page shows for `c` with the engine the next run plays
/// (`cmac`: cmac's), by group. Each card and engine has its own: none that
/// means nothing there (as `items` had it since 2026-12-08).
pub(in super::super) fn entries(c: &Choices, cmac: bool) -> Vec<Entry> {
    let (amd, rtx) = (c.maker == Maker::Amd, c.maker == Maker::NvidiaRtx);
    let mut all = Vec::new();
    let mut add = |group: Group, ids: &[Id]| all.extend(ids.iter().map(|&id| Entry { id, group, sub: None }));
    use Id::{Key, Row};
    // "Adaptive Engine" and "Tune my card" (2026-12-23, the learning plan's A5): first on the page.
    // (The four rows of whole groups of new engine work are gone since 2.2.2.)
    // (The Adaptive Engine on a Radeon card alone, 2026-12-30: it works on what the translator of
    // those cards makes, and its parts are held off on any other. Typed in Extra it is kept.)
    if cmac {
        // ("Tune my card" where there is something to tune, 2026-12-24: the engine's own session on
        // Radeon, whose knobs do nothing on another maker's card, and the Benchmark page's search
        // on an RTX card, [`tuned_by_search`].)
        if amd {
            add(Group::Adaptive, &[Id::Mine(Mine::Adaptive), Id::Mine(Mine::TuneNow)]);
        } else if rtx {
            add(Group::Advanced, &[Id::Mine(Mine::TuneNow)]);
        }
    }
    // Upscaling and frame generation.
    if cmac {
        add(Group::Upscaling, &[Row(What::Fsr), Row(What::FsrVersion), Row(What::Sharpen), Row(What::FramegenLevel), Row(What::Cap)]);
        // Mud-Vision, GDFG's mode (2026-12-29): the frame generator on an AMD card only, never
        // NVIDIA's or Intel's.
        if super::super::super::choices::mud_vision_offered(c.maker) {
            add(Group::Upscaling, &[Key(MUD_VISION)]);
        }
        if rtx {
            add(Group::Upscaling, &[Row(What::Reflex), Row(What::Neural)]);
            // DLSS 5's eight live controls under it, only while it is on.
            if c.neural != 0 {
                add(
                    Group::Upscaling,
                    &[
                        Row(What::NeuralPasses),
                        Row(What::NeuralStyle),
                        Row(What::NeuralStrength),
                        Row(What::NeuralDetail),
                        Row(What::NeuralLocalTone),
                        Row(What::NeuralSkinDetail),
                        Row(What::NeuralAutoMask),
                        Row(What::NeuralPreset),
                    ],
                );
            }
            // DLSS Ray Reconstruction: handed to cmac's settings.ini as F1's row. Around
            // it, as in another port: the one click above, Beer RR's own row below. (With
            // the ray tracing rows on the Quality tab, below, since 2026-12-26.) Reflex 2
            // Frame Warp: RTX cards, greyed until Ready Check installs its runtime.
            add(Group::Upscaling, &[Id::Ini("frame_warp"), Id::Ini("frame_warp_reach")]);
        }
        // The optional components' rows (2026-12-19, the components audit),
        // greyed until Ready Check installs each: DLSS INT8 with the DLSS
        // rows, then frame generation's backend, the unlocker and XeSS's.
        if rtx {
            add(Group::Upscaling, &[Row(What::Int8), Row(What::FgBackend), Row(What::MfgUnlocker)]);
            add(Group::Upscaling, &[Key("CMAC_FG_CAMERA"), Id::Start("sl_hudless")]);
        }
        // (Not where the frame generation row offers Intel XeSS itself, an AMD or Intel
        // card, 2026-12-29: `Choices::xess_fg_most`.)
        if c.xess_fg_most() < 2 {
            add(Group::Upscaling, &[Row(What::XessFg)]);
        }
        add(Group::Upscaling, &[Key("CMAC_SHARPENER")]);
    } else {
        add(Group::Upscaling, &[Row(What::Fsr), Row(What::FsrVersion), Row(What::Framegen), Row(What::FramegenTimes), Row(What::FramegenTarget), Row(What::Cap)]);
    }
    if amd {
        add(Group::Upscaling, &[Row(What::AntiLag)]);
    }
    // Display and console.
    add(Group::Display, &[Row(What::Console), Row(What::Output), Row(What::Borderless)]);
    if cmac {
        add(Group::Display, &[Key("CMAC_VSYNC"), Key("CMAC_ULTRAWIDE"), Key("CMAC_NO_LETTERBOX"), Id::Ini("gamma")]);
        add(Group::Display, &[Key("CMAC_UNFOCUSED_FPS")]);
        // Overlays: the performance overlay moved here from Advanced.
        add(Group::Display, &[Row(What::PerfOverlay), Id::Ini("perf_alerts"), Key("CMAC_HIDE_PIPELINE_BANNER")]);
    }
    // Quality.
    add(Group::Quality, &[Row(What::RayTracing)]);
    if cmac && rtx {
        add(Group::Quality, &[Id::Mine(Mine::BeerRr), Id::Ini("ray_reconstruction"), Key(BEER)]);
    }
    if !cmac && c.ray_tracing {
        add(Group::Quality, &[Row(What::RtParts)]);
    }
    add(Group::Quality, &[Row(What::MediumGraphics)]);
    if cmac {
        add(Group::Quality, &[Row(What::Draw)]);
        add(
            Group::Quality,
            &[
                Key("CMAC_TEXTURE_DETAIL"),
                Id::Start("texture_sharpness"),
                Key("CMAC_DRAW_SCALE"),
                Key("CMAC_CROWD_DENSITY"),
                Key("CMAC_TRAFFIC_DENSITY"),
                Key("CMAC_MOTION_BLUR"),
                Key("CMAC_DEPTH_OF_FIELD"),
                Id::Ini("vignette"),
                Key("CMAC_AIM_VIGNETTE"),
                Key("CMAC_DARK_EDGES"),
                Key("CMAC_HEAT_HAZE"),
                Id::Start("aniso16"),
                Id::Start("hair_tile_shadows"),
                Id::Start("yellow_cast"),
                Key("CMAC_RT_QUALITY"),
                Id::Start("full_reflections"),
                Key("CMAC_RT_GI_ULTRA"),
                Key("CMAC_RT_EXPERIMENTAL"),
                Key("CMAC_RT_Q3_PROBES"),
                Key("CMAC_RT_PROBE_ATLAS_32"),
                Key("CMAC_RR_DENOISER"),
                Key("CMAC_RT_GI_ULTRA_HOLD"),
            ],
        );
    }
    // Game.
    // The engine that plays, first (2026-12-26): where there is a choice.
    if cmac && launcher::cmac::native::offered(c) {
        add(Group::Game, &[Id::Mine(Mine::Engine)]);
    }
    if cmac {
        add(
            Group::Game,
            &[
                Key("CMAC_GAME_LANGUAGE"),
                Key("CMAC_SKIP_INTRO"),
                Id::Ini("first_person"),
                Id::Ini("fov_first_on_foot"),
                Id::Ini("fov_first_vehicle"),
                Key("CMAC_WEATHER_FIX"),
                Key("CMAC_VARIED_WEATHER"),
                Id::Ini("rain_fix"),
                // (2026-12-22: the achievements' pop-up, its sound and the progress notes, as
                // in the F1 menu's list of them.)
                Id::Start("achievement_popup"),
                Id::Start("achievement_sound"),
                Id::Start("achievement_notes"),
            ],
        );
    } else {
        add(Group::Game, &[Key("MUD_SKIP_INTRO")]);
    }
    // Controller.
    if cmac {
        add(Group::Controller, &[Key("CMAC_PROMPTS"), Key("CMAC_DUALSENSE"), Key("CMAC_DS_TRIGGER_STRENGTH")]);
        // 2026-12-22: the pull curve's row only where the next Play's mode turns the curve on
        // (the default RTX mode), so that not set is On; then trigger rumble's, on every card.
        if launcher::cmac::trial_pad_pull(c) {
            add(Group::Controller, &[Key("CMAC_DS_TRIGGER_PULL")]);
        }
        add(
            Group::Controller,
            &[
                Key("CMAC_DS_TRIGGER_RUMBLE"),
                Key("CMAC_DS_HAPTICS"),
                Id::Start("ds_ps5_feel"),
                Id::Start("ds_speaker"),
                Id::Start("ds_speaker_gain"),
                Id::Start("ds_police_radio"),
                Id::Start("ds_rumble_hum"),
                Id::Start("ds_bt_haptics"),
                Key("CMAC_DS_LIGHTBAR"),
                Id::Ini("left_stick_sensitivity"),
                Id::Ini("left_stick_curve"),
                Id::Ini("right_stick_sensitivity"),
                Id::Ini("right_stick_curve"),
            ],
        );
    } else {
        add(Group::Controller, &[Key("MUD_PROMPTS"), Key("MUD_DS_TRIGGERS"), Key("MUD_DS_LIGHTBAR")]);
    }
    // Launcher. (Your colour and Interface size under the theme, 2026-12-22.)
    add(Group::Launcher, &[Id::Mine(Mine::Skin), Id::Mine(Mine::Colour), Id::Mine(Mine::Size), Id::Mine(Mine::Minimise), Id::Mine(Mine::Remember), Id::Mine(Mine::Shortcut), Id::Mine(Mine::Steam), Id::Mine(Mine::Setup)]);
    // (An earlier version, last, 2026-12-22: where the launcher updates itself.)
    if launcher::update::LIVE {
        add(Group::Launcher, &[Id::Mine(Mine::Earlier)]);
    }
    // Advanced.
    if cmac {
        add(Group::Advanced, &[Id::Mine(Mine::Mode), Id::Mine(Mine::Lazy), Row(What::CompileFirst)]);
        // (Cache packs under what is prepared, 2026-12-22.)
        if launcher::cmac::cachepack::OFFERED {
            add(Group::Advanced, &[Id::Mine(Mine::PackSave), Id::Mine(Mine::PackUse)]);
        }
        add(Group::Advanced, &[Key("CMAC_CRASH_DUMP"), Key("CMAC_D3D12_DRED")]);
        if rtx {
            // (2026-12-22: and the shader translator, for these cards alone.)
            add(Group::Advanced, &[Key("CMAC_DLSS_PRESET"), Key("CMAC_SHADER_TRANSLATOR")]);
        }
        add(Group::Advanced, &[Key("CMAC_SUBRENDER_WORKERS"), Key("CMAC_THIN_THREADS"), Key("CMAC_KEPT_MIPS_MB"), Key("CMAC_NO_TEARING")]);
        add(Group::Advanced, &[Id::Start("stream_budget"), Id::Start("card_budget")]);
        add(Group::Advanced, &experimental::PICTURE.iter().map(|f| Id::Ini(f.key)).collect::<Vec<_>>());
        // (The unlocker's typed switch left for its own row in Upscaling,
        // 2026-12-19.)
        if rtx {
            add(Group::Advanced, &[Row(What::DlssFiles)]);
        }
    } else {
        add(Group::Advanced, &[Row(What::Fast), Row(What::Stream), Row(What::Soft), Row(What::Log), Row(What::GpuOpt)]);
        if c.cpu.may_use_e_cores() {
            add(Group::Advanced, &[Row(What::SlowCores)]);
        }
        add(Group::Advanced, &[Row(What::Safe), Row(What::Prepare), Row(What::CompileFirst), Row(What::Shaders), Row(What::Warm), Row(What::WarmAll)]);
    }
    add(Group::Advanced, &[Row(What::Overrides)]);
    // The learning library and the self-tuning shaders (2026-12-23, the learning plan's A5): the
    // Adaptive Engine's parts, on a Radeon card as its switch is.
    if cmac && amd {
        all.extend(LEARNING_ROWS.iter().map(|&id| Entry { id, group: Group::Advanced, sub: Some(Sub::Learning) }));
    } else if cmac {
        // (On any other card these two alone: the size holds for the load cache too.)
        all.extend(LIBRARY_ROWS.iter().map(|&id| Entry { id, group: Group::Advanced, sub: None }));
    }
    // Experimental: the title's untested settings, cmac's alone; before them the single new
    // pieces of the engine (2026-12-22).
    if cmac {
        for key in [
            "thin_scheduler",
            "thread_roles",
            "job_futex",
            "sysdep_queue_wake",
            "lock_shard",
            "occlusion_avx512",
            "tls_direct",
            "next_heap_ahead",
            "inline_compute_v2",
            "rt_nvapi_native",
            "driver_background",
            "cache_cleanup",
        ] {
            if rtx || key != "rt_nvapi_native" {
                all.push(Entry { id: Id::Start(key), group: Group::Experimental, sub: None });
            }
        }
        for sub in Sub::ALL {
            // (Those of ray tracing with the rest of it on the Quality tab, 2026-12-26.)
            all.extend(experimental::ALL.iter().filter(|f| f.sub == sub).map(|f| {
                let (group, sub) = if is_ray_tracing(f.key) { (Group::Quality, None) } else { (Group::Experimental, Some(sub)) };
                Entry { id: Id::Ini(f.key), group, sub }
            }));
        }
    }
    all
}

/// Its name.
pub(in super::super) fn label(id: Id) -> &'static str {
    match id {
        Id::Row(what) => super::super::lang::label(what),
        Id::Key(key) => key_row(key).map_or(key, |k| t(k.label)),
        // (By the words F1 has for it, 2026-12-30.)
        Id::Ini(key) => ini_text(key, "label").or_else(|| experimental::field(key).map(|f| f.label)).unwrap_or(key),
        Id::Start(key) => start_label(key).0,
        Id::Mine(Mine::Minimise) => t("launcher.hub.minimise"),
        Id::Mine(Mine::Skin) => t("launcher.hub.theme"),
        Id::Mine(Mine::Remember) => t("launcher.hub.remember"),
        Id::Mine(Mine::Shortcut) => t("launcher.setup.extras.shortcut"),
        Id::Mine(Mine::Steam) => t("launcher.steam.label"),
        Id::Mine(Mine::Setup) => t("launcher.setup.again.label"),
        Id::Mine(Mine::Earlier) => t("launcher.update.earlier.label"),
        Id::Mine(Mine::Size) => t("launcher.size.label"),
        Id::Mine(Mine::Colour) => t("launcher.colour.label"),
        Id::Mine(Mine::Mode) => t("launcher.hub.mode"),
        Id::Mine(Mine::Lazy) => t("launcher.hub.lazy"),
        Id::Mine(Mine::BeerRr) => t("launcher.beer_rr.once"),
        Id::Mine(Mine::PackSave) => t("launcher.pack.save.label"),
        Id::Mine(Mine::PackUse) => t("launcher.pack.use.label"),
        Id::Mine(Mine::Adaptive) => t("launcher.adaptive.label"),
        // (The Benchmark page's name for it: on an RTX card both start the same search.)
        Id::Mine(Mine::TuneNow) => t("launcher.tune.go"),
        Id::Mine(Mine::LibrarySize) => t("launcher.library.size.label"),
        Id::Mine(Mine::LibraryReset) => t("launcher.library.reset.label"),
        Id::Mine(Mine::TuneReset) => t("launcher.tune.reset.label"),
        Id::Mine(Mine::Engine) => t("launcher.engine.label"),
    }
}

/// The `label` or `about` F1 has for one of the title's settings, in the display language.
fn ini_text(key: &str, which: &str) -> Option<&'static str> {
    mudskipper_core::i18n::lookup(&format!("setting.{key}.{which}"))
}

/// One line of what it does, whatever its value.
pub(in super::super) fn help(id: Id) -> &'static str {
    match id {
        Id::Row(what) => super::super::lang::short(what),
        Id::Key(key) => key_row(key).map_or("", |k| t(k.help)),
        // (F1's own words for these three name its keys and rows.)
        Id::Ini("first_person") => t("launcher.rows.first_person.help"),
        Id::Ini("taa") => t("launcher.rows.taa.help"),
        Id::Ini("sync_interval") => t("launcher.rows.sync.help"),
        Id::Ini(key) => ini_text(key, "about").or_else(|| experimental::field(key).map(|f| f.about)).unwrap_or(""),
        Id::Start(key) => start_label(key).1,
        Id::Mine(Mine::Minimise) => t("launcher.hub.minimise.help"),
        Id::Mine(Mine::Skin) => t("launcher.hub.theme.help"),
        Id::Mine(Mine::Remember) => t("launcher.hub.remember.help"),
        Id::Mine(Mine::Shortcut) => t("launcher.setup.extras.shortcut_text"),
        Id::Mine(Mine::Steam) => t("launcher.steam.help"),
        Id::Mine(Mine::Setup) => t("launcher.setup.again.help"),
        Id::Mine(Mine::Earlier) => t("launcher.update.earlier.help"),
        Id::Mine(Mine::Size) => t("launcher.size.help"),
        Id::Mine(Mine::Colour) => t("launcher.colour.help"),
        Id::Mine(Mine::Mode) => t("launcher.hub.mode.help"),
        Id::Mine(Mine::Lazy) => t("launcher.hub.lazy.help"),
        Id::Mine(Mine::BeerRr) => t("launcher.beer_rr.once.help"),
        Id::Mine(Mine::PackSave) => t("launcher.pack.save.help"),
        Id::Mine(Mine::PackUse) => t("launcher.pack.use.help"),
        Id::Mine(Mine::Adaptive) => t("launcher.adaptive.help"),
        Id::Mine(Mine::TuneNow) => t("launcher.tune.now.help"),
        Id::Mine(Mine::LibrarySize) => t("launcher.library.size.help"),
        Id::Mine(Mine::LibraryReset) => t("launcher.library.reset.help"),
        Id::Mine(Mine::TuneReset) => t("launcher.tune.reset.help"),
        Id::Mine(Mine::Engine) => t("launcher.engine.help"),
    }
}

/// What kind of control it has.
pub(in super::super) fn kind(id: Id) -> Kind {
    match id {
        Id::Row(what) => kind_of(what),
        Id::Mine(Mine::Shortcut | Mine::Steam | Mine::Setup | Mine::Earlier | Mine::Colour | Mine::PackSave | Mine::PackUse) => Kind::Button,
        Id::Mine(Mine::TuneNow | Mine::LibraryReset | Mine::TuneReset) => Kind::Button,
        _ => Kind::Step,
    }
}

/// Where the launcher keeps whether it minimises while playing, and the
/// window's place (`Mine`): read at the start and when changed.
pub(in super::super) fn mine_on(m: Mine) -> usize {
    match m {
        Mine::Minimise => usize::from(profiles::MINIMISE.load(std::sync::atomic::Ordering::Acquire)),
        Mine::Remember => usize::from(super::window_place::remembered()),
        Mine::Skin => super::super::skin::current(),
        // (Automatic is the first of the sizes; a colour of one's own is there or not.)
        Mine::Size => launcher::comfort::SIZES.iter().position(|&p| p == super::super::size_chosen()).unwrap_or(0),
        Mine::Colour => usize::from(super::super::skin::own().is_some()),
        Mine::Mode | Mine::Lazy | Mine::Shortcut | Mine::Steam | Mine::Setup | Mine::Earlier | Mine::PackSave | Mine::PackUse | Mine::BeerRr => 0,
        // (Kept in the choices: [`options`].)
        Mine::Adaptive | Mine::TuneNow | Mine::LibrarySize | Mine::LibraryReset | Mine::TuneReset | Mine::Engine => 0,
    }
}

/// The places of `all`, a row's values as [`listed`] has them, in the order the page shows them:
/// Off on the left, On on the right (2026-12-26, for every setting).
fn order(all: &[String]) -> Vec<usize> {
    mudskipper_menu::order::off_first(all, t("launcher.value.off"), t("launcher.value.on"), t("menu.choice.auto"))
}

/// Its values as shown, and which is chosen; empty for a button or a box.
pub(in super::super) fn options(id: Id, c: &Choices) -> (Vec<String>, usize) {
    let (all, at) = listed(id, c);
    let order = order(&all);
    let shown = order.iter().position(|&n| n == at).unwrap_or(0);
    (order.into_iter().map(|n| all[n].clone()).collect(), shown)
}

/// The value it has with the defaults, by its place among [`options`]: what "changed" and Reset
/// compare with.
pub(in super::super) fn default_of(id: Id, defaults: &Choices) -> usize {
    let at = default_listed(id, defaults);
    order(&listed(id, defaults).0).iter().position(|&n| n == at).unwrap_or(at)
}

/// Sets `id` to its value `n` of [`options`] in `c`; the launcher's own behaviours are
/// set by the caller ([`super::act`]).
pub(in super::super) fn set(id: Id, n: usize, c: &mut Choices) {
    let n = order(&listed(id, c).0).get(n).copied().unwrap_or(n);
    set_listed(id, n, c);
}

/// Its values as its own list has them (mostly the one that is not set first), and which is
/// chosen.
fn listed(id: Id, c: &Choices) -> (Vec<String>, usize) {
    let off_on = || vec![t("launcher.value.off").to_owned(), t("launcher.value.on").to_owned()];
    match id {
        Id::Row(what) => match kind_of(what) {
            Kind::Step => values(what, c),
            Kind::Switch => (off_on(), usize::from(switch_of(what, &mut c.clone()).is_some_and(|b| *b))),
            _ => (Vec::new(), 0),
        },
        // Beer RR's row by what it comes to: "New picture work" turns it off too (2026-12-22).
        Id::Key(BEER) => (vec![t("launcher.value.on").to_owned(), t("launcher.value.off").to_owned()], usize::from(!more_better::beer_row_on(c))),
        Id::Key(key) => {
            let Some(row) = key_row(key) else { return (Vec::new(), 0) };
            let kept = profiles::extra(c, key).unwrap_or("");
            // (An effect with nothing chosen here is as F1 has it, 2026-12-31.)
            let kept = if kept.is_empty() && launcher::cmac::effect_off_in_f1(key) { "0" } else { kept };
            // A value kept another way (1 for 100%, 0 for Full; presets and older files)
            // shows where the same number stands, else as not set (2026-12-20).
            let same = |v: &str| v.eq_ignore_ascii_case(kept) || (!v.is_empty() && v.parse::<f64>().ok().zip(kept.parse::<f64>().ok()).is_some_and(|(a, b)| a == b));
            let at = row.values.iter().position(|(v, _)| same(v)).or_else(|| row.values.iter().position(|(v, _)| v.is_empty())).unwrap_or(0);
            (row.values.iter().map(|(_, shown)| t(shown).to_owned()).collect(), at)
        }
        Id::Ini(key) => {
            let Some(f) = experimental::field(key) else { return (Vec::new(), 0) };
            let kept = profiles::extra(c, &format!("{}{key}", experimental::PREFIX)).unwrap_or("").to_ascii_lowercase();
            // No Auto (2026-12-20): not set
            // shows what F1 holds now ([`ini_shown`]).
            let at = f.values.iter().position(|v| *v == kept).unwrap_or_else(|| ini_shown(key, c));
            // (On, Off and the levels in the launcher's language, the rest with a capital, 2026-12-23.)
            let shown = |v: &str| match v {
                "on" => t("launcher.value.on").to_owned(),
                "off" => t("launcher.value.off").to_owned(),
                "low" => t("launcher.graphics.low").to_owned(),
                "medium" => t("launcher.graphics.medium").to_owned(),
                "high" => t("launcher.graphics.high").to_owned(),
                "ultra" => t("menu.choice.ultra").to_owned(),
                "auto" => t("menu.choice.auto").to_owned(),
                "always" => t("menu.choice.always").to_owned(),
                "linear" => t("menu.choice.linear").to_owned(),
                "quadratic" => t("menu.choice.quadratic").to_owned(),
                _ => v[..1].to_uppercase() + &v[1..].replace('_', " "),
            };
            (f.values.iter().map(|v| shown(v)).collect(), at)
        }
        // (A learning row by the card of the choices, 2026-12-23: held off on another card.)
        Id::Start(key) if learning_row(key) => test_build::row(key)
            .map_or_else(Default::default, |row| (row.values.iter().map(|v| t(v.1).to_owned()).collect(), test_build::at_for(&c.extra, row, c.maker))),
        Id::Start(key) if test_build::row(key).is_some() => test_build::row(key)
            .map_or_else(Default::default, |row| (row.values.iter().map(|v| t(v.1).to_owned()).collect(), test_build::at(&c.extra, row))),
        Id::Start(key) => {
            let values = experimental::STARTS.iter().find(|(k, _)| *k == key).map_or(&[][..], |(_, v)| v);
            let kept = profiles::extra(c, &format!("{}{key}", experimental::START_PREFIX)).unwrap_or("");
            // (Off or On alone where it is a switch: not set shows what F1 holds now.)
            if experimental::start_usual(key).is_some() {
                return (off_on(), values.iter().position(|v| *v == kept).unwrap_or_else(|| start_shown(key)));
            }
            let at = values.iter().position(|v| *v == kept).map_or(0, |n| n + 1);
            (std::iter::once(t("menu.value.default").to_owned()).chain(values.iter().map(|v| format!("{v} MB"))).collect(), at)
        }
        Id::Mine(Mine::Mode) => (
            vec![t("launcher.value.full").to_owned(), t("menu.choice.balanced").to_owned(), t("launcher.value.fast").to_owned()],
            usize::from(c.prepare_mode.min(2)),
        ),
        Id::Mine(Mine::Lazy) => (off_on(), usize::from(c.lazy_pipelines)),
        // (Names, the same in every language.)
        Id::Mine(Mine::Engine) => (vec![launcher::cmac::native::STANDARD.to_owned(), launcher::cmac::native::NAME.to_owned()], usize::from(c.native_engine)),
        Id::Mine(Mine::BeerRr) => (off_on(), usize::from(more_better::beer_on(c))),
        Id::Mine(Mine::Skin) => (super::super::skin::ALL.iter().map(|s| t(s.name).to_owned()).collect(), super::super::skin::current()),
        Id::Mine(Mine::Shortcut | Mine::Steam | Mine::Setup | Mine::Earlier | Mine::Colour | Mine::PackSave | Mine::PackUse) => (Vec::new(), 0),
        Id::Mine(Mine::TuneNow | Mine::LibraryReset | Mine::TuneReset) => (Vec::new(), 0),
        Id::Mine(Mine::Adaptive) => (off_on(), usize::from(test_build::adaptive_on(&c.extra, Some(c.maker)))),
        Id::Mine(Mine::LibrarySize) => library_sizes(c),
        Id::Mine(Mine::Size) => (launcher::comfort::SIZES.iter().map(|&p| if p == 0 { t("launcher.size.auto").to_owned() } else { mudskipper_core::i18n::format("launcher.size.percent", &[&p]) }).collect(), mine_on(Mine::Size)),
        Id::Mine(m) => (off_on(), mine_on(m)),
    }
}

/// The library's sizes as shown, and the one chosen: "" is the engine's own (40 GB with the
/// library on, 256 with it off: A1's `DEFAULT_CAP_GB`); a size an older launcher kept (2, 4, 16)
/// shows as itself, last.
fn library_sizes(c: &Choices) -> (Vec<String>, usize) {
    use mudskipper_core::i18n::format as tf;
    let kept = profiles::extra(c, "CMAC_DSTORAGE_CACHE_GB").unwrap_or("");
    let auto = if library_on(c) { 40 } else { 256 };
    let mut shown: Vec<String> = LIBRARY_GB.iter().map(|v| if v.is_empty() { tf("launcher.library.size.auto", &[&auto]) } else { tf("launcher.library.size.gb", &[v]) }).collect();
    let at = LIBRARY_GB.iter().position(|v| *v == kept).unwrap_or_else(|| {
        shown.push(tf("launcher.library.size.gb", &[&kept]));
        shown.len() - 1
    });
    (shown, at)
}

/// Whether the library is on with the choices `c` (its row, by their card).
pub(in super::super) fn library_on(c: &Choices) -> bool {
    test_build::row("library").is_some_and(|row| row.values[test_build::at_for(&c.extra, row, c.maker)].0 == "1")
}

/// Whether "Tune my card" is the Benchmark page's search for this card's shaders
/// (`launcher::benchmark::tune`, 2026-12-24) and not the engine's own session: on an RTX card.
pub(in super::super) fn tuned_by_search(c: &Choices) -> bool {
    c.maker == Maker::NvidiaRtx
}

/// Whether a learning row can be changed: not while "Adaptive Engine" is turned off (greyed).
/// (Its default off on another card than AMD's greys nothing: a tester turns single rows on.)
pub(in super::super) fn learning_usable(id: Id, c: &Choices) -> bool {
    // (The library's two are no part of the Adaptive Engine where there is no switch for it.)
    let own = c.maker != Maker::Amd && LIBRARY_ROWS.contains(&id);
    let learning = LEARNING_ROWS.contains(&id) && !own || id == Id::Mine(Mine::TuneNow) && !tuned_by_search(c);
    !learning || !test_build::adaptive_off_by_hand(&c.extra)
}

/// The typed default of `key`: the CMAC profile's ([`launcher::choices::CMAC_EXTRA`]),
/// not the player's own Extra, which [`defaults`] carries for the rest. (Ray Reconstruction
/// and what goes with it: none on a card too slow for it, 2026-12-23.)
fn typed_default(key: &str) -> Option<&'static str> {
    let own = key.trim_start_matches(experimental::PREFIX);
    if (more_better::is_ray_reconstructions(key) || own == "ray_reconstruction") && !launcher::recommend::ray_reconstruction_suits() {
        return None;
    }
    launcher::choices::CMAC_EXTRA
        .split("; ")
        .filter_map(|part| part.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

/// [`default_of`] by its place in [`listed`].
fn default_listed(id: Id, defaults: &Choices) -> usize {
    match id {
        Id::Row(_) => listed(id, defaults).1,
        // (The defaults' own value where they type one: the CMAC profile's, 2026-12-20.)
        Id::Ini(key) => experimental::field(key)
            .and_then(|f| {
                let v = typed_default(&format!("{}{key}", experimental::PREFIX))?;
                f.values.iter().position(|x| x.eq_ignore_ascii_case(v))
            })
            .unwrap_or_else(|| {
                // (Without the player's own choice, which the defaults carry: while a pick waits
                // its start would hand that on, 2026-12-29.)
                let mut own = defaults.clone();
                profiles::set(&mut own, &format!("{}{key}", experimental::PREFIX), "");
                ini_shown(key, &own)
            }),
        // (What a group row that is off turns off too rests there: `test_build::rest`, 2026-12-22.)
        Id::Key(BEER) => usize::from(test_build::off(&defaults.extra, test_build::PICTURE)),
        Id::Key(key) if typed_default(key).is_some() => key_row(key)
            .and_then(|row| row.values.iter().position(|(v, _)| Some(*v) == typed_default(key)))
            .unwrap_or(0),
        // Not set: the engine's own, wherever it stands in the list (2026-12-20: with no
        // Auto row, 100% sits last in Draw distance and the densities; taking the first
        // value reset them to 20% and 0%, no cars or people).
        Id::Key(key) => key_row(key).and_then(|row| row.values.iter().position(|(v, _)| v.is_empty())).unwrap_or(0),
        Id::Start(key) if learning_row(key) => test_build::row(key).map_or(0, |row| test_build::rest_for(&defaults.extra, row, defaults.maker)),
        Id::Start(key) => match test_build::row(key) {
            Some(row) => test_build::rest(&defaults.extra, row),
            None => experimental::start_usual(key).map_or(0, usize::from),
        },
        // (On with the CMAC profile, 2026-12-23, where the card is one for it: off, Reset took
        // Ray Reconstruction away from the profile.)
        Id::Mine(Mine::BeerRr) => usize::from(defaults.maker == Maker::NvidiaRtx && typed_default("ini.ray_reconstruction") == Some("on")),
        // ("Adaptive Engine": on on Radeon, off on every other card, 2026-12-23.)
        Id::Mine(Mine::Adaptive) => usize::from(test_build::adaptive_on("", Some(defaults.maker))),
        Id::Mine(Mine::Engine) => usize::from(defaults.native_engine),
        // (The launcher's own, off.)
        _ => 0,
    }
}

/// [`set`] by its place in [`listed`].
fn set_listed(id: Id, n: usize, c: &mut Choices) {
    match id {
        Id::Row(what) => match kind_of(what) {
            Kind::Step => choose(what, n, c),
            Kind::Switch => {
                if let Some(b) = switch_of(what, c) {
                    *b = n == 1;
                }
            }
            _ => {}
        },
        Id::Key(BEER) => more_better::set_beer_row(c, n == 0),
        Id::Key(key) => {
            let Some(row) = key_row(key) else { return };
            let value = row.values.get(n).map_or("", |(v, _)| v);
            // (An effect F1 has off, 2026-12-31: its On is written out, to reach F1's file, and Off
            // is no choice of the launcher's.)
            let value = match value {
                "" if launcher::cmac::effect_off_in_f1(key) => "1",
                "0" if launcher::cmac::effect_off_in_f1(key) => "",
                value => value,
            };
            profiles::set(c, key, value);
            // (The triggers' own switch follows their strength, as before.)
            if key == "CMAC_DS_TRIGGER_STRENGTH" {
                profiles::set(c, "CMAC_DS_TRIGGERS", match value {
                    "" => "",
                    "off" => "0",
                    _ => "1",
                });
            }
        }
        Id::Ini(key) => {
            let name = format!("{}{key}", experimental::PREFIX);
            profiles::set(c, &name, "");
            // (What F1 holds already is no choice of the launcher's: not set.)
            let value = if n == ini_shown(key, c) { "" } else { experimental::field(key).and_then(|f| f.values.get(n)).copied().unwrap_or("") };
            profiles::set(c, &name, value);
        }
        Id::Start(key) if learning_row(key) => {
            if let Some(row) = test_build::row(key) {
                c.extra = test_build::set_for(&c.extra, row, n, c.maker);
            }
        }
        Id::Start(key) if test_build::row(key).is_some() => {
            if let Some(row) = test_build::row(key) {
                c.extra = test_build::set(&c.extra, row, n);
            }
        }
        Id::Start(key) => {
            let values = experimental::STARTS.iter().find(|(k, _)| *k == key).map_or(&[][..], |(_, v)| v);
            // (A switch has no "default" before its two values, and is kept whatever it is:
            // turned back on, it reaches the file F1 has it off in.)
            let place = if experimental::start_usual(key).is_some() { Some(n) } else { n.checked_sub(1) };
            let value = place.and_then(|n| values.get(n)).copied().unwrap_or("");
            profiles::set(c, &format!("{}{key}", experimental::START_PREFIX), value);
        }
        Id::Mine(Mine::Mode) => c.prepare_mode = n.min(2) as u8,
        Id::Mine(Mine::Lazy) => c.lazy_pipelines = n == 1,
        Id::Mine(Mine::Engine) => c.native_engine = n == 1,
        Id::Mine(Mine::BeerRr) => more_better::beer(c, n == 1),
        Id::Mine(Mine::Adaptive) => c.extra = test_build::set_adaptive(&c.extra, Some(c.maker), n == 1),
        // (A pick of an older launcher's size, shown last, keeps it.)
        Id::Mine(Mine::LibrarySize) => {
            if let Some(v) = LIBRARY_GB.get(n) {
                profiles::set(c, "CMAC_DSTORAGE_CACHE_GB", v);
            }
        }
        Id::Mine(_) => {}
    }
}

/// Whether it is one of the picture's effects ([`experimental::EFFECTS`], and the warm tint, which
/// no preset had).
pub(in super::super) fn is_effect(id: Id) -> bool {
    match id {
        Id::Key(key) => experimental::EFFECTS.contains(&key),
        Id::Ini(key) => experimental::field(key).is_some_and(experimental::is_effect),
        _ => id == Id::Start("yellow_cast"),
    }
}

/// Whether it has a value to choose (not a button or a box).
pub(in super::super) fn has_value(id: Id) -> bool {
    matches!(kind(id), Kind::Step | Kind::Switch)
}

/// The words a search looks through: its name, what it does, its group and its values,
/// lowercase.
pub(in super::super) fn haystack(e: &Entry, c: &Choices) -> String {
    let mut words = format!("{} {} {} ", label(e.id), help(e.id), e.group.name());
    if let Some(sub) = e.sub {
        words.push_str(sub.name());
    }
    for v in options(e.id, c).0 {
        words.push(' ');
        words.push_str(&v);
    }
    match e.id {
        // (Texture quality was its name before Texture detail.)
        Id::Key(key @ "CMAC_TEXTURE_DETAIL") => words.push_str(&format!(" {key} {}", t("setting.texture_quality.label"))),
        Id::Key(key) => words.push_str(&format!(" {key}")),
        Id::Ini(key) | Id::Start(key) => words.push_str(&format!(" {}", key.replace('_', " "))),
        _ => {}
    }
    words.to_lowercase()
}

/// The search's words.
pub(in super::super) fn terms(query: &str) -> Vec<String> {
    let mut all: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    all.sort();
    all.dedup();
    all
}

/// Whether every word of the search is found.
pub(in super::super) fn matches(haystack: &str, terms: &[String]) -> bool {
    terms.iter().all(|w| haystack.contains(w.as_str()))
}

/// One line under a setting that says what its value does, and changes
/// with it: real figures where the launcher has them (the render size, the
/// video memory ray tracing takes, `memory.rs`), else what the engine
/// does. `None` where its plain help says it all.
pub(in super::super) fn why(id: Id, c: &Choices) -> Option<String> {
    use mudskipper_core::i18n::format as tf;
    let (_, at) = listed(id, c);
    let said = |key: &'static str| t(key).to_owned();
    // (A component not there yet, by its name.)
    let install = |name: &str| tf("launcher.why.install", &[&name]);
    Some(match id {
        Id::Row(What::Fsr) => {
            if c.fsr == 0 {
                said("launcher.why.upscaler_off")
            } else {
                let scale = PROFILE_SCALES[c.fsr.min(PROFILE_SCALES.len() - 1)];
                if scale >= 1.0 {
                    said("launcher.why.upscaler_full")
                } else {
                    tf("launcher.fsr.draws", &[&format!("{:.0}", scale * scale * 100.0)])
                }
            }
        }
        // Intel XeSS frame generation chosen in the row (2026-12-29, an AMD or Intel card).
        Id::Row(What::FramegenLevel) if c.xess_fg_main() && c.fsr != 0 => tf("launcher.why.frames_xess", &[&(c.xess_fg_times() - 1)]),
        // Mud-Vision's extra frames: the row's 2x to 4x is the most, the screen's refresh rate says how many of them.
        Id::Row(What::FramegenLevel) | Id::Row(What::Framegen) | Id::Row(What::FramegenTimes) if c.mud_vision_main() => tf("launcher.mud_vision.count", &[&(c.framegen_times_in_effect() - 1)]),
        Id::Row(What::FramegenLevel) | Id::Row(What::Framegen) | Id::Row(What::FramegenTimes) => {
            if !(c.framegen && c.fsr != 0) {
                said("launcher.why.frames_off")
            } else {
                // (Up to 6x where cmac plays, 2026-12-22. There the card and
                // its driver say how many are really made: 5x and 6x are
                // what is asked for, and the line says so.)
                let n = c.framegen_times_in_effect() - 1;
                let made = tf("launcher.why.frames", &[&n]);
                if n >= 4 { format!("{made} {}", tf("launcher.why.frames_most", &[&(n + 1)])) } else { made }
            }
        }
        Id::Row(What::Cap) => {
            let ms = c.cap.parse::<f64>().unwrap_or(0.0);
            if ms <= 0.0 {
                said("launcher.why.cap_none")
            } else {
                let fps = 1000.0 / ms;
                // (Mud-Vision: the cap holds the drawn frames alone.)
                if c.framegen && c.fsr != 0 && !c.mud_vision_main() {
                    let times = f64::from(c.framegen_times_in_effect());
                    tf("launcher.why.cap_shows", &[&format!("{fps:.0}"), &format!("{:.0}", fps / times)])
                } else {
                    tf("launcher.why.cap_holds", &[&format!("{fps:.0}")])
                }
            }
        }
        Id::Row(What::Reflex) => said(if c.reflex > 0 { "launcher.antilag.short" } else { "launcher.why.delay_own" }),
        Id::Row(What::AntiLag) => said(if c.antilag { "launcher.antilag.short" } else { "launcher.why.delay_own" }),
        Id::Row(What::Draw) => said(match c.draw {
            0 => "launcher.why.draw_console",
            1 => "launcher.why.draw_high",
            _ => "launcher.why.draw_ultra",
        }),
        // (What is missing first, as the other components' rows: 2026-12-19.)
        Id::Row(What::Neural) => {
            if !launcher::cmac::neural_installed() {
                install(if launcher::cmac::neural_component() == "dlss-nr" { "DLSS 5 Neural Rendering (RTX 50)" } else { "DLSS 5 Neural Rendering (RTX 20/30/40)" })
            } else if !(c.fsr != 0 && c.uses_dlss()) {
                said("launcher.rr.needs_dlss")
            } else if c.neural == 0 {
                said("launcher.why.neural_off")
            } else {
                said("launcher.neural.short")
            }
        }
        Id::Row(What::Sharpen) => said(if c.sharpen == 0 { "launcher.why.sharpen_off" } else { "launcher.why.sharpen_on" }),
        Id::Row(What::Console) if profiles::pro_active(c) => said("launcher.why.console_pro"),
        Id::Row(What::Console) => said(if c.series_s { "launcher.why.console_s" } else { "launcher.why.console_x" }),
        Id::Row(What::Borderless) => said(if c.borderless { "launcher.why.window_full" } else { "launcher.why.window_own" }),
        Id::Row(What::RayTracing) => {
            if !c.ray_tracing {
                said("launcher.why.rays_off")
            } else {
                tf("launcher.why.rays_on", &[&launcher::choices::shown(RT_LEVELS[c.rt_level.min(RT_LEVELS.len() - 1)].1)])
            }
        }
        // Five: what each sets, in a line.
        Id::Row(What::MediumGraphics) if more_better::of(c).is_some() => t(match GRAPHICS[c.graphics].0 {
            "ps5_pro" => "launcher.graphics.ps5_pro",
            "series_x" => "launcher.graphics.series_x",
            "series_s" => "launcher.graphics.series_s",
            "low_spec_8gb" => "launcher.graphics.low_spec_8gb",
            _ => "launcher.graphics.high_end_pc",
        })
        .to_owned(),
        Id::Row(What::MediumGraphics) => said(match GRAPHICS[c.graphics.min(GRAPHICS.len() - 1)].0 {
            "console" => "launcher.why.graphics_console",
            "high" => "launcher.why.graphics_high",
            "medium" => "launcher.why.graphics_medium",
            _ => "launcher.why.graphics_low",
        }),
        // Mud-Vision (2026-12-29): what it does, or why it is off with these choices.
        Id::Key(MUD_VISION) if at == 1 && !c.mud_vision_main() => t("launcher.mud_vision.needs").to_owned(),
        Id::Key(MUD_VISION) if at == 1 => t("launcher.mud_vision.on").to_owned(),
        Id::Key(MUD_VISION) => t("launcher.mud_vision.off").to_owned(),
        Id::Key("CMAC_VSYNC") => said(if at == 1 { "launcher.why.vsync_on" } else { "launcher.why.vsync_off" }),
        // Why FSR 4 is not among the choices of an AMD card not made for it (2026-12-26).
        Id::Row(What::FsrVersion) if c.maker == Maker::Amd && !c.fsr4_offered() => t("launcher.fsr_version.older").to_owned(),
        // (No XeSS upscaler on an AMD card, 2026-12-29: `window::xess_sr_for`.)
        Id::Row(What::FsrVersion) if c.maker == Maker::Amd => return None,
        // Intel XeSS as the upscaler: offered with Ready Check's XeSS, else where to get
        // it.
        Id::Row(What::FsrVersion) => {
            if launcher::addons::installed("xess").is_none() {
                said("launcher.why.xess_get")
            } else if c.xess_sr {
                said("launcher.why.xess_on")
            } else {
                return None;
            }
        }
        // The optional components' rows (2026-12-19): what is missing first.
        Id::Row(What::XessFg) => {
            if launcher::addons::installed("xess").is_none() {
                install("Intel XeSS")
            } else if c.fsr == 0 {
                said("launcher.why.xess_fg_needs")
            } else if c.xess_fg == 0 {
                said("launcher.why.xess_fg_off")
            } else {
                said("launcher.why.xess_fg_on")
            }
        }
        Id::Row(What::FgBackend) => {
            if launcher::addons::installed("streamline").is_none() {
                install("NVIDIA Streamline")
            } else if c.fg_backend == 0 {
                said("launcher.why.fg_cmac")
            } else {
                said("launcher.why.fg_streamline")
            }
        }
        Id::Row(What::MfgUnlocker) => {
            if !launcher::cmac::this_card_takes_mfg_unlocker() {
                said("launcher.why.mfg_50")
            } else if launcher::addons::installed("mfg").is_none() {
                install("MFG Unlocker")
            } else if c.fg_backend != 1 || launcher::addons::installed("streamline").is_none() {
                said("launcher.why.mfg_streamline")
            } else if c.mfg_unlocker {
                said("launcher.why.mfg_on")
            } else {
                said("launcher.why.mfg_off")
            }
        }
        Id::Row(What::Int8) => {
            if launcher::cmac::this_card_runs_dlss_g() {
                said("launcher.why.int8_card")
            } else if launcher::addons::installed("dlss-int8").is_none() {
                install("DLSS INT8")
            } else if !(c.fsr != 0 && c.uses_dlss()) {
                said("launcher.rr.needs_dlss")
            } else if c.int8 == 0 {
                said("launcher.why.int8_off")
            } else {
                said("launcher.why.int8_on")
            }
        }
        // DLSS Ray Reconstruction (2026-12-19): what is missing first, as
        // [`ray_reconstruction_usable`] greys it.
        // (Off and On since the Auto rows went, 2026-12-20: On said Off's line and
        // Off F1's until 2026-12-22.)
        Id::Ini("ray_reconstruction") => match ray_reconstruction_missing(c) {
            Some(why) => why.to_owned(),
            None => said(if at == 1 { "launcher.why.rr_on" } else { "launcher.why.rr_off" }),
        },
        // Beer RR (2026-12-22): what is missing first, as its row and the one
        // click are greyed ([`beer_rr_missing`], [`beer_rr_once_missing`]).
        Id::Key(BEER) => match beer_rr_missing(c) {
            Some(why) => why.to_owned(),
            None if at == 0 && card_too_small_for_beer_rr() => t("launcher.beer_rr.small_card").to_owned(),
            None => t(if at == 0 { "launcher.beer_rr.on" } else { "launcher.beer_rr.off" }).to_owned(),
        },
        Id::Mine(Mine::BeerRr) => match beer_rr_once_missing(c) {
            Some(why) => why.to_owned(),
            None if card_too_small_for_beer_rr() => t("launcher.beer_rr.small_card").to_owned(),
            None => t(if at == 1 { "launcher.beer_rr.once.on" } else { "launcher.beer_rr.once.off" }).to_owned(),
        },
        // Reflex 2 Frame Warp (2026-12-19): what is missing first.
        Id::Ini("frame_warp" | "frame_warp_reach") if launcher::addons::installed("dlss-latewarp").is_none() => install("NVIDIA Reflex 2 Frame Warp"),
        Id::Ini("frame_warp" | "frame_warp_reach") if c.framegen && c.fsr != 0 => said("launcher.why.warp_pauses"),
        Id::Mine(Mine::Mode) => said(["launcher.why.prepare_full", "launcher.why.prepare_balanced", "launcher.why.prepare_fast"][at.min(2)]),
        Id::Mine(Mine::Engine) => t(if at == 1 { "launcher.engine.native_why" } else { "launcher.engine.cmac_why" }).to_owned(),
        // The learning rows (2026-12-23, the learning plan's A5): what the engine said last.
        id if LEARNING_ROWS.contains(&id) || matches!(id, Id::Mine(Mine::Adaptive | Mine::TuneNow)) => return learning_why(id, c, at),
        _ => return None,
    })
}

/// The line under a learning row: the engine's last status (`cmac::learning`), or why it is off.
fn learning_why(id: Id, c: &Choices, at: usize) -> Option<String> {
    use launcher::cmac::learning;
    use mudskipper_core::i18n::format as tf;
    if id == Id::Mine(Mine::Adaptive) {
        let on = test_build::adaptive_on(&c.extra, Some(c.maker));
        return Some(t(if on { "launcher.adaptive.on_why" } else { "launcher.adaptive.off_why" }).to_owned());
    }
    if id == Id::Mine(Mine::TuneNow) && tuned_by_search(c) {
        return Some(format!("{} {}", tf("launcher.tune.now.why", &[&super::super::page_benchmark::tuning_minutes()]), t("launcher.tune.who")));
    }
    if test_build::adaptive_off_by_hand(&c.extra) {
        return Some(t("launcher.learning.adaptive_off").to_owned());
    }
    let s = learning::status(c).unwrap_or_default();
    Some(match id {
        Id::Mine(Mine::TuneNow) => tf("launcher.tune.now.why", &[&learning::tune_minutes()]),
        Id::Mine(Mine::LibraryReset) if learning::resetting() => t("launcher.library.resetting").to_owned(),
        Id::Mine(Mine::LibraryReset) | Id::Start("library") => {
            let held = learning::cache_dir(c).map_or(0, |d| learning::library_bytes(&d));
            if !library_on(c) {
                tf("launcher.library.status_off", &[&learning::gb(held)])
            } else if s.library_entries == 0 {
                t("launcher.library.status_empty").to_owned()
            } else {
                tf("launcher.library.status", &[&s.library_entries, &learning::gb(s.library_bytes.max(held)), &s.areas])
            }
        }
        Id::Mine(Mine::LibrarySize) => {
            let held = learning::cache_dir(c).map_or(0, |d| learning::library_bytes(&d));
            let cap = LIBRARY_GB.get(at).and_then(|v| v.parse::<u64>().ok()).unwrap_or(if library_on(c) { 40 } else { 256 }) << 30;
            if held <= cap {
                return None;
            }
            tf("launcher.library.status_over", &[&learning::gb(held), &learning::gb(cap)])
        }
        Id::Mine(Mine::TuneReset) | Id::Start("shader_tuning") if s.tune_hot == 0 => t("launcher.tune.status_none").to_owned(),
        Id::Mine(Mine::TuneReset) | Id::Start("shader_tuning") => tf("launcher.tune.status", &[&s.tune_done, &s.tune_hot, &s.tune_chosen]),
        Id::Start("const_learn") if s.const_programs > 0 => tf("launcher.const.status", &[&s.const_programs]),
        Id::Start("lds_auto_trim") if s.trim_programs > 0 => tf("launcher.trim.status", &[&s.trim_programs, &s.trim_kb]),
        _ => return None,
    })
}

/// What DLSS Ray Reconstruction lacks on `c`: a GeForce RTX card, DLSS as the upscaler,
/// ray tracing on and Ready Check's component; `None` where it can run.
pub(in super::super) fn ray_reconstruction_missing(c: &Choices) -> Option<&'static str> {
    if c.maker != Maker::NvidiaRtx {
        Some(t("launcher.rr.needs_rtx"))
    } else if !(c.fsr != 0 && c.uses_dlss()) {
        Some(t("launcher.rr.needs_dlss"))
    } else if !c.ray_tracing {
        Some(t("launcher.rr.needs_rt"))
    } else if !ray_reconstruction_installed() {
        Some(t("launcher.rr.needs_component"))
    } else {
        None
    }
}

/// Whether Ray Reconstruction's runtime is there. (Not asked of the PC the
/// tests run on: there, unless a test says so.)
fn ray_reconstruction_installed() -> bool {
    #[cfg(test)]
    if let Some(there) = RR_THERE.get() {
        return there;
    }
    launcher::addons::ray_reconstruction().is_some()
}

#[cfg(test)]
thread_local! {
    /// What the tests say of the component; `None`: as it is on this PC.
    pub(in super::super) static RR_THERE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Beer RR's row in the Extra settings.
const BEER: &str = more_better::BEER;

/// Whether the engine leaves Beer RR off on this PC's card for its memory
/// (2026-12-24): on a card of 10 GB or less the game's render targets share
/// their memory (`cmac_gpu::cardmem::share_pool`), and Beer RR needs them
/// apart. Its rows said "on" there while the game drew its own reflections.
fn card_too_small_for_beer_rr() -> bool {
    #[cfg(test)]
    if let Some(small) = SMALL_CARD.get() {
        return small;
    }
    launcher::pc::pc_card_is_small()
}

#[cfg(test)]
thread_local! {
    /// What the tests say of the card's size; `None`: as it is on this PC.
    static SMALL_CARD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// What Beer RR's own row lacks on `c` (2026-12-22): all that Ray
/// Reconstruction needs, and Ray Reconstruction itself on; `None` where it can
/// be chosen.
pub(in super::super) fn beer_rr_missing(c: &Choices) -> Option<&'static str> {
    ray_reconstruction_missing(c).or_else(|| (!more_better::ray_reconstruction_on(c)).then(|| t("launcher.beer_rr.needs_rr")))
}

/// What the one click lacks on `c`: the card and the component, for it turns on the rest
/// by itself. On, it can always be turned off.
pub(in super::super) fn beer_rr_once_missing(c: &Choices) -> Option<&'static str> {
    if more_better::beer_on(c) {
        None
    } else if c.maker != Maker::NvidiaRtx {
        Some(t("launcher.rr.needs_rtx"))
    } else {
        (!ray_reconstruction_installed()).then(|| t("launcher.rr.needs_component"))
    }
}

/// Whether DLSS Ray Reconstruction's row can be changed ([`ray_reconstruction_missing`]).
pub(in super::super) fn ray_reconstruction_usable(c: &Choices) -> bool {
    ray_reconstruction_missing(c).is_none()
}

/// The choices "Reset everything" and the "changed" marks compare with:
/// this PC's defaults (`Choices::for_this_pc`, the plain defaults in the
/// tests) with the game's place and the saves choice kept.
pub(in super::super) fn defaults(c: &Choices) -> Choices {
    // (This PC's are worked out once: the page asks at every paint.)
    static PC: std::sync::OnceLock<Choices> = std::sync::OnceLock::new();
    let base = if cfg!(test) { Choices::default().for_maker(c.maker) } else { PC.get_or_init(Choices::for_this_pc).clone() };
    Choices { exe: c.exe.clone(), maker: c.maker, cpu: c.cpu, fresh_game: c.fresh_game, import_save: c.import_save, import_from: c.import_from.clone(), extra: c.extra.clone(), owned: c.owned, ..base }
}

/// This PC's defaults with their own Extra settings in place of the ones typed: what a preset is
/// put over to see what each setting rests at in it (`profiles::rest`).
pub(in super::super) fn own_defaults(c: &Choices) -> Choices {
    static PC: std::sync::OnceLock<Choices> = std::sync::OnceLock::new();
    let extra = if cfg!(test) { Choices::default().for_maker(c.maker).extra } else { PC.get_or_init(Choices::for_this_pc).extra.clone() };
    Choices { extra, ..defaults(c) }
}

/// Where an F1 row the launcher has no value for stands: what cmac's settings file
/// holds for `key` now, else the first value (2026-12-20: no Auto row). While a picked preset waits
/// for the next start, what that start gives it with the choices `c` (2026-12-29).
fn ini_shown(key: &str, c: &Choices) -> usize {
    use super::super::super::cmac;
    let Some(f) = experimental::field(key) else { return 0 };
    #[cfg(test)]
    if cmac::F1_FOR_TEST.with_borrow(Option::is_none) {
        return 0;
    }
    // (Not in F1's file: the title's own or cmac's default, not the first value, 2026-12-20.)
    cmac::waiting_value(c, key).or_else(|| cmac::menu_value(key)).and_then(|v| f.values.iter().position(|x| x.eq_ignore_ascii_case(&v))).unwrap_or_else(|| experimental::own_at(key))
}

/// The same for a start option that is on or off (2026-12-22): what the menu's own file holds,
/// else the engine's usual.
fn start_shown(key: &str) -> usize {
    let held = if cfg!(test) { None } else { super::super::super::cmac::menu_start(key) };
    match held.as_deref() {
        Some("0") => 0,
        Some("1") => 1,
        _ => experimental::start_usual(key).map_or(0, usize::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(maker: Maker) -> (Choices, bool) {
        let c = Choices { maker, ..Choices::default() };
        let cmac = true;
        (c, cmac)
    }

    /// 2026-12-30: "Sun shadow quality", a row of the Quick setup, has its name, its line and
    /// its levels in every language.
    #[test]
    fn sun_shadow_quality_is_in_every_language() {
        use mudskipper_core::i18n::{languages, messages};
        let id = Id::Ini("directional_shadow_quality");
        assert_eq!((label(id), help(id)), ("Sun shadow quality", "Quality of the sun's shadows."));
        assert_eq!(listed(id, &Choices::default()).0, ["Low", "Medium", "High", "Ultra"]);
        let english = messages("en").unwrap();
        for (tag, _) in languages().filter(|(tag, _)| *tag != "en") {
            let said = messages(tag).unwrap();
            for key in ["setting.directional_shadow_quality.label", "setting.directional_shadow_quality.about", "launcher.graphics.low", "launcher.graphics.medium", "launcher.graphics.high"] {
                let of = |all: &[(&str, &str)]| all.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v).to_owned());
                assert!(of(said).is_some_and(|v| Some(v) != of(english)), "{tag}: {key}");
            }
        }
    }

    /// What a row says comes from the catalogs (2026-12-30): a text written here in English
    /// stayed so in every language. Each name, line and explanation, at every value.
    #[test]
    fn every_text_of_a_row_is_in_the_catalogs() {
        let english = mudskipper_core::i18n::messages("en").unwrap();
        // The text itself, or one with its numbers and names filled in: its words in order.
        let known = |said: &str| {
            english.iter().any(|(_, text)| {
                let mut words = text.split(|ch: char| "{}".contains(ch) || ch.is_ascii_digit()).filter(|w| !w.is_empty());
                *text == said
                    || text.contains("{0}")
                        && words.clone().map(str::len).sum::<usize>() >= 12
                        && (text.starts_with('{') || words.clone().next().is_some_and(|w| said.starts_with(w)))
                        && words.try_fold(said, |rest, w| rest.split_once(w).map(|(_, after)| after)).is_some()
            })
        };
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            for c in [c.clone(), Choices { fsr: 1, framegen: true, neural: 1, ..c }] {
                for e in entries(&c, cmac) {
                    for said in [label(e.id), help(e.id)] {
                        assert!(known(said), "{maker:?} {:?}: {said:?} is in no catalog", e.id);
                    }
                    for at in 0..if has_value(e.id) { listed(e.id, &c).0.len() } else { 0 } {
                        let mut at_it = c.clone();
                        if !matches!(e.id, Id::Mine(_)) {
                            set(e.id, at, &mut at_it);
                        }
                        if let Some(said) = why(e.id, &at_it) {
                            assert!(known(&said) && !said.contains('{'), "{maker:?} {:?}: {said:?} is in no catalog", e.id);
                        }
                    }
                }
            }
        }
    }

    /// Every setting has a name and its line, each stands once, and each
    /// choice has values to go through; a value set reads back as set.
    #[test]
    fn every_setting_is_named_once_and_reads_back() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            let all = entries(&c, cmac);
            let mut seen = Vec::new();
            for e in &all {
                assert!(!seen.contains(&e.id), "{maker:?}: {:?} twice", e.id);
                seen.push(e.id);
                assert!(!label(e.id).is_empty() && !help(e.id).is_empty(), "{:?}", e.id);
                if has_value(e.id) && !matches!(e.id, Id::Mine(_)) {
                    let (values, _) = options(e.id, &c);
                    assert!(!values.is_empty(), "{:?}", e.id);
                    let mut changed = c.clone();
                    let last = values.len() - 1;
                    set(e.id, last, &mut changed);
                    // (A single choice, or one the card does not allow, may not move.)
                    if values.len() > 1 && !matches!(e.id, Id::Row(What::FsrVersion)) {
                        assert_eq!(options(e.id, &changed).1, last, "{maker:?}: {:?}", e.id);
                    }
                }
            }
            // Every group has something on every card, but Experimental, which is cmac's alone,
            // and the Adaptive Engine, a Radeon card's.
            for g in Group::ALL {
                let some = all.iter().any(|e| e.group == g);
                let there = match g {
                    Group::Experimental => cmac,
                    Group::Adaptive => maker == Maker::Amd,
                    _ => true,
                };
                assert_eq!(some, there, "{maker:?}: {g:?}");
            }
        }
    }

    /// The search finds a setting by its name, its values and its key, and
    /// needs every word.
    #[test]
    fn search_finds_by_name_value_and_key() {
        let (c, cmac) = with(Maker::NvidiaRtx);
        let all = entries(&c, cmac);
        let found = |q: &str| all.iter().filter(|e| matches(&haystack(e, &c), &terms(q))).map(|e| e.id).collect::<Vec<_>>();
        assert!(found("vsync").contains(&Id::Key("CMAC_VSYNC")));
        assert!(found("water reflection").contains(&Id::Ini("water_reflection_quality")));
        assert!(found("texture sharpness").contains(&Id::Start("texture_sharpness")));
        // By its name, which is F1's, and by the one it had before.
        let textures = Id::Key("CMAC_TEXTURE_DETAIL");
        assert_eq!(label(textures), "Texture detail");
        assert!(found("texture detail").contains(&textures) && found("texture quality").contains(&textures));
        assert!(found("zzzz nothing").is_empty());
    }

    /// Every optional component's row stands on an RTX card where cmac
    /// plays, and the search finds it by the component's name (2026-12-19,
    /// the add-ons audit).
    #[test]
    fn every_add_on_row_is_shown_and_found() {
        let (c, cmac) = with(Maker::NvidiaRtx);
        assert!(cmac);
        let all = entries(&c, cmac);
        let found = |q: &str| all.iter().filter(|e| matches(&haystack(e, &c), &terms(q))).map(|e| e.id).collect::<Vec<_>>();
        for (q, what) in [
            ("dlss 5", What::Neural),
            ("neural", What::Neural),
            ("int8", What::Int8),
            ("streamline", What::FgBackend),
            ("mfg", What::MfgUnlocker),
            ("xess", What::XessFg),
        ] {
            assert!(found(q).contains(&Id::Row(what)), "{q}: {what:?} not found");
        }
        // XeSS's row on any card cmac plays on.
        let (c, cmac) = with(Maker::Other);
        assert!(cmac && entries(&c, cmac).iter().any(|e| e.id == Id::Row(What::XessFg)));
    }

    /// DLSS 5's eight controls stand under its row only while it is on, in F1's order:
    /// each named and found by "dlss 5", F1's default first, a value set read back, and
    /// nothing of them kept in the Extra settings.
    #[test]
    fn dlss_5s_controls_stand_only_while_it_is_on() {
        const ROWS: [What; 8] = [
            What::NeuralPasses,
            What::NeuralStyle,
            What::NeuralStrength,
            What::NeuralDetail,
            What::NeuralLocalTone,
            What::NeuralSkinDetail,
            What::NeuralAutoMask,
            What::NeuralPreset,
        ];
        let usable = super::super::super::usable;
        let (off, cmac) = with(Maker::NvidiaRtx);
        assert!(cmac && off.neural == 0);
        assert!(!entries(&off, cmac).iter().any(|e| ROWS.iter().any(|w| e.id == Id::Row(*w))), "hidden with DLSS 5 off");
        let on = Choices { neural: 1, ..off.clone() };
        let all = entries(&on, cmac);
        let at = all.iter().position(|e| e.id == Id::Row(What::Neural)).unwrap();
        let found = |q: &str| all.iter().filter(|e| matches(&haystack(e, &on), &terms(q))).map(|e| e.id).collect::<Vec<_>>();
        let d = defaults(&on);
        for (n, what) in ROWS.into_iter().enumerate() {
            let id = Id::Row(what);
            assert_eq!((all[at + 1 + n].id, all[at + 1 + n].group), (id, Group::Upscaling), "under DLSS 5's row, in F1's order");
            assert!(!label(id).is_empty() && !help(id).is_empty() && help(id).chars().count() <= 110, "{what:?}");
            assert!(!super::super::super::lang::help(what).is_empty(), "{what:?}: no help");
            assert!(found("dlss 5").contains(&id), "{what:?} not found");
            // Greyed with DLSS 5 off, else usable where DLSS 5's own row is.
            assert!(!usable(what, &off, false), "{what:?}");
            assert_eq!(usable(what, &on, false), usable(What::Neural, &on, false), "{what:?}");
            // F1's default (the first of its values) is the launcher's, wherever it is shown: Off
            // stands on the left and On on the right (2026-12-26).
            let (values, chosen) = options(id, &on);
            let words = super::super::super::super::choices::NEURAL_ROWS[n].values;
            assert_eq!((values.len(), on.neural_more[n], chosen), (words.len(), 0, default_of(id, &d)), "{what:?}");
            let mut changed = on.clone();
            let other = if chosen == values.len() - 1 { 0 } else { values.len() - 1 };
            set(id, other, &mut changed);
            assert_eq!(options(id, &changed).1, other, "{what:?}");
            assert_ne!(changed.neural_more[n], 0, "{what:?}");
            assert_eq!(changed.extra, on.extra, "{what:?}: nothing in the Extra settings");
            assert_eq!(Choices { neural_more: on.neural_more, ..changed }, on, "{what:?}: nothing else changes");
        }
        // No DLSS 5 on another card cmac plays on: none.
        let (other, cmac) = with(Maker::Other);
        let other = Choices { neural: 1, ..other };
        assert!(cmac && !entries(&other, cmac).iter().any(|e| ROWS.iter().any(|w| e.id == Id::Row(*w))));
    }

    /// A choice made and reset by its default comes back; Extra keeps what
    /// it held besides.
    #[test]
    fn a_setting_goes_back_to_its_default() {
        let (c, cmac) = with(Maker::NvidiaRtx);
        let c = Choices { extra: "MUD_KEEP=1".into(), ..c };
        let d = defaults(&c);
        let mut changed = c.clone();
        for e in entries(&c, cmac).iter().filter(|e| has_value(e.id) && !matches!(e.id, Id::Mine(_))) {
            set(e.id, options(e.id, &c).0.len() - 1, &mut changed);
            set(e.id, default_of(e.id, &d), &mut changed);
            assert_eq!(options(e.id, &changed).1, default_of(e.id, &d), "{:?}", e.id);
        }
        assert!(changed.extra.contains("MUD_KEEP=1"), "{}", changed.extra);
        // (The CMAC profile's typed defaults come back with it since 2026-12-20.)
        assert!(!changed.extra.contains("CMAC_VSYNC") && !changed.extra.contains("ini.water_reflection_quality"), "{}", changed.extra);
    }

    /// The black bars' row: in Display after Ultrawide where cmac plays, on no card where
    /// Mudskipper does; not set is Off, the picture as it was, and only On types its
    /// `CMAC_NO_LETTERBOX=1`, which Off takes away again.
    #[test]
    fn the_black_bars_row_is_cmacs_and_off_until_chosen() {
        let id = Id::Key("CMAC_NO_LETTERBOX");
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(entries(&c, false).iter().all(|e| e.id != id), "{maker:?}: a row where Mudskipper plays");
            if maker == Maker::Amd {
                continue;
            }
            let display: Vec<Id> = entries(&c, true).iter().filter(|e| e.group == Group::Display).map(|e| e.id).collect();
            let at = display.iter().position(|e| *e == id).unwrap_or_else(|| panic!("{maker:?}: no row"));
            assert_eq!(display[at - 1], Id::Key("CMAC_ULTRAWIDE"), "{maker:?}");
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!(options(id, &c), (vec![t("launcher.value.off").to_owned(), t("launcher.value.on").to_owned()], 0));
        assert_eq!(default_of(id, &defaults(&c)), 0);
        let mut changed = c.clone();
        set(id, 1, &mut changed);
        assert!(changed.extra.contains("CMAC_NO_LETTERBOX=1"), "{}", changed.extra);
        assert_eq!(options(id, &changed).1, 1);
        set(id, 0, &mut changed);
        assert!(!changed.extra.contains("CMAC_NO_LETTERBOX"), "{}", changed.extra);
        // Its name is in the catalog, as F1's row of the same words.
        assert_ne!(label(id), "look.start.no_letterbox.label");
    }

    /// 2026-12-29: Mud-Vision's frame generator row on an AMD card only, GDFG the default, its
    /// choice kept as `CMAC_AMD_MUDVISION=1` in the Extra settings and taken back out with GDFG.
    #[test]
    fn mud_visions_row_is_amd_only_with_gdfg_the_default() {
        let id = Id::Key(MUD_VISION);
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(entries(&c, true).iter().all(|e| e.id != id), "{maker:?}: never offered");
        }
        let c = Choices { maker: Maker::Amd, fsr: 1, framegen: true, ..Choices::default() };
        assert!(entries(&c, false).iter().all(|e| e.id != id), "a row where Mudskipper plays");
        assert_eq!(entries(&c, true).iter().filter(|e| e.group == Group::Upscaling && e.id == id).count(), 1);
        assert_eq!(heading(&Entry { id, group: Group::Upscaling, sub: None }), (1, "look.section.generation"));
        assert_eq!(custom_place(id).map(|p| p.1), Some("look.section.generation"));
        let (names, shown) = options(id, &c);
        // (2026-12-30: Mud-Vision in GDFG's place; the default, GDFG, under F1's name for it.)
        assert_eq!((names.len(), names[1].as_str(), shown), (2, "Mud-Vision", 0));
        assert!(!names.iter().any(|n| n.contains("GDFG") || n.starts_with("menu.")), "{names:?}");
        assert!(!c.extra.contains(MUD_VISION) && !defaults(&c).extra.contains(MUD_VISION), "GDFG stays the default");
        assert_eq!(default_of(id, &defaults(&c)), 0);
        let mut mv = c.clone();
        set(id, 1, &mut mv);
        assert!(mv.extra.contains(&format!("{MUD_VISION}=1")) && mv.mud_vision_main(), "{}", mv.extra);
        assert_eq!(options(id, &mv).1, 1);
        assert!(why(id, &mv).is_some_and(|w| w.contains("Mud-Vision")));
        assert!(why(id, &Choices { framegen: false, ..mv.clone() }).is_some_and(|w| w.contains("only while our frame generation")));
        // How many frames it makes: the row's count at the most.
        let level = Id::Row(What::FramegenLevel);
        for framegen_times in [2, 3, 4] {
            assert!(why(level, &Choices { framegen_times, ..mv.clone() }).is_some_and(|w| w.contains(&format!("up to {},", framegen_times - 1))));
        }
        assert!(why(level, &c).is_some_and(|w| w.starts_with("Generated frames for each drawn one: 1.")), "GDFG: the row's count");
        // The cap: the drawn frames alone with Mud-Vision, the frames shown with GDFG.
        let capped = |c: &Choices| why(Id::Row(What::Cap), &Choices { cap: "16.667".into(), framegen_times: 2, ..c.clone() }).unwrap();
        assert_eq!(capped(&mv), "Holds the game at 60 frames a second.");
        assert_eq!(capped(&c), "Shows 60 frames a second; the game draws 30 of them.");
        set(id, 0, &mut mv);
        assert!(!mv.extra.contains(MUD_VISION) && !mv.mud_vision_chosen(), "{}", mv.extra);
        // Its texts are in the catalog, none shown as its key.
        let texts = [label(id).to_owned(), help(id).to_owned(), why(id, &mv).unwrap()];
        assert!(texts.iter().all(|w| w.contains(' ') && !w.contains("mud_vision")), "{texts:?}");
    }

    #[test]
    fn the_more_better_rows_are_cmacs_and_change_nothing_until_chosen() {
        let rows = [
            ("CMAC_UNFOCUSED_FPS", Group::Display, "30", 2, "launcher.value.off"),
            ("CMAC_FG_CAMERA", Group::Upscaling, "projection", 1, "look.fg_camera.real"),
            ("CMAC_THIN_THREADS", Group::Advanced, "4", 2, "launcher.rows.by_processor"),
        ];
        for (key, group, value, at, first) in rows {
            let id = Id::Key(key);
            for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
                let c = Choices { maker, ..Choices::default() };
                assert!(entries(&c, false).iter().all(|e| e.id != id), "{key} {maker:?}: a row where Mudskipper plays");
                if maker == Maker::Amd {
                    continue;
                }
                let wanted = usize::from(key != "CMAC_FG_CAMERA" || maker == Maker::NvidiaRtx);
                assert_eq!(entries(&c, true).iter().filter(|e| e.group == group && e.id == id).count(), wanted, "{key} {maker:?}");
            }
            let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            let (names, shown) = options(id, &c);
            assert_eq!((names[0].as_str(), shown), (t(first), 0), "{key}");
            assert!(!c.extra.contains(key) && !defaults(&c).extra.contains(key), "{key}");
            let mut changed = c.clone();
            set(id, at, &mut changed);
            assert!(changed.extra.contains(&format!("{key}={value}")), "{key}: {}", changed.extra);
            assert_eq!(options(id, &changed).1, at, "{key}");
            set(id, 0, &mut changed);
            assert!(!changed.extra.contains(key), "{key}: {}", changed.extra);
            assert!(!label(id).starts_with("look.") && !help(id).is_empty(), "{key}");
            assert!(names.iter().all(|n| !n.starts_with("look.")), "{key}: {names:?}");
        }
    }

    /// The rows for what is new in CMAC (2026-12-22, `cmac::test_build`): where cmac plays and
    /// nowhere else, each once; the rows of RTX features on RTX cards alone; nothing typed by a default, a choice and its reset.
    #[test]
    fn the_test_builds_rows_stand_where_cmac_plays() {
        use super::super::super::super::cmac::test_build::ROWS;
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            let ours = |e: &&Entry| ROWS.iter().any(|r| e.id == Id::Start(r.key));
            assert!(!entries(&c, false).iter().any(|e| ours(&e)), "{maker:?}: a row where Mudskipper plays");
            if maker == Maker::Amd {
                continue;
            }
            let all = entries(&c, true);
            for r in ROWS {
                // (The learning rows are a Radeon card's alone.)
                let wanted = usize::from(!learning_row(r.key) && (maker == Maker::NvidiaRtx || !matches!(r.key, "sl_hudless" | "rt_nvapi_native")));
                assert_eq!(all.iter().filter(|e| e.id == Id::Start(r.key)).count(), wanted, "{maker:?}: {}", r.key);
                assert!(!c.extra.contains(r.key), "{}", r.key);
            }
        }
        // A group turned off by its switch shows its rows at the old behaviour, unmarked.
        let mut changed = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        profiles::set(&mut changed, "CMAC_NEW_PICTURE_WORK", "0");
        for id in [Id::Start("aniso16"), Id::Start("texture_sharpness"), Id::Key(BEER)] {
            assert_eq!(options(id, &changed).1, 0, "{id:?}: Off, on the left");
            assert_eq!(options(id, &changed).1, default_of(id, &defaults(&changed)), "{id:?}");
        }
    }
    /// A DualSense's pull curve and trigger rumble (2026-12-22): rows of cmac's Controller
    /// group, on no card where Mudskipper plays. Not set is On for both, which is what the
    /// engine does then: trigger rumble on every card, the pull curve where the next Play's
    /// mode turns it on (the default RTX mode), so its row stands only there. Only Off types
    /// a switch, and On takes it away again.
    #[test]
    fn the_trigger_pull_and_rumble_rows_are_on_until_turned_off() {
        let (pull, rumble) = (Id::Key("CMAC_DS_TRIGGER_PULL"), Id::Key("CMAC_DS_TRIGGER_RUMBLE"));
        let mode_pulls = super::super::super::super::cmac::trial_pad_pull;
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(entries(&c, false).iter().all(|e| e.id != pull && e.id != rumble), "{maker:?}: a row where Mudskipper plays");
            if maker == Maker::Amd {
                continue;
            }
            let pad: Vec<Id> = entries(&c, true).iter().filter(|e| e.group == Group::Controller).map(|e| e.id).collect();
            assert!(pad.contains(&rumble), "{maker:?}: no trigger rumble row");
            assert_eq!(pad.contains(&pull), mode_pulls(&c), "{maker:?}: the pull row follows the mode");
            // A mode is an RTX card's alone: elsewhere no pull curve unless asked for, so no row that reads On.
            assert!(maker == Maker::NvidiaRtx || !mode_pulls(&c), "{maker:?}");
        }
        let c = Choices { maker: Maker::NvidiaRtx, extra: String::new(), ..Choices::default() };
        // (Where no mode is named in this test's own environment.)
        if std::env::var_os("MUD_NV_TRIAL").is_none() {
            assert!(mode_pulls(&c), "the default RTX mode has the pull curve");
            assert!(!mode_pulls(&Choices { extra: "MUD_NV_TRIAL=off".into(), ..c.clone() }), "the ordinary launch has none");
            let pad: Vec<Id> = entries(&c, true).iter().filter(|e| e.group == Group::Controller).map(|e| e.id).collect();
            let at = pad.iter().position(|e| *e == pull).expect("the pull row");
            assert_eq!((pad[at - 1], pad[at + 1]), (Id::Key("CMAC_DS_TRIGGER_STRENGTH"), rumble));
        }
        for (id, key) in [(pull, "CMAC_DS_TRIGGER_PULL"), (rumble, "CMAC_DS_TRIGGER_RUMBLE")] {
            assert_eq!(options(id, &c), (vec![t("launcher.value.off").to_owned(), t("launcher.value.on").to_owned()], 1), "{key}");
            assert_eq!(default_of(id, &defaults(&c)), 1, "{key}");
            let mut changed = c.clone();
            set(id, 0, &mut changed);
            assert!(changed.extra.contains(&format!("{key}=0")), "{key}: {}", changed.extra);
            assert_eq!(options(id, &changed).1, 0, "{key}");
            set(id, 1, &mut changed);
            assert!(!changed.extra.contains(key), "{key}: {}", changed.extra);
            // Its name is in the catalog, as F1's row of the same words.
            assert!(!label(id).starts_with("look.start."), "{key}");
        }
        // Trigger rumble's other style, typed by hand, is still On.
        let wall = Choices { extra: "CMAC_DS_TRIGGER_RUMBLE=wall".into(), ..c.clone() };
        assert_eq!(options(rumble, &wall).1, 1);
    }

    /// The varied weather row: beside the weather fix where cmac plays, on no card where
    /// Mudskipper does; High until chosen, and each other strength, or Off, types its own
    /// word, which High takes away again.
    #[test]
    fn the_varied_weather_row_is_cmacs_and_high_until_chosen() {
        let id = Id::Key("CMAC_VARIED_WEATHER");
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(entries(&c, false).iter().all(|e| e.id != id), "{maker:?}: a row where Mudskipper plays");
            if maker != Maker::Amd {
                assert_eq!(entries(&c, true).iter().filter(|e| e.group == Group::Game && e.id == id).count(), 1, "{maker:?}");
            }
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!((options(id, &c).0.len(), options(id, &c).1, default_of(id, &defaults(&c))), (5, 3, 3));
        assert!(!c.extra.contains("CMAC_VARIED_WEATHER") && !defaults(&c).extra.contains("CMAC_VARIED_WEATHER"));
        let mut changed = c.clone();
        for (i, word) in [(0, "off"), (1, "low"), (2, "medium"), (4, "extreme")] {
            set(id, i, &mut changed);
            assert!(changed.extra.contains(&format!("CMAC_VARIED_WEATHER={word}")), "{}", changed.extra);
            assert_eq!(options(id, &changed).1, i);
        }
        set(id, 3, &mut changed);
        assert!(!changed.extra.contains("CMAC_VARIED_WEATHER"), "{}", changed.extra);
        // Its names are texts, not keys.
        assert_ne!(label(id), "setting.varied_weather.label");
        assert!(options(id, &c).0.iter().all(|v| !v.contains('.')), "{:?}", options(id, &c).0);
    }

    /// 2026-12-30: the texture detail from two down to two up with Default in the middle, which is
    /// no switch at all; every other value reaches the engine as its switch and shows where it was
    /// set, and one kept by an older launcher shows where it did.
    #[test]
    fn the_texture_detail_goes_from_two_down_to_two_up_around_the_default() {
        const KEY: &str = "CMAC_TEXTURE_DETAIL";
        let id = Id::Key(KEY);
        let home = tempfile::tempdir().unwrap();
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let row = ["\u{2212}2", "\u{2212}1", t("menu.value.default"), "+1", "+2"];
        assert_eq!(options(id, &c), (row.map(str::to_owned).to_vec(), 2));
        assert_eq!(default_of(id, &defaults(&c)), 2);
        for (n, value) in [Some("2"), Some("1"), None, Some("up1"), Some("up2")].into_iter().enumerate() {
            let mut changed = c.clone();
            set(id, n, &mut changed);
            assert_eq!(profiles::extra(&changed, KEY), value);
            assert_eq!(options(id, &changed).1, n);
            let (env, line) = launcher::cmac::started(&changed, home.path());
            assert_eq!(env.get(KEY).map(String::as_str), value, "handed to the engine");
            assert!(line.contains(&format!(" texture_detail={}", value.unwrap_or("default"))), "{line}");
        }
        for (kept, at) in [("0", 2), ("1", 1), ("2", 0)] {
            assert_eq!(options(id, &Choices { extra: format!("{KEY}={kept}"), ..c.clone() }).1, at, "{kept}");
        }
    }

    /// The rows beside ray tracing quality: cmac's alone, each once, not set (off, or the
    /// source's default) until chosen, each value typing its own switch and the first
    /// taking it away again; the source's warning about the finer probes is in that row's
    /// help.
    #[test]
    fn the_other_ray_tracing_rows_are_cmacs_and_not_set_until_chosen() {
        for (key, values, word) in [
            ("CMAC_RT_GI_ULTRA", &["1"][..], "Global illumination to ultra"),
            ("CMAC_RT_EXPERIMENTAL", &["1"], "costs frame rate"),
            ("CMAC_RT_Q3_PROBES", &["16", "8"], "32 is the usual choice"),
            ("CMAC_RT_PROBE_ATLAS_32", &["1"], "breaks mirror reflections indoors"),
            ("CMAC_RR_DENOISER", &["light", "raw"], "only while Crisp reflections is off"),
            ("CMAC_RT_GI_ULTRA_HOLD", &["1"], "Off: ultra stays ultra"),
        ] {
            let id = Id::Key(key);
            let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            assert!(entries(&c, false).iter().all(|e| e.id != id), "{key}: a row where Mudskipper plays");
            let all = entries(&c, true);
            assert_eq!(all.iter().filter(|e| e.group == Group::Quality && e.id == id).count(), 1, "{key}: once in Quality");
            assert_eq!((options(id, &c).0.len(), options(id, &c).1), (values.len() + 1, 0), "{key}");
            assert_eq!(default_of(id, &defaults(&c)), 0, "{key}");
            assert!(!c.extra.contains(key) && !defaults(&c).extra.contains(key), "{key}: typed by itself");
            let mut changed = c.clone();
            for (k, value) in values.iter().enumerate() {
                set(id, k + 1, &mut changed);
                assert!(changed.extra.split_whitespace().any(|w| w == format!("{key}={value}")), "{key}: {}", changed.extra);
                assert_eq!(options(id, &changed).1, k + 1, "{key}={value}");
            }
            set(id, 0, &mut changed);
            assert!(!changed.extra.contains(key), "{key}: {}", changed.extra);
            assert!(!label(id).starts_with("look.start."), "{key} has no name: {}", label(id));
            assert!(help(id).contains(word), "{key}: {}", help(id));
        }
    }

    /// The ray tracing quality row: among Quality where cmac plays, on no card where Mudskipper
    /// does; Crisp by default, the CMAC profile's; a chosen value types its `CMAC_RT_QUALITY`,
    /// which Off takes away again. Its help says what it does and what it costs.
    #[test]
    fn the_ray_tracing_quality_row_is_cmacs_and_crisp_by_default() {
        let id = Id::Key("CMAC_RT_QUALITY");
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(entries(&c, false).iter().all(|e| e.id != id), "{maker:?}: a row where Mudskipper plays");
            if maker == Maker::Amd {
                continue;
            }
            let quality: Vec<Id> = entries(&c, true).iter().filter(|e| e.group == Group::Quality).map(|e| e.id).collect();
            assert_eq!(quality.iter().filter(|e| **e == id).count(), 1, "{maker:?}: once");
            assert!(quality.contains(&Id::Key("CMAC_HEAT_HAZE")), "{maker:?}: among cmac's Quality rows");
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let shown = [t("launcher.value.off"), t("menu.choice.auto"), "Crisp", "Max", "Raw", "RR"].map(str::to_owned);
        assert_eq!(options(id, &c), (shown.to_vec(), 2));
        assert_eq!(default_of(id, &defaults(&c)), 2);
        assert!(c.extra.contains("CMAC_RT_QUALITY=crisp") && defaults(&c).extra.contains("CMAC_RT_QUALITY=crisp"));
        let mut changed = c.clone();
        for (k, value) in ["auto", "crisp", "max", "raw", "rr"].into_iter().enumerate() {
            set(id, k + 1, &mut changed);
            assert!(changed.extra.contains(&format!("CMAC_RT_QUALITY={value}")), "{}", changed.extra);
            assert_eq!(options(id, &changed).1, k + 1);
        }
        set(id, 0, &mut changed);
        assert!(!changed.extra.contains("CMAC_RT_QUALITY"), "{}", changed.extra);
        assert_ne!(label(id), "look.start.rt_quality.label");
        let about = help(id);
        assert!(about.contains("farther") && about.contains("Off costs no frame rate"), "{about}");
    }

    /// 2026-12-26: Off on the left and On on the right. Every setting there is, on each maker's card, with DLSS 5's rows and without:
    /// where it has Off, Off is first; where it has On beside it, On is last (but Reflex's boost
    /// and such, which are more than On). What is chosen and the default are the same values as
    /// in the row's own list, and each value picked is the one that is then shown.
    #[test]
    fn off_is_on_the_left_and_on_on_the_right_for_every_setting() {
        let (off, on) = (t("launcher.value.off"), t("launcher.value.on"));
        let mut switches = 0;
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            for neural in [0, 1] {
                let c = Choices { neural, ..Choices::default().for_maker(maker) };
                let d = defaults(&c);
                for e in entries(&c, true).into_iter().filter(|e| has_value(e.id)) {
                    let (shown, at) = options(e.id, &c);
                    let place = |word: &str| shown.iter().position(|v| v == word);
                    let Some(first) = place(off) else { continue };
                    assert_eq!(first, 0, "{maker:?} {:?}: {shown:?}", e.id);
                    if let Some(last) = place(on) {
                        switches += 1;
                        let more = shown[last + 1..].iter().all(|v| v.starts_with(on));
                        assert!(last + 1 == shown.len() || more, "{maker:?} {:?}: {shown:?}", e.id);
                    }
                    let (own, own_at) = listed(e.id, &c);
                    assert_eq!(shown[at], own[own_at], "{maker:?} {:?}: what is chosen", e.id);
                    assert_eq!(shown[default_of(e.id, &d)], listed(e.id, &d).0[default_listed(e.id, &d)], "{maker:?} {:?}: the default", e.id);
                }
            }
        }
        assert!(switches > 60, "{switches}");
    }

    /// 2026-12-26: one heading on the Quality tab holds every row of it, in both views.
    #[test]
    fn every_ray_tracing_setting_stands_under_ray_tracing() {
        let c = Choices::default().for_maker(Maker::NvidiaRtx);
        let all = entries(&c, true);
        for id in [
            Id::Row(What::RayTracing),
            Id::Mine(Mine::BeerRr),
            Id::Ini("ray_reconstruction"),
            Id::Key(BEER),
            Id::Key("CMAC_RT_QUALITY"),
            Id::Start("full_reflections"),
            Id::Ini("global_illumination_quality"),
            Id::Ini("reflection_quality"),
            Id::Ini("rt_directional_shadows"),
            Id::Ini("rt_dynamic_shadows"),
            Id::Ini("bvh_quality"),
        ] {
            let e = all.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("{id:?}: no row"));
            assert_eq!((e.group, heading(e).1), (Group::Quality, "look.section.ray_tracing"), "{id:?}");
            assert!(custom_place(id).is_none_or(|(_, name)| name == "look.section.ray_tracing"), "{id:?}");
        }
        for e in all.iter().filter(|e| label(e.id).to_lowercase().contains("ray-traced")) {
            assert_eq!(heading(e).1, "look.section.ray_tracing", "{:?}", e.id);
        }
    }

    /// Beer RR: its one click and its row around Ray Reconstruction's on an RTX card where
    /// cmac plays, on no other; both on by default (the click since the CMAC profile has
    /// all of it, 2026-12-23), and nothing of their own typed; the row greyed with a reason
    /// until Ray Reconstruction is usable and on.
    #[test]
    fn beer_rrs_rows_stand_around_ray_reconstruction() {
        let (once, rr, row) = (Id::Mine(Mine::BeerRr), Id::Ini("ray_reconstruction"), Id::Key(BEER));
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            for cmac in [false, true] {
                let ids: Vec<Id> = entries(&c, cmac).iter().map(|e| e.id).collect();
                if maker == Maker::NvidiaRtx && cmac {
                    let at = ids.iter().position(|e| *e == rr).expect("Ray Reconstruction's row");
                    assert_eq!((ids[at - 1], ids[at + 1]), (once, row));
                } else {
                    assert!(!ids.contains(&once) && !ids.contains(&row), "{maker:?}, cmac {cmac}");
                }
            }
        }
        let c = Choices::default().for_maker(Maker::NvidiaRtx);
        let d = defaults(&c);
        for id in [once, row] {
            assert_eq!((options(id, &c).1, default_of(id, &d)), (1, 1), "{id:?}");
            assert_eq!(options(id, &c).0, vec![t("launcher.value.off"), t("launcher.value.on")]);
            for text in [label(id), help(id)] {
                assert!(!text.is_empty() && !text.starts_with("launcher.") && !text.starts_with("look."), "{text}");
            }
            assert!(help(id).chars().count() <= 130, "{}", help(id));
        }
        assert!(!c.extra.contains(BEER) && !d.extra.contains(BEER));
        RR_THERE.set(Some(true));
        // Reset on the one click alone gives the profile's own back.
        let mut again = c.clone();
        set(once, 0, &mut again);
        assert_eq!(options(once, &again).1, 0);
        set(once, default_of(once, &d), &mut again);
        assert!(more_better::beer_on(&again), "{}", again.extra);
        // Why each is greyed, one thing after the other.
        let mut off = Choices { fsr: 1, ray_tracing: true, rt_level: 2, dlss: true, ..c.clone() };
        more_better::set_ray_reconstruction_whole(&mut off, false);
        for (c, missing) in [
            (Choices { maker: Maker::Other, ..off.clone() }, "launcher.rr.needs_rtx"),
            (Choices { fsr: 0, ..off.clone() }, "launcher.rr.needs_dlss"),
            (Choices { ray_tracing: false, ..off.clone() }, "launcher.rr.needs_rt"),
            (off.clone(), "launcher.beer_rr.needs_rr"),
        ] {
            assert_eq!(beer_rr_missing(&c), Some(t(missing)));
            assert_eq!(why(row, &c).as_deref(), Some(t(missing)));
        }
        let mut on = off.clone();
        set(rr, 1, &mut on);
        assert_eq!(beer_rr_missing(&on), None);
        // On a card of 10 GB or less it stays off, and both rows say so.
        SMALL_CARD.set(Some(true));
        assert_eq!(why(row, &on).as_deref(), Some(t("launcher.beer_rr.small_card")));
        assert_eq!(why(once, &on).as_deref(), Some(t("launcher.beer_rr.small_card")));
        SMALL_CARD.set(Some(false));
        assert_eq!(why(row, &on).as_deref(), Some(t("launcher.beer_rr.on")));
        set(row, 0, &mut on);
        assert!(on.extra.contains("CMAC_RR_RAW=0"), "{}", on.extra);
        assert_eq!((options(row, &on).1, why(row, &on).as_deref()), (0, Some(t("launcher.beer_rr.off"))));
        set(row, 1, &mut on);
        assert!(!on.extra.contains(BEER), "{}", on.extra);
        // Ray Reconstruction's own lines: On's with On, Off's with Off.
        assert!(why(rr, &on).unwrap().contains("cleans up ray-traced"));
        assert!(why(rr, &off).unwrap().contains("own denoisers"));
        // The one click needs the card and the component alone.
        assert_eq!(beer_rr_once_missing(&Choices { fsr: 0, ray_tracing: false, ..off.clone() }), None);
        RR_THERE.set(Some(false));
        assert_eq!(beer_rr_once_missing(&off), Some(t("launcher.rr.needs_component")));
        assert_eq!(beer_rr_missing(&off), Some(t("launcher.rr.needs_component")));
        let mut all = off.clone();
        set(once, 1, &mut all);
        assert_eq!((options(once, &all).1, beer_rr_once_missing(&all)), (1, None), "on: it can be turned off");
        set(once, 0, &mut all);
        assert_eq!(options(once, &all).1, 0);
        assert_eq!((all.fsr, all.ray_tracing, all.extra.contains("CMAC_RR_RAW=0")), (off.fsr, off.ray_tracing, true));
        RR_THERE.set(None);
    }

    /// "Game graphics" ends with another port's five where cmac plays, each saying in a
    /// line what it sets, and has the four as before on Mudskipper's engine.
    #[test]
    fn the_graphics_row_offers_more_betters_five_where_cmac_plays() {
        let id = Id::Row(What::MediumGraphics);
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            let (names, at) = options(id, &c);
            assert_eq!((names.len(), at), (if cmac { 9 } else { 4 }, 2), "{maker:?}");
            if !cmac {
                continue;
            }
            let mut said = Vec::new();
            for n in 4..names.len() {
                let mut changed = c.clone();
                set(id, n, &mut changed);
                assert_eq!(options(id, &changed).1, n);
                assert!(names[n].ends_with("(More Better)"), "{}", names[n]);
                let line = why(id, &changed).unwrap();
                assert!(line.starts_with("More Better: ") && !said.contains(&line), "{line}");
                said.push(line);
                set(id, 2, &mut changed);
                assert_eq!((changed.graphics, changed.fsr, changed.reflex), (2, c.fsr, c.reflex));
            }
        }
    }

    /// The achievements' three options (2026-12-22): rows of cmac's Game group, on no card where
    /// Mudskipper plays (its engine shows no achievements). Not set is the engine's own: the
    /// pop-up and its sound on, the progress notes off. Each is handed to the menu's own file as
    /// F1 keeps it.
    #[test]
    fn the_achievements_rows_are_cmacs_and_as_the_engine_has_them() {
        let rows = [("achievement_popup", 1), ("achievement_sound", 1), ("achievement_notes", 0)];
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            let ids = |cmac: bool| entries(&c, cmac).iter().filter(|e| matches!(e.id, Id::Start(k) if k.starts_with("achievement"))).map(|e| (e.id, e.group)).collect::<Vec<_>>();
            assert!(ids(false).is_empty(), "{maker:?}: a row where Mudskipper plays");
            assert_eq!(ids(true), rows.map(|(k, _)| (Id::Start(k), Group::Game)), "{maker:?}");
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        for (key, usual) in rows {
            let id = Id::Start(key);
            assert_eq!(options(id, &c), (vec![t("launcher.value.off").to_owned(), t("launcher.value.on").to_owned()], usual), "{key}");
            assert_eq!(default_of(id, &defaults(&c)), usual, "{key}");
            assert!(!label(id).starts_with("launcher.") && !help(id).starts_with("achievements.") && help(id).chars().count() <= 110, "{key}");
            let mut changed = c.clone();
            for n in [1 - usual, usual] {
                set(id, n, &mut changed);
                assert_eq!(options(id, &changed).1, n, "{key}");
                assert_eq!(experimental::starts(&changed.extra), [(key, n.to_string())], "{key}");
            }
        }
    }

    /// The shader translator's row: on RTX cards where cmac plays and nowhere else; not set is
    /// Standard, nothing typed; its other value types `CMAC_SHADER_TRANSLATOR=lmb081`, which
    /// Standard takes away again.
    #[test]
    fn the_shader_translators_row_is_for_rtx_cards_and_standard_until_chosen() {
        let id = Id::Key("CMAC_SHADER_TRANSLATOR");
        for (maker, cmac, there) in [(Maker::NvidiaRtx, true, 1), (Maker::NvidiaRtx, false, 0), (Maker::Other, true, 0), (Maker::Amd, false, 0)] {
            let c = Choices { maker, ..Choices::default() };
            assert_eq!(entries(&c, cmac).iter().filter(|e| e.id == id && e.group == Group::Advanced).count(), there, "{maker:?} {cmac}");
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!((options(id, &c).1, default_of(id, &defaults(&c))), (0, 0));
        assert!(!c.extra.contains("CMAC_SHADER_TRANSLATOR"));
        let mut changed = c.clone();
        set(id, 1, &mut changed);
        assert!(changed.extra.contains("CMAC_SHADER_TRANSLATOR=lmb081"), "{}", changed.extra);
        set(id, 0, &mut changed);
        assert!(!changed.extra.contains("CMAC_SHADER_TRANSLATOR"), "{}", changed.extra);
        assert!(!label(id).starts_with("look.start."));
    }

    /// "Add to Steam" (2026-12-22, `launcher::steam`): a button in Launcher
    /// just under the desktop shortcut, on every card and engine; named
    /// from the catalog, found by "steam", with no value to change or reset.
    #[test]
    fn add_to_steam_stands_under_the_desktop_shortcut() {
        let id = Id::Mine(Mine::Steam);
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            let all = entries(&c, cmac);
            let launcher: Vec<Id> = all.iter().filter(|e| e.group == Group::Launcher).map(|e| e.id).collect();
            let at = launcher.iter().position(|e| *e == id).unwrap_or_else(|| panic!("{maker:?}: no row"));
            assert_eq!(launcher[at - 1], Id::Mine(Mine::Shortcut), "{maker:?}");
            assert!(all.iter().filter(|e| matches(&haystack(e, &c), &terms("steam"))).any(|e| e.id == id), "{maker:?}: not found by its name");
            assert!(matches!(kind(id), Kind::Button) && !has_value(id) && options(id, &c) == (Vec::<String>::new(), 0), "{maker:?}");
        }
        assert_eq!((label(id), help(id)), ("Steam library", "Adds Mudskipper to your Steam library as a non-Steam game."));
    }

    /// "Your colour" and "Interface size" (2026-12-22, `comfort`): under the
    /// theme in Launcher on every card and engine; the size steps through
    /// Automatic and the five sizes and stands on Automatic, the colour is a
    /// button with no value; both are named from the catalog.
    #[test]
    fn the_colour_and_the_size_stand_under_the_theme() {
        use mudskipper_core::i18n::english;
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            let launcher: Vec<Id> = entries(&c, cmac).iter().filter(|e| e.group == Group::Launcher).map(|e| e.id).collect();
            assert_eq!(launcher[..3], [Id::Mine(Mine::Skin), Id::Mine(Mine::Colour), Id::Mine(Mine::Size)], "{maker:?}");
            let (sizes, chosen) = options(Id::Mine(Mine::Size), &c);
            assert_eq!((sizes.len(), chosen), (launcher::comfort::SIZES.len(), 0), "{maker:?}");
            assert!(matches!(kind(Id::Mine(Mine::Size)), Kind::Step) && has_value(Id::Mine(Mine::Size)));
            assert!(matches!(kind(Id::Mine(Mine::Colour)), Kind::Button) && !has_value(Id::Mine(Mine::Colour)) && options(Id::Mine(Mine::Colour), &c).0.is_empty());
        }
        assert_eq!(english("launcher.size.label"), Some("Interface size"));
        assert_eq!(english("launcher.colour.label"), Some("Your colour"));
        for key in ["launcher.size.help", "launcher.colour.help"] {
            assert!(english(key).is_some_and(|help| help.chars().count() <= 110), "{key}");
        }
        for key in ["launcher.size.auto", "launcher.size.percent", "launcher.colour.button", "launcher.colour.ask", "launcher.colour.bad"] {
            assert!(english(key).is_some(), "{key}");
        }
    }

    /// "Earlier version" (2026-12-22, `update::history`): a button, the last
    /// of Launcher, on every card and engine where the launcher updates
    /// itself; named from the catalog, found by "version" and by "update",
    /// with no value to change or reset.
    #[test]
    fn an_earlier_version_is_the_last_of_launcher() {
        use mudskipper_core::i18n::english;
        let id = Id::Mine(Mine::Earlier);
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let (c, cmac) = with(maker);
            let all = entries(&c, cmac);
            let launcher: Vec<Id> = all.iter().filter(|e| e.group == Group::Launcher).map(|e| e.id).collect();
            assert_eq!(launcher.last() == Some(&id), launcher::update::LIVE, "{maker:?}");
            assert_eq!(launcher.iter().filter(|e| **e == id).count(), usize::from(launcher::update::LIVE), "{maker:?}");
            assert!(matches!(kind(id), Kind::Button) && !has_value(id) && options(id, &c) == (Vec::<String>::new(), 0), "{maker:?}");
        }
        let (name, about) = (english("launcher.update.earlier.label").unwrap(), english("launcher.update.earlier.help").unwrap());
        assert_eq!(name, "Earlier version");
        assert!(about.contains("update") && about.contains("saves") && about.chars().count() <= 110, "{about}");
        for key in ["button", "looking", "none", "failed", "listed", "waits"] {
            assert!(english(&format!("launcher.update.earlier.{key}")).is_some(), "{key}");
        }
    }

    /// "Adaptive Engine" and "Tune my card" (2026-12-23, the learning plan's A5): first on the
    /// page where cmac plays, the engine's switch on a Radeon card alone and on by itself there;
    /// a choice is kept only where it differs from the card's own; Reset brings the card's own
    /// back. On any other card one typed in Extra is kept and works as typed.
    #[test]
    fn the_adaptive_engine_stands_first_and_follows_the_card() {
        let adaptive = Id::Mine(Mine::Adaptive);
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(!entries(&c, false).iter().any(|e| e.group == Group::Adaptive), "{maker:?}");
            let tune = Id::Mine(Mine::TuneNow);
            let ids: Vec<Id> = entries(&c, true).iter().map(|e| e.id).filter(|id| [adaptive, tune].contains(id)).collect();
            // (Another maker's card has nothing to tune: no button that does nothing, 2026-12-24.)
            assert_eq!(ids, match maker { Maker::Amd => vec![adaptive, tune], Maker::NvidiaRtx => vec![tune], Maker::Other => vec![] }, "{maker:?}");
            let typed = Choices { extra: "CMAC_ADAPTIVE=1;CMAC_LIBRARY=1".into(), ..c.clone() };
            assert_eq!(entries(&typed, true).len(), entries(&c, true).len(), "{maker:?}");
            assert!(test_build::adaptive_on(&typed.extra, Some(maker)) && library_on(&typed), "{maker:?}: as typed");
            let own = usize::from(maker == Maker::Amd);
            assert_eq!((options(adaptive, &c).1, default_of(adaptive, &defaults(&c))), (own, own), "{maker:?}");
            assert!(has_value(adaptive) && matches!(kind(Id::Mine(Mine::TuneNow)), Kind::Button));
            let mut flipped = c.clone();
            set(adaptive, 1 - own, &mut flipped);
            assert_eq!(options(adaptive, &flipped).1, 1 - own, "{maker:?}");
            assert!(flipped.extra.contains("CMAC_ADAPTIVE="), "{maker:?}: {}", flipped.extra);
            assert_eq!(learning_usable(Id::Start("library"), &flipped), own == 0, "{maker:?}: greyed while off");
            // The search is no part of the Adaptive Engine: off by hand leaves it as it is.
            let off = Choices { extra: "CMAC_ADAPTIVE=0".into(), ..c.clone() };
            assert_eq!(learning_usable(tune, &off), maker == Maker::NvidiaRtx, "{maker:?}");
            assert_eq!(why(tune, &c) == why(tune, &off), maker == Maker::NvidiaRtx, "{maker:?}");
            set(adaptive, own, &mut flipped);
            assert_eq!(flipped.extra, c.extra, "{maker:?}");
            assert!(!label(adaptive).is_empty() && !help(adaptive).is_empty() && why(adaptive, &c).is_some());
        }
        assert_eq!(Group::ALL[0], Group::Adaptive);
        // One name for the search, here and on the Benchmark page, and what it is said to do: how
        // long it takes and for which cards. No promise of frame rate from the Adaptive Engine.
        assert_eq!(label(Id::Mine(Mine::TuneNow)), "Tune my card");
        let said = why(Id::Mine(Mine::TuneNow), &Choices { maker: Maker::NvidiaRtx, ..Choices::default() }).unwrap();
        assert!(said.contains("48 minutes") && said.contains("RTX 20, 30 and 40") && said.contains("RTX 50"), "{said}");
        let about = help(adaptive);
        assert!(about.contains("on your drive") && about.contains("size") && !about.to_lowercase().contains("fps"), "{about}");
    }

    /// The engine that plays (2026-12-26): first on the game's tab, on an RTX card alone, CMAC
    /// Native until the other one is chosen (2026-12-31).
    #[test]
    fn the_engine_is_chosen_on_rtx_cards_and_is_native_until_then() {
        let engine = Id::Mine(Mine::Engine);
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            let game: Vec<Id> = entries(&c, true).iter().filter(|e| e.group == Group::Game).map(|e| e.id).collect();
            assert_eq!(game.first() == Some(&engine), maker == Maker::NvidiaRtx, "{maker:?}");
            assert_eq!(game.contains(&engine), maker == Maker::NvidiaRtx, "{maker:?}");
        }
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!(options(engine, &c), (vec!["CMAC".to_owned(), "CMAC Native".to_owned()], 1));
        assert!(has_value(engine) && !label(engine).is_empty() && !help(engine).is_empty());
        let before = why(engine, &c);
        set(engine, 0, &mut c);
        assert!(!c.native_engine && why(engine, &c) != before);
        assert_eq!((options(engine, &c).1, default_of(engine, &defaults(&c))), (0, 1));
        super::super::reset(&mut c, Some(Group::Game)).unwrap();
        assert!(c.native_engine, "Reset brings CMAC Native back");
    }

    /// The learning rows (2026-12-23): in Advanced under their heading on a Radeon card, once
    /// each, in order; on any other card the library's size and its reset alone, under Memory; the
    /// load cache's size row became the library's; off on another card than AMD's until turned on,
    /// and Reset of Advanced takes a choice away again.
    #[test]
    fn the_learning_rows_stand_in_advanced_and_rest_off_until_tested() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(!entries(&c, false).iter().any(|e| LEARNING_ROWS.contains(&e.id)), "{maker:?}");
            let all = entries(&c, true);
            let ours: Vec<&Entry> = all.iter().filter(|e| LEARNING_ROWS.contains(&e.id)).collect();
            let shown: &[Id] = if maker == Maker::Amd { &LEARNING_ROWS } else { &LIBRARY_ROWS };
            assert_eq!(ours.iter().map(|e| e.id).collect::<Vec<_>>(), shown, "{maker:?}");
            let sub = (maker == Maker::Amd).then_some(Sub::Learning);
            assert!(ours.iter().all(|e| e.group == Group::Advanced && e.sub == sub), "{maker:?}");
            assert!(maker == Maker::Amd || ours.iter().all(|e| heading(e) == (1, "look.section.memory")), "{maker:?}");
            let off = Choices { extra: "CMAC_ADAPTIVE=0".into(), ..c.clone() };
            assert!(LIBRARY_ROWS.iter().all(|&id| learning_usable(id, &off) != (maker == Maker::Amd)), "{maker:?}");
            assert!(!all.iter().any(|e| e.id == Id::Key("CMAC_DSTORAGE_CACHE_GB")) && key_row("CMAC_DSTORAGE_CACHE_GB").is_none());
            assert!(!Sub::Learning.name().is_empty() && !Sub::ALL.contains(&Sub::Learning));
            // Off until tested: every card here (AMD until its gates, the others until a tester).
            // (AMD: a row whose gate passed rests on, its line gone from NOT_YET_ON_AMD.)
            for key in test_build::LEARNING.into_iter().filter(|k| maker != Maker::Amd || test_build::NOT_YET_ON_AMD.contains(k)) {
                let id = Id::Start(key);
                assert_eq!((options(id, &c).1, default_of(id, &defaults(&c))), (0, 0), "{maker:?}: {key}");
            }
        }
        let rtx = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let mut changed = rtx.clone();
        set(Id::Start("library"), 1, &mut changed);
        assert!(library_on(&changed) && !library_on(&rtx));
        let all_on = Choices { extra: test_build::set_adaptive("", Some(Maker::NvidiaRtx), true), ..rtx };
        assert!(test_build::LEARNING.iter().all(|k| options(Id::Start(k), &all_on).1 > 0), "the toggle on is all of it");
        let c = Choices { maker: Maker::Amd, extra: "MUD_KEEP=1".into(), ..Choices::default() };
        let mut changed = c.clone();
        set(Id::Start("const_learn"), 1, &mut changed);
        assert_eq!(options(Id::Start("const_learn"), &changed).1, 1);
        // (Advanced's Reset is Advanced's view's, where its rows show, 2026-12-24.)
        super::super::advanced_as(true);
        super::super::reset(&mut changed, Some(Group::Advanced)).unwrap();
        super::super::advanced_as(false);
        assert_eq!(options(Id::Start("const_learn"), &changed).1, 0, "{}", changed.extra);
        let found = |q: &str| entries(&c, true).iter().filter(|e| matches(&haystack(e, &c), &terms(q))).map(|e| e.id).collect::<Vec<_>>();
        assert!(found("library").contains(&Id::Start("library")) && found("tune").contains(&Id::Mine(Mine::TuneNow)) && found("trim").contains(&Id::Start("lds_auto_trim")));
    }

    /// The library's size: not set is the engine's own (40 GB with the library on, 256 off); a
    /// size an older launcher kept shows as itself, last; each listed size reads back.
    #[test]
    fn the_library_size_keeps_older_values_and_shows_its_automatic_size() {
        let id = Id::Mine(Mine::LibrarySize);
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let (shown, at) = options(id, &c);
        assert_eq!((shown.len(), at), (LIBRARY_GB.len(), 0));
        assert!(shown[0].contains("256"), "{shown:?}");
        let on = Choices { extra: test_build::set_for("", test_build::row("library").unwrap(), 0, Maker::NvidiaRtx), ..c.clone() };
        assert!(options(id, &on).0[0].contains("40"));
        let older = Choices { extra: "CMAC_DSTORAGE_CACHE_GB=4".into(), ..c.clone() };
        let (shown, at) = options(id, &older);
        assert_eq!((shown.len(), at), (LIBRARY_GB.len() + 1, LIBRARY_GB.len()));
        assert!(shown[at].contains('4'));
        let mut kept = older.clone();
        set(id, at, &mut kept);
        assert_eq!(kept.extra, older.extra, "picking the older size keeps it");
        for n in 0..LIBRARY_GB.len() {
            let mut picked = c.clone();
            set(id, n, &mut picked);
            assert_eq!(options(id, &picked).1, n);
        }
    }
}
