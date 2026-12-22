//! 2026-12-18, the launcher revamp. Every setting the Settings page shows,
//! by group, with what each can be, which is its default, what it says
//! for its value, and how a search finds it. The layout follows vodka
//! 0.7.7's Settings page (launcher/src/pages/settings.ts and settings/*,
//! skuza-oss/vodka, GPL-3.0-or-later): groups that open and close, a
//! search, the settings changed from their defaults, each with a way back.
//!
//! A setting is one of four sorts ([`Id`]): one of the window's own rows
//! ([`What`]: its values, choice and switch as before); a `NAME=value` of
//! the launcher's Extra settings, which reaches the engine as its
//! environment (`CMAC_*` where cmac plays, `MUD_*` where Mudskipper's
//! engine does); one of the title's own settings handed to cmac's
//! settings file (`ini.<key>`, [`experimental`]) or a start option handed
//! to its menu file (`start.<key>`); or the launcher's own behaviour.

use mudskipper_core::i18n::text as t;

use super::super::super::choices::{Choices, GRAPHICS, Maker, PROFILE_SCALES, RT_LEVELS};
use super::super::super::cmac::experimental::{self, Sub};
use super::super::super as launcher;
use super::super::profiles;
use super::super::{What, choose, switch_of, values};
use super::{Kind, kind_of};

/// The groups, top to bottom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in super::super) enum Group {
    Upscaling,
    Display,
    Quality,
    Game,
    Controller,
    Launcher,
    Advanced,
    Experimental,
}

impl Group {
    pub(in super::super) const ALL: [Group; 8] =
        [Group::Upscaling, Group::Display, Group::Quality, Group::Game, Group::Controller, Group::Launcher, Group::Advanced, Group::Experimental];

    /// Its name (the catalog's where it has one; the rest in English).
    pub(in super::super) fn name(self) -> &'static str {
        match self {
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

    pub(in super::super) fn bit(self) -> u16 {
        1 << self as u16
    }
}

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
    /// Shader preparation: Full, Balanced, Fast (`Choices::prepare_mode`).
    Mode,
    /// Pipelines built on demand (`Choices::lazy_pipelines`).
    Lazy,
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

// On or off, no Auto (2026-12-20, the owner: "remove auto on all the settings its either on or
// off"): not set shows as what the engine does then.
const OFF_ON: &[(&str, &str)] = &[("", "launcher.value.off"), ("1", "launcher.value.on")];
const ON_OFF: &[(&str, &str)] = &[("", "launcher.value.on"), ("0", "launcher.value.off")];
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

/// Every `NAME=value` setting. (Values and labels were the profile bar's
/// controls until 2026-12-18, `profiles.rs`; the Advanced ones are vodka
/// 0.7.7's Advanced fields by cmac's names, `process/environment.rs`.)
pub(in super::super) const KEYS: &[KeyRow] = &[
    KeyRow { key: "CMAC_VSYNC", label: "look.start.vsync.label", help: "Waits for the screen so the picture never tears.", values: OFF_ON },
    KeyRow { key: "CMAC_ULTRAWIDE", label: "Ultrawide", help: "Widens the picture for 21:9 and wider screens.", values: OFF_ON },
    KeyRow {
        key: "CMAC_TEXTURE_DETAIL",
        label: "setting.texture_quality.label",
        help: "How sharp textures are. Lower uses less video memory.",
        values: &[("", "launcher.value.full"), ("1", "\u{2212}1"), ("2", "\u{2212}2")],
    },
    // (2026-12-19: every step cmac's F1 offers, `cmac-game` `DRAW_SCALE` and
    // `DENSITY_SCALE`, as vodka 0.8.1's launcher offers its definitions' all.)
    KeyRow {
        key: "CMAC_DRAW_SCALE",
        label: "Draw distance",
        help: "How far objects and grass keep their detail. Below 100% the game also hides more small objects.",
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
    KeyRow { key: "CMAC_CROWD_DENSITY", label: "Crowd density", help: "Fewer people take load off the processor in busy areas.", values: DENSITY },
    KeyRow { key: "CMAC_TRAFFIC_DENSITY", label: "Traffic density", help: "Fewer moving and parked cars take load off the processor in busy areas.", values: DENSITY },
    KeyRow { key: "CMAC_MOTION_BLUR", label: "setting.motion_blur.label", help: "Blurs fast movement.", values: ON_OFF },
    KeyRow { key: "CMAC_DEPTH_OF_FIELD", label: "setting.depth_of_field.label", help: "Softens what is out of focus.", values: ON_OFF },
    KeyRow { key: "CMAC_AIM_VIGNETTE", label: "Aim and speed vignette", help: "Darkens the corners while you aim or drive fast.", values: ON_OFF },
    // 2026-12-19, vodka 0.8.1's Effects rows (cmac's switches since 2026-12-10).
    KeyRow { key: "CMAC_DARK_EDGES", label: "Dark screen edges", help: "Darkens the borders of the picture. If the edges look blocky with this off, turn it back on.", values: ON_OFF },
    KeyRow { key: "CMAC_HEAT_HAZE", label: "Heat haze", help: "Shimmer above hot roads and engines.", values: ON_OFF },
    // 2026-12-19, vodka 0.8.1's Overlays, Controller and Advanced switches
    // that cmac has: not set is the engine's own.
    KeyRow { key: "CMAC_HIDE_PIPELINE_BANNER", label: "Hide shader progress", help: "Hides the on-screen shader loading bar.", values: &[("", "launcher.value.off"), ("1", "launcher.value.on")] },
    KeyRow { key: "CMAC_NO_TEARING", label: "Allow tearing", help: "Lower input delay. Turn it off if the screen tears.", values: &[("", "launcher.value.on"), ("1", "launcher.value.off")] },
    KeyRow { key: "CMAC_D3D12_DRED", label: "GPU crash details", help: "Logs extra crash details for bug reports. Slightly lowers the frame rate.", values: &[("", "launcher.value.off"), ("1", "launcher.value.on")] },
    KeyRow { key: "CMAC_DUALSENSE", label: "PlayStation input", help: "DualSense reads PlayStation pads with their adaptive triggers, plugged in before or after the game starts. Choose SDL for a Switch or other pad it does not find.", values: &[("", "DualSense"), ("0", "SDL")] },
    KeyRow {
        key: "CMAC_GAME_LANGUAGE",
        label: "launcher.hub.game_language",
        help: "The game's own language, text and speech.",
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
    KeyRow { key: "CMAC_SKIP_INTRO", label: "launcher.hub.skip", help: "Goes straight to the game's menu.", values: OFF_ON },
    KeyRow { key: "MUD_SKIP_INTRO", label: "launcher.hub.skip", help: "Goes straight to the game's menu.", values: OFF_ON },
    KeyRow { key: "CMAC_WEATHER_FIX", label: "setting.weather_fix.label", help: "Try this if the weather stops changing.", values: OFF_ON },
    KeyRow {
        key: "CMAC_PROMPTS",
        label: "launcher.hub.prompts",
        help: "The button pictures the game shows.",
        values: &[("", "Your controller"), ("keys", "look.prompts.keys"), ("xbox", "Xbox"), ("playstation", "PlayStation")],
    },
    KeyRow { key: "MUD_PROMPTS", label: "launcher.hub.prompts", help: "The button pictures the game shows.", values: &[("", "Your controller"), ("playstation", "PlayStation"), ("xbox", "Xbox")] },
    KeyRow {
        key: "CMAC_DS_TRIGGER_STRENGTH",
        label: "look.start.ds_trigger_strength.label",
        help: "How hard a DualSense's triggers push back.",
        values: &[("", "look.intensity.strong"), ("medium", "look.intensity.medium"), ("weak", "look.intensity.weak"), ("off", "launcher.value.off")],
    },
    KeyRow { key: "MUD_DS_TRIGGERS", label: "look.start.ds_triggers.label", help: "A DualSense's triggers push back.", values: ON_OFF },
    KeyRow {
        key: "CMAC_DS_LIGHTBAR",
        label: "look.start.ds_lightbar.label",
        help: "The colour of a DualSense's light bar.",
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
        help: "The colour of a DualSense's light bar.",
        values: &[("", "look.lightbar.dynamic"), ("000000", LIGHTBAR[5]), ("0000ff", LIGHTBAR[0]), ("red", LIGHTBAR[1]), ("amber", LIGHTBAR[2]), ("magenta", LIGHTBAR[3]), ("white", LIGHTBAR[4])],
    },
    KeyRow { key: "CMAC_DS_HAPTICS", label: "DualSense haptics", help: "Rumble through a DualSense's own haptics.", values: ON_OFF },
    KeyRow { key: "CMAC_CRASH_DUMP", label: "launcher.hub.crash", help: "Writes a dump file when the game crashes, for a bug report.", values: ON_OFF },
    // (2026-12-19: vodka 0.8.1's presets, M to A; F1 takes each, `dlss_preset`.)
    KeyRow {
        key: "CMAC_DLSS_PRESET",
        label: "DLSS preset",
        help: "Changes how DLSS rebuilds the picture. Leave it on M if unsure.",
        values: &[("", "M"), ("L", "L"), ("K", "K"), ("J", "J"), ("E", "E"), ("D", "D"), ("C", "C"), ("B", "B"), ("A", "A")],
    },
    KeyRow { key: "CMAC_SHARPENER", label: "Sharpening filter", help: "The filter Sharpening uses.", values: &[("", "RCAS"), ("cas", "CAS"), ("nis", "NIS")] },
    KeyRow { key: "CMAC_MIP_BIAS", label: "Texture sharpness", help: "Sharper textures at a distance, at some cost to shimmer.", values: &[("", "menu.value.default"), ("auto", "Match upscaler"), ("-0.5", "\u{2212}0.5"), ("-1", "\u{2212}1")] },
    KeyRow { key: "CMAC_SUBRENDER_WORKERS", label: "Recording threads", help: "Processor threads that record the game's drawing.", values: &[("", "By processor"), ("5", "5"), ("6", "6"), ("7", "7"), ("8", "8")] },
    KeyRow { key: "CMAC_KEPT_MIPS_MB", label: "Kept texture levels", help: "Video memory kept for texture levels already loaded.", values: &[("", "By card"), ("512", "512 MB"), ("1024", "1024 MB"), ("2048", "2048 MB")] },
    KeyRow { key: "CMAC_DSTORAGE_CACHE_GB", label: "Load cache size", help: "Disk space kept for decoded game data between runs.", values: &[("2", "2 GB"), ("4", "4 GB"), ("8", "8 GB"), ("16", "16 GB"), ("", "256 GB")] },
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
    match key {
        "stream_budget" => ("Stream budget", "Video memory the game streams its world into."),
        _ => ("Card budget", "Video memory the engine counts on having."),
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
    // Upscaling and frame generation.
    if cmac {
        add(Group::Upscaling, &[Row(What::Fsr), Row(What::FsrVersion), Row(What::Sharpen), Row(What::FramegenLevel), Row(What::Cap)]);
        if rtx {
            add(Group::Upscaling, &[Row(What::Reflex), Row(What::Neural)]);
            // DLSS Ray Reconstruction (2026-12-19, vodka 0.8.1's Image
            // quality row): handed to cmac's settings.ini as F1's row.
            add(Group::Upscaling, &[Id::Ini("ray_reconstruction")]);
            // Reflex 2 Frame Warp (vodka 0.8.1's Input delay row, 2026-12-19): RTX
            // cards, greyed until Ready Check installs its runtime.
            add(Group::Upscaling, &[Id::Ini("frame_warp"), Id::Ini("frame_warp_reach")]);
        }
        // The optional components' rows (2026-12-19, the components audit),
        // greyed until Ready Check installs each: DLSS INT8 with the DLSS
        // rows, then frame generation's backend, the unlocker and XeSS's.
        if rtx {
            add(Group::Upscaling, &[Row(What::Int8), Row(What::FgBackend), Row(What::MfgUnlocker)]);
        }
        add(Group::Upscaling, &[Row(What::XessFg)]);
        // (Sharpening's filter beside its strength, as vodka 0.8.1's Image
        // quality has it; it was in Advanced.)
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
        add(Group::Display, &[Key("CMAC_VSYNC"), Key("CMAC_ULTRAWIDE"), Id::Ini("gamma")]);
        // Overlays (vodka 0.8.1's Display > Overlays, 2026-12-19): the
        // performance overlay moved here from Advanced.
        add(Group::Display, &[Row(What::PerfOverlay), Id::Ini("perf_alerts"), Key("CMAC_HIDE_PIPELINE_BANNER")]);
    }
    // Quality.
    add(Group::Quality, &[Row(What::RayTracing)]);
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
                Key("CMAC_DRAW_SCALE"),
                Key("CMAC_CROWD_DENSITY"),
                Key("CMAC_TRAFFIC_DENSITY"),
                Key("CMAC_MOTION_BLUR"),
                Key("CMAC_DEPTH_OF_FIELD"),
                Id::Ini("vignette"),
                Key("CMAC_AIM_VIGNETTE"),
                Key("CMAC_DARK_EDGES"),
                Key("CMAC_HEAT_HAZE"),
            ],
        );
    }
    // Game.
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
                Id::Ini("rain_fix"),
            ],
        );
    } else {
        add(Group::Game, &[Key("MUD_SKIP_INTRO")]);
    }
    // Controller.
    if cmac {
        add(
            Group::Controller,
            &[
                Key("CMAC_PROMPTS"),
                Key("CMAC_DUALSENSE"),
                Key("CMAC_DS_TRIGGER_STRENGTH"),
                Key("CMAC_DS_HAPTICS"),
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
    // Launcher.
    add(Group::Launcher, &[Id::Mine(Mine::Skin), Id::Mine(Mine::Minimise), Id::Mine(Mine::Remember), Row(What::ThemeTune), Id::Mine(Mine::Shortcut)]);
    // Advanced.
    if cmac {
        add(Group::Advanced, &[Id::Mine(Mine::Mode), Id::Mine(Mine::Lazy), Row(What::CompileFirst), Key("CMAC_CRASH_DUMP"), Key("CMAC_D3D12_DRED")]);
        if rtx {
            add(Group::Advanced, &[Key("CMAC_DLSS_PRESET")]);
        }
        add(Group::Advanced, &[Key("CMAC_MIP_BIAS"), Key("CMAC_SUBRENDER_WORKERS"), Key("CMAC_KEPT_MIPS_MB"), Key("CMAC_DSTORAGE_CACHE_GB"), Key("CMAC_NO_TEARING")]);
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
    // Experimental: the title's untested settings, cmac's alone.
    if cmac {
        for sub in Sub::ALL {
            all.extend(experimental::ALL.iter().filter(|f| f.sub == sub).map(|f| Entry { id: Id::Ini(f.key), group: Group::Experimental, sub: Some(sub) }));
        }
    }
    all
}

/// Its name.
pub(in super::super) fn label(id: Id) -> &'static str {
    match id {
        Id::Row(what) => super::super::lang::label(what),
        Id::Key(key) => key_row(key).map_or(key, |k| t(k.label)),
        Id::Ini(key) => experimental::field(key).map_or(key, |f| f.label),
        Id::Start(key) => start_label(key).0,
        Id::Mine(Mine::Minimise) => t("launcher.hub.minimise"),
        Id::Mine(Mine::Skin) => t("launcher.hub.theme"),
        Id::Mine(Mine::Remember) => "Remember window",
        Id::Mine(Mine::Shortcut) => "Desktop shortcut",
        Id::Mine(Mine::Mode) => t("launcher.hub.mode"),
        Id::Mine(Mine::Lazy) => t("launcher.hub.lazy"),
    }
}

/// One line of what it does, whatever its value.
pub(in super::super) fn help(id: Id) -> &'static str {
    match id {
        Id::Row(what) => super::super::lang::short(what),
        Id::Key(key) => key_row(key).map_or("", |k| k.help),
        Id::Ini(key) => experimental::field(key).map_or("", |f| f.about),
        Id::Start(key) => start_label(key).1,
        Id::Mine(Mine::Minimise) => "The launcher steps aside while you play.",
        Id::Mine(Mine::Skin) => "The launcher's colours.",
        Id::Mine(Mine::Remember) => "Opens maximised and where it was, if it was.",
        Id::Mine(Mine::Shortcut) => "Puts a shortcut to the launcher on your desktop.",
        Id::Mine(Mine::Mode) => "How much is prepared before the game starts.",
        Id::Mine(Mine::Lazy) => "Loads faster but new areas may stutter the first time.",
    }
}

/// What kind of control it has.
pub(in super::super) fn kind(id: Id) -> Kind {
    match id {
        Id::Row(what) => kind_of(what),
        Id::Mine(Mine::Shortcut) => Kind::Button,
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
        Mine::Mode | Mine::Lazy | Mine::Shortcut => 0,
    }
}

/// Its values as shown, and which is chosen; empty for a button or a box.
pub(in super::super) fn options(id: Id, c: &Choices) -> (Vec<String>, usize) {
    let off_on = || vec![t("launcher.value.off").to_owned(), t("launcher.value.on").to_owned()];
    match id {
        Id::Row(what) => match kind_of(what) {
            Kind::Step => values(what, c),
            Kind::Switch => (off_on(), usize::from(switch_of(what, &mut c.clone()).is_some_and(|b| *b))),
            _ => (Vec::new(), 0),
        },
        Id::Key(key) => {
            let Some(row) = key_row(key) else { return (Vec::new(), 0) };
            let kept = profiles::extra(c, key).unwrap_or("");
            // A value kept another way (1 for 100%, 0 for Full; presets and older files)
            // shows where the same number stands, else as not set (2026-12-20).
            let same = |v: &str| v.eq_ignore_ascii_case(kept) || (!v.is_empty() && v.parse::<f64>().ok().zip(kept.parse::<f64>().ok()).is_some_and(|(a, b)| a == b));
            let at = row.values.iter().position(|(v, _)| same(v)).or_else(|| row.values.iter().position(|(v, _)| v.is_empty())).unwrap_or(0);
            (row.values.iter().map(|(_, shown)| t(shown).to_owned()).collect(), at)
        }
        Id::Ini(key) => {
            let Some(f) = experimental::field(key) else { return (Vec::new(), 0) };
            let kept = profiles::extra(c, &format!("{}{key}", experimental::PREFIX)).unwrap_or("").to_ascii_lowercase();
            // No Auto (2026-12-20, the owner: "remove auto on all the settings"): not set
            // shows what F1 holds now ([`ini_shown`]).
            let at = f.values.iter().position(|v| *v == kept).unwrap_or_else(|| ini_shown(key));
            (f.values.iter().map(|v| (*v).to_owned()).collect(), at)
        }
        Id::Start(key) => {
            let values = experimental::STARTS.iter().find(|(k, _)| *k == key).map_or(&[][..], |(_, v)| v);
            let kept = profiles::extra(c, &format!("{}{key}", experimental::START_PREFIX)).unwrap_or("");
            let at = values.iter().position(|v| *v == kept).map_or(0, |n| n + 1);
            (std::iter::once(t("menu.value.default").to_owned()).chain(values.iter().map(|v| format!("{v} MB"))).collect(), at)
        }
        Id::Mine(Mine::Mode) => (
            vec![t("launcher.value.full").to_owned(), t("menu.choice.balanced").to_owned(), t("launcher.value.fast").to_owned()],
            usize::from(c.prepare_mode.min(2)),
        ),
        Id::Mine(Mine::Lazy) => (off_on(), usize::from(c.lazy_pipelines)),
        Id::Mine(Mine::Skin) => (super::super::skin::ALL.iter().map(|s| t(s.name).to_owned()).collect(), super::super::skin::current()),
        Id::Mine(Mine::Shortcut) => (Vec::new(), 0),
        Id::Mine(m) => (off_on(), mine_on(m)),
    }
}

/// The typed default of `key`: the CMAC profile's ([`launcher::choices::CMAC_EXTRA`]),
/// not the player's own Extra, which [`defaults`] carries for the rest.
fn typed_default(key: &str) -> Option<&'static str> {
    launcher::choices::CMAC_EXTRA
        .split("; ")
        .filter_map(|part| part.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

/// The value it has with the defaults: what "changed" and Reset compare with.
pub(in super::super) fn default_of(id: Id, defaults: &Choices) -> usize {
    match id {
        Id::Row(_) => options(id, defaults).1,
        // (The defaults' own value where they type one: the CMAC profile's, 2026-12-20.)
        Id::Ini(key) => experimental::field(key)
            .and_then(|f| {
                let v = typed_default(&format!("{}{key}", experimental::PREFIX))?;
                f.values.iter().position(|x| x.eq_ignore_ascii_case(v))
            })
            .unwrap_or_else(|| ini_shown(key)),
        Id::Key(key) if typed_default(key).is_some() => key_row(key)
            .and_then(|row| row.values.iter().position(|(v, _)| Some(*v) == typed_default(key)))
            .unwrap_or(0),
        // Not set: the engine's own, wherever it stands in the list (2026-12-20: with no
        // Auto row, 100% sits last in Draw distance and the densities; taking the first
        // value reset them to 20% and 0%, no cars or people).
        Id::Key(key) => key_row(key).and_then(|row| row.values.iter().position(|(v, _)| v.is_empty())).unwrap_or(0),
        // (The launcher's own, off.)
        _ => 0,
    }
}

/// Sets `id` to its value `n` in `c`; the launcher's own behaviours are
/// set by the caller ([`super::act`]).
pub(in super::super) fn set(id: Id, n: usize, c: &mut Choices) {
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
        Id::Key(key) => {
            let Some(row) = key_row(key) else { return };
            let value = row.values.get(n).map_or("", |(v, _)| v);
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
            // (What F1 holds already is no choice of the launcher's: not set.)
            let value = if n == ini_shown(key) { "" } else { experimental::field(key).and_then(|f| f.values.get(n)).copied().unwrap_or("") };
            profiles::set(c, &format!("{}{key}", experimental::PREFIX), value);
        }
        Id::Start(key) => {
            let values = experimental::STARTS.iter().find(|(k, _)| *k == key).map_or(&[][..], |(_, v)| v);
            let value = n.checked_sub(1).and_then(|n| values.get(n)).copied().unwrap_or("");
            profiles::set(c, &format!("{}{key}", experimental::START_PREFIX), value);
        }
        Id::Mine(Mine::Mode) => c.prepare_mode = n.min(2) as u8,
        Id::Mine(Mine::Lazy) => c.lazy_pipelines = n == 1,
        Id::Mine(_) => {}
    }
}

/// Whether it has a value to choose (not a button or a box).
pub(in super::super) fn has_value(id: Id) -> bool {
    matches!(kind(id), Kind::Step | Kind::Switch)
}

/// The words a search looks through: its name, what it does, its group
/// and its values, lowercase (vodka's `matchesTerms` over the label,
/// description and choices).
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
        Id::Key(key) => words.push_str(&format!(" {key}")),
        Id::Ini(key) | Id::Start(key) => words.push_str(&format!(" {}", key.replace('_', " "))),
        _ => {}
    }
    words.to_lowercase()
}

/// The search's words (vodka's `searchTerms`: lowercase, split on spaces,
/// each once).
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

/// What a group's header says of its values: a few of them, short.
pub(in super::super) fn summary(group: Group, c: &Choices, cmac: bool) -> String {
    let shown = |id: Id| {
        let (all, at) = options(id, c);
        all.get(at).cloned().unwrap_or_default()
    };
    let cut = |text: String| text.split(" (").next().unwrap_or("").to_owned();
    let parts: Vec<String> = match group {
        Group::Upscaling => {
            let fg = if c.framegen && c.fsr != 0 { format!("{} {}x", t("launcher.framegen.label"), c.framegen_times.clamp(2, 4)) } else { format!("{} {}", t("launcher.framegen.label"), t("launcher.value.off").to_lowercase()) };
            vec![cut(shown(Id::Row(What::Fsr))), fg, shown(Id::Row(What::Cap))]
        }
        Group::Display => {
            let window = if c.borderless { t("launcher.borderless.label").to_owned() } else { "Windowed".to_owned() };
            vec![shown(Id::Row(What::Console)), shown(Id::Row(What::Output)), window]
        }
        Group::Quality => vec![format!("{} {}", t("launcher.ray_tracing.label"), shown(Id::Row(What::RayTracing)).to_lowercase()), cut(shown(Id::Row(What::MediumGraphics)))],
        Group::Game if cmac => vec![format!("{} {}", t("launcher.hub.game_language"), shown(Id::Key("CMAC_GAME_LANGUAGE")).to_lowercase()), format!("{} {}", t("launcher.hub.skip"), shown(Id::Key("CMAC_SKIP_INTRO")).to_lowercase())],
        Group::Game => vec![format!("{} {}", t("launcher.hub.skip"), shown(Id::Key("MUD_SKIP_INTRO")).to_lowercase())],
        Group::Controller => vec![format!("{} {}", t("launcher.hub.prompts"), shown(Id::Key(if cmac { "CMAC_PROMPTS" } else { "MUD_PROMPTS" })).to_lowercase())],
        Group::Launcher => vec![shown(Id::Mine(Mine::Skin)), if mine_on(Mine::Minimise) == 1 { "Minimises while playing".to_owned() } else { "Stays open while playing".to_owned() }],
        Group::Advanced if cmac => vec![format!("{} {}", t("launcher.hub.mode"), shown(Id::Mine(Mine::Mode)).to_lowercase())],
        Group::Advanced => vec![if c.safe() { t("launcher.value.safe").to_owned() } else { t("launcher.value.fast").to_owned() }],
        Group::Experimental => {
            let set = experimental::chosen(&c.extra).iter().filter(|(k, _)| experimental::ALL.iter().any(|f| f.key == *k)).count();
            vec![if set == 0 { "All at the game's own".to_owned() } else { format!("{set} set by hand") }]
        }
    };
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  \u{b7}  ")
}

/// One line under a setting that says what its value does, and changes
/// with it: real figures where the launcher has them (the render size, the
/// video memory ray tracing takes, `memory.rs`), else what the engine
/// does. `None` where its plain help says it all.
pub(in super::super) fn why(id: Id, c: &Choices) -> Option<String> {
    let (all, at) = options(id, c);
    let _ = all;
    Some(match id {
        Id::Row(What::Fsr) => {
            if c.fsr == 0 {
                "The game's own upscaler.".to_owned()
            } else {
                let scale = PROFILE_SCALES[c.fsr.min(PROFILE_SCALES.len() - 1)];
                if scale >= 1.0 {
                    "Full resolution, with the upscaler's anti-aliasing.".to_owned()
                } else {
                    format!("Draws {:.0}% of the pixels, then upscales.", scale * scale * 100.0)
                }
            }
        }
        Id::Row(What::FramegenLevel) | Id::Row(What::Framegen) | Id::Row(What::FramegenTimes) => {
            if !(c.framegen && c.fsr != 0) {
                "Every frame shown is drawn by the game.".to_owned()
            } else {
                let n = c.framegen_times.clamp(2, 4) - 1;
                format!("{n} generated frame{} for each drawn one; adds a little delay.", if n == 1 { "" } else { "s" })
            }
        }
        Id::Row(What::Cap) => {
            let ms = c.cap.parse::<f64>().unwrap_or(0.0);
            if ms <= 0.0 {
                "No limit: the card draws as fast as it can.".to_owned()
            } else {
                let fps = 1000.0 / ms;
                if c.framegen && c.fsr != 0 {
                    let times = f64::from(c.framegen_times.clamp(2, 4));
                    format!("Shows {fps:.0} frames a second; the game draws {:.0} of them.", fps / times)
                } else {
                    format!("Holds the game at {fps:.0} frames a second.")
                }
            }
        }
        Id::Row(What::Reflex) => if c.reflex > 0 { "Shortens the delay between your input and the screen." } else { "Input delay as the game has it." }.to_owned(),
        Id::Row(What::AntiLag) => if c.antilag { "Shortens the delay between your input and the screen." } else { "Input delay as the game has it." }.to_owned(),
        Id::Row(What::Draw) => match c.draw {
            0 => "The game's own console distances: the most pop-in.",
            1 => "Trees, grass, cars and props keep their detail further out: much less pop-in.",
            _ => "The furthest detail: the least pop-in, at a cost in frame rate.",
        }
        .to_owned(),
        // (What is missing first, as the other components' rows: 2026-12-19.)
        Id::Row(What::Neural) => {
            if !launcher::cmac::neural_installed() {
                if launcher::cmac::neural_component() == "dlss-nr" {
                    "Install DLSS 5 Neural Rendering (RTX 50) in Ready Check > Components to use it."
                } else {
                    "Install DLSS 5 Neural Rendering (RTX 20/30/40) in Ready Check > Components to use it."
                }
            } else if !(c.fsr != 0 && c.uses_dlss()) {
                "Needs DLSS upscaling."
            } else if c.neural == 0 {
                "The picture as DLSS makes it."
            } else {
                "NVIDIA's DLSS 5 model redraws the picture. Costs frame rate."
            }
            .to_owned()
        }
        Id::Row(What::Sharpen) => if c.sharpen == 0 { "The upscaler's picture as it is." } else { "Sharpens the upscaled picture." }.to_owned(),
        Id::Row(What::Console) if profiles::pro_active(c) => "The PS5 Pro's higher levels on the Series X. Best with 12 GB of video memory.".to_owned(),
        Id::Row(What::Console) => if c.series_s { "Series S uses less video memory and shows less detail." } else { "Series X shows more detail and uses more video memory." }.to_owned(),
        Id::Row(What::Borderless) => if c.borderless { "Full screen without changing the screen's mode: Alt+Tab is quick." } else { "A window you can move." }.to_owned(),
        Id::Row(What::RayTracing) => {
            if !c.ray_tracing {
                "No ray tracing: the most frames.".to_owned()
            } else if c.plays_mudskipper() {
                "Ray-traced light, about 0.8 GB more video memory.".to_owned()
            } else {
                format!("{} ray-traced shadows, about 0.8 GB more video memory.", RT_LEVELS[c.rt_level.min(RT_LEVELS.len() - 1)].1)
            }
        }
        Id::Row(What::MediumGraphics) => match GRAPHICS[c.graphics.min(GRAPHICS.len() - 1)].0 {
            "console" => "The Series X's own levels.",
            "high" => "Above the Series X: more detail, heavier on the card.",
            "medium" => "Below the Series X: lighter on the card.",
            _ => "The lowest levels: the lightest on the card.",
        }
        .to_owned(),
        Id::Key("CMAC_VSYNC") if at == 2 => "Prevents tearing but can add input delay.".to_owned(),
        Id::Key("CMAC_VSYNC") if at == 1 => "Lowest delay; the picture can tear.".to_owned(),
        // Intel XeSS as the upscaler (vodka 0.8.1's, 2026-12-19): offered
        // with Ready Check's XeSS, else where to get it.
        Id::Row(What::FsrVersion) if launcher::cmac::chosen(c) => {
            if launcher::addons::installed("xess").is_none() {
                "Intel XeSS upscaling too: install Intel XeSS in Ready Check > Components."
            } else if c.xess_sr {
                "Intel XeSS upscales, on any card; the profile above sets its quality mode."
            } else {
                return None;
            }
            .to_owned()
        }
        // The optional components' rows (2026-12-19): what is missing first.
        Id::Row(What::XessFg) => {
            if launcher::addons::installed("xess").is_none() {
                "Install Intel XeSS in Ready Check > Components to use it."
            } else if c.fsr == 0 {
                "Needs an upscaler: it takes its inputs from it."
            } else if c.xess_fg == 0 {
                "Intel's frame generator is not used."
            } else {
                "Intel's frame generator in place of the one above; adds a little delay."
            }
            .to_owned()
        }
        Id::Row(What::FgBackend) => {
            if launcher::addons::installed("streamline").is_none() {
                "Install NVIDIA Streamline in Ready Check > Components to use it."
            } else if c.fg_backend == 0 {
                "CMAC paces DLSS's generated frames itself."
            } else {
                "NVIDIA Streamline presents and paces DLSS's generated frames."
            }
            .to_owned()
        }
        Id::Row(What::MfgUnlocker) => {
            if !launcher::cmac::this_card_takes_mfg_unlocker() {
                "An RTX 50 card generates up to 4x itself."
            } else if launcher::addons::installed("mfg").is_none() {
                "Install the MFG Unlocker in Ready Check > Components to use it."
            } else if c.fg_backend != 1 || launcher::addons::installed("streamline").is_none() {
                "Works only with Streamline as the frame generation backend."
            } else if c.mfg_unlocker {
                "Third-party, at your own risk: DLSS frame generation up to 4x."
            } else {
                "Third-party, at your own risk. Not loaded."
            }
            .to_owned()
        }
        Id::Row(What::Int8) => {
            if launcher::cmac::this_card_runs_dlss_g() {
                "For RTX 20 and 30 cards only."
            } else if launcher::addons::installed("dlss-int8").is_none() {
                "Install DLSS INT8 in Ready Check > Components to use it."
            } else if !(c.fsr != 0 && c.uses_dlss()) {
                "Needs DLSS upscaling."
            } else if c.int8 == 0 {
                "DLSS as NVIDIA ships it."
            } else {
                "DLSS on the community INT8 runtime: quicker on RTX 20 and 30."
            }
            .to_owned()
        }
        // DLSS Ray Reconstruction (2026-12-19): what is missing first, as
        // [`ray_reconstruction_usable`] greys it.
        Id::Ini("ray_reconstruction") => match ray_reconstruction_missing(c) {
            Some(why) => why.to_owned(),
            None if at == 2 => "DLSS cleans up ray-traced reflections, shadows and light. Costs some frame rate and video memory.".to_owned(),
            None if at == 1 => "DLSS upscales as usual; the game's own denoisers clean up ray tracing.".to_owned(),
            None => "As F1 has it (off unless turned on there).".to_owned(),
        },
        // Reflex 2 Frame Warp (2026-12-19): what is missing first.
        Id::Ini("frame_warp" | "frame_warp_reach") if launcher::addons::installed("dlss-latewarp").is_none() => {
            "Install NVIDIA Reflex 2 Frame Warp in Ready Check > Components to use it.".to_owned()
        }
        Id::Ini("frame_warp" | "frame_warp_reach") if c.framegen && c.fsr != 0 => "Pauses while frame generation is on.".to_owned(),
        Id::Mine(Mine::Mode) => ["Prepares everything before play.", "Prepares what you have played before.", "Starts quickest; new areas may stutter."][at.min(2)].to_owned(),
        _ => return None,
    })
}

/// What DLSS Ray Reconstruction lacks on `c` (2026-12-19, cmac `rr`, from
/// vodka 0.8.1): a GeForce RTX card, DLSS as the upscaler, ray tracing on
/// and Ready Check's component; `None` where it can run.
pub(in super::super) fn ray_reconstruction_missing(c: &Choices) -> Option<&'static str> {
    if c.maker != Maker::NvidiaRtx {
        Some("Needs a GeForce RTX card.")
    } else if !(c.fsr != 0 && c.uses_dlss()) {
        Some("Needs DLSS as the upscaler.")
    } else if !c.ray_tracing {
        Some("Needs ray tracing on: it cleans up ray-traced light.")
    } else if launcher::addons::installed("dlss-rr").is_none() {
        Some("Install DLSS Ray Reconstruction in Ready Check > Components to use it.")
    } else {
        None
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

#[cfg(test)]
mod tests {
    use super::*;

    fn with(maker: Maker) -> (Choices, bool) {
        let c = Choices { maker, ..Choices::default() };
        let cmac = super::super::super::super::cmac::chosen(&c);
        (c, cmac)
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
            // Every group has something on every card, but Experimental,
            // which is cmac's alone.
            for g in Group::ALL {
                let some = all.iter().any(|e| e.group == g);
                assert_eq!(some, g != Group::Experimental || cmac, "{maker:?}: {g:?}");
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
        assert!(found("CMAC_MIP_BIAS").contains(&Id::Key("CMAC_MIP_BIAS")));
        assert!(found("zzzz nothing").is_empty());
    }

    /// Every optional component's row stands on an RTX card where cmac
    /// plays, and the search finds it by the component's name (2026-12-19,
    /// the add-ons audit: the owner, "make sure I can enable DLSS5 and all
    /// the other extras").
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
}

/// Where an F1 row the launcher has no value for stands: what cmac's settings file
/// holds for `key` now, else the first value (2026-12-20: no Auto row).
fn ini_shown(key: &str) -> usize {
    let Some(f) = experimental::field(key) else { return 0 };
    if cfg!(test) {
        return 0;
    }
    // (Not in F1's file: the title's own or cmac's default, not the first value, 2026-12-20.)
    super::super::super::cmac::menu_value(key).and_then(|v| f.values.iter().position(|x| x.eq_ignore_ascii_case(&v))).unwrap_or_else(|| experimental::own_at(key))
}