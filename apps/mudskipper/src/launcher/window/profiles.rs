//! 2026-12-17. Settings shared by the two launch paths. Profiles contain
//! graphics values only. A profile can never target a path, load an
//! extension, queue save changes or inject free-form launch overrides.
use super::super::cmac;
use super::super::choices::{DRAW, RT_MEDIUM, rt_level_on};
use super::super::cmac::experimental::EFFECTS;
use super::super::{more_better, settings_file};
use super::*;
use kit::{INK, Icon, mix, with_alpha};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::result::Result::Ok;
use std::sync::atomic::AtomicBool;

pub(super) static MINIMISE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum Action {
    /// A preset, Custom or a saved profile picked on the Settings page: leaving
    /// Custom's own settings (or a saved profile's not saved) for a preset or a
    /// saved profile asks first ([`replace_box`]).
    Pick(usize),
    /// The same without asking (the first setup's own choice of a preset).
    Use(usize),
    /// The settings shown saved into the saved profile in use. (The presets
    /// are the consoles' own and are never saved over, 2026-12-24.)
    Save,
    Create,
    /// The saved profile at this place of the list, in use or not (since 2026-12-25; the one in
    /// use alone until then): another name.
    Rename(usize),
    /// Its file deleted, after a yes (2026-12-20).
    Delete(usize),
    /// Copy (2026-12-22): its settings in a second file, under a name of its own.
    Duplicate(usize),
    Import,
    Export,
    Rebuild,
    /// 2026-12-18, the Settings page's own (`settings::page_act`): a value
    /// chosen, set back to its default (one, a group's, all), the "changed"
    /// filter, the desktop shortcut.
    Choose(settings::Id, u16),
    Reset(settings::Id),
    ResetGroup(settings::Group),
    ResetAll,
    Changed,
    /// The output sizes under their setting shown or put away (2026-12-23).
    Sizes,
    /// The main settings or every setting there is (2026-12-24).
    Advanced,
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
    /// 2026-12-23, "Tune my card" beside "Adaptive Engine" ([`tune_now`]), and Settings >
    /// Advanced's two learning resets (`cmac::learning`).
    TuneNow,
    LibraryReset,
    TuneReset,
    /// 2026-12-19, the transactional Undo: puts back what the last preset or console
    /// profile changed.
    Undo,
    /// "Trim to fit" under the video memory bar.
    Trim,
    /// The shape of the output sizes shown (2026-12-22, `settings::output_sizes`).
    Shape(u8),
}

/// The presets, then Custom ([`CUSTOM`]); saved profiles follow. Since 2026-12-24
/// each preset is its console ([`preset`]). Since 2026-12-25 they are named for
/// what a player gets (Potato, Performance, Balanced, Quality, Best picture), and every setting can be changed in each of them: Custom is no choice beside
/// them any more, only what settings that are no preset's and no saved profile's are
/// called.
pub(super) const CHOICES: [&str; 6] = [
    "launcher.preset.potato",
    "launcher.preset.low",
    "launcher.preset.medium",
    "launcher.preset.high",
    "launcher.preset.ultra",
    "menu.choice.custom",
];
/// The cards each preset is for, in a few words: on its card ([`cards`]).
const ABOUT: [&str; CUSTOM] =
    ["launcher.preset.potato.for", "launcher.preset.low.for", "launcher.preset.medium.for", "launcher.preset.high.for", "launcher.preset.ultra.for"];
/// How fast each preset is and how good its picture, of five, on its card: a
/// rough order to choose by, no measurement.
const METERS: [(u8, u8); CUSTOM] = [(5, 1), (4, 2), (3, 3), (2, 4), (1, 5)];
/// The place of Custom in [`CHOICES`]: the presets are before it, the
/// saved profiles after it.
pub(super) const CUSTOM: usize = CHOICES.len() - 1;
/// The places of the presets in [`CHOICES`].
pub(super) const POTATO: usize = 0;
pub(super) const LOW: usize = 1;
pub(super) const MEDIUM: usize = 2;
pub(super) const HIGH: usize = 3;
pub(super) const ULTRA: usize = 4;

/// The PS5 Pro console profile: the Series X with these of the title's own levels, handed to cmac's
/// `settings.ini` as the Experimental group's are (`ini.<key>`). (Without the
/// `volumetrics_raymarch_resolution_unclamped` on since 2026-12-26: the game's own is off, and
/// players saw blocky bands in lamp light with it. `lmb_presets::LEFT_OUT`. And none of them below
/// the game's own since the same day: the table held people's clothes at `high` where the game has
/// `ultra`, and shaded in larger blocks (`vrs_enabled`), which the game does not.)
pub(in crate::launcher) const PRO: [(&str, &str); 44] = [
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
    ("people_texture_limit", "ultra"),
    ("people_props_texture_limit", "ultra"),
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
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_texture_limit", "medium"),
    ("map_msaa", "on"),
    ("vrs_enabled", "off"),
];

fn pro_key(key: &str) -> String {
    format!("{}{key}", cmac::experimental::PREFIX)
}

/// Whether the PS5 Pro profile is in use: the Series X where cmac plays with most of
/// [`PRO`]'s levels.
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
    row_in(&c.extra, key)
}
/// The value of `key` in `rows`, written as the Extra settings are.
fn row_in<'a>(rows: &'a str, key: &str) -> Option<&'a str> {
    rows.split([';', '\n'])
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

// The presets of 2026-12-24: each its console, with no other settings. Each starts from
// the console's own picture ([`console_base`]): every layer the launcher can put
// over the game's own levels taken off, the card's own upscaler (DLSS on an
// NVIDIA RTX card, FSR elsewhere) and its own frame generation (DLSS's or GDFG;
// never FSR's: `cmac::frame_generator`). Then:
// - Potato: every graphics setting off or at its lowest ([`potato`]) but the effects, with frame
//   generation on at 4x;
// - Low: the Series S console mode (`--console series-s`), FSR or DLSS Performance, rays at Low
//   and [`PERFORMANCE_KEYS`] (2026-12-29: it was Balanced's picture on the Series S);
// - Medium: the Series X console mode, the game's own, Balanced, rays at Medium;
// - High: the PS5 Pro console mode ([`PRO`]'s levels on the Series X), Quality;
// - Ultra: another port's "PS5 Pro" preset (`mudskipper_menu::lmb_presets`,
//   `more_better::choose`), with Quality, and since 2026-12-30 a step above the preset High in
//   every level, without frame generation ([`best_picture`]). (2026-12-26: the upscaler's mode goes
//   by the preset's name, and Balanced, Quality and Best
//   picture have Beer RR and Crisp: [`fine_reflections`].) The output, the window and the game's place are never a
//   preset's, nor since 2026-12-31 the picture's effects (`cmac::experimental::EFFECTS`).

/// The Extra settings a preset takes off: each puts something over the game's
/// own picture (a level of detail, a distance, a density, the ray
/// tracing's tuning, the DLSS model). Not set is the engine's own.
const LAYERED: [&str; 14] = [
    "CMAC_TEXTURE_DETAIL",
    "CMAC_DRAW_SCALE",
    "CMAC_CROWD_DENSITY",
    "CMAC_TRAFFIC_DENSITY",
    "CMAC_DLSS_PRESET",
    "CMAC_SHARPENER",
    "CMAC_RT_QUALITY",
    "CMAC_RT_GI_ULTRA",
    "CMAC_RT_EXPERIMENTAL",
    "CMAC_RT_Q3_PROBES",
    "CMAC_RT_PROBE_ATLAS_32",
    "CMAC_RR_DENOISER",
    "CMAC_RT_GI_ULTRA_HOLD",
    more_better::BEER,
];

/// Potato's Extra settings: the lowest of each row, but crowds and traffic at
/// 10% (none at all leaves streets and missions empty that need them).
const POTATO_KEYS: [(&str, &str); 4] =
    [("CMAC_TEXTURE_DETAIL", "2"), ("CMAC_DRAW_SCALE", "0.2"), ("CMAC_CROWD_DENSITY", "0.1"), ("CMAC_TRAFFIC_DENSITY", "0.1")];

/// Potato's levels of the game's own settings: every one of them off or at its lowest
/// (2026-12-24), but those of
/// [`POTATO_LEFT`], and since 2026-12-31 the three of the light, one level up: at Low black
/// spots come and go on walls and pillars from one frame to the next.
const POTATO_LEVELS: [(&str, &str); 72] = [
    ("ambient_lighting_quality", "medium"),
    ("global_illumination_quality", "medium"),
    ("hair_quality", "low"),
    ("lighting_quality", "medium"),
    ("particle_quality", "low"),
    ("reflection_quality", "low"),
    ("subsurface_scatter_quality", "low"),
    ("alpha_transmission", "low"),
    ("bvh_quality", "low"),
    ("damage_models_enabled", "off"),
    ("deepsurface_quality", "low"),
    ("directional_screen_space_shadow_quality", "0"),
    ("fur_display_quality", "low"),
    ("grass_lod", "0.25"),
    ("hair_gpu_memory_budget", "low"),
    ("hair_simulation_quality", "low"),
    ("object_detail_distance", "0.25"),
    ("texture_distance_all", "0.25"),
    ("texture_distance_high_mat", "0.0625"),
    ("texture_distance_medium_mat", "0.125"),
    ("texture_distance_low_mat", "0.25"),
    ("texture_distance_buildings", "0.25"),
    ("texture_distance_objects", "0.25"),
    ("texture_distance_hd_models", "0.25"),
    ("texture_distance_lone_hd", "0.25"),
    ("texture_distance_distant", "0.5"),
    ("texture_distance_far_1", "1"),
    ("texture_distance_far_2", "2"),
    ("texture_distance_far_3", "4"),
    ("texture_distance_far_4", "8"),
    ("texture_streaming_quality", "low"),
    ("particle_lighting_quality", "low"),
    ("people_texture_limit", "low"),
    ("people_props_texture_limit", "low"),
    ("pom_quality", "low"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
    ("rt_dynamic_shadows", "off"),
    ("scattering_volume_quality", "low"),
    ("shadow_alpha_shadow_quality", "low"),
    ("shadow_alpha_tinted_shadows", "off"),
    ("shadow_grass_shadows", "low"),
    ("shadow_long_shadows", "off"),
    ("shadow_particle_shadows", "off"),
    ("shadow_soft_shadows", "low"),
    ("ssro_sample_count", "1"),
    ("terrain_quality", "low"),
    ("terrain_shadow_quality", "low"),
    ("tree_quality", "low"),
    ("tree_tessellation_enabled", "off"),
    ("imposter_quality", "low"),
    ("vehicle_texture_limit", "low"),
    ("vehicle_hd_count", "0"),
    ("volumetrics_lighting_quality", "low"),
    ("volumetrics_raymarch_resolution_unclamped", "off"),
    ("water_reflection_res_x", "256"),
    ("water_reflection_res_y", "128"),
    ("water_reflection_ssr", "off"),
    ("water_reflection_quality", "low"),
    ("water_refraction_quality", "low"),
    ("water_surface_wave_sim_quality", "low"),
    ("water_tessellation_quality", "low"),
    ("weapon_texture_limit", "low"),
    ("world_height_shadow_quality", "0"),
    ("map_msaa", "off"),
    ("timecycle_quality", "low"),
    // (Their lowest is their last: the least detail on cars, the most small things left out,
    // the smallest lens flares, decorations and textures.)
    ("vehicle_lod_bias", "1"),
    ("small_cull_threshold", "4"),
    ("lens_flares_screen_res_div_exponent", "4"),
    ("decoration_texture_shift", "3"),
    ("texture_level_bias", "1"),
    // (Variable-rate shading on is the coarser picture: shaded in larger blocks.)
    ("vrs_enabled", "on"),
];

/// The game's own settings Potato leaves alone. The ten the game's own Low preset sets (sun
/// and local shadows, mirrors, tessellation, textures, volumetrics, water, decals, water
/// lighting and simulation; cmac's `PRESET_KEYS`): that preset (`graphics` Low) knows their
/// smallest sizes. And three that are no level of the picture: the asynchronous compute and
/// transfer queues (off, the same work only waits longer) and the texture upgrades a frame (how
/// fast the streamer catches up: at its least, textures stay blurry long after they are near).
#[cfg(test)]
const POTATO_LEFT: [&str; 13] = [
    "directional_shadow_quality",
    "local_shadow_quality",
    "mirror_quality",
    "tessellation",
    "texture_quality",
    "volumetrics_quality",
    "water_quality",
    "decal_quality",
    "water_lighting_quality",
    "water_simulation_quality",
    "async_compute_enabled",
    "transfer_queues_enabled",
    "texture_upgrades_a_frame",
];

/// The places of [`PROFILES`]' upscaler modes the presets use.
const QUALITY: usize = 1;
const BALANCED: usize = 2;
const ULTRA_PERFORMANCE: usize = 6;
/// The frames shown for each drawn one in Potato (2026-12-24). The card's own frame
/// generation makes them: GDFG has 4x on every card; DLSS's makes what the card
/// and its driver give (4x on an RTX 50, 2x on an RTX 40).
pub(super) const POTATO_FRAMES: u8 = 4;
const PERFORMANCE: usize = 3;
/// Performance's Ray tracing level (2026-12-29): Low of [`RT_LEVELS`], no ray-traced shadows of
/// moving things.
const LOW_RT: usize = 1;
/// What Performance has below Balanced beside its upscaler and rays (2026-12-29: the
/// two felt the same): textures a step down, the sun's shadow maps at medium (the game's own is
/// high).
const PERFORMANCE_KEYS: [(&str, &str); 2] = [("CMAC_TEXTURE_DETAIL", "1"), ("ini.directional_shadow_quality", "medium")];

/// The rows of the picture and of the engine's speed kept in Extra as F1's own (`cmac::test_build`,
/// `cmac::experimental::PLAYER`) that no profile carries, with an older launcher's sharpness. A
/// preset takes them off with the rest ([`LAYERED`]), also what was changed in F1 and followed from
/// there (2026-12-29); one of them set after it is a change of the preset ([`same_layers`]).
const START_LAYERED: [&str; 16] = [
    "start.aniso16",
    "start.texture_sharpness",
    cmac::test_build::OLD_SHARPNESS,
    "start.full_reflections",
    "start.hair_tile_shadows",
    "ini.rain_fix",
    "start.thin_scheduler",
    // (Settings' row of `thin_threads`.)
    "CMAC_THIN_THREADS",
    "start.thread_roles",
    "start.occlusion_avx512",
    "start.next_heap_ahead",
    "start.tls_direct",
    "start.job_futex",
    "start.sysdep_queue_wake",
    "start.lock_shard",
    "start.inline_compute_v2",
];

/// Whether `c` holds the same of [`START_LAYERED`] as the preset's choices `preset`, but for the
/// rows still as they are in `older` ([`List::older`]).
fn same_layers(preset: &Choices, c: &Choices, older: &str) -> bool {
    START_LAYERED.iter().all(|key| {
        let now = extra(c, key).unwrap_or("");
        now == extra(preset, key).unwrap_or("") || row_in(older, key) == Some(now)
    })
}

/// The rows of [`START_LAYERED`] in which `c` is not the preset `index`, for [`List::older`].
fn other_layers(c: &Choices, index: usize) -> String {
    let mut plain = c.clone();
    preset(&mut plain, index);
    let other = START_LAYERED.iter().filter_map(|key| {
        let now = extra(c, key).unwrap_or("");
        (now != extra(&plain, key).unwrap_or("")).then(|| format!("{key}={now}"))
    });
    other.collect::<Vec<_>>().join("; ")
}

/// What a preset takes off in Extra beside the levels a profile carries, for [`Undo`].
fn layers() -> impl Iterator<Item = &'static str> {
    LAYERED.into_iter().chain(START_LAYERED).chain(["ini.ray_reconstruction"])
}

/// What `c` holds of each of [`EFFECTS`], empty where nothing is set.
fn effects(c: &Choices) -> [String; EFFECTS.len()] {
    EFFECTS.map(|k| extra(c, k).unwrap_or("").to_owned())
}

/// Whether the effects are the player's alone in what is in use: not in a saved profile, which
/// carries some of them.
pub(super) fn effects_apart(c: &Choices) -> bool {
    LIST.with_borrow(|l| selected(l, c) <= CUSTOM)
}

thread_local! {
    /// The card a test's presets are made for: a small one or not ([`small_card`]).
    #[cfg(test)]
    static SMALL_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A card of 16 GB or more or not ([`large_card`]).
    #[cfg(test)]
    static LARGE_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this PC's card has under 10.5 GB (10,752 MB, the launcher's line for a small card).
fn small_card() -> bool {
    #[cfg(test)]
    {
        SMALL_FOR_TEST.get()
    }
    #[cfg(not(test))]
    {
        crate::launcher::pc::pc().card.as_ref().is_some_and(|&(_, _, bytes)| bytes >> 20 < 10_752)
    }
}

/// Whether this PC's card has 16 GB or more (15,000 MB: such a card reports a little under
/// 16 GiB).
fn large_card() -> bool {
    #[cfg(test)]
    {
        LARGE_FOR_TEST.get()
    }
    #[cfg(not(test))]
    {
        crate::launcher::pc::pc().card.as_ref().is_some_and(|&(_, _, bytes)| bytes >> 20 >= 15_000)
    }
}

/// The sun's shadow maps at Ultra where the card has the memory for them. (2026-12-26, shadows seen to
/// build and move while driving: the step from the first map to
/// the next, coarser one, which travels ahead of the car. At High the shadow's edge past it is
/// smeared and streaky, at Ultra it is sharp. Measured on an RTX 5070 Ti: a tenth of a
/// millisecond a frame and about 550 MB of card memory, which a full 12 GB card does not have.)
fn fine_sun_shadows(c: &mut Choices) {
    if large_card() {
        set(c, &pro_key("directional_shadow_quality"), "ultra");
    }
}

/// Best picture's levels on every card (2026-12-30), over its console's: a step above Quality. It
/// was hard to tell from it, and below it in the last four. Each is a level that F1's own High,
/// another port's High-End PC or the launcher's Detail distance has too, none above them, and none
/// of `lmb_presets::LEFT_OUT`. They cost time on the card, little of its memory. Not here, with why:
/// the levels held back for squares in the sun's shadows, coloured noise, flicker or triangles on
/// cars; and local shadows at ultra, which beside the sun's and the textures' stopped the game on
/// 2026-12-06 (`choices`).
const BEST: [(&str, &str); 31] = [
    ("lighting_quality", "ultra"),
    ("reflection_quality", "ultra"),
    ("mirror_quality", "ultra"),
    ("volumetrics_quality", "ultra"),
    ("volumetrics_lighting_quality", "high"),
    ("scattering_volume_quality", "high"),
    ("ambient_lighting_quality", "high"),
    ("timecycle_quality", "high"),
    ("ssro_sample_count", "4"),
    ("particle_quality", "ultra"),
    ("particle_lighting_quality", "ultra"),
    ("subsurface_scatter_quality", "ultra"),
    ("hair_quality", "ultra"),
    ("hair_simulation_quality", "ultra"),
    ("fur_display_quality", "ultra"),
    ("tessellation", "ultra"),
    ("pom_quality", "ultra"),
    ("decal_quality", "ultra"),
    ("terrain_quality", "high"),
    ("terrain_shadow_quality", "high"),
    ("shadow_grass_shadows", "ultra"),
    ("water_lighting_quality", "ultra"),
    ("water_simulation_quality", "ultra"),
    ("water_surface_wave_sim_quality", "ultra"),
    ("water_tessellation_quality", "ultra"),
    ("water_reflection_quality", "high"),
    ("water_refraction_quality", "high"),
    // (Quality's own, and no more: the preset's table is a level lower, or on an NVIDIA card
    // `cmac::SUN_SHADOW_FIX` is.)
    ("local_shadow_quality", "high"),
    ("shadow_soft_shadows", "high"),
    ("directional_screen_space_shadow_quality", "2"),
    ("async_compute_enabled", "on"),
];
/// Best picture's levels that fill the card's memory, from 16 GB up ([`large_card`]): sharper
/// textures and weapons, more of the hair. Under it they stay at the preset's own, a level lower
/// and no lower than Quality's.
const BEST_LARGE: [(&str, &str); 3] = [("texture_streaming_quality", "ultra"), ("weapon_texture_limit", "ultra"), ("hair_gpu_memory_budget", "ultra")];

/// Best picture's own levels on this card ([`BEST`], [`BEST_LARGE`]). A card under 10.5 GB has no
/// room for more detail in the distance: Detail distance High (its row says so) and the vehicles'
/// are for the others.
fn best_picture(c: &mut Choices) {
    let mut levels = BEST.to_vec();
    if !small_card() {
        c.draw = 1;
        levels.push(("vehicle_lod_bias", "-0.5"));
        // (Quality's, which has the ray tracing level's own. An NVIDIA card keeps low in both.)
        if c.maker != Maker::NvidiaRtx {
            levels.push(("rt_directional_shadows", "medium"));
        }
    }
    if large_card() {
        levels.extend(BEST_LARGE);
    }
    for (key, value) in levels {
        set(c, &pro_key(key), value);
    }
    fine_sun_shadows(c);
}

/// The console's own picture on this card: what every preset starts from.
fn console_base(c: &mut Choices) {
    more_better::leave(c);
    let rtx = c.maker == Maker::NvidiaRtx;
    c.series_s = false;
    c.fsr = QUALITY;
    c.fsr4 = c.fsr4_offered();
    c.dlss = rtx;
    c.xess_sr = false;
    c.sharpen = 0;
    c.neural = 0;
    c.neural_more = [0; super::super::choices::NEURAL_ROWS.len()];
    c.int8 = 0;
    c.xess_fg = 0;
    c.framegen = false;
    c.framegen_times = 2;
    // (The frame cap and the frame-generation target are the player's, as the screen's
    // VSync is: no console runs uncapped, and the in-game menu's cap is followed.)
    c.reflex = 1;
    c.antilag = true;
    // Ray tracing at High, where the card has room for it: the sun's and local lights'
    // ray-traced shadows at the console's own low on every card at Low, Medium and High
    // (`cmac::console_rays`; on an NVIDIA card always). On a card under 10.5 GB off, as the
    // launcher has it there by default (`Choices::read`) and the card's advice says
    // (`recommend`): the textures fill such a card without rays.
    let small = small_card();
    c.ray_tracing = !small;
    c.rt_level = if small { 0 } else { RT_LEVELS.len() - 1 };
    c.draw = 0;
    c.graphics = super::super::choices::CONSOLE_GRAPHICS;
    for key in LAYERED.into_iter().chain(START_LAYERED) {
        set(c, key, "");
    }
    // (The frame pacing's sync interval is no picture, the effects are the player's: they stay.)
    for f in carried().filter(|f| f.key != "sync_interval" && !cmac::experimental::is_effect(f)) {
        set(c, &pro_key(f.key), "");
    }
    more_better::set_ray_reconstruction_whole(c, false);
}

/// Potato: every graphics setting off or at its lowest but the effects, frame generation 4x.
fn potato(c: &mut Choices) {
    c.series_s = true;
    c.fsr = ULTRA_PERFORMANCE;
    c.ray_tracing = false;
    c.rt_level = 0;
    c.framegen = true;
    c.framegen_times = POTATO_FRAMES;
    c.graphics = 0;
    c.draw = 0;
    let amd = c.maker == Maker::Amd;
    for (key, value) in potato_keys(amd) {
        set(c, key, value);
    }
    for (key, value) in potato_levels(amd) {
        set(c, &pro_key(key), value);
    }
    // (An AMD card: the upscaled picture sharpened at 0.5, `CMAC_SHARPENING=0.5`; [`AMD_POTATO_LEFT`].)
    if amd {
        c.sharpen = AMD_POTATO_SHARPEN;
    }
}

/// Potato on an AMD card (2026-12-29: a better look without costing fps,
/// each part measured free on the card): the
/// textures at the Series S console's own (the full texture detail, `CMAC_TEXTURE_DETAIL`
/// not set, and the texture levels of [`AMD_POTATO_LEFT`] left to the game), variable-rate
/// shading off, the water's reflections at the game's own size (512x256), and the upscaled
/// picture sharpened at 0.5. Every other card's Potato is as before.
const AMD_POTATO_LEFT: [&str; 24] = [
    "texture_level_bias",
    "decoration_texture_shift",
    "texture_distance_all",
    "texture_distance_high_mat",
    "texture_distance_medium_mat",
    "texture_distance_low_mat",
    "texture_distance_buildings",
    "texture_distance_objects",
    "texture_distance_hd_models",
    "texture_distance_lone_hd",
    "texture_distance_distant",
    "texture_distance_far_1",
    "texture_distance_far_2",
    "texture_distance_far_3",
    "texture_distance_far_4",
    "texture_streaming_quality",
    "people_texture_limit",
    "people_props_texture_limit",
    "vehicle_texture_limit",
    "weapon_texture_limit",
    "water_reflection_res_x",
    "water_reflection_res_y",
    // (Set as [`potato_levels`] has it on AMD: off, the flights' own value, not left to the game.)
    "vrs_enabled",
    // (Not set at all on AMD: the full texture detail is the row's unset value.)
    "CMAC_TEXTURE_DETAIL",
];

/// Potato's sharpening on an AMD card (2026-12-29): 0.5, the place of `choices::SHARPEN`
/// that hands `CMAC_SHARPENING=0.5`.
const AMD_POTATO_SHARPEN: usize = 5;

/// Potato's Extra settings on the card ([`POTATO_KEYS`]; on AMD without the texture detail,
/// [`AMD_POTATO_LEFT`]).
fn potato_keys(amd: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    POTATO_KEYS.into_iter().filter(move |(k, _)| !(amd && AMD_POTATO_LEFT.contains(k)))
}

/// Potato's levels on the card ([`POTATO_LEVELS`]; on AMD without the texture and water
/// reflection sizes of [`AMD_POTATO_LEFT`], and variable-rate shading off).
fn potato_levels(amd: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
    POTATO_LEVELS.into_iter().filter_map(move |(k, v)| match (amd, k) {
        (true, "vrs_enabled") => Some((k, "off")),
        (true, _) if AMD_POTATO_LEFT.contains(&k) => None,
        _ => Some((k, v)),
    })
}

/// Ray Reconstruction with raw reflections (Beer RR, on by itself with it) where the card is quick
/// enough for it and traces rays (`recommend::ray_reconstruction_suits`), and with `crisp` the
/// ray tracing quality that traces reflections half as far again. (2026-12-26: the
/// three together took 8 to 10 frames a second from an RTX 4070 Ti at 3440x1440.)
fn fine_reflections(c: &mut Choices, crisp: bool) {
    if c.maker != Maker::NvidiaRtx || !c.ray_tracing || !crate::launcher::recommend::ray_reconstruction_suits() {
        return;
    }
    if crisp {
        more_better::set_ray_reconstruction_whole(c, true);
    } else {
        more_better::set_ray_reconstruction(c, true);
    }
}

/// The place in the graphics row of another port's "PS5 Pro".
fn ultra_graphics() -> usize {
    mudskipper_menu::lmb_presets::FIRST + mudskipper_menu::lmb_presets::ALL.iter().position(|p| p.key == "ps5_pro").unwrap_or(0)
}

/// The preset `index` of [`CHOICES`] put into `c`.
pub(super) fn preset(c: &mut Choices, index: usize) {
    console_base(c);
    match index {
        POTATO => potato(c),
        LOW => {
            c.series_s = true;
            c.fsr = PERFORMANCE;
            if c.ray_tracing {
                c.rt_level = LOW_RT;
            }
            for (key, value) in PERFORMANCE_KEYS {
                set(c, key, value);
            }
        }
        MEDIUM => {
            c.fsr = BALANCED;
            if c.ray_tracing {
                c.rt_level = rt_level_on(c.maker, RT_MEDIUM);
            }
            fine_reflections(c, false);
        }
        HIGH => {
            c.fsr = QUALITY;
            console(c, 2);
            fine_reflections(c, true);
            // Ray tracing at Medium (2026-12-24), its sun shadows the level's, not the Pro's low (`cmac::console_rays`
            // holds Low and Medium only, and not on an AMD card since 2026-12-28, where they follow
            // the level too; an NVIDIA card keeps its own low, `NVIDIA_RT_SHADOWS`).
            if c.ray_tracing {
                c.rt_level = rt_level_on(c.maker, RT_MEDIUM);
            }
            set(c, &pro_key("rt_directional_shadows"), "");
            fine_sun_shadows(c);
        }
        ULTRA => {
            more_better::choose(c, ultra_graphics());
            c.fsr = QUALITY;
            // (Frame generation off and Reflex on, as in Quality, 2026-12-30: that preset has 2x
            // and Boost.)
            (c.framegen, c.reflex) = (false, 1);
            // (A level of the launcher's goes before the preset's own: `cmac::hand_preset`.)
            best_picture(c);
        }
        // (No other: Custom is the settings as they are, [`put`].)
        _ => debug_assert!(false, "no preset {index}"),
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

/// A new profile (2026-12-21; kept 2026-12-24): each of [`levels`]' settings at the CMAC profile's level where `c` has none
/// chosen. Whether any was set.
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
        // (The levels up last, 2026-12-30, and Max FPS's values, 2026-12-19: a saved profile keeps
        // the place of each value it has.)
        "CMAC_TEXTURE_DETAIL" => &["", "0", "1", "2", "up1", "up2"],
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
                c.uses_fsr4() as _,
                (c.dlss && c.maker == Maker::NvidiaRtx) as _,
                c.framegen as _,
                c.framegen_times as _,
                c.reflex,
                c.output,
                c.sharpen,
                c.borderless as _,
                c.ray_tracing as _,
                rt_level_on(c.maker, c.rt_level),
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
        c.fsr4 = fsr4 != 0 && c.fsr4_offered();
        c.dlss = dlss != 0 && c.maker == Maker::NvidiaRtx;
        c.framegen = fg != 0;
        c.framegen_times = times as u8;
        c.reflex = reflex;
        c.output = output;
        c.sharpen = sharp;
        c.borderless = borderless != 0;
        c.ray_tracing = rt != 0;
        // (Medium in a profile saved before 2026-12-29 is High on an RTX card.)
        c.rt_level = rt_level_on(c.maker, level);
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

/// What a profile's file may hold, as [`Picture::decode`] reads it, each place with its
/// name: for the reason a refused file is given.
fn layout(experimental: &dyn Fn(&str) -> Option<(&'static str, &'static [&'static str])>) -> super::super::profile_check::Layout<'_> {
    use super::super::profile_check::{Layout, Place};
    const FIELDS: [&str; 14] = [
        "Console",
        "Upscaler mode",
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
/// What a preset or the console profile changed, as it was before: the picture's fields
/// and the PS5 Pro's levels.
struct Undo {
    picture: Picture,
    pro: Vec<String>,
    /// What [`layers`] held (2026-12-29): no profile's picture has all of them.
    layers: Vec<String>,
    /// The effects as they were, where the action changed one (2026-12-31). `None`: one changed
    /// since stays.
    effects: Option<[String; EFFECTS.len()]>,
    /// What was there before one of the graphics presets, where one was chosen
    /// (2026-12-22, `Choices::before_preset`).
    before: String,
    /// The profile in use before it ([`List::base`]).
    base: Option<String>,
    /// [`List::older`] before it.
    older: String,
    /// DLSS 5, its eight controls, DLSS INT8, XeSS and XeSS frame generation as they were, each
    /// where the action changed it: Trim to fit (2026-12-22), a preset picked (2026-12-30). They
    /// are no part of a profile's picture, whose file stays as it is. `None` where the action
    /// left it as the player has it.
    neural: Option<usize>,
    neural_more: Option<[usize; super::super::choices::NEURAL_ROWS.len()]>,
    int8: Option<usize>,
    xess_sr: Option<bool>,
    xess_fg: Option<usize>,
    /// Whether a preset still waited to be written whole ([`cmac::preset_picked`]) before what is
    /// taken back: a preset or a saved profile picked, an import, or a Reset all after this
    /// action ([`reset_all`]). `None`: nothing of these, and Undo leaves what waits alone.
    whole: Option<bool>,
}

impl Undo {
    fn capture(c: &Choices) -> Undo {
        Undo {
            picture: Picture::capture(c),
            pro: PRO.iter().map(|(k, _)| extra(c, &pro_key(k)).unwrap_or("").to_owned()).collect(),
            layers: layers().map(|k| extra(c, k).unwrap_or("").to_owned()).collect(),
            effects: Some(effects(c)),
            before: c.before_preset.clone(),
            base: None,
            older: String::new(),
            neural: None,
            neural_more: None,
            int8: None,
            xess_sr: None,
            xess_fg: None,
            whole: None,
        }
    }

    /// What Undo takes back of an action (Trim to fit, a preset or a saved profile picked):
    /// `before` it, where it made `after`.
    fn of(before: &Choices, after: &Choices) -> Undo {
        Undo {
            effects: Some(effects(before)).filter(|was| *was != effects(after)),
            neural: (after.neural != before.neural).then_some(before.neural),
            neural_more: (after.neural_more != before.neural_more).then_some(before.neural_more),
            int8: (after.int8 != before.int8).then_some(before.int8),
            xess_sr: (after.xess_sr != before.xess_sr).then_some(before.xess_sr),
            xess_fg: (after.xess_fg != before.xess_fg).then_some(before.xess_fg),
            ..Undo::capture(before)
        }
    }

    fn apply(&self, c: &mut Choices) {
        let effects = self.effects.clone().unwrap_or_else(|| effects(c));
        self.picture.apply(c);
        for (k, v) in EFFECTS.iter().zip(&effects) {
            if extra(c, k).unwrap_or("") != v {
                set(c, k, v);
            }
        }
        c.before_preset.clone_from(&self.before);
        for ((k, _), v) in PRO.iter().zip(&self.pro) {
            set(c, &pro_key(k), v);
        }
        for (k, v) in layers().zip(&self.layers) {
            if extra(c, k).unwrap_or("") != v {
                set(c, k, v);
            }
        }
        c.neural = self.neural.unwrap_or(c.neural);
        c.neural_more = self.neural_more.unwrap_or(c.neural_more);
        c.int8 = self.int8.unwrap_or(c.int8);
        c.xess_sr = self.xess_sr.unwrap_or(c.xess_sr);
        c.xess_fg = self.xess_fg.unwrap_or(c.xess_fg);
    }
}

#[derive(Default)]
struct List {
    saved: Vec<Named>,
    /// The profile in use, by [`key_at`]'s names: it stays the one in use
    /// while its settings are changed, until another is picked (2026-12-21).
    base: Option<String>,
    undo: Option<Undo>,
    /// The preset in use and the day kept with it, where a preset's settings changed after that
    /// ([`PRESETS_OF`]): asked about once where they did on this card ([`renew`]).
    renew: Option<(usize, String)>,
    /// Rows of [`START_LAYERED`] that stood beside the preset in use when a launcher before
    /// [`LAYERS_OF`] kept it (2026-12-30): it did not count them, and its player changed nothing
    /// since, so while they are as they were they are no change of the preset. Written as the
    /// Extra settings are, one not set with no value; the third line of [`BASE_FILE`]. Empty
    /// again with the next pick.
    older: String,
}

/// The presets' names in files ([`BASE_FILE`]).
const IDS: [&str; CUSTOM] = ["potato", "low", "medium", "high", "ultra"];
/// The presets' names in the files of launchers before 2026-12-24 (CMAC, Max
/// FPS, Performance, Balanced, Quality): none is a console, so a file that
/// names one is read as Custom with the settings as they are ([`refresh`]).
const OLD_IDS: [&str; 5] = ["cmac", "max_fps", "performance", "balanced", "quality"];
/// Which profile is in use, in the launcher's folder.
const BASE_FILE: &str = "profile-in-use.txt";
/// The day the presets' own settings last changed, the second line of [`BASE_FILE`] (2026-12-26):
/// a preset kept there without it was picked in an earlier launcher.
const PRESETS_OF: &str = "2026-12-31";
/// The day from which a row of [`START_LAYERED`] set beside a preset is a change of it
/// ([`same_layers`]).
const LAYERS_OF: &str = "2026-12-29";

/// The day the settings of the preset `index` last changed on a card of `maker`, one under
/// 10.5 GB or not (`small`); `None`: never since a day is kept. (A file from before holds the
/// settings themselves, so nothing changes by itself.) On 2026-12-26 Balanced's, Quality's and
/// Best picture's upscaler mode, on every card. On 2026-12-29 Performance, on every card, and
/// Balanced's rays from High to Medium: no change on an RTX card, where the two are the same
/// ([`rt_level_on`]), nor on a small card, which has none; and Potato on an AMD card
/// ([`AMD_POTATO_LEFT`]). On 2026-12-30 Best picture, on every card ([`best_picture`]). On
/// 2026-12-31 Potato's light, on every card ([`POTATO_LEVELS`]).
fn renewed(index: usize, maker: Maker, small: bool) -> Option<&'static str> {
    match index {
        POTATO => Some("2026-12-31"),
        LOW => Some("2026-12-29"),
        MEDIUM if maker != Maker::NvidiaRtx && !small => Some("2026-12-29"),
        MEDIUM | HIGH => Some("2026-12-26"),
        ULTRA => Some("2026-12-30"),
        _ => None,
    }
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

/// The profile kept as `key` by this launcher or an earlier one: an earlier
/// one's preset is Custom now ([`OLD_IDS`]).
fn base_of(l: &List, kept: &str) -> Option<String> {
    let key = kept.lines().next().unwrap_or_default().trim();
    if OLD_IDS.contains(&key) {
        return key_at(l, CUSTOM);
    }
    at_key(l, key).is_some().then(|| key.to_owned())
}

/// The preset an earlier launcher kept as the one in use, with the day it kept (days are written
/// year first: the earlier one is the lesser text; none kept is the least).
fn picked_before(kept: &str) -> Option<(usize, String)> {
    let mut lines = kept.lines().map(str::trim);
    let key = lines.next()?;
    let index = IDS.iter().position(|id| *id == key)?;
    let day = lines.next().unwrap_or_default();
    (day < PRESETS_OF).then(|| (index, day.to_owned()))
}

/// Whether the settings of the preset `index`, kept on `day`, have changed since for the choices
/// `c` on this card, and are not the ones in use already: then its player is asked ([`renew`]).
fn asks_renew(l: &List, c: &Choices, index: usize, day: &str) -> bool {
    renewed(index, c.maker, small_card()).is_some_and(|changed| day < changed) && !is_exactly(l, c, index)
}

/// The profile `index` put into `c`. Custom changes nothing: it starts from the
/// settings in use, whichever preset or profile they came from (2026-12-24).
fn put(l: &List, c: &mut Choices, index: usize) {
    match index {
        n if n < CUSTOM => preset(c, n),
        CUSTOM => {}
        n => {
            if let Some(saved) = l.saved.get(n - CUSTOM - 1) {
                saved.picture.apply(c);
            }
        }
    }
}

/// Whether `c` is the profile `index` to the letter. (From 2026-12-24 to 25 a preset's
/// upscaler, ray tracing and frame generation did not count: they alone could be changed in it.
/// Now every setting can, and each that was is said to be. A saved profile has no
/// [`START_LAYERED`]: they are no change of it.)
fn is_exactly(l: &List, c: &Choices, index: usize) -> bool {
    let mut copy = c.clone();
    put(l, &mut copy, index);
    Picture::capture(&copy) == Picture::capture(c) && (index >= CUSTOM || same_layers(&copy, c, &l.older))
}

/// Keeps which profile is in use, for the next start too.
fn keep_base(root: &Path, base: Option<&str>) {
    keep_base_with(root, base, "");
}

/// Which profile is in use could not be written: said by the window with the next choice it keeps.
pub(super) static BASE_NOT_KEPT: AtomicBool = AtomicBool::new(false);

/// [`keep_base`] with the rows of [`List::older`].
fn keep_base_with(root: &Path, base: Option<&str>, older: &str) {
    let third = if older.is_empty() { "" } else { "\n" };
    let done = match base {
        Some(base) => settings_file::write(&root.join(BASE_FILE), &format!("{base}\n{PRESETS_OF}\n{older}{third}")),
        None => fs::remove_file(root.join(BASE_FILE)),
    };
    if let Err(e) = done
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "which profile is in use could not be written");
        BASE_NOT_KEPT.store(true, Ordering::Release);
    }
}

/// Keeps what `c` is now, for Undo, before a preset or the console profile
/// changes it.
pub(super) fn keep_for_undo(c: &Choices) {
    LIST.with_borrow_mut(|l| l.undo = Some(Undo { base: l.base.clone(), older: l.older.clone(), ..Undo::capture(c) }));
}
/// For the pictures: the preset or Custom `index` in use, or a saved profile
/// named `name` with the settings `c`; with neither, none picked.
#[cfg(test)]
pub(super) fn use_for_test(index: Option<usize>, saved: Option<(&Choices, &str)>) {
    LIST.with_borrow_mut(|l| {
        l.saved.clear();
        l.base = index.and_then(|n| key_at(l, n));
        if let Some((c, name)) = saved {
            l.saved.push(Named { path: PathBuf::from("test.mudprofile"), name: name.to_owned(), picture: Picture::capture(c) });
            l.base = key_at(l, CUSTOM + 1);
        }
    });
}

/// For the pictures: one more saved profile, not the one in use.
#[cfg(test)]
pub(super) fn add_for_test(c: &Choices, name: &str) {
    LIST.with_borrow_mut(|l| l.saved.push(Named { path: PathBuf::from("test-2.mudprofile"), name: name.to_owned(), picture: Picture::capture(c) }));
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
    if !cfg!(test) {
        move_old_profiles(&h);
    }
    // (A new player's Medium, kept as the one in use: [`start_new`].)
    if NEW_PLAYER.swap(false, Ordering::AcqRel) && !h.join(BASE_FILE).exists() {
        let _ = fs::create_dir_all(&h);
        keep_base(&h, Some(IDS[MEDIUM]));
    }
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
    // (A preset saved over by an earlier launcher, `profiles\presets\*.mudprofile`, is
    // no preset's since 2026-12-24, the presets being the consoles' own: it is a saved
    // profile of its own now, [`move_old_profiles`].)
    let base = fs::read_to_string(h.join(BASE_FILE)).ok();
    LIST.with_borrow_mut(|l| {
        l.saved = saved;
        l.renew = base.as_deref().and_then(picked_before);
        l.older = base.as_deref().and_then(|b| b.lines().nth(2)).unwrap_or_default().trim().to_owned();
        l.base = base.and_then(|b| base_of(l, &b));
    });
}

/// The profile in use, and whether its settings were changed since it was
/// picked or saved. One picked stays the one in use while its settings are
/// changed (2026-12-21); with
/// none picked, the one the settings are to the letter, else Custom. (A preset an earlier
/// launcher kept is not said to be changed before [`renew`] has looked at it, 2026-12-30: what
/// differs may be the preset's own change.)
fn in_use(l: &List, c: &Choices) -> (usize, bool) {
    if let Some(index) = l.base.as_deref().and_then(|b| at_key(l, b)) {
        let waits = l.renew.as_ref().is_some_and(|(n, _)| *n == index);
        return (index, index != CUSTOM && !waits && !is_exactly(l, c, index));
    }
    let saved = (CUSTOM + 1..=CUSTOM + l.saved.len()).find(|&n| is_exactly(l, c, n));
    (saved.or_else(|| (0..CUSTOM).find(|&n| is_exactly(l, c, n))).unwrap_or(CUSTOM), false)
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

/// Which preset `c` is to the letter, for a play's log: `potato`, `low`, `medium`, `high` or
/// `ultra`, else `own`. By the launcher's own presets alone, so that any thread can ask; no name
/// of a player's own profile is ever said. (CMAC, Balanced and Performance until 2026-12-24.)
pub(in crate::launcher) fn look_word(c: &Choices) -> &'static str {
    let is = |n: usize| {
        let mut copy = c.clone();
        preset(&mut copy, n);
        Picture::capture(&copy) == Picture::capture(c) && same_layers(&copy, c, "")
    };
    (0..CUSTOM).find(|&n| is(n)).map_or("own", |n| IDS[n])
}

/// What the settings rest at while a preset or a saved profile is in use (2026-12-25): its own,
/// over this PC's defaults `d`; `None` in Custom, whose settings rest at `d`. The Settings page
/// marks what differs from it, and its Reset goes back to it.
pub(super) fn rest(c: &Choices, d: &Choices) -> Option<Choices> {
    LIST.with_borrow(|l| {
        let index = selected(l, c);
        (index != CUSTOM).then(|| {
            let mut p = d.clone();
            put(l, &mut p, index);
            p
        })
    })
}

/// What [`rest`] goes by besides the choices: the profile in use and the saved ones.
pub(super) struct Stood {
    base: Option<String>,
    older: String,
    saved: Vec<Picture>,
}

impl Stood {
    pub(super) fn now() -> Stood {
        LIST.with_borrow(|l| Stood { base: l.base.clone(), older: l.older.clone(), saved: l.saved.iter().map(|s| s.picture.clone()).collect() })
    }

    /// Whether it all is as it was.
    pub(super) fn stands(&self) -> bool {
        LIST.with_borrow(|l| self.base == l.base && self.older == l.older && self.saved.iter().eq(l.saved.iter().map(|s| &s.picture)))
    }
}

/// The preset or saved profile in use put into `c` whole, where one is (Reset all).
pub(super) fn put_back(c: &mut Choices) {
    LIST.with_borrow(|l| {
        let index = selected(l, c);
        put(l, c, index);
    });
}

/// A preset picked before its own settings changed (2026-12-26): asked once, as the launcher
/// opens, whether to take its new ones. A file keeps the settings, not the preset, so without
/// this a player would go on with the old ones and never know, or lose frames with no word if
/// they were changed for them. Kept, they are the player's own: Custom. Not while something else
/// is asked, set up or running; the next [`REFRESH`] asks then.
pub(super) fn renew(window: HWND) {
    let Some((index, day)) = LIST.with_borrow(|l| l.renew.clone()) else { return };
    let busy = BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire);
    if busy || ask::modal() || setup::open() {
        return;
    }
    let Ok(root) = home() else { return };
    let c = chosen(window);
    let Some(name) = LIST.with_borrow_mut(|l| looked_at(&root, l, &c, index, &day)) else { return };
    let take = ask::yes(window, renew_box(index, c.maker, &name));
    act(window, Action::Use(if take { index } else { CUSTOM }));
}

/// The preset `index` kept on `day`, looked at for [`renew`]: its name, where its player is to be
/// asked. Else nothing is new on this card, or its new settings are the ones in use: the player's
/// settings, changed or not, and F1's stay (2026-12-29). Only the day is kept, and what stood
/// beside the preset uncounted until now ([`List::older`]).
fn looked_at(root: &Path, l: &mut List, c: &Choices, index: usize, day: &str) -> Option<String> {
    l.renew = None;
    if asks_renew(l, c, index, day) {
        return Some(title(l, index));
    }
    if day < LAYERS_OF {
        l.older = other_layers(c, index);
    }
    keep_base_with(root, Some(IDS[index]), &l.older);
    None
}

/// The preset in use for a start of the game (`Choices::preset`): its name in files, changed
/// since or not (it is still its console), else empty.
pub(in crate::launcher) fn preset_for_start(c: &Choices) -> &'static str {
    LIST.with_borrow(|l| IDS.get(selected(l, c)).copied().unwrap_or(""))
}

/// A new player's settings (2026-12-24, `setup::new_pc`): the preset Medium, the Series X,
/// the launcher's console before the presets; kept as the one in use once the list is read
/// ([`refresh`]). The first setup's own choice comes after.
pub(super) fn start_new(c: &mut Choices) {
    preset(c, MEDIUM);
    NEW_PLAYER.store(true, Ordering::Release);
}

/// A new player's first start ([`start_new`]), until the list is first read.
static NEW_PLAYER: AtomicBool = AtomicBool::new(false);

/// The Custom settings an earlier launcher kept apart (`custom.mudprofile` in its folder) and
/// the presets it let a player save over (`profiles\presets\*.mudprofile`; 2026-12-24): each
/// moved into the profiles folder as a saved profile of its own, named after it with "(old)",
/// so that none is out of reach. Each is moved only once it is copied; one that does not read
/// stays where it is.
fn move_old_profiles(home: &Path) {
    let dir = home.join("profiles");
    let old = std::iter::once((home.join("custom.mudprofile"), Some("Custom")))
        .chain(fs::read_dir(dir.join("presets")).into_iter().flatten().flatten().map(|e| (e.path(), None)))
        .filter(|(path, _)| path.extension().is_some_and(|x| x == "mudprofile") && path.is_file());
    for (path, name) in old.collect::<Vec<_>>() {
        let Some((was, picture)) = read_profile(&path) else { continue };
        let taken: Vec<String> = fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| read_profile(&e.path()).map(|(n, _)| n)).collect();
        let of = name.unwrap_or(was.as_str());
        let free = (1..100)
            .map(|n| {
                let tail = if n == 1 { " (old)".to_owned() } else { format!(" (old {n})") };
                let head: String = of.trim().chars().take(NAME_MOST - tail.chars().count()).collect();
                format!("{}{tail}", head.trim_end())
            })
            .find(|free| !taken.iter().any(|other| other.to_lowercase() == free.to_lowercase()) && !CHOICES.iter().any(|&key| t(key).to_lowercase() == free.to_lowercase()));
        let Some(free) = free else { continue };
        if create(&dir, &free, &picture).is_ok() {
            let _ = fs::remove_file(&path);
        }
    }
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

/// How many of five, in small bars beside `label`, over the width `w`.
fn meter(ui: &mut Ui, [x, y, w]: [i32; 3], label: &str, n: u8, rgb: u32) {
    // (Shorter bars on a narrow card: the word goes first.)
    let (bar, between) = if w < 130 { (7, 2) } else { (10, 3) };
    let bars_w = 5 * bar + 4 * between;
    ui.c.text(label, [x, y, w - bars_w - 6, 16], 12, 600, kit::SUBTEXT, kit::LINE);
    for i in 0..5 {
        let at = [x + w - bars_w + i * (bar + between), y + 6, bar, 5];
        ui.c.round_argb(at, 2, if i < i32::from(n) { with_alpha(rgb, 1.0) } else { 0x24ffffff });
    }
}

/// The presets, a card each, side by side: the name, how fast and how good it is in small bars,
/// and the cards it is for. The one in use is lit, with its settings changed since or not. (None is
/// marked as the recommended one: 2026-12-26.) Returns their height.
pub(super) fn cards(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> i32 {
    const BETWEEN: i32 = 10;
    const IN: i32 = 12;
    let count = CUSTOM as i32;
    let card_w = (w - (count - 1) * BETWEEN) / count;
    let text_w = card_w - 2 * IN;
    let (now, changed) = LIST.with_borrow(|l| in_use(l, c));
    // (Every card as high as the one with the most lines; low, so that the Quick setup's twelve
    // rows fit under them.)
    let for_h = ABOUT.iter().map(|who| ui.c.text_height(t(who), text_w, 12, 400)).max().unwrap_or(0);
    let h = 5 + 20 + 1 + 15 + 15 + 4 + for_h + 5;
    if !ui.visible(y, h) {
        return h;
    }
    for n in 0..CUSTOM {
        let at = [x + n as i32 * (card_w + BETWEEN), y, card_w, h];
        let lit = n == now;
        let hover = if enabled { ui.hit(at, own(Action::Pick(n))) } else { 0.0 };
        if lit {
            ui.c.round_argb(at, kit::RADIUS, with_alpha(kit::ROSE, 0.14 + 0.05 * hover));
            ui.c.stroke_round_argb(at, kit::RADIUS, 1.5, with_alpha(kit::ROSE_BRIGHT, 0.9));
        } else {
            ui.c.round_argb(at, kit::RADIUS, mix(kit::CARD_ARGB, 0x20ffffff, hover));
            ui.c.stroke_round_argb(at, kit::RADIUS, 1.0, mix(kit::CARD_EDGE_ARGB, 0x50ffffff, hover));
        }
        let tx = at[0] + IN;
        // A tick on the one in use, a pencil once it is changed.
        // (A long name on a narrow card is a little smaller, and stands without the mark where the
        // two do not fit: the card is lit, and the line over the list says what is changed.)
        let name = t(CHOICES[n]);
        let mark = lit && ui.c.text_width(name, 14, 700) <= text_w - 22;
        let name_w = if mark { text_w - 22 } else { text_w };
        let size = if ui.c.text_width(name, 16, 700) > name_w { 14 } else { 16 };
        ui.c.text(name, [tx, y + 5, name_w, 20], size, 700, INK, kit::LINE);
        if mark {
            ui.icon(if changed { kit::Icon::Edit } else { kit::Icon::Check }, [tx + text_w - 16, y + 6, 16, 18], 13, if changed { kit::AMBER } else { kit::ROSE });
        }
        let (fast, good) = METERS[n];
        meter(ui, [tx, y + 26, text_w], "FPS", fast, kit::TEAL);
        meter(ui, [tx, y + 41, text_w], t("launcher.preset.meter.picture"), good, kit::ROSE);
        ui.c.text(t(ABOUT[n]), [tx, y + 60, text_w, for_h], 12, 400, kit::DIM, DT_WORDBREAK);
    }
    h
}

/// The height of [`tools`]' row.
pub(super) const TOOLS_H: i32 = 34;

/// Under the presets (2026-12-21, slimmer since 2026-12-25): what is in use in one line where no
/// card says it (one's own settings, a saved profile) and, amber, once it is changed (nothing for
/// a preset as it is: 2026-12-26); beside it only what can be done now: a changed preset put back as it
/// is, the changes kept as a profile (a saved one's in itself, else in a new one), and Undo while
/// a preset can be taken back. The saved profiles have a page of their own ([`page`]). Returns its
/// buttons, from the right.
pub(super) fn tools(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> Vec<Hit> {
    let (index, changed, name, undo) = LIST.with_borrow(|l| {
        let (index, changed) = in_use(l, c);
        (index, changed, title(l, index), l.undo.is_some())
    });
    let mut right = x + w;
    let mut hits = Vec::new();
    let mut button = |ui: &mut Ui, label: &'static str, action: Action, main: bool| {
        let b = if main { kit::Button::primary(t(label)) } else { kit::Button::secondary(t(label)) }.enabled(enabled).round();
        let bw = ui.button_w(&b);
        ui.button([right - bw, y, bw, TOOLS_H], &b, Hit::Own(own(action)));
        hits.push(Hit::Own(own(action)));
        right -= bw + 8;
    };
    if index > CUSTOM && changed {
        button(ui, "launcher.profile.save", Action::Save, true);
    }
    // (A changed preset too, 2026-12-24: its changes can be kept as a profile of their own,
    // the preset itself being never saved over.)
    if index == CUSTOM || changed && index < CUSTOM {
        button(ui, "launcher.hub.create", Action::Create, false);
    }
    if changed {
        // (Picked again: as it was, and Undo has the changes.)
        button(ui, if index < CUSTOM { "look.foot.reset" } else { "launcher.profile.discard" }, Action::Use(index), false);
    }
    if undo && index <= CUSTOM {
        button(ui, "launcher.preset.undo", Action::Undo, false);
    }
    let text = if changed {
        tf(if index < CUSTOM { "launcher.setup.picture.kept_changed" } else { "launcher.profile.changed" }, &[&name])
    } else if index == CUSTOM {
        t("launcher.profile.custom").to_owned()
    } else if index < CUSTOM {
        return hits;
    } else {
        tf("launcher.profile.in_use", &[&name])
    };
    let colour = if changed { kit::AMBER } else { kit::SUBTEXT };
    let room = (right - x - 12).max(0);
    // (Where the whole does not fit, the name alone: its colour and Reset say the rest.)
    let text = if ui.c.text_width(&text, 13, 600) > room { name } else { text };
    ui.c.text(&text, [x + 2, y, room, TOOLS_H], 13, 600, colour, kit::LINE);
    hits
}

/// How many profiles the player has saved.
pub(super) fn saved_count() -> usize {
    LIST.with_borrow(|l| l.saved.len())
}

/// What a saved profile holds, in a few words: its upscaler, ray tracing and frame generation.
fn holds(l: &List, c: &Choices, index: usize) -> String {
    let mut p = c.clone();
    put(l, &mut p, index);
    let word = |what: What| {
        let id = settings::Id::Row(what);
        let (all, at) = settings::catalog::options(id, &p);
        all.get(at).map(|value| format!("{}: {value}", settings::catalog::label(id)))
    };
    [What::Fsr, What::RayTracing, What::FramegenLevel].into_iter().filter_map(word).collect::<Vec<_>>().join("   \u{b7}   ")
}

/// Settings > My profiles (2026-12-25; behind a small menu
/// until then): a button for a new one, the way in and out for a file, and each saved profile
/// with what it holds and what can be done with it, in use or not. Returns its height.
pub(super) fn page(ui: &mut Ui, c: &Choices, [x, y, w]: [i32; 3], enabled: bool) -> i32 {
    const CARD_H: i32 = 64;
    const MORE_H: i32 = 46;
    let (now, changed, names) = LIST.with_borrow(|l| {
        let (now, changed) = in_use(l, c);
        let names: Vec<(String, String)> = (0..l.saved.len()).map(|n| (l.saved[n].name.clone(), holds(l, c, CUSTOM + 1 + n))).collect();
        (now, changed, names)
    });
    let mut at = y;
    let lead_h = ui.c.text_height(t("launcher.profile.lead"), w, 16, 600);
    ui.c.text(t("launcher.profile.lead"), [x, at, w, lead_h], 16, 600, INK, DT_WORDBREAK);
    at += lead_h + 14;
    if ui.visible(at, kit::BUTTON_H) {
        let mut bx = x;
        for (label, icon, action, main) in [
            ("launcher.hub.create", kit::Icon::Add, Action::Create, true),
            ("look.share.import.label", kit::Icon::Folder, Action::Import, false),
            ("look.share.export.label", kit::Icon::Page, Action::Export, false),
        ] {
            let b = if main { kit::Button::primary(t(label)) } else { kit::Button::secondary(t(label)) }.icon(icon).enabled(enabled);
            let bw = ui.button_w(&b);
            ui.button([bx, at, bw, kit::BUTTON_H], &b, Hit::Own(own(action)));
            bx += bw + 8;
        }
    }
    at += kit::BUTTON_H + 18;
    if names.is_empty() {
        ui.empty([x, at, w, 190], kit::Icon::Person, t("launcher.profile.none"), "");
        return at + 190 - y;
    }
    for (n, (name, holds)) in names.iter().enumerate() {
        let index = CUSTOM + 1 + n;
        let lit = index == now;
        let unsaved = lit && changed;
        let h = CARD_H + if unsaved { MORE_H } else { 0 };
        if ui.visible(at, h) {
            let place = [x, at, w, h];
            ui.c.round_argb(place, kit::RADIUS, if lit { with_alpha(kit::ROSE, 0.12) } else { kit::CARD_ARGB });
            ui.c.stroke_round_argb(place, kit::RADIUS, if lit { 1.5 } else { 1.0 }, if lit { with_alpha(kit::ROSE_BRIGHT, 0.85) } else { kit::CARD_EDGE_ARGB });
            let mut right = x + w - 14;
            let mut button = |ui: &mut Ui, y: i32, label: &'static str, action: Action, kind: u8| {
                let b = match kind {
                    0 => kit::Button::quiet(t(label)),
                    1 => kit::Button::secondary(t(label)),
                    _ => kit::Button::primary(t(label)),
                }
                .enabled(enabled);
                let bw = ui.button_w(&b);
                ui.button([right - bw, y, bw, TOOLS_H], &b, Hit::Own(own(action)));
                right -= bw + 6;
            };
            let by = at + (CARD_H - TOOLS_H) / 2;
            if !lit {
                button(ui, by, "launcher.profile.use", Action::Pick(index), 1);
            }
            button(ui, by, "launcher.hub.delete", Action::Delete(index), 0);
            // (Not while its changes wait to be saved, 2026-12-22: a copy is of the file.)
            if !unsaved {
                button(ui, by, "launcher.profile.copy", Action::Duplicate(index), 0);
            }
            button(ui, by, "launcher.hub.rename", Action::Rename(index), 0);
            let room = right - x - 52;
            let word = t("launcher.saves.in_use");
            let tag_w = if lit { ui.tag_w(word) + 10 } else { 0 };
            ui.icon(kit::Icon::Person, [x + 14, at, 24, CARD_H], 17, if lit { kit::ROSE } else { kit::DIM });
            let name_w = ui.c.text_width(name, 15, 700).min(room - tag_w);
            ui.c.text(name, [x + 50, at + 11, name_w + 2, 22], 15, 700, INK, kit::LINE);
            if lit {
                ui.tag(x + 50 + name_w + 10, at + 12, word, Tone::Accent);
            }
            ui.c.text(holds, [x + 50, at + 34, room, 18], 12, 400, kit::SUBTEXT, kit::LINE);
            if unsaved {
                ui.hairline(x + 14, at + CARD_H, w - 28);
                right = x + w - 14;
                let y = at + CARD_H + 6;
                let mut button = |ui: &mut Ui, label: &'static str, action: Action, main: bool| {
                    let b = if main { kit::Button::primary(t(label)) } else { kit::Button::quiet(t(label)) }.enabled(enabled);
                    let bw = ui.button_w(&b);
                    ui.button([right - bw, y, bw, TOOLS_H], &b, Hit::Own(own(action)));
                    right -= bw + 6;
                };
                button(ui, "launcher.profile.save", Action::Save, true);
                button(ui, "launcher.profile.discard", Action::Use(index), false);
                ui.c.text(t("launcher.profile.unsaved"), [x + 50, y, right - x - 56, TOOLS_H], 13, 600, kit::AMBER, kit::LINE);
            }
        }
        at += h + 10;
    }
    at - y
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

/// The saved profile at the place `index` of the list, or in words why there is none to rename,
/// copy or delete (2026-12-22): a preset and Custom are the launcher's own. Their buttons are not
/// offered; where one is asked for all the same, this is said instead of nothing.
fn saved_or_why(l: &List, index: usize) -> std::result::Result<&Named, String> {
    index
        .checked_sub(CUSTOM + 1)
        .and_then(|n| l.saved.get(n))
        .ok_or_else(|| tf("launcher.profile.built_in", &[&title(l, index), &t("launcher.hub.create")]))
}
/// The name of the profile in use once the saved profile at `gone` is
/// deleted (2026-12-22: a clear answer to "what is used now").
/// The settings stay as they are, so it is another saved profile or a
/// preset where they are one to the letter, else Custom: what [`in_use`]
/// finds with none picked.
fn title_after_delete(l: &List, c: &Choices, gone: &Path) -> String {
    let saved = (CUSTOM + 1..=CUSTOM + l.saved.len()).find(|&n| l.saved[n - CUSTOM - 1].path != gone && is_exactly(l, c, n));
    title(l, saved.or_else(|| (0..CUSTOM).find(|&n| is_exactly(l, c, n))).unwrap_or(CUSTOM))
}

/// The most characters a profile's name has: what its file reads back with
/// ([`Picture::decode`]) and the name box takes (`hub::key`).
const NAME_MOST: usize = 32;
/// The characters Windows lets no file's name hold. A profile's file has a
/// name of the launcher's own making ([`create`]), so its name is a caption
/// only; they are refused all the same (2026-12-22, for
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
    write_profile(path, name, &picture)
}

/// A profile's file written whole or not at all: the old one stays where the PC stops or the
/// disk is full.
fn write_profile(path: &Path, name: &str, picture: &Picture) -> Result<()> {
    Ok(settings_file::write(path, &picture.encode(name))?)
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

/// Delete (2026-12-22: never a silent loss, and a clear answer to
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

/// Custom's own settings, or a saved profile's not saved, left for the preset or
/// saved profile `name` (2026-12-24): its settings replace them, and they are not
/// kept. Enter and the controller start on Keep my settings.
pub(super) fn replace_box(name: &str) -> ask::Popup {
    ask::Popup::danger(tf("launcher.pop.replace.title", &[&name]))
        .text(t("launcher.pop.replace.text"))
        .yes_danger(tf("launcher.pop.replace.go", &[&name]))
        .cancel(t("launcher.pop.replace.back"))
}

/// What [`renew_box`] says of the preset `index` on a card of `maker`.
fn renew_text(index: usize, maker: Maker) -> &'static str {
    match index {
        POTATO => "launcher.pop.renew.potato",
        LOW | MEDIUM => "launcher.pop.renew.faster",
        ULTRA => "launcher.pop.renew.best",
        _ if maker == Maker::NvidiaRtx => "launcher.pop.renew.finer",
        _ => "launcher.pop.renew.sharper",
    }
}

/// The preset `index`, called `name`, has new settings ([`renew`]). Enter and the controller
/// start on Keep my settings.
pub(super) fn renew_box(index: usize, maker: Maker, name: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.pop.renew.title", &[&name]))
        .text(t(renew_text(index, maker)))
        .note(tf("launcher.pop.renew.note", &[&name]))
        .yes(t("launcher.pop.renew.go"))
        .cancel(t("launcher.pop.replace.back"))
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
    anyhow::ensure!(!path.exists(), "{} is there already", path.display());
    write_profile(&path, name, picture)?;
    Ok(path)
}

/// Whether picking the profile `n` with the settings `c` asks first ([`replace_box`]): it
/// would replace Custom's own settings, or a saved profile's changed and not saved, with
/// other settings (a preset's or a saved profile's; 2026-12-24). Custom itself keeps them.
fn asks_first(l: &List, c: &Choices, n: usize) -> bool {
    let (index, changed) = in_use(l, c);
    let own_settings = index == CUSTOM || index > CUSTOM && changed;
    n != index && n != CUSTOM && own_settings && !is_exactly(l, c, n)
}

/// Whether `a` has all of its settings written into the engine's files at the next start, over
/// what F1 changed there since (2026-12-29): a preset picked (its Reset picks it again) and Reset
/// all. Not a saved profile, nor Custom, which is the settings as they are.
fn writes_whole(a: Action) -> bool {
    matches!(a, Action::Pick(n) | Action::Use(n) if n < CUSTOM) || a == Action::ResetAll
}

/// Says for the next start whether the settings `a` puts in place are written whole
/// ([`writes_whole`]); whether something picked before it still was to be.
fn mark_whole(root: &Path, a: Action) -> bool {
    cmac::preset_picked(root, writes_whole(a))
}

/// The profile `n` picked by `a` (Pick or Use), once nothing is left to ask: its settings in `c`,
/// kept as the one in use, with what was there for Undo. A preset goes to the engine's files whole
/// at the next start (2026-12-29); a saved profile picked after it goes as it always did, and
/// Custom, which keeps the settings, leaves what waits.
fn picked(root: &Path, c: &mut Choices, a: Action, n: usize) {
    let whole = (n != CUSTOM).then(|| mark_whole(root, a));
    LIST.with_borrow_mut(|l| {
        let before = c.clone();
        put(l, c, n);
        l.undo = Some(Undo { base: l.base.clone(), older: std::mem::take(&mut l.older), whole, ..Undo::of(&before, c) });
        // (Picked now: nothing of an earlier launcher's to look at.)
        l.renew = None;
        l.base = key_at(l, n);
        keep_base(root, l.base.as_deref());
    });
}

/// Undo: what was there before the last action, in `c` and in use again. Whether there was any.
fn undone(root: &Path, c: &mut Choices) -> bool {
    let Some(undo) = LIST.with_borrow_mut(|l| l.undo.take()) else { return false };
    undo.apply(c);
    if let Some(whole) = undo.whole {
        cmac::preset_unpicked(root, whole);
    }
    keep_base_with(root, undo.base.as_deref(), &undo.older);
    LIST.with_borrow_mut(|l| (l.base, l.older) = (undo.base, undo.older));
    true
}

/// An imported profile's `picture` put into `c`, what was there kept for Undo. It is a saved
/// profile: a preset picked just before is not written whole any more (2026-12-29).
fn imported(root: &Path, c: &mut Choices, picture: &Picture) {
    keep_for_undo(c);
    let whole = mark_whole(root, Action::Import);
    LIST.with_borrow_mut(|l| {
        if let Some(undo) = &mut l.undo {
            undo.whole = Some(whole);
        }
    });
    picture.apply(c);
}

/// Reset all, once asked: written whole at the next start as a preset is. It keeps no Undo of its
/// own: the one there is, of an action before it, takes that back too (2026-12-29). What waited
/// before that action counts then, or before this Reset where a start came between.
fn reset_all(root: &Path, c: &mut Choices) -> Result<()> {
    settings::reset(c, None)?;
    let same_start = cmac::pick_untried(root);
    let whole = mark_whole(root, Action::ResetAll);
    LIST.with_borrow_mut(|l| {
        if let Some(undo) = &mut l.undo {
            undo.whole = undo.whole.filter(|_| same_start).or(Some(whole));
        }
    });
    Ok(())
}

/// What `a` does to the settings `c` and to a pick that waits, once nothing is left to ask
/// ([`perform`]): a preset or a saved profile picked, Undo, the file `read` imported, Reset all.
/// Whether anything was done.
fn settle(root: &Path, c: &mut Choices, a: Action, read: Option<&Picture>) -> Result<bool> {
    match (a, read) {
        (Action::Pick(n) | Action::Use(n), _) => picked(root, c, a, n),
        (Action::Undo, _) => return Ok(undone(root, c)),
        (Action::Import, Some(picture)) => imported(root, c, picture),
        (Action::ResetAll, _) => reset_all(root, c)?,
        _ => return Ok(false),
    }
    Ok(true)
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
        Action::Pick(n) | Action::Use(n) => {
            // Custom's own settings, or a saved profile's changed and not saved, left for a
            // preset or a saved profile: asked first, for they are not kept (2026-12-24).
            // (Custom alone keeps them as they are, [`put`].)
            let (ask_first, name) = LIST.with_borrow(|l| (asks_first(l, &c, n), title(l, n)));
            if matches!(a, Action::Pick(_)) && ask_first && !ask::yes(window, replace_box(&name)) {
                return Ok(());
            }

            settle(&root, &mut c, a, None)?;
        }
        // The settings shown saved into the saved profile in use. (A preset or Custom has no
        // file: the button is not offered for them.)
        Action::Save => {
            let picture = Picture::capture(&c);
            let Some((path, name)) = LIST.with_borrow(|l| saved_of(l, &c).map(|s| (s.path.clone(), s.name.clone()))) else { return Ok(()) };
            write_profile(&path, &name, &picture)?;
            keep_base(&root, path.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            refresh();
            ask::toast(window, Tone::Good, &tf("launcher.profile.saved", &[&name]));
            return Ok(());
        }
        Action::Trim => {
            let card = crate::launcher::pc::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20);
            let Some(trimmed) = card.and_then(|card| super::super::memory::trim(&c, card)) else { return Ok(()) };
            // (With DLSS 5, which Trim turns off first since 2026-12-22: Undo
            // gives it back too.)
            LIST.with_borrow_mut(|l| l.undo = Some(Undo { base: l.base.clone(), older: l.older.clone(), ..Undo::of(&c, &trimmed) }));
            c = trimmed;
        }
        Action::Undo => {
            if !settle(&root, &mut c, a, None)? {
                return Ok(());
            }
        }
        Action::Create => {
            // (Its name checked like a renamed one's, 2026-12-22: [`ask_name`].)
            let Some(name) = ask_name(window, save_box(), "", None) else { return Ok(()) };
            // (With the CMAC profile's levels where none is chosen, 2026-12-21: [`with_levels`];
            // kept 2026-12-24.)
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
        Action::Rename(n) => {
            let (path, was) = LIST.with_borrow(|l| saved_or_why(l, n).map(|p| (p.path.clone(), p.name.clone()))).map_err(anyhow::Error::msg)?;
            let Some(name) = ask_name(window, rename_box(&was), &was, Some(path.as_path())) else { return Ok(()) };
            if name != was {
                rename(&profiles, &path, &name)?;
                refresh();
                ask::toast(window, Tone::Good, &tf("launcher.profile.renamed", &[&was, &name]));
            }
            return Ok(());
        }
        // 2026-12-22. A saved profile a second time, under a name of its own
        // (one that is free is in the box to start from). A copy of the one in
        // use is the one in use from then on, so that it can be changed and
        // saved at once; the settings are the same, and the first stays as it
        // is.
        Action::Duplicate(n) => {
            let (path, of, was_in_use) = LIST
                .with_borrow(|l| saved_or_why(l, n).map(|p| (p.path.clone(), p.name.clone(), selected(l, &c) == n)))
                .map_err(anyhow::Error::msg)?;
            let start = LIST.with_borrow(|l| copy_name(l, &of));
            let Some(name) = ask_name(window, copy_box(&of), &start, None) else { return Ok(()) };
            let made = duplicate(&profiles, &path, &name)?;
            if was_in_use {
                keep_base(&root, made.file_name().and_then(|f| f.to_str()).map(|f| format!("saved:{f}")).as_deref());
            }
            refresh();
            let done = if was_in_use { tf("launcher.profile.copied", &[&of, &name]) } else { tf("launcher.profile.saved", &[&name]) };
            ask::toast(window, Tone::Good, &done);
            return Ok(());
        }
        Action::Delete(n) => {
            let (path, name, then, was_in_use) = LIST
                .with_borrow(|l| {
                    let now = selected(l, &c);
                    saved_or_why(l, n).map(|p| (p.path.clone(), p.name.clone(), if now == n { title_after_delete(l, &c, &p.path) } else { title(l, now) }, now == n))
                })
                .map_err(anyhow::Error::msg)?;
            if !ask::yes(window, delete_box(&name, &then)) {
                return Ok(());
            }
            delete(&profiles, &path)?;
            // (Another than the one in use: that one stays in use.)
            if !was_in_use {
                refresh();
                ask::toast(window, Tone::Good, &tf("launcher.profile.deleted", &[&name, &then]));
                return Ok(());
            }
            // The settings stay as they are: no longer a saved profile's,
            // they are a preset's where they match one, else Custom's. That one is
            // kept as the one in use (2026-12-24): with none kept, Custom's page
            // would turn into a preset's in the middle of an edit, as soon as the
            // settings came to match one.
            keep_base(&root, None);
            refresh();
            let now = LIST.with_borrow_mut(|l| {
                let now = selected(l, &c);
                l.base = key_at(l, now);
                keep_base(&root, l.base.as_deref());
                title(l, now)
            });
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
            settle(&root, &mut c, a, Some(&picture))?;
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
            settle(&root, &mut c, a, None)?;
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
        Action::Changed | Action::Sizes | Action::Advanced | Action::Shape(_) => return Ok(()),
    }
    show(window, c);
    saved(window);
    if matches!(
        a,
        Action::Choose(settings::Id::Mine(_), _) | Action::Pick(_) | Action::Use(_) | Action::Undo | Action::Trim | Action::Import | Action::ResetAll | Action::ResetGroup(_)
    ) {
        refresh_cache(window);
    }
    Ok(())
}

/// "Tune my card" (2026-12-23, the learning plan's A5 and B6): the Benchmark page's first track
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
        let get = ask::yes(window, ask::Popup::question(t("launcher.tune.go")).text(t("launcher.tune.now.needs_tool")).yes(t("launcher.tune.now.install")).no(t("launcher.pop.cancel")));
        if get {
            tool::install(window);
        }
        return;
    }
    // An RTX card: the engine's session has no knob that acts there (its translator's are AMD's
    // alone), the search on the Benchmark page does (2026-12-24).
    if settings::catalog::tuned_by_search(c) {
        switch_page(window, Page::Benchmark);
        return page_benchmark::begin_tuning(window, c);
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
        mods: None,
    };
    tracing::info!("learning: Tune my card, {minutes} min on track {}", learning::TUNE_TRACK);
    learning::forget();
    if benchmark::start(window, tuned, plan) {
        switch_page(window, Page::Benchmark);
    } else {
        ask::toast(window, Tone::Warn, t("launcher.tune.now.busy"));
    }
}

/// Settings > Launcher > Your colour: asks for the colour as hex digits, what is chosen
/// now in the box's line, until it is one or the box is left. Nothing typed gives the
/// theme's own accent back. What is wrong with what was typed stands under the line, and
/// it stays in it (`ask::ask_text`, as a profile's name is asked).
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
    use super::super::super::choices::{CONSOLE_GRAPHICS, GRAPHICS};
    use super::*;
    #[test]
    fn profiles_only_carry_graphics_fields() {
        let mut c = Choices {
            maker: Maker::NvidiaRtx,
            extra: "SECRET=test; cmac_draw_scale = 1".into(),
            ..Choices::default()
        };
        preset(&mut c, POTATO);
        assert_eq!(extra(&c, "CMAC_DRAW_SCALE"), Some("0.2"));
        assert_eq!(extra(&c, "SECRET"), Some("test"));
        assert_eq!(c.fsr, ULTRA_PERFORMANCE);
        let p = Picture::capture(&c);
        let text = p.encode("one");
        assert!(!text.contains("SECRET"));
        assert_eq!(Picture::decode(&text), Some(("one".into(), p)));
        assert!(Picture::decode(&format!("{text}exe=other\n")).is_none());
        preset(&mut c, MEDIUM);
        assert_eq!((extra(&c, "CMAC_DRAW_SCALE"), extra(&c, "CMAC_TRAFFIC_DENSITY")), (None, None));
        assert_eq!((c.fsr, extra(&c, "SECRET")), (BALANCED, Some("test")));
    }

    /// 2026-12-30: the texture detail's levels up stand after what an older saved profile can
    /// hold, so its places mean what they did; each value comes back as it was saved.
    #[test]
    fn a_saved_profile_keeps_its_texture_detail() {
        const KEY: &str = "CMAC_TEXTURE_DETAIL";
        assert_eq!(options(KEY), ["", "0", "1", "2", "up1", "up2"]);
        for value in options(KEY) {
            let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            set(&mut c, KEY, value);
            let (_, back) = Picture::decode(&Picture::capture(&c).encode("one")).unwrap();
            let mut other = Choices { maker: Maker::NvidiaRtx, extra: "CMAC_TEXTURE_DETAIL=1".into(), ..Choices::default() };
            back.apply(&mut other);
            assert_eq!(extra(&other, KEY), (!value.is_empty()).then_some(*value));
        }
        // No preset has a level up.
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for n in 0..CUSTOM {
                let mut c = Choices { maker, extra: "CMAC_TEXTURE_DETAIL=up2".into(), ..Choices::default() };
                preset(&mut c, n);
                assert!(matches!(extra(&c, KEY), None | Some("1" | "2")), "{maker:?} {n}: {}", c.extra);
            }
        }
    }

    /// Settings of a player's own over everything a preset can take off: what each
    /// preset is starts from these too.
    fn layered(maker: Maker) -> Choices {
        let mut c = Choices { maker, sharpen: 4, neural: 1, xess_sr: true, draw: 2, framegen: true, framegen_times: 3, cap: "16.667".into(), reflex: 0, antilag: false, series_s: true, ..Choices::default() };
        c.extra = "SECRET=1; ini.sync_interval=1; ini.mirror_quality=low; ini.bvh_quality=ultra; CMAC_TEXTURE_DETAIL=1; CMAC_HEAT_HAZE=0; CMAC_RT_QUALITY=max; CMAC_DLSS_PRESET=K; CMAC_VSYNC=1; start.aniso16=16; start.texture_sharpness=off; CMAC_MIP_BIAS=-1".into();
        c
    }

    /// 2026-12-24: Potato has everything off or at its lowest, Low is the Series S, Medium the
    /// Series X, High and Ultra the PS5 Pro. Each is its console and nothing else, from whatever was there, on an NVIDIA and an AMD card
    /// alike, each with the card's own upscaler and frame generation.
    #[test]
    fn each_preset_is_its_console_and_nothing_else() {
        let list = List::default();
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let rtx = maker == Maker::NvidiaRtx;
            for n in 0..CUSTOM {
                // (VSync is the screen's, as the window mode is: a preset leaves it.)
                let (mut c, mut plain) = (layered(maker), Choices { maker, cap: "16.667".into(), extra: "CMAC_VSYNC=1; ini.sync_interval=1".into(), ..Choices::default() });
                preset(&mut c, n);
                preset(&mut plain, n);
                // The same, whatever was there before; never the player's own beside it.
                assert_eq!(Picture::capture(&c), Picture::capture(&plain), "{maker:?} {n}");
                assert_eq!((extra(&c, "SECRET"), extra(&c, "CMAC_VSYNC"), extra(&c, "CMAC_HEAT_HAZE")), (Some("1"), Some("1"), Some("0")), "{maker:?} {n}: the player's own stay");
                assert_eq!(extra(&c, "ini.sync_interval"), (n != ULTRA).then_some("1"), "{maker:?} {n}");
                // (Potato on an AMD card sharpened at 0.5, 2026-12-29.)
                let sharpen = if maker == Maker::Amd && n == POTATO { AMD_POTATO_SHARPEN } else { 0 };
                assert_eq!((c.dlss, c.fsr4, c.xess_sr, c.sharpen, c.neural), (rtx, maker == Maker::Amd, false, sharpen, 0), "{maker:?} {n}");
                assert_eq!((selected(&list, &c), look_word(&c)), (n, IDS[n]), "{maker:?} {n}");
                // (The frame cap is the player's: kept, and no part of what makes the preset.)
                assert_eq!(c.cap, "16.667", "{maker:?} {n}");
                for key in ["CMAC_RT_QUALITY", "CMAC_DLSS_PRESET", "start.aniso16", "start.texture_sharpness", "CMAC_MIP_BIAS"]
                    .into_iter()
                    .filter(|k| (n != POTATO || POTATO_KEYS.iter().all(|(p, _)| p != k)) && ((n != ULTRA && n != HIGH) || *k != "CMAC_RT_QUALITY"))
                {
                    assert_eq!(extra(&c, key), None, "{maker:?} {n}: {key} is no console's");
                }
            }
            // The three consoles: their own console mode, the game's own levels, rays at the
            // console's own, no frame generation, Reflex on.
            // (2026-12-29: Performance at DLSS or FSR Performance with rays at Low and its two
            // lighter settings; Balanced and Quality with rays at Medium, High on an RTX card.)
            for (n, series_s, fsr) in [(LOW, true, PERFORMANCE), (MEDIUM, false, BALANCED), (HIGH, false, QUALITY)] {
                let mut c = layered(maker);
                preset(&mut c, n);
                assert_eq!((c.series_s, c.fsr, c.graphics, c.draw), (series_s, fsr, CONSOLE_GRAPHICS, 0), "{maker:?} {n}");
                let level = if n == LOW { 1 } else if rtx { 3 } else { 2 };
                for (key, value) in PERFORMANCE_KEYS {
                    assert_eq!(extra(&c, key) == Some(value), n == LOW, "{maker:?} {n}: {key}");
                }
                assert_eq!((c.ray_tracing, c.rt_level, c.framegen, c.reflex), (true, level, false, 1), "{maker:?} {n}");
                assert_eq!(pro_active(&c), n == HIGH, "{maker:?} {n}");
                // Ray Reconstruction with raw reflections at Balanced and Quality where the card has
                // it, Quality with Crisp too; never at Performance (2026-12-26).
                assert_eq!(more_better::ray_reconstruction_on(&c), rtx && n != LOW, "{maker:?} {n}");
                assert_eq!(extra(&c, "CMAC_RT_QUALITY"), (rtx && n == HIGH).then_some("crisp"), "{maker:?} {n}");
                assert!(more_better::beer_row_on(&c) && more_better::of(&c).is_none(), "{maker:?} {n}");
                for f in carried().filter(|f| f.key != "sync_interval" && (n != LOW || f.key != "directional_shadow_quality")) {
                    let pro = PRO.iter().find(|(k, _)| *k == f.key && *k != "rt_directional_shadows").map(|(_, v)| *v);
                    assert_eq!(extra(&c, &pro_key(f.key)), pro.filter(|_| n == HIGH), "{maker:?} {n}: {}", f.key);
                }
            }
            // Ultra: the PS5 Pro preset, at DLSS or FSR Quality.
            let mut c = layered(maker);
            preset(&mut c, ULTRA);
            assert_eq!(more_better::of(&c).map(|p| p.key), Some("ps5_pro"), "{maker:?}");
            assert_eq!(GRAPHICS[c.graphics].0, "ps5_pro");
            // (Without its frame generation and Boost, and the detail in the distance at High: 2026-12-30.)
            assert_eq!((c.series_s, c.fsr, c.framegen, c.reflex, c.draw), (false, QUALITY, false, 1, 1), "{maker:?}");
            assert!(!pro_active(&c), "{maker:?}: not Quality's console beside it");
            assert_eq!(more_better::beer_on(&c), rtx, "{maker:?}: raw reflections and Crisp with it");
            assert_eq!(more_better::ray_reconstruction_on(&c), rtx, "{maker:?}: Ray Reconstruction where the card has it");
            assert!(c.ray_tracing, "{maker:?}");
        }
    }

    /// 2026-12-26: the PS5 Pro's levels are never below the game's own, and nothing is
    /// shaded in larger blocks. (The two the game holds at a `custom` of its own have no
    /// place to compare.)
    #[test]
    fn no_level_of_the_ps5_pro_is_below_the_games_own() {
        for (key, value) in PRO {
            let f = cmac::experimental::field(key).unwrap_or_else(|| panic!("{key}: no field"));
            let at = f.values.iter().position(|v| *v == value).unwrap_or_else(|| panic!("{key}={value}: not offered"));
            if !["volumetrics_quality", "water_quality"].contains(&key) {
                assert!(at >= cmac::experimental::own_at(key), "{key}={value}: below the game's own");
            }
        }
        assert!(PRO.contains(&("vrs_enabled", "off")));
    }

    /// Potato: every graphics setting off or at its lowest, and frame generation at 4x
    /// (2026-12-24).
    #[test]
    fn potato_is_the_lowest_of_everything_with_frame_generation_at_4x() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let mut c = layered(maker);
            preset(&mut c, POTATO);
            assert_eq!((c.series_s, c.fsr, c.ray_tracing, c.rt_level, c.graphics, c.draw), (true, PROFILES.len() - 1, false, 0, 0, 0), "{maker:?}");
            assert_eq!(PROFILES[c.fsr].0, "ultra_performance");
            assert_eq!(GRAPHICS[c.graphics].0, "low");
            assert!(c.framegen && c.framegen_times == POTATO_FRAMES && c.framegen_times_in_effect() == 4, "{maker:?}: frame generation 4x");
            assert!(!more_better::ray_reconstruction_on(&c));
        }
        // Each Extra setting at the lowest its row offers, but crowds and traffic at 10%.
        for (key, value) in POTATO_KEYS {
            let row = super::settings::catalog::key_row(key).unwrap_or_else(|| panic!("{key}: no row"));
            assert!(row.values.iter().any(|(v, _)| *v == value), "{key}={value}");
            let least = match key {
                "CMAC_CROWD_DENSITY" | "CMAC_TRAFFIC_DENSITY" => "0.1",
                "CMAC_TEXTURE_DETAIL" => "2",
                _ => row.values[0].0,
            };
            assert_eq!(value, least, "{key}");
        }
        // Each level of the game's at its lowest: every one of them, but those the game's own
        // Low preset sets and the three that are no level of the picture (2026-12-24).
        for (key, value) in POTATO_LEVELS {
            let f = cmac::experimental::field(key).unwrap_or_else(|| panic!("{key}: no field"));
            let last = ["lens_flares_screen_res_div_exponent", "vehicle_lod_bias", "small_cull_threshold", "decoration_texture_shift", "texture_level_bias"].contains(&key);
            let least = match key {
                // (Shaded in larger blocks: the coarser picture.)
                "vrs_enabled" => "on",
                // (Black spots at Low.)
                "ambient_lighting_quality" | "global_illumination_quality" | "lighting_quality" => "medium",
                _ if last => f.values[f.values.len() - 1],
                _ => f.values[0],
            };
            assert_eq!(value, least, "{key}");
            assert!(!POTATO_LEFT.contains(&key), "{key}");
            assert_eq!(POTATO_LEVELS.iter().filter(|(k, _)| *k == key).count(), 1, "{key} twice");
        }
        for f in cmac::experimental::ALL {
            assert!(POTATO_LEVELS.iter().any(|(k, _)| *k == f.key) || POTATO_LEFT.contains(&f.key), "{}: not at its lowest in Potato", f.key);
        }
        for key in POTATO_LEFT.iter().take(10) {
            assert!(cmac::experimental::field(key).is_some(), "{key}");
        }
        // And on the engine's side: each level handed over as it is set.
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let mut c = layered(maker);
            preset(&mut c, POTATO);
            let chosen = cmac::experimental::chosen(&c.extra);
            for (key, value) in POTATO_LEVELS {
                assert!(chosen.iter().any(|(k, v)| *k == key && v == value), "{maker:?} {key}={value}");
            }
            assert_eq!((extra(&c, "CMAC_TEXTURE_DETAIL"), c.sharpen), (Some("2"), 0), "{maker:?}: as before");
        }
        // 2026-12-29: a better look for Potato without costing fps. On an AMD card the textures are the Series S
        // console's (full detail, the texture levels the game's own), variable-rate shading
        // off, the water's reflections at the game's size, and sharpening at 0.5.
        let mut c = layered(Maker::Amd);
        preset(&mut c, POTATO);
        let chosen = cmac::experimental::chosen(&c.extra);
        for (key, value) in potato_levels(true) {
            assert!(chosen.iter().any(|(k, v)| *k == key && v == value), "AMD {key}={value}");
        }
        for key in AMD_POTATO_LEFT.iter().filter(|k| !k.starts_with("CMAC_") && **k != "vrs_enabled") {
            assert!(!chosen.iter().any(|(k, _)| k == key), "AMD {key}: the game's own");
            assert!(POTATO_LEVELS.iter().any(|(k, _)| k == key), "{key}: one of Potato's");
        }
        assert!(chosen.iter().any(|(k, v)| *k == "vrs_enabled" && v == "off"));
        assert_eq!(extra(&c, "CMAC_TEXTURE_DETAIL"), None, "the full texture detail");
        assert_eq!(super::super::super::choices::SHARPEN[c.sharpen].0, "0.5");
        assert_eq!(potato_levels(true).count(), POTATO_LEVELS.len() - 22);
        assert_eq!(potato_keys(true).count(), POTATO_KEYS.len() - 1);
        assert!(c.framegen && c.framegen_times == POTATO_FRAMES && c.series_s && !c.ray_tracing && c.fsr == ULTRA_PERFORMANCE);
    }

    /// 2026-12-26: the sun's shadow maps at Ultra in Quality and Best picture on a card of 16 GB
    /// or more, and in no other preset or on a smaller card.
    #[test]
    fn a_large_card_gets_the_suns_finest_shadow_maps() {
        let key = pro_key("directional_shadow_quality");
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for large in [false, true] {
                LARGE_FOR_TEST.set(large);
                for n in [POTATO, LOW, MEDIUM, HIGH, ULTRA] {
                    let mut c = layered(maker);
                    preset(&mut c, n);
                    let fine = large && (n == HIGH || n == ULTRA);
                    assert_eq!(extra(&c, &key) == Some("ultra"), fine, "{maker:?} {n} large {large}");
                    if n == HIGH {
                        assert!(pro_active(&c), "{maker:?}: still the console it plays as");
                    }
                    // Taken off again with the preset.
                    preset(&mut c, MEDIUM);
                    assert_eq!(extra(&c, &key), None, "{maker:?} {n} large {large}");
                }
            }
            LARGE_FOR_TEST.set(false);
        }
    }

    /// 2026-12-24: on a card under 10.5 GB the consoles trace no rays, as the launcher has it
    /// there by default and the card's advice says; on a larger one they trace them at their own
    /// level.
    #[test]
    fn a_small_card_gets_the_consoles_without_rays() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for small in [false, true] {
                SMALL_FOR_TEST.set(small);
                for n in [LOW, MEDIUM, HIGH] {
                    let mut c = layered(maker);
                    preset(&mut c, n);
                    let rays = if small { (false, 0) } else { (true, if n == LOW { 1 } else if maker == Maker::NvidiaRtx { 3 } else { 2 }) };
                    assert_eq!((c.ray_tracing, c.rt_level), rays, "{maker:?} {n} small={small}");
                    assert_eq!(more_better::ray_reconstruction_on(&c), !small && maker == Maker::NvidiaRtx && n != LOW, "{maker:?} {n} small={small}: no rays, nothing to clean");
                    assert_eq!(look_word(&c), IDS[n], "{maker:?} {n} small={small}");
                }
            }
        }
        SMALL_FOR_TEST.set(false);
    }

    /// Custom starts from the settings in use, whichever preset gave them; a preset in use is said to be, Custom and a saved profile are not.
    #[test]
    fn custom_carries_the_presets_settings() {
        let list = List::default();
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            for n in 0..CUSTOM {
                let mut c = layered(maker);
                preset(&mut c, n);
                let mut custom = c.clone();
                put(&list, &mut custom, CUSTOM);
                assert_eq!(custom, c, "{maker:?} {n}");
                use_for_test(Some(n), None);
                assert_eq!(in_use_now(&c), (t(CHOICES[n]).to_owned(), false));
                use_for_test(Some(CUSTOM), None);
                assert_eq!(in_use_now(&c), (t(CHOICES[CUSTOM]).to_owned(), false));
                use_for_test(None, Some((&c, "Mine")));
                assert_eq!(in_use_now(&c), ("Mine".to_owned(), false));
            }
        }
        use_for_test(None, None);
        // None picked: the preset the settings are, else Custom.
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut c, HIGH);
        assert_eq!(preset_for_start(&c), "high");
        c.fsr = BALANCED;
        assert_eq!(preset_for_start(&c), "");
    }

    /// A launcher before 2026-12-24 kept CMAC, Max FPS, Performance, Balanced or Quality as the
    /// profile in use: none is a console, so it reads as Custom with the settings as they are.
    #[test]
    fn an_older_preset_in_use_reads_as_custom() {
        let mut list = List::default();
        for old in OLD_IDS {
            assert_eq!(base_of(&list, old).as_deref(), Some("custom"), "{old}");
        }
        for (n, id) in IDS.iter().enumerate() {
            assert_eq!(base_of(&list, &format!("{id}\n")).as_deref(), Some(*id));
            assert_eq!(at_key(&list, id), Some(n));
        }
        assert_eq!(base_of(&list, "nothing"), None);
        list.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: Picture::capture(&Choices::default()) });
        assert_eq!(base_of(&list, "saved:a.mudprofile").as_deref(), Some("saved:a.mudprofile"));
        // Custom kept: the settings stand, whatever they are.
        list.base = base_of(&list, "balanced");
        let c = Choices::default();
        assert_eq!(in_use(&list, &c), (CUSTOM, false));
    }

    /// A preset picked before its own settings changed (Quality 2026-12-26, Performance and Balanced
    /// 2026-12-29, Best picture 2026-12-30) is asked about once; one picked since, another
    /// preset, Custom and a saved profile never.
    #[test]
    fn a_preset_picked_before_it_changed_is_asked_about_once() {
        // Whether the player is asked, with one setting of their own, for a file as `kept`.
        let asked = |maker, small, kept: &str| {
            SMALL_FOR_TEST.set(small);
            let (index, day) = picked_before(kept)?;
            let mut c = Choices { maker, ..Choices::default() };
            preset(&mut c, index);
            assert!(!asks_renew(&List::default(), &c, index, &day), "{maker:?} {kept:?}: its new settings in use already");
            set(&mut c, "ini.mirror_quality", "low");
            let asks = asks_renew(&List::default(), &c, index, &day);
            SMALL_FOR_TEST.set(false);
            asks.then_some(index)
        };
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for small in [false, true] {
                for n in 0..CUSTOM {
                    // Picked in a launcher of 2026-12-26: Performance everywhere; Balanced only where
                    // its rays went from High to Medium, so on no RTX card and on none under 10.5 GB.
                    // And Potato, whose light went up on 2026-12-31.
                    let new = n == LOW || n == MEDIUM && maker != Maker::NvidiaRtx && !small || n == POTATO || n == ULTRA;
                    assert_eq!(asked(maker, small, &format!("{}\n2026-12-26\n", IDS[n])), new.then_some(n), "{maker:?} small={small}");
                    // Picked in one of 2026-12-29: Best picture and Potato; of 2026-12-30: Potato alone.
                    assert_eq!(asked(maker, small, &format!("{}\n2026-12-29\n", IDS[n])), (n == ULTRA || n == POTATO).then_some(n), "{maker:?} small={small}");
                    assert_eq!(asked(maker, small, &format!("{}\n2026-12-30\n", IDS[n])), (n == POTATO).then_some(n), "{maker:?} small={small}");
                    // Picked before that: every one.
                    for kept in [IDS[n].to_owned(), format!("{}\n", IDS[n]), format!("{}\r\n2026-01-01\r\n", IDS[n])] {
                        assert_eq!(asked(maker, small, &kept), Some(n), "{maker:?} small={small} {kept:?}");
                    }
                    // Picked in this one: never.
                    assert_eq!(asked(maker, small, &format!("{}\n{PRESETS_OF}\n", IDS[n])), None);
                }
            }
        }
        for kept in ["", "custom", "saved:medium.mudprofile", "nothing"] {
            assert_eq!(picked_before(kept), None, "{kept:?}");
        }
        // What is written since: the same one in use, and not asked about again.
        let root = std::env::temp_dir().join(format!("mudskipper-renew-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut list = List::default();
        list.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: Picture::capture(&Choices::default()) });
        for key in IDS.into_iter().chain(["custom", "saved:a.mudprofile"]) {
            keep_base(&root, Some(key));
            let kept = fs::read_to_string(root.join(BASE_FILE)).unwrap();
            assert_eq!((base_of(&list, &kept).as_deref(), picked_before(&kept)), (Some(key), None));
        }
        keep_base(&root, None);
        assert!(!root.join(BASE_FILE).exists());
        let _ = fs::remove_dir_all(&root);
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

    /// A profile saved again takes the old one's place whole: the old file itself is never cut
    /// or written into, so a stop in the middle leaves it.
    #[test]
    fn a_saved_profile_is_never_half_written() {
        use std::io::Read as _;
        let root = tempfile::tempdir().unwrap();
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, 2);
        let p = Picture::capture(&c);
        let path = create(root.path(), "first", &p).unwrap();
        let old = fs::read_to_string(&path).unwrap();
        let mut open = fs::File::open(&path).unwrap();
        rename(root.path(), &path, "second").unwrap();
        let mut still = String::new();
        open.read_to_string(&mut still).unwrap();
        assert_eq!(still, old, "written into the old file");
        assert_eq!(read_profile(&path), Some(("second".to_owned(), p)));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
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
        for other in ["Rainy night", "rainy NIGHT", "POTATO", quality.as_str(), custom.as_str()] {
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
    /// preset and Custom are refused in words that name them. Before a delete, the profile said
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
            let Err(why) = saved_or_why(&list, selected(&list, &c)) else { panic!("{index} is not a saved profile") };
            assert!(why.contains(&title(&list, index)) && why.contains(t("launcher.hub.create")), "{why}");
        }
        let add = |list: &mut List, file: &str, name: &str, of: &Choices| {
            list.saved.push(Named { path: PathBuf::from(file), name: name.to_owned(), picture: Picture::capture(of) });
            list.base = key_at(list, CUSTOM + 1);
        };
        // What is said before, and what is in use once the file is gone
        // (`perform` and `refresh` leave the list so).
        let delete_first = |list: &mut List, c: &Choices| {
            let gone = saved_or_why(list, selected(list, c)).map(|p| p.path.clone()).expect("a saved profile is in use");
            let said = title_after_delete(list, c, &gone);
            list.saved.retain(|s| s.path != gone);
            list.base = None;
            (said, title(list, selected(list, c)))
        };
        // A saved profile with a preset's settings: that preset.
        add(&mut list, "a.mudprofile", "Mine", &c);
        assert_eq!(saved_or_why(&list, selected(&list, &c)).map(|p| p.name.as_str()).ok(), Some("Mine"));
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
    }

    /// 2026-12-21. The profile picked stays the one in use while its settings
    /// are changed (by the in-game menu where it is a preset), and says so; a
    /// profile carries the Experimental levels, and an old file still reads
    /// and leaves them alone.
    #[test]
    fn profiles_are_edited_in_place_and_carry_the_experimental_levels() {
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "SECRET=test".into(), ..Choices::default() };
        let mut list = List::default();
        put(&list, &mut c, HIGH);
        assert_eq!(in_use(&list, &c), (HIGH, false));
        assert_eq!(extra(&c, "ini.mirror_quality"), Some("high"));
        list.base = key_at(&list, HIGH);
        set(&mut c, "ini.mirror_quality", "low");
        // (After the pick, which takes it off since 2026-12-29.)
        set(&mut c, "ini.rain_fix", "on");
        c.fsr = BALANCED;
        assert_eq!(in_use(&list, &c), (HIGH, true), "changed, and still High");
        // Custom from there: the same settings, now the player's own.
        put(&list, &mut c, CUSTOM);
        list.base = key_at(&list, CUSTOM);
        assert_eq!((in_use(&list, &c), extra(&c, "ini.mirror_quality"), c.fsr), ((CUSTOM, false), Some("low"), BALANCED));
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
        put(&list, &mut c, HIGH);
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
    /// off first; a trim that left it alone, and the Undo of every other action that
    /// did, leave DLSS 5 as the player has it by then.
    #[test]
    fn undo_after_trim_gives_dlss_5_back() {
        let before = Choices { maker: Maker::NvidiaRtx, dlss: true, neural: 2, ray_tracing: true, rt_level: 1, ..Choices::default() };
        let after = Choices { neural: 0, ray_tracing: false, rt_level: 0, ..before.clone() };
        let undo = Undo::of(&before, &after);
        assert_eq!(undo.neural, Some(2));
        let mut c = after.clone();
        undo.apply(&mut c);
        assert!(c.neural == 2 && c.ray_tracing && c.rt_level == 1, "{c:?}");

        assert_eq!(Undo::of(&before, &Choices { ray_tracing: false, ..before.clone() }).neural, None);
        let mut later = Choices { neural: 1, ..after };
        Undo::capture(&before).apply(&mut later);
        assert!(later.neural == 1 && later.ray_tracing, "{later:?}");
    }

    /// 2026-12-30: a preset turns DLSS 5, DLSS INT8, XeSS and XeSS frame generation off; Undo
    /// brings each back as it was. A saved profile leaves them, and so does its Undo.
    #[test]
    fn undo_of_a_preset_gives_dlss_5_int8_and_xess_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let more = |c: &Choices| (c.neural, c.neural_more, c.int8, c.xess_sr, c.xess_fg);
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let before = Choices {
                maker,
                dlss: maker == Maker::NvidiaRtx,
                neural: 2,
                neural_more: [2, 1, 3, 4, 2, 5, 1, 2],
                int8: 3,
                xess_sr: true,
                xess_fg: 2,
                ..Choices::default()
            };
            for n in 0..CUSTOM {
                LIST.with_borrow_mut(|l| *l = List::default());
                let mut c = before.clone();
                picked(root, &mut c, Action::Pick(n), n);
                assert_eq!((c.neural, c.int8, c.xess_sr, c.xess_fg), (0, 0, false, 0), "{maker:?} {n}");
                assert!(undone(root, &mut c), "{maker:?} {n}");
                assert_eq!(more(&c), more(&before), "{maker:?} {n}");
            }
            // A saved profile: DLSS 5 changed after it stays the player's.
            LIST.with_borrow_mut(|l| {
                *l = List::default();
                l.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: Picture::capture(&Choices { sharpen: 4, ..before.clone() }) });
            });
            let mut c = before.clone();
            picked(root, &mut c, Action::Use(CUSTOM + 1), CUSTOM + 1);
            assert_eq!((c.sharpen, more(&c)), (4, more(&before)), "{maker:?}");
            c.neural = 1;
            assert!(undone(root, &mut c), "{maker:?}");
            assert_eq!((c.sharpen, c.neural), (before.sharpen, 1), "{maker:?}");
        }
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-30: after an update a preset kept by an earlier launcher is not said to be changed
    /// for a row that launcher did not count, and the row stays as the player has it; a row
    /// changed after that is a change; a pick starts afresh and its Undo brings back both.
    #[test]
    fn an_update_calls_no_untouched_preset_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // (Not Best picture nor Potato: their own settings changed since, so their players are asked.)
        for n in [MEDIUM, HIGH] {
            let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
            preset(&mut c, n);
            for (key, value) in [("ini.rain_fix", "off"), ("start.aniso16", "0")] {
                set(&mut c, key, value);
            }
            let kept = c.clone();
            let mut l = List { base: key_at(&List::default(), n), renew: Some((n, "2026-12-26".into())), ..List::default() };
            assert_eq!(in_use(&l, &c), (n, false), "{n}: not looked at yet");
            assert_eq!(looked_at(root, &mut l, &c, n, "2026-12-26"), None, "{n}");
            assert_eq!((in_use(&l, &c), &c), ((n, false), &kept), "{n}");
            // Kept for the next start of the launcher.
            let file = fs::read_to_string(root.join(BASE_FILE)).unwrap();
            assert_eq!((base_of(&l, &file).as_deref(), picked_before(&file), file.lines().nth(2)), (Some(IDS[n]), None, Some(l.older.as_str())), "{n}");
            assert!(l.older.contains("ini.rain_fix=off") && l.older.contains("start.aniso16=0"), "{}", l.older);
            // Changed since then.
            for (key, value) in [("ini.rain_fix", ""), ("start.full_reflections", "1"), ("ini.mirror_quality", "medium")] {
                let mut own = c.clone();
                set(&mut own, key, value);
                assert_eq!(in_use(&l, &own), (n, key != "ini.rain_fix"), "{n}: {key}");
            }
            LIST.with_borrow_mut(|list| *list = l);
            picked(root, &mut c, Action::Use(n), n);
            LIST.with_borrow(|l| assert!(l.older.is_empty() && in_use(l, &c) == (n, false), "{n}"));
            assert_eq!(fs::read_to_string(root.join(BASE_FILE)).unwrap(), format!("{}\n{PRESETS_OF}\n", IDS[n]));
            assert!(undone(root, &mut c));
            LIST.with_borrow(|l| assert_eq!(in_use(l, &c), (n, false), "{n}: Undo"));
            assert_eq!((extra(&c, "ini.rain_fix"), extra(&c, "start.aniso16")), (Some("off"), Some("0")), "{n}");
        }
        // One this launcher kept: a row set beside it is a change, today as after the next update.
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut c, MEDIUM);
        set(&mut c, "ini.rain_fix", "off");
        let mut l = List { base: key_at(&List::default(), MEDIUM), ..List::default() };
        assert_eq!(looked_at(root, &mut l, &c, MEDIUM, LAYERS_OF), None);
        assert_eq!(in_use(&l, &c), (MEDIUM, true));
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-30: Potato as an AMD card had it before 2026-12-29 is asked about, not called
    /// changed by its player.
    #[test]
    fn an_older_amd_potato_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut c, POTATO);
        c.sharpen = 0;
        for (key, value) in POTATO_KEYS {
            set(&mut c, key, value);
        }
        for (key, value) in POTATO_LEVELS {
            set(&mut c, &pro_key(key), value);
        }
        for day in ["", "2026-12-26"] {
            let mut l = List { base: key_at(&List::default(), POTATO), renew: Some((POTATO, day.into())), ..List::default() };
            assert_eq!(in_use(&l, &c), (POTATO, false), "{day}");
            assert_eq!(looked_at(dir.path(), &mut l, &c, POTATO, day).as_deref(), Some(t(CHOICES[POTATO])), "{day}");
        }
    }

    /// 2026-12-30: Best picture as it was before its levels went up is asked about once, on every
    /// card and whenever it was picked: the new ones are the preset, unchanged; the old ones kept
    /// are Custom, as they were.
    #[test]
    fn an_older_best_picture_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for (small, large) in SIZES {
                SMALL_FOR_TEST.set(small);
                LARGE_FOR_TEST.set(large);
                let mut old = Choices { maker, ..Choices::default() };
                preset(&mut old, ULTRA);
                (old.draw, old.framegen, old.reflex) = (0, true, 2);
                for f in carried() {
                    set(&mut old, &pro_key(f.key), "");
                }
                fine_sun_shadows(&mut old);
                for day in ["", "2026-12-26", "2026-12-29"] {
                    let what = format!("{maker:?} small={small} large={large} {day:?}");
                    let mut l = List { base: key_at(&List::default(), ULTRA), renew: Some((ULTRA, day.into())), ..List::default() };
                    assert_eq!(in_use(&l, &old), (ULTRA, false), "{what}: not looked at yet");
                    assert_eq!(looked_at(root, &mut l, &old, ULTRA, day).as_deref(), Some(t(CHOICES[ULTRA])), "{what}");
                    for (index, kept) in [(ULTRA, false), (CUSTOM, true)] {
                        LIST.with_borrow_mut(|l| *l = List { base: key_at(&List::default(), ULTRA), ..List::default() });
                        let mut c = old.clone();
                        picked(root, &mut c, Action::Use(index), index);
                        LIST.with_borrow(|l| assert_eq!(in_use(l, &c), (index, false), "{what}"));
                        assert_eq!(c == old, kept, "{what}");
                        // Not asked again.
                        assert_eq!(picked_before(&fs::read_to_string(root.join(BASE_FILE)).unwrap()), None, "{what}");
                        // Undo brings the old ones back.
                        assert!(kept || undone(root, &mut c) && Picture::capture(&c) == Picture::capture(&old), "{what}");
                    }
                }
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-30: with the preset the first setup marks for a card in use, the card's advice
    /// changes nothing but the output, which is no preset's. Two limits of the memory stay below
    /// the preset (`recommend`): rays Low with Balanced on 11 to 13 GB, and textures one level
    /// down with an AMD card's Potato. One line is above it: rays Low where Balanced has them Off,
    /// on 10 GB, as shop windows lose their reflections without them and the memory has the room.
    /// Once applied, there is nothing left.
    #[test]
    fn the_advice_for_a_card_keeps_its_preset() {
        use crate::launcher::recommend::{self, Set};
        let (rtx, amd, other) = (Maker::NvidiaRtx, Maker::Amd, Maker::Other);
        let (rays, textures) = (Some(Set::RayTracing(1)), Some(Set::Textures(1)));
        for (maker, name, gb, index, below) in [
            (rtx, "NVIDIA GeForce RTX 3050 Laptop GPU", 4u64, POTATO, None),
            (rtx, "NVIDIA GeForce RTX 2060", 6, LOW, None),
            (rtx, "NVIDIA GeForce RTX 3050", 8, LOW, None),
            (rtx, "NVIDIA GeForce RTX 4060", 8, LOW, None),
            (rtx, "NVIDIA GeForce RTX 3070", 8, LOW, None),
            (rtx, "NVIDIA GeForce RTX 3080", 10, MEDIUM, rays),
            (rtx, "NVIDIA GeForce RTX 2080 Ti", 11, MEDIUM, rays),
            (rtx, "NVIDIA GeForce RTX 3060", 12, LOW, None),
            (rtx, "NVIDIA GeForce RTX 4070", 12, MEDIUM, rays),
            (rtx, "NVIDIA GeForce RTX 4060 Ti", 16, LOW, None),
            (rtx, "NVIDIA GeForce RTX 5070 Ti", 16, MEDIUM, None),
            (rtx, "NVIDIA GeForce RTX 5080", 16, MEDIUM, None),
            (rtx, "NVIDIA GeForce RTX 3090", 24, MEDIUM, None),
            (rtx, "NVIDIA GeForce RTX 4090", 24, HIGH, None),
            (other, "NVIDIA GeForce GTX 1650", 4, POTATO, None),
            (other, "NVIDIA GeForce GTX 1660", 6, LOW, None),
            (other, "NVIDIA GeForce GTX 1080", 8, LOW, None),
            (other, "NVIDIA GeForce GTX 1080 Ti", 11, MEDIUM, rays),
            (amd, "AMD Radeon RX 6400", 4, POTATO, textures),
            (amd, "AMD Radeon RX 7600", 8, LOW, None),
            (amd, "AMD Radeon RX 6700", 10, MEDIUM, rays),
            (amd, "AMD Radeon RX 6700 XT", 12, MEDIUM, rays),
            (amd, "AMD Radeon RX 7600 XT", 16, LOW, None),
            (amd, "AMD Radeon RX 9060 XT", 16, LOW, None),
            (amd, "AMD Radeon RX 6800 XT", 16, MEDIUM, None),
            (amd, "AMD Radeon RX 7800 XT", 16, MEDIUM, None),
            (amd, "AMD Radeon RX 7900 XTX", 24, HIGH, None),
            (other, "Intel Arc A380", 6, LOW, None),
            (other, "Intel Arc A750", 8, LOW, None),
            (other, "Intel Arc B570", 10, MEDIUM, rays),
            (other, "Intel Arc B580", 12, MEDIUM, rays),
            (other, "Intel Arc A770", 16, MEDIUM, None),
        ] {
            let bytes = gb << 30;
            let card = recommend::card(name, bytes);
            for lines in [1080, 1440, 2160] {
                assert_eq!(recommend::profile_for(card, Some(lines)), IDS[index], "{name}");
                SMALL_FOR_TEST.set(bytes >> 20 < 10_752);
                LARGE_FOR_TEST.set(bytes >> 20 >= 15_000);
                let mut c = Choices { maker, ..Choices::default() };
                preset(&mut c, index);
                // (In the tests every card counts as quick enough for it.)
                if !card.runs_ray_reconstruction() {
                    more_better::set_ray_reconstruction_whole(&mut c, false);
                }
                let advice = recommend::advice(&c, name, Some(bytes), Some(lines));
                let changes: Vec<Set> = advice.lines.iter().filter(|l| !l.matches && !matches!(l.set, Set::Output(_))).map(|l| l.set).collect();
                assert_eq!(changes, Vec::from_iter(below), "{name} {gb} at {lines}");
                recommend::apply(&mut c, &advice);
                assert_eq!(recommend::advice(&c, name, Some(bytes), Some(lines)).to_apply(), 0, "{name} {gb} at {lines}");
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
    }

    /// 2026-12-30: the question about a preset's new settings speaks of RTX cards to their
    /// players alone; Best picture's has words of its own, and since 2026-12-31 Potato's (its light
    /// changed, and it was told the picture is sharper).
    #[test]
    fn the_new_settings_question_names_no_other_makers_cards() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for index in 0..CUSTOM {
                let says = t(renew_text(index, maker)).contains("RTX");
                assert_eq!(says, maker == Maker::NvidiaRtx && ![POTATO, LOW, MEDIUM, ULTRA].contains(&index), "{maker:?} {index}");
                assert_eq!(renew_text(index, maker) == "launcher.pop.renew.best", index == ULTRA, "{maker:?} {index}");
                assert_eq!(renew_text(index, maker) == "launcher.pop.renew.potato", index == POTATO, "{maker:?} {index}");
            }
        }
    }

    // End to end (2026-12-24): what each preset hands the engine, read from what Play passes
    // (`cmac::passed`: the switches, then F1's rows by their switch or their key), on each maker.

    /// The cards the presets are checked on: a Radeon, an RTX 40 or 50 with DLSS's frame
    /// generation DLL and without it, an RTX 20 or 30, and another maker's. (Under test every RTX
    /// card counts as one that runs DLSS frame generation, `cmac::this_card_runs_dlss_g`, so the
    /// RTX 20 or 30 is the card with DLSS's models and no frame generation DLL; the RTX 20/30
    /// branch of the generator itself is pinned in `cmac`'s tests.)
    #[derive(Clone, Copy, Debug)]
    enum Card {
        Radeon,
        Rtx4050WithDll,
        Rtx4050NoDll,
        Rtx2030,
        Other,
    }
    const CARDS: [Card; 5] = [Card::Radeon, Card::Rtx4050WithDll, Card::Rtx4050NoDll, Card::Rtx2030, Card::Other];

    impl Card {
        fn maker(self) -> Maker {
            match self {
                Card::Radeon => Maker::Amd,
                Card::Other => Maker::Other,
                _ => Maker::NvidiaRtx,
            }
        }
        fn rtx(self) -> bool {
            self.maker() == Maker::NvidiaRtx
        }
        /// Whether DLSS's frame generation runs here.
        fn dlss_g(self) -> bool {
            matches!(self, Card::Rtx4050WithDll)
        }
        /// The player's choices on this card: a DLSS folder of its own (empty off RTX, so
        /// no folder of the PC the tests run on is picked up), the output, the window and
        /// the game's place of the player's, and settings of their own over everything.
        fn choices(self, dir: &Path) -> Choices {
            let dlss = dir.join(format!("{self:?}"));
            fs::create_dir_all(&dlss).unwrap();
            if self.rtx() {
                fs::write(dlss.join("nvngx_dlss.dll"), b"x").unwrap();
            }
            if self.dlss_g() {
                fs::write(dlss.join("nvngx_dlssg.dll"), b"x").unwrap();
            }
            let mut c = layered(self.maker());
            c.extra = format!("{}; MUD_DLSS_DIR={}", c.extra, dlss.display());
            c.output = 2;
            c.borderless = true;
            c.exe = "D:\\Games\\title\\title.exe".into();
            c
        }
    }

    /// What Play hands the engine for `c`.
    fn handed(c: &Choices) -> Vec<String> {
        cmac::passed(c)
    }

    /// The last value handed under any of `names` (a row's key or its switch).
    fn row<'h>(h: &'h [String], names: &[&str]) -> Option<&'h str> {
        h.iter().rev().filter_map(|p| p.split_once('=')).find(|(k, _)| names.contains(k)).map(|(_, v)| v)
    }

    fn generation(h: &[String]) -> Option<&str> {
        row(h, &["frame_generation", "CMAC_FRAME_GENERATION"])
    }
    fn generator(h: &[String]) -> Option<&str> {
        row(h, &["frame_generator", "CMAC_FRAME_GENERATOR"])
    }
    fn scale(fsr: usize) -> String {
        format!("{:.3}", super::super::super::choices::PROFILE_SCALES[fsr])
    }

    /// `card`'s choices with the preset `n` put in.
    fn on(card: Card, dir: &Path, n: usize) -> Choices {
        let mut c = card.choices(dir);
        preset(&mut c, n);
        c
    }

    /// No FSR frame generation anywhere: not as the generator, not by any FSR frame
    /// generation switch.
    fn no_fsr_frame_generation(h: &[String], what: &str) {
        for p in h {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let k = k.to_ascii_uppercase();
            assert!(!((k == "FRAME_GENERATOR" || k == "CMAC_FRAME_GENERATOR") && v.eq_ignore_ascii_case("fsr")), "{what}: {p}");
            assert!(!(k.contains("FSR") && (k.contains("FRAMEGEN") || k.contains("FRAME_GEN")) && v != "0" && !v.eq_ignore_ascii_case("off")), "{what}: {p}");
        }
    }

    /// Check 1: Potato asks for frame generation at 4x on every card: GDFG on a Radeon, another
    /// maker's card and an RTX card without DLSS's, DLSS's on an RTX 40 or 50 with its DLL.
    /// Never FSR's, in any preset on any card.
    #[test]
    fn potato_hands_frame_generation_at_4x_by_the_cards_own_generator() {
        let dir = tempfile::tempdir().unwrap();
        for card in CARDS {
            let c = on(card, dir.path(), POTATO);
            let h = handed(&c);
            let most = c.framegen_times_most();
            let asked = POTATO_FRAMES.min(most);
            assert_eq!(asked, 4, "{card:?}: every card can be asked for 4x (most {most})");
            assert_eq!(c.framegen_times_in_effect(), asked, "{card:?}");
            assert_eq!(generation(&h), Some("4x"), "{card:?}: {h:?}");
            let want = if card.dlss_g() { "dlss" } else if card.maker() == Maker::Amd { "default" } else { "gdfg" };
            assert_eq!(generator(&h), Some(want), "{card:?}: {h:?}");
            for n in 0..CUSTOM {
                let h = handed(&on(card, dir.path(), n));
                no_fsr_frame_generation(&h, &format!("{card:?} {n}"));
                if let Some(g) = generator(&h) {
                    assert!(g == "gdfg" || g == "dlss" || (g == "default" && card.maker() == Maker::Amd), "{card:?} {n}: {g}");
                }
            }
        }
    }

    /// Check 2: Potato: ray tracing off, the upscaler at its fastest, every one of its Extra settings
    /// and levels handed over, the vehicles' detail at its lowest, the game's own TAA, and the
    /// player's output, window and game left as they were.
    #[test]
    fn potato_hands_the_lowest_of_everything_and_keeps_the_players_own() {
        let dir = tempfile::tempdir().unwrap();
        let fastest = super::super::super::choices::PROFILE_SCALES.iter().copied().filter(|s| *s > 0.0).fold(f64::MAX, f64::min);
        let mut failures = Vec::new();
        for card in CARDS {
            let before = card.choices(dir.path());
            let was = handed(&before);
            let c = on(card, dir.path(), POTATO);
            let h = handed(&c);
            assert_eq!(row(&h, &["CMAC_RT", "ray_tracing"]), Some("off"), "{card:?}: {h:?}");
            assert_eq!(row(&h, &["CMAC_UPSCALER_SCALE", "upscaler_mode"]), Some(format!("{fastest:.3}").as_str()), "{card:?}");
            assert_eq!(cmac::upscaler_mode(c.fsr), "ultra performance");
            assert_eq!(row(&h, &["CMAC_UPSCALER", "upscaler"]), Some(if card.rtx() { "dlss" } else { "fsr" }), "{card:?}");
            // (On an AMD card without the texture levels and the water's reflection sizes,
            // variable-rate shading off and the picture sharpened at 0.5: 2026-12-29.)
            let amd = card.maker() == Maker::Amd;
            for (key, value) in potato_keys(amd) {
                assert_eq!(row(&h, &[key]), Some(value), "{card:?}: {key}");
            }
            for (key, value) in potato_levels(amd) {
                assert_eq!(row(&h, &[key]), Some(value), "{card:?}: {key}");
            }
            if amd {
                // (As the Series S console has them: Low's, but for its own texture detail.)
                let low = handed(&on(card, dir.path(), LOW));
                assert_eq!(row(&h, &["CMAC_TEXTURE_DETAIL"]), None, "{card:?}: the full texture detail");
                for key in AMD_POTATO_LEFT.iter().filter(|k| **k != "vrs_enabled" && **k != "CMAC_TEXTURE_DETAIL") {
                    assert_eq!(row(&h, &[key]), row(&low, &[key]), "{card:?}: {key} as the Series S has it");
                }
                assert_eq!(row(&h, &["vrs_enabled"]), Some("off"), "{card:?}");
                assert_eq!(row(&h, &["CMAC_SHARPENING", "upscaler_sharpening"]), Some("0.5"), "{card:?}");
            } else {
                assert_eq!(row(&h, &["CMAC_SHARPENING", "upscaler_sharpening"]), Some("off"), "{card:?}: as before");
            }
            // (The lowest vehicle detail is the last of its row, 1: the checked research.)
            let lod = row(&h, &["vehicle_lod_bias"]);
            if lod != Some("1") {
                failures.push(format!("{card:?}: vehicle_lod_bias handed {lod:?}, not 1"));
            }
            assert_eq!(row(&h, &["taa"]), None, "{card:?}: TAA is the game's own under an upscaler");
            assert_eq!((c.output, c.borderless, c.exe.as_str()), (before.output, before.borderless, before.exe.as_str()), "{card:?}");
            for names in [&["CMAC_RESOLUTION", "resolution"][..], &["CMAC_DISPLAY_MODE", "display_mode"]] {
                assert!(row(&was, names).is_some(), "{card:?}: {names:?}");
                assert_eq!(row(&h, names), row(&was, names), "{card:?}: {names:?}");
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Check 3: Low is the Series S console mode, Medium the Series X, High the PS5 Pro console
    /// profile, Ultra the PS5 Pro preset with its rows.
    #[test]
    fn the_console_presets_reach_the_engine_as_their_consoles() {
        let dir = tempfile::tempdir().unwrap();
        for card in CARDS {
            let reflex = if card.rtx() { "on" } else { "off" };
            let console = GRAPHICS[CONSOLE_GRAPHICS].0;
            // Low: the Series S (`--console series-s`, which the command line takes from
            // `series_s`: `cmac`'s tests), the upscaler on Performance as its name says, no PS5 Pro.
            let c = on(card, dir.path(), LOW);
            let h = handed(&c);
            assert!(c.series_s, "{card:?}");
            assert_eq!(row(&h, &["CMAC_UPSCALER_SCALE", "upscaler_mode"]), Some(scale(PERFORMANCE).as_str()), "{card:?}");
            assert_eq!(row(&h, &["CMAC_GRAPHICS_PRESET", "graphics_preset"]), Some(console), "{card:?}");
            assert_eq!(row(&h, &["CMAC_REFLEX", "reflex"]), Some(reflex), "{card:?}");
            assert_eq!(row(&h, &["CMAC_CONSOLE_PROFILE"]), None, "{card:?}");
            // Medium (shown as Balanced): the Series X, the upscaler on Balanced as its name says.
            let c = on(card, dir.path(), MEDIUM);
            let h = handed(&c);
            assert!(!c.series_s, "{card:?}: no --console series-s");
            assert_eq!(row(&h, &["CMAC_UPSCALER_SCALE", "upscaler_mode"]), Some(scale(BALANCED).as_str()), "{card:?}");
            assert_eq!(row(&h, &["CMAC_GRAPHICS_PRESET", "graphics_preset"]), Some(console), "{card:?}");
            assert_eq!(row(&h, &["CMAC_CONSOLE_PROFILE"]), None, "{card:?}");
            // High (shown as Quality): the PS5 Pro's levels on the Series X, named for the black box.
            let c = on(card, dir.path(), HIGH);
            let h = handed(&c);
            assert!(!c.series_s, "{card:?}");
            assert_eq!(row(&h, &["CMAC_CONSOLE_PROFILE"]), Some("ps5pro"), "{card:?}");
            assert_eq!(row(&h, &["CMAC_UPSCALER_SCALE", "upscaler_mode"]), Some(scale(QUALITY).as_str()), "{card:?}");
            // (Its sun shadows the Medium level's;
            // an RTX card keeps CMAC's low.)
            for (k, v) in PRO.iter().filter(|(k, _)| *k != "rt_directional_shadows") {
                assert_eq!(row(&h, &[k]), Some(*v), "{card:?}: {k}");
            }
            let sun = if c.maker == Maker::NvidiaRtx { "low" } else { "medium" };
            assert_eq!(row(&h, &["rt_directional_shadows"]), Some(sun), "{card:?}");
            // Ultra: the PS5 Pro, its levels and rows; Ray Reconstruction and Beer RR only
            // on an RTX card.
            let c = on(card, dir.path(), ULTRA);
            let h = handed(&c);
            let mb = more_better::of(&c).unwrap_or_else(|| panic!("{card:?}: no More Better preset"));
            assert_eq!(mb.key, "ps5_pro", "{card:?}");
            assert!(!c.series_s, "{card:?}");
            assert_eq!(row(&h, &["CMAC_CONSOLE_PROFILE"]), None, "{card:?}: not vodka's PS5 Pro on top");
            assert_eq!(row(&h, &["CMAC_GRAPHICS_PRESET", "graphics_preset"]), Some("ps5_pro"), "{card:?}");
            // (Its own levels first, 2026-12-30, and the detail in the distance; frame generation
            // off and Reflex as Quality has them.)
            // (Ray Reconstruction goes by the files beside it, and is asked for below.)
            let own: Vec<_> = cmac::experimental::chosen(&c.extra).into_iter().filter(|(k, _)| *k != "ray_reconstruction").collect();
            let far = cmac::draw_settings(c.draw);
            assert!(own.len() > 30, "{card:?}: {own:?}");
            for (k, v) in own.iter().map(|(k, v)| (*k, v.as_str())).chain(far) {
                assert_eq!(row(&h, &[k]), Some(v), "{card:?}: {k}");
            }
            for (k, v) in mb.all_levels().into_iter().filter(|(k, _)| own.iter().all(|o| o.0 != *k) && far.iter().all(|f| f.0 != *k)) {
                assert_eq!(row(&h, &[k]), Some(v), "{card:?}: {k}");
            }
            assert_eq!(generation(&h), Some("off"), "{card:?}");
            assert_eq!(row(&h, &["CMAC_REFLEX", "reflex"]), Some(reflex), "{card:?}");
            assert_eq!(more_better::ray_reconstruction_on(&c), card.rtx(), "{card:?}");
            if !card.rtx() {
                assert_ne!(row(&h, &["ray_reconstruction"]), Some("on"), "{card:?}");
                assert_eq!(row(&h, &["rr_raw", more_better::BEER]), None, "{card:?}");
            }
        }
    }

    /// Check 4: No preset hands an NVIDIA card (or another maker's) an AMD-only switch, nor GDFG
    /// where DLSS's frame generation runs; no Radeon gets DLSS's or Reflex's rows.
    #[test]
    fn no_preset_hands_a_card_another_makers_switches() {
        let dir = tempfile::tempdir().unwrap();
        const AMD_ONLY: [&str; 5] = ["CMAC_FSR_VERSION", "CMAC_ANTILAG2", "antilag2", "CMAC_D3D12_DRED", "CMAC_ADAPTIVE"];
        const NVIDIA_ONLY: [&str; 5] = ["rr_raw", "CMAC_RR_RAW", "shader_translator", "neural_rendering_scale", "CMAC_DLSS_PRESET"];
        for card in CARDS {
            for n in 0..CUSTOM {
                let c = on(card, dir.path(), n);
                let h = handed(&c);
                let what = format!("{card:?} {n}");
                if card.maker() != Maker::Amd {
                    for key in AMD_ONLY {
                        assert_eq!(row(&h, &[key]), None, "{what}: {key}");
                    }
                    for key in cmac::test_build::LEARNING_SWITCHES {
                        assert!(!matches!(row(&h, &[key]), Some("1" | "on")), "{what}: {key} is the Radeon's learning");
                    }
                }
                if card.dlss_g() && generation(&h).is_some_and(|g| g != "off") {
                    assert_eq!(generator(&h), Some("dlss"), "{what}: GDFG where DLSS's runs");
                }
                if card.maker() == Maker::Amd {
                    assert_eq!(row(&h, &["CMAC_REFLEX", "reflex"]), Some("off"), "{what}");
                    assert_ne!(row(&h, &["CMAC_UPSCALER", "upscaler"]), Some("dlss"), "{what}");
                    assert_ne!(row(&h, &["ray_reconstruction"]), Some("on"), "{what}");
                    assert!(!c.uses_dlss(), "{what}");
                    for key in NVIDIA_ONLY {
                        assert_eq!(row(&h, &[key]), None, "{what}: {key}");
                    }
                    assert_ne!(row(&h, &["neural_rendering"]), Some("on"), "{what}");
                    let dlss = |p: &&String| p.to_ascii_uppercase().contains("DLSS") && !p.ends_with('=') && !p.ends_with("=off");
                    assert!(!h.iter().any(|p| dlss(&p)), "{what}: {:?}", h.iter().filter(dlss).collect::<Vec<_>>());
                }
            }
        }
    }

    /// By hand, to fly the presets as the launcher starts them: what each hands the engine on an RTX card.
    #[test]
    #[ignore = "prints only"]
    fn what_each_preset_hands_over() {
        let dir = tempfile::tempdir().unwrap();
        let dlss = dir.path().join(format!("{:?}", Card::Rtx4050WithDll));
        fs::create_dir_all(&dlss).unwrap();
        fs::write(dlss.join("nvngx_dlssd.dll"), b"x").unwrap();
        for n in 0..CUSTOM {
            let c = on(Card::Rtx4050WithDll, dir.path(), n);
            println!("PRESET {}\tconsole={}", IDS[n], if c.series_s { "series-s" } else { "series-x" });
            for p in handed(&c) {
                println!("PRESET {}\t{p}", IDS[n]);
            }
        }
    }

    /// Cards of 8, 12 and 16 GB ([`small_card`], [`large_card`]).
    const SIZES: [(bool, bool); 3] = [(true, false), (false, false), (false, true)];

    /// Everything the preset `n` sets, on a card of each maker (RTX, Radeon, another) at each of
    /// [`SIZES`]: the launcher's own choices, its Extra settings, and each row a pick writes into
    /// F1's two files. A line a setting; the nine values where they are not all the same.
    fn whole(n: usize) -> String {
        let dir = tempfile::tempdir().unwrap();
        let mut all: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        for (at, (card, (small, large))) in [Card::Rtx4050WithDll, Card::Radeon, Card::Other].into_iter().flat_map(|c| SIZES.map(|s| (c, s))).enumerate() {
            SMALL_FOR_TEST.set(small);
            LARGE_FOR_TEST.set(large);
            let mut c = on(card, dir.path(), n);
            c.preset = IDS[n];
            let (home, title) = played_home("");
            cmac::started(&c, home.path());
            let mut rows = rows_of(&title);
            rows.retain(|key, _| cmac::presets_row(key.split_once(':').unwrap().1));
            rows.extend(layers().map(|key| (format!("extra:{key}"), extra(&c, key).unwrap_or("not set").to_owned())));
            let picture = Picture::capture(&c);
            rows.insert("launcher: series_s, fsr, fsr4, dlss, framegen and the rest".into(), format!("{:?}", picture.fields));
            rows.insert("launcher: draw".into(), format!("{:?}", picture.draw));
            rows.insert("launcher: neural, xess, int8".into(), format!("{} {:?} {} {} {}", c.neural, c.neural_more, c.xess_sr, c.xess_fg, c.int8));
            for (key, value) in rows {
                all.entry(key).or_insert_with(|| vec!["-".to_owned(); at]).push(value);
            }
            for values in all.values_mut() {
                values.resize(at + 1, "-".to_owned());
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
        let line = |(key, values): (&String, &Vec<String>)| {
            let one = values.iter().all(|v| *v == values[0]);
            format!("{key} = {}\n", if one { values[0].clone() } else { values.join(" | ") })
        };
        all.iter().map(line).collect()
    }

    /// 2026-12-30: Quality is what the published frame rates are measured with, so nothing it sets
    /// changes unseen: all of it, on every maker's card at every size, is what `tests/quality.txt`
    /// says. (Changed on purpose, the test prints the new text; then those frame rates go too.)
    #[test]
    fn quality_is_whole_what_it_was() {
        let (now, was) = (whole(HIGH), include_str!("tests/quality.txt").replace('\r', ""));
        if now != was {
            println!("{now}");
        }
        let news: Vec<_> = now.lines().filter(|l| !was.lines().any(|w| w == *l)).collect();
        let gone: Vec<_> = was.lines().filter(|l| !now.lines().any(|n| n == *l)).collect();
        assert!(now == was, "new {news:#?}, gone {gone:#?}");
    }

    /// 2026-12-30: Best picture is a step above Quality. In the files a start writes for the engine
    /// no level is below Quality's, on each card at each of [`SIZES`]; many are above it, and the
    /// larger the card the more. What is held back for faults in the picture stays at Quality's, the
    /// rest beside the levels is as in Quality, and another preset takes all of it away.
    #[test]
    fn best_picture_is_a_step_above_quality() {
        /// The rows where less is the better picture.
        const LESS: [&str; 6] = ["decoration_texture_shift", "lens_flares_screen_res_div_exponent", "small_cull_threshold", "texture_level_bias", "vehicle_lod_bias", "vrs_enabled"];
        /// Above Quality's: squares in the sun's shadows, a full heap, triangles on cars, noise on
        /// faces, flicker, blocky bands in lamp light.
        const HELD: [&str; 8] = [
            "shadow_soft_shadows",
            "directional_screen_space_shadow_quality",
            "local_shadow_quality",
            "texture_quality",
            "global_illumination_quality",
            "alpha_transmission",
            "tree_tessellation_enabled",
            mudskipper_menu::lmb_presets::LEFT_OUT,
        ];
        let dir = tempfile::tempdir().unwrap();
        let shadows = cmac::experimental::field("rt_directional_shadows").unwrap().values;
        for card in CARDS {
            let mut counts = Vec::new();
            for (small, large) in SIZES {
                SMALL_FOR_TEST.set(small);
                LARGE_FOR_TEST.set(large);
                let what = format!("{card:?} small={small} large={large}");
                let [(quality, was), (best, now)] = [HIGH, ULTRA].map(|n| {
                    let mut c = on(card, dir.path(), n);
                    c.preset = IDS[n];
                    let (home, title) = played_home("");
                    cmac::started(&c, home.path());
                    (c, rows_of(&title))
                });
                let mut above = Vec::new();
                for (key, values) in cmac::experimental::ALL.iter().map(|f| (f.key, f.values)).chain([("rt_local_shadows", shadows)]) {
                    let row = format!("settings.ini:{key}");
                    let [a, b] = [&was, &now].map(|rows| in_effect(&row, rows.get(&row)));
                    if HELD.contains(&key) {
                        assert_eq!(b, a, "{what}: {key} is held at Quality's");
                    }
                    if a == b {
                        continue;
                    }
                    let place = |v: &Option<String>| {
                        let at = values.iter().position(|x| Some(*x) == v.as_deref()).unwrap_or_else(|| panic!("{what}: {key} at {v:?}")) as i32;
                        if LESS.contains(&key) { -at } else { at }
                    };
                    assert!(place(&b) > place(&a), "{what}: {key} is {b:?}, below Quality's {a:?}");
                    above.push(key);
                }
                println!("{what}: {} above Quality: {above:?}", above.len());
                assert!(above.len() >= 8, "{what}: {above:?}");
                // What fills the memory: the detail in the distance not on a small card, the
                // sharpest textures on 16 GB alone.
                assert_eq!(above.contains(&"object_detail_distance"), !small, "{what}");
                for (key, value) in BEST_LARGE {
                    assert_eq!(now[&format!("settings.ini:{key}")] == value, large, "{what}: {key}");
                }
                if card.rtx() {
                    for key in ["rt_directional_shadows", "rt_local_shadows"] {
                        assert_eq!(now[&format!("settings.ini:{key}")], "low", "{what}: {key}");
                    }
                }
                counts.push(above.len());
                // Beside the levels.
                let same = |c: &Choices| (c.series_s, c.fsr, c.dlss, c.fsr4, c.framegen, c.reflex, c.antilag, c.sharpen, c.neural);
                assert_eq!(same(&best), same(&quality), "{what}");
                assert!(best.ray_tracing >= quality.ray_tracing && best.rt_level >= quality.rt_level, "{what}: rays");
                assert!(more_better::ray_reconstruction_on(&best) >= more_better::ray_reconstruction_on(&quality), "{what}");
                assert!(more_better::beer_on(&best) >= more_better::beer_on(&quality), "{what}");
                assert!(!pro_active(&best), "{what}");
                for n in 0..CUSTOM {
                    let mut after = best.clone();
                    preset(&mut after, n);
                    let alone = on(card, dir.path(), n);
                    assert_eq!((Picture::capture(&after), handed(&after)), (Picture::capture(&alone), handed(&alone)), "{what}: then {n}");
                }
            }
            assert!(counts[0] < counts[1] && counts[1] < counts[2], "{card:?}: {counts:?}");
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
    }

    /// Check 5: Custom picked right after a preset hands the engine what the preset handed it.
    #[test]
    fn custom_after_a_preset_hands_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let list = List::default();
        for card in CARDS {
            for n in 0..CUSTOM {
                let c = on(card, dir.path(), n);
                let mut custom = c.clone();
                put(&list, &mut custom, CUSTOM);
                assert_eq!(handed(&custom), handed(&c), "{card:?} {n}");
                assert_eq!(custom.series_s, c.series_s, "{card:?} {n}: the command line");
                assert_eq!(look_word(&custom), IDS[n], "{card:?} {n}");
            }
        }
    }

    /// Check 6: A preset put in twice is the same as once, and one put in after another is the
    /// same as it alone: nothing of the first is left (Potato's lowest values above all).
    #[test]
    fn a_preset_leaves_nothing_of_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let mut failures = Vec::new();
        for card in CARDS {
            for b in 0..CUSTOM {
                let alone = on(card, dir.path(), b);
                let mut twice = alone.clone();
                preset(&mut twice, b);
                if handed(&twice) != handed(&alone) || twice != alone {
                    failures.push(format!("{card:?} {b} twice: not the same as once"));
                }
                for a in 0..CUSTOM {
                    let mut after = on(card, dir.path(), a);
                    preset(&mut after, b);
                    let (h, want) = (handed(&after), handed(&alone));
                    if h != want {
                        let left: Vec<_> = h.iter().filter(|p| !want.contains(p)).collect();
                        let lost: Vec<_> = want.iter().filter(|p| !h.contains(p)).collect();
                        failures.push(format!("{card:?} {a} then {b}: left {left:?}, lost {lost:?}"));
                    }
                    if Picture::capture(&after) != Picture::capture(&alone) || after.series_s != alone.series_s {
                        failures.push(format!("{card:?} {a} then {b}: the settings differ"));
                    }
                    if a == POTATO && b != POTATO {
                        // (An AMD card's Potato its own, 2026-12-29: `potato_keys`, `potato_levels`.)
                        let amd = card.maker() == Maker::Amd;
                        if amd && after.sharpen == AMD_POTATO_SHARPEN && alone.sharpen != AMD_POTATO_SHARPEN {
                            failures.push(format!("{card:?} Potato then {b}: its sharpening left"));
                        }
                        for (key, value) in potato_keys(amd).chain(potato_levels(amd)) {
                            let key = if key.starts_with("CMAC_") { key.to_owned() } else { pro_key(key) };
                            if extra(&after, &key) == Some(value) && extra(&alone, &key) != Some(value) {
                                failures.push(format!("{card:?} Potato then {b}: {key}={value} left"));
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// 2026-12-24: leaving Custom's own settings, or a saved profile's not saved, for any other
    /// settings asks first, a saved profile's as well as a preset's; Custom keeps them, and
    /// nothing is asked where nothing would be lost.
    #[test]
    fn leaving_own_settings_for_a_saved_profile_asks_first() {
        let mut mine = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut mine, HIGH);
        mine.fsr = QUALITY;
        let mut list = List { saved: vec![Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: Picture::capture(&mine) }], ..List::default() };
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut c, LOW);
        c.draw = 2;
        // In Custom: a saved profile and a preset ask, Custom does not.
        list.base = key_at(&list, CUSTOM);
        assert!(asks_first(&list, &c, CUSTOM + 1), "Custom to a saved profile");
        assert!(asks_first(&list, &c, MEDIUM), "Custom to a preset");
        assert!(!asks_first(&list, &c, CUSTOM));
        // A saved profile changed: the same; as it was saved, nothing is lost.
        let other = Named { path: PathBuf::from("b.mudprofile"), name: "Other".into(), picture: Picture::capture(&c) };
        list.saved.push(other);
        list.base = key_at(&list, CUSTOM + 1);
        let mut changed = mine.clone();
        changed.draw = 1;
        assert!(asks_first(&list, &changed, CUSTOM + 2), "a changed saved profile to another");
        assert!(!asks_first(&list, &mine, CUSTOM + 2), "a saved profile as it was saved");
        // A preset in use, changed or not: its settings are its console's, never asked about.
        list.base = key_at(&list, LOW);
        assert!(!asks_first(&list, &c, CUSTOM + 1));
    }

    /// A preset stays the one in use while its settings are changed (2026-12-25: every one can
    /// be), and says so; a start still names it, for its console.
    #[test]
    fn a_changed_preset_stays_in_use() {
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut c, MEDIUM);
        use_for_test(Some(MEDIUM), None);
        assert_eq!((in_use_now(&c).1, preset_for_start(&c)), (false, "medium"));
        for change in [(|c: &mut Choices| c.draw = 2) as fn(&mut Choices), |c| c.fsr = QUALITY, |c| c.ray_tracing = !c.ray_tracing, |c| c.framegen = !c.framegen] {
            let mut mine = c.clone();
            change(&mut mine);
            assert_eq!((in_use_now(&mine).1, preset_for_start(&mine)), (true, "medium"));
        }
        use_for_test(Some(CUSTOM), None);
        assert_eq!(preset_for_start(&c), "");
        use_for_test(None, Some((&c, "Mine")));
        assert_eq!(preset_for_start(&c), "");
        // The frame cap is the player's: a preset with another cap is still the preset.
        let mut capped = Choices { maker: Maker::Amd, cap: "16.667".into(), ..Choices::default() };
        preset(&mut capped, HIGH);
        use_for_test(Some(HIGH), None);
        assert!(!in_use_now(&capped).1);
        capped.cap = "33.333".into();
        assert!(!in_use_now(&capped).1);
        use_for_test(None, None);
    }

    /// A new profile (2026-12-21; kept 2026-12-24): the CMAC profile's levels where none is chosen, a choice kept.
    #[test]
    fn a_new_profile_takes_the_cmac_levels() {
        let mut q = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        preset(&mut q, MEDIUM);
        set(&mut q, "ini.mirror_quality", "low");
        assert!(with_levels(&mut q));
        assert_eq!(extra(&q, "ini.mirror_quality"), Some("low"));
        assert_eq!(extra(&q, "ini.water_simulation_quality"), Some("high"));
        assert!(levels().all(|(k, _)| extra(&q, k).is_some()));
        assert!(levels().all(|(k, _)| k != "ini.sync_interval" && !more_better::is_ray_reconstructions(k)));
        assert!(!with_levels(&mut q), "all set: nothing more");
        // 2026-12-22. An AMD card plays cmac too (one engine for both makers).
        let mut amd = Choices { maker: Maker::Amd, extra: String::new(), ..Choices::default() };
        assert!(with_levels(&mut amd), "cmac's levels on an AMD card too");
    }

    /// Each preset sets ray tracing, the upscaler and frame generation to its console's (Potato
    /// 4x frame generation, no rays on a card under 10.5 GB), whatever they were changed to.
    #[test]
    fn a_preset_picked_puts_its_own_rays_upscaler_and_frame_generation() {
        let rows = |c: &Choices| (c.fsr, c.fsr4, c.dlss, c.xess_sr, c.framegen, c.framegen_times, c.ray_tracing, c.rt_level);
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for small in [false, true] {
                SMALL_FOR_TEST.set(small);
                for n in 0..CUSTOM {
                    let mut c = layered(maker);
                    preset(&mut c, n);
                    if n == POTATO {
                        assert!(c.framegen && c.framegen_times == POTATO_FRAMES && !c.ray_tracing, "{maker:?} small={small}");
                    }
                    if small && [LOW, MEDIUM, HIGH].contains(&n) {
                        assert!(!c.ray_tracing && c.rt_level == 0, "{maker:?} {n}");
                    }
                    let mut mine = c.clone();
                    (mine.ray_tracing, mine.rt_level) = (!c.ray_tracing, if c.ray_tracing { 0 } else { 2 });
                    (mine.fsr, mine.fsr4, mine.dlss, mine.xess_sr) = (if c.fsr == QUALITY { BALANCED } else { QUALITY }, !c.fsr4, !c.dlss, true);
                    (mine.framegen, mine.framegen_times) = (!c.framegen, 3);
                    for b in 0..CUSTOM {
                        let mut again = mine.clone();
                        preset(&mut again, b);
                        let mut fresh = layered(maker);
                        preset(&mut fresh, b);
                        assert_eq!(rows(&again), rows(&fresh), "{maker:?} {n} then {b}");
                    }
                }
            }
        }
        SMALL_FOR_TEST.set(false);
    }

    /// 2026-12-24: a new player's settings start in Medium, the Series X.
    #[test]
    fn a_new_player_starts_in_medium() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        start_new(&mut c);
        NEW_PLAYER.store(false, Ordering::Release);
        assert_eq!(look_word(&c), "medium");
        assert!(!c.series_s);
        let list = List::default();
        assert_eq!(in_use(&list, &c), (MEDIUM, false));
    }

    /// A launcher's folder with a title played before: F1's two files, holding `settings`.
    fn played_home(settings: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let title = home.path().join("cmac").join("data").join("title");
        fs::create_dir_all(&title).unwrap();
        fs::write(title.join("settings.ini"), settings).unwrap();
        fs::write(title.join("menu_style.ini"), "").unwrap();
        (home, title)
    }

    /// The rows of F1's files after a start, by file and key.
    fn rows_of(title: &Path) -> std::collections::BTreeMap<String, String> {
        ["settings.ini", "menu_style.ini"]
            .iter()
            .flat_map(|file| {
                let text = fs::read_to_string(title.join(file)).unwrap();
                text.lines()
                    .filter_map(|l| l.split_once('='))
                    .map(|(k, v)| (format!("{file}:{}", k.trim()), v.trim().to_owned()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The value the row `key` of F1's files has in effect where the file holds `value`: no row and
    /// `default` are the game's own value. `None` where that is not known (or is a level of the
    /// game's no row offers, `custom`): such a row is no difference to count.
    fn in_effect(key: &str, value: Option<&String>) -> Option<String> {
        if let Some(value) = value.filter(|v| !v.is_empty() && *v != "default") {
            return Some(value.clone());
        }
        let key = key.split_once(':').unwrap().1;
        match key {
            "texture_detail" => Some("full".to_owned()),
            "rt_local_shadows" => Some("low".to_owned()),
            "volumetrics_quality" | "water_quality" | "world_height_shadow_quality" => None,
            _ => cmac::experimental::field(key).map(|f| f.values[cmac::experimental::own_at(key)].to_owned()),
        }
    }

    /// What differs between `a` and `b` by the value each row has in effect, one line each; a row
    /// with a value not known on either side is left out, but a switch only one of them has is in.
    fn differing(
        a: &std::collections::BTreeMap<String, String>,
        b: &std::collections::BTreeMap<String, String>,
        value: impl Fn(&str, Option<&String>) -> Option<String>,
    ) -> Vec<String> {
        let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
        keys.into_iter()
            .filter_map(|k| {
                let (a, b) = (value(k, a.get(k)), value(k, b.get(k)));
                let known = !k.contains(".ini:") || a.is_some() && b.is_some();
                (known && a != b).then(|| format!("{k} {} > {}", a.as_deref().unwrap_or("-"), b.as_deref().unwrap_or("-")))
            })
            .collect()
    }

    /// 2026-12-29 (Performance and Balanced felt the same): each preset differs from
    /// the next in four values or more of the engine's own settings files, counted in what a
    /// start really writes there, after every rule on the way (`NVIDIA_RT_SHADOWS`,
    /// `console_rays`), and by the value in effect: no row against `default` or against the
    /// game's own value is no difference. Performance and Balanced have fewer since the effects are
    /// no preset's (2026-12-31): two, named below, on a card under 10.5 GB and three on an RTX card
    /// above it, and a switch beside them.
    #[test]
    fn neighbouring_presets_differ_in_the_engines_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        for (small, large) in [(false, false), (false, true), (true, false)] {
            for card in CARDS {
                SMALL_FOR_TEST.set(small);
                LARGE_FOR_TEST.set(large);
                let starts: Vec<_> = (0..CUSTOM)
                    .map(|n| {
                        let mut c = on(card, dir.path(), n);
                        c.preset = IDS[n];
                        let (home, title) = played_home("");
                        let (mut env, line) = cmac::started(&c, home.path());
                        // (The test's own folders are no difference.)
                        env.retain(|k, _| !k.ends_with("_DIR"));
                        println!("{card:?} small={small}: {line}");
                        (rows_of(&title), env)
                    })
                    .collect();
                for n in 1..CUSTOM {
                    let file = differing(&starts[n - 1].0, &starts[n].0, in_effect);
                    let switches = differing(&starts[n - 1].1, &starts[n].1, |_, v| v.cloned());
                    let what = format!("{card:?} small={small} large={large} {} > {}", IDS[n - 1], IDS[n]);
                    println!("{what}: file {} {file:?}; switches {switches:?}", file.len());
                    if small && n == MEDIUM {
                        // The one pair with fewer than four rows in the files: no rays in either, so
                        // two rows, and one more setting that goes to the engine as a switch.
                        let names = |all: &[String]| all.iter().map(|l| l.split(' ').next().unwrap().to_owned()).collect::<Vec<_>>();
                        assert_eq!(names(&file), ["settings.ini:directional_shadow_quality", "settings.ini:upscaler_mode"], "{what}");
                        assert_eq!(names(&switches), ["CMAC_TEXTURE_DETAIL"], "{what}");
                    } else if n == MEDIUM {
                        // (An RTX card: three rows, and the textures' switch.)
                        assert!(file.len() + switches.len() >= 4, "{what}: {file:?} {switches:?}");
                    } else {
                        assert!(file.len() >= 4, "{what}: {file:?}");
                    }
                }
                // (The sun's shadow maps at Ultra in Quality and Best picture, on 16 GB alone.)
                for n in [HIGH, ULTRA] {
                    assert_eq!(starts[n].0["settings.ini:directional_shadow_quality"], if large { "ultra" } else { "high" }, "{card:?} {n}");
                }
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
    }

    /// 2026-12-29: a preset picked is written whole, over what F1 changed; a start without a pick
    /// leaves F1's change; the player's own rows are never written over.
    #[test]
    fn a_picked_preset_goes_over_f1s_changes_and_a_plain_start_does_not() {
        let dir = tempfile::tempdir().unwrap();
        for card in CARDS {
            let mut c = on(card, dir.path(), LOW);
            c.preset = IDS[LOW];
            let (home, title) = played_home("");
            cmac::started(&c, home.path());
            let first = rows_of(&title);
            let ini = title.join("settings.ini");
            // F1 changes two of the preset's rows, one it says nothing of, and two of the player's.
            let f1 = |text: String| {
                let mut out: Vec<String> = text
                    .lines()
                    .filter(|l| !["upscaler_mode", "directional_shadow_quality", "motion_blur", "reflection_quality", "vsync"].contains(&l.split('=').next().unwrap().trim()))
                    .map(str::to_owned)
                    .collect();
                out.extend(["upscaler_mode = native", "directional_shadow_quality = ultra", "motion_blur = on", "reflection_quality = ultra", "vsync = f1s"].map(str::to_owned));
                out.join("\r\n") + "\r\n"
            };
            fs::write(&ini, f1(fs::read_to_string(&ini).unwrap())).unwrap();
            let changed = rows_of(&title);
            cmac::started(&c, home.path());
            assert_eq!(rows_of(&title), changed, "{card:?}: a plain start keeps F1's change");

            assert!(!cmac::preset_picked(home.path(), true), "{card:?}");
            let (_, line) = cmac::started(&c, home.path());
            let now = rows_of(&title);
            for key in ["upscaler_mode", "directional_shadow_quality"] {
                let key = format!("settings.ini:{key}");
                assert_eq!(now.get(&key), first.get(&key), "{card:?}: {key}");
            }
            assert_eq!(now["settings.ini:reflection_quality"], "default", "{card:?}: the game's own");
            assert_eq!((now["settings.ini:vsync"].as_str(), now["settings.ini:motion_blur"].as_str()), ("f1s", "on"), "{card:?}: the player's own");
            assert!(line.starts_with("Performance (low), values handed to the engine: console=series-s ") && !line.contains('\n'), "{card:?}: {line}");
            assert!(line.contains(" rr_raw=default "), "{card:?}: {line}");
            assert!(line.contains(" directional_shadow_quality=medium ") && line.contains(" texture_detail=1 "), "{card:?}: {line}");

            // Once only: F1's next change stays again. And taken back, as Undo does, nothing is forced.
            fs::write(&ini, f1(fs::read_to_string(&ini).unwrap())).unwrap();
            cmac::started(&c, home.path());
            assert_eq!(rows_of(&title), changed, "{card:?}: once only");
            cmac::preset_picked(home.path(), true);
            assert!(cmac::preset_picked(home.path(), false), "{card:?}");
            let (_, line) = cmac::started(&c, home.path());
            assert_eq!(rows_of(&title), changed, "{card:?}: undone");
            // The line says what the engine is really handed, F1's change with it.
            assert!(line.contains(" upscaler_mode=native ") && line.contains(" motion_blur=on "), "{card:?}: {line}");
        }
        // Best picture has a row for the sync interval: the player's all the same.
        let mut c = on(Card::Radeon, dir.path(), ULTRA);
        c.preset = IDS[ULTRA];
        let (home, title) = played_home("");
        cmac::started(&c, home.path());
        let ini = title.join("settings.ini");
        let text = fs::read_to_string(&ini).unwrap();
        let f1: Vec<&str> = text.lines().filter(|l| !l.starts_with("sync_interval") && !l.starts_with("upscaler_mode")).collect();
        fs::write(&ini, f1.join("\r\n") + "\r\nsync_interval = 2\r\nupscaler_mode = native\r\n").unwrap();
        cmac::preset_picked(home.path(), true);
        cmac::started(&c, home.path());
        let now = rows_of(&title);
        assert_eq!((now["settings.ini:sync_interval"].as_str(), now["settings.ini:upscaler_mode"].as_str()), ("2", "quality"));

        for n in 0..CUSTOM {
            assert!(writes_whole(Action::Use(n)) && writes_whole(Action::Pick(n)));
        }
        assert!(writes_whole(Action::ResetAll) && !writes_whole(Action::Use(CUSTOM)) && !writes_whole(Action::Pick(CUSTOM + 1)) && !writes_whole(Action::Undo));
    }

    /// The keys of F1's rows: those of its `settings.ini`, then every other, read from the
    /// engine's own two tables and the menu's layout. (Buttons, and three rows that stand for
    /// another row or are kept outside F1's files, are left out.)
    fn f1_keys() -> (std::collections::BTreeSet<String>, std::collections::BTreeSet<String>) {
        // (`frame_pacing`: its row goes with the smooth frame pacing change, which has it always on.)
        const NO_ROW: [&str; 9] = ["recommend", "export", "import", "restart", "exit", "frame_cap_typed", "keyboard_driving", "heap", "frame_pacing"];
        let table = |source: &str, from: &str, marks: &[&str]| {
            let body = &source[source.find(from).unwrap_or_else(|| panic!("{from}"))..];
            let body = &body[..body.find("\n];").expect("the table's end")];
            let after = |mark: &str| body.split(mark).skip(1).filter_map(|s| s.trim_start().strip_prefix('"')?.split('"').next()).map(str::to_owned).collect::<Vec<_>>();
            marks.iter().flat_map(|m| after(m)).collect::<std::collections::BTreeSet<_>>()
        };
        let settings = table(include_str!("../../../../../nvidia/cmac/crates/cmac-game/src/settings.rs"), "pub const SETTINGS: &[Setting] = &[", &["key: ", "untested(", "fov("]);
        let mut menu = table(include_str!("../../../../../nvidia/cmac/crates/cmac-hle/src/settings/extra.rs"), "const STARTS: &[Start] = &[", &["key: "]);
        assert!(settings.len() > 100 && menu.len() > 70, "{} {}", settings.len(), menu.len());
        menu.extend(mudskipper_menu::rows::placed().map(|(_, _, k)| k.trim_start_matches(['+', '*']).to_owned()));
        menu.extend(cmac::experimental::STARTS.map(|(k, _)| k.to_owned()));
        menu.retain(|k| !NO_ROW.contains(&k.as_str()) && !settings.contains(k));
        (settings, menu)
    }

    /// 2026-12-29: every row F1 has is either one a picked preset writes (the picture and the
    /// speed) or the player's own, so that a new row fails here until it is sorted
    /// (`cmac::PRESET_SETS`, `cmac::PLAYERS_ROWS`).
    #[test]
    fn every_row_of_f1_is_a_presets_or_the_players() {
        let (settings, menu) = f1_keys();
        let picked: Vec<&str> = cmac::picked_rows().collect();
        let sorted: Vec<&str> = picked.iter().chain(cmac::PLAYERS_ROWS).copied().collect();
        for key in settings.iter().chain(&menu) {
            assert_eq!(sorted.iter().filter(|k| *k == key).count(), 1, "{key}: in neither list, or twice");
        }
        for key in &sorted {
            assert!(settings.contains(*key) || menu.contains(*key), "{key}: no row of F1's");
        }
    }

    /// 2026-12-29: the engine's rows by name, on the side each was decided to be on.
    #[test]
    fn the_engines_speed_rows_are_a_presets_and_its_shaders_the_players() {
        const SPEED: [&str; 10] = [
            "thin_scheduler",
            "thin_threads",
            "thread_roles",
            "occlusion_avx512",
            "next_heap_ahead",
            "tls_direct",
            "job_futex",
            "sysdep_queue_wake",
            "lock_shard",
            "inline_compute_v2",
        ];
        const KEPT: [&str; 33] = [
            "motion_blur",
            "motion_blur_limit",
            "motion_blur_scale",
            "depth_of_field",
            "vignette",
            "aim_vignette",
            "dark_edges",
            "film_grain",
            "lens_flares",
            "heat_haze",
            "rt_nvapi_native",
            "lds_auto_trim",
            "shader_translator",
            "shader_tuning",
            "const_learn",
            "library",
            "library_prefetch",
            "nvapi_cvv",
            "driver_background",
            "pipeline_wait",
            "cache_cleanup",
            "stream_budget",
            "card_budget",
            "sync_interval",
            "scaling_mode",
            "fg_backend",
            "fg_camera",
            "mfg_unlocker",
            "sl_hudless",
            "yellow_cast",
            "gamma",
            "exposure",
            "frame_rate",
        ];
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        for key in SPEED {
            assert!(cmac::presets_row(key) && !cmac::PLAYERS_ROWS.contains(&key), "{key}");
            let name = if key == "thin_threads" { "CMAC_THIN_THREADS".to_owned() } else { format!("start.{key}") };
            set(&mut c, &name, "0");
            let mut own = Choices { maker: Maker::Amd, ..Choices::default() };
            preset(&mut own, MEDIUM);
            set(&mut own, &name, "0");
            assert_eq!(look_word(&own), "own", "{name}: a change of the preset");
        }
        for key in KEPT {
            assert!(!cmac::presets_row(key) && cmac::PLAYERS_ROWS.contains(&key), "{key}");
        }
        // (These two are other shaders: a pick leaves the launcher's own copy too.)
        for name in ["start.rt_nvapi_native", "start.lds_auto_trim"] {
            let mut own = Choices { maker: Maker::Amd, ..Choices::default() };
            preset(&mut own, MEDIUM);
            set(&mut own, name, "0");
            assert_eq!(look_word(&own), IDS[MEDIUM], "{name}: no change of the preset");
            preset(&mut own, MEDIUM);
            assert_eq!(extra(&own, name), Some("0"), "{name}");
        }
        let before = c.clone();
        let undo = Undo::capture(&c);
        preset(&mut c, MEDIUM);
        for key in SPEED {
            assert!(!c.extra.contains(key), "{key}: {}", c.extra);
        }
        assert!(!c.extra.contains("CMAC_THIN_THREADS"), "{}", c.extra);
        undo.apply(&mut c);
        for name in ["CMAC_THIN_THREADS", "start.thin_scheduler", "start.inline_compute_v2", "start.job_futex"] {
            assert_eq!((extra(&c, name), extra(&before, name)), (Some("0"), Some("0")), "{name}");
        }
    }

    /// 2026-12-29: no row the five presets differ in, on one card or another, is missing from what
    /// a pick writes over F1, so a pick gives the same picture every time.
    #[test]
    fn a_pick_writes_every_row_the_five_presets_differ_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut differ = std::collections::BTreeSet::new();
        for (small, large) in [(false, false), (true, false), (false, true)] {
            SMALL_FOR_TEST.set(small);
            LARGE_FOR_TEST.set(large);
            for card in CARDS {
                let mut before: Option<std::collections::BTreeMap<String, String>> = None;
                for n in 0..CUSTOM {
                    let mut c = on(card, dir.path(), n);
                    if card.rtx() {
                        fs::write(dir.path().join(format!("{card:?}")).join("nvngx_dlssd.dll"), b"x").unwrap();
                    }
                    c.preset = IDS[n];
                    let (home, title) = played_home("");
                    let (env, _) = cmac::started(&c, home.path());
                    let mut rows: std::collections::BTreeMap<String, String> =
                        rows_of(&title).into_iter().map(|(k, v)| (k.split_once(':').unwrap().1.to_owned(), v)).collect();
                    // (Handed as a switch: F1's row of the same name.)
                    for (switch, key) in [
                        ("CMAC_TEXTURE_DETAIL", "texture_detail"),
                        ("CMAC_DEPTH_OF_FIELD", "depth_of_field"),
                        ("CMAC_DRAW_SCALE", "draw_scale"),
                        ("CMAC_CROWD_DENSITY", "crowd_density"),
                        ("CMAC_TRAFFIC_DENSITY", "traffic_density"),
                        ("CMAC_AIM_VIGNETTE", "aim_vignette"),
                        ("CMAC_DARK_EDGES", "dark_edges"),
                        ("CMAC_HEAT_HAZE", "heat_haze"),
                        ("CMAC_RT_QUALITY", "rt_quality"),
                    ] {
                        if let Some(v) = env.get(switch) {
                            rows.insert(key.to_owned(), v.clone());
                        }
                    }
                    rows.retain(|_, v| !["default", "", "full"].contains(&v.as_str()));
                    if let Some(before) = &before {
                        differ.extend(rows.iter().filter(|(k, v)| before.get(*k) != Some(v)).map(|(k, _)| k.clone()));
                    }
                    before = Some(rows);
                }
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
        // (The last is what was there before Best picture.)
        let missing: Vec<&String> = differ.iter().filter(|k| !cmac::presets_row(k) && *k != "preset_before").collect();
        assert!(missing.is_empty(), "the presets differ in it, a pick does not write it: {missing:?}");
    }

    /// 2026-12-29: with every row of F1's at an old value, a pick of any preset (from none, from
    /// itself or from another) leaves none of it in the picture and the speed: F1's files are those
    /// of the same pick over clean ones, but for the player's own rows, which all stay. On an RTX,
    /// a Radeon and another card, in F1's two files and in the settings store.
    #[test]
    fn a_pick_leaves_only_the_players_own_rows_of_f1() {
        const OLD: &str = "f1s";
        // (Before any start of the launcher's it writes what it hands over, as ever: of the player's
        // rows, those it hands nothing for stay then.)
        const NOT_HANDED: [&str; 5] = ["sync_interval", "frame_warp", "scaling_mode", "stream_budget", "card_budget"];
        let not_handed = |key: &str| NOT_HANDED.contains(&key) || EFFECT_ROWS.contains(&key);
        type Rows = std::collections::BTreeMap<String, String>;
        let (settings, menu) = f1_keys();
        let dir = tempfile::tempdir().unwrap();
        // F1's rows after the pick of `n`, with the old values there before it (`old`) or not.
        let after = |card: Card, in_store: bool, from: Option<usize>, n: usize, old: bool| -> Rows {
            use mudskipper_menu::store::{CMAC, CMAC_MENU, Store};
            let (home, title) = played_home("");
            let store = in_store.then(|| Store::at(home.path()));
            let start = |n: usize| {
                let mut c = on(card, dir.path(), n);
                c.preset = IDS[n];
                // (No sync interval chosen in the launcher: one is handed over as chosen.)
                set(&mut c, "ini.sync_interval", "");
                match &store {
                    Some(store) => cmac::started_in_store(&c, home.path(), store),
                    None => drop(cmac::started(&c, home.path())),
                }
            };
            let read = |file: &str, part: &str| match &store {
                Some(store) => store.read(part).unwrap_or_default(),
                None => fs::read_to_string(title.join(file)).unwrap(),
            };
            let files = [("settings.ini", CMAC, &settings), ("menu_style.ini", CMAC_MENU, &menu)];
            if let Some(from) = from {
                start(from);
            }
            if old {
                for (file, part, keys) in files {
                    let mut lines: Vec<String> = read(file, part).lines().filter(|l| !keys.contains(l.split('=').next().unwrap().trim())).map(str::to_owned).collect();
                    lines.extend(keys.iter().map(|k| format!("{k} = {OLD}")));
                    let text = lines.join("\r\n") + "\r\n";
                    match &store {
                        Some(store) => store.write(part, &text).unwrap(),
                        None => fs::write(title.join(file), text).unwrap(),
                    }
                }
            }
            cmac::preset_picked(home.path(), true);
            start(n);
            // (And at the plain start after it.)
            start(n);
            files
                .iter()
                .flat_map(|(file, part, _)| read(file, part).lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect::<Vec<_>>())
                .collect()
        };
        // What the engine has of the picture and the speed: a row at rest is no row.
        let picture = |rows: &Rows| -> Rows {
            let mut rows = rows.clone();
            rows.retain(|k, v| k != "preset_before" && !cmac::PLAYERS_ROWS.contains(&k.as_str()) && v != "default" && !(k == "texture_detail" && v == "full"));
            rows
        };
        for card in [Card::Radeon, Card::Rtx4050WithDll, Card::Other] {
            for n in 0..CUSTOM {
                let clean = picture(&after(card, false, None, n, false));
                for in_store in [false, true] {
                    for from in [None, Some(LOW), Some(ULTRA)] {
                        let what = format!("{card:?} store={in_store} {from:?} > {n}");
                        let now = after(card, in_store, from, n, true);
                        let left: Vec<&str> = cmac::picked_rows().filter(|k| now.get(*k).is_some_and(|v| v == OLD)).collect();
                        assert!(left.is_empty(), "{what}: F1's old value left: {left:?}");
                        assert_eq!(picture(&now), clean, "{what}");
                        for key in cmac::PLAYERS_ROWS.iter().filter(|k| from.is_some() || not_handed(k)) {
                            assert_eq!(now.get(*key).map(String::as_str), Some(OLD), "{what}: {key}, the player's own");
                        }
                    }
                }
            }
        }
    }

    /// 2026-12-29: the real way of the launcher: rows changed in F1 are followed into the launcher's
    /// choices, a preset is picked, the game started. F1's files are those of the same pick with
    /// nothing changed, but for the player's own rows; Undo brings back what was followed.
    #[test]
    fn a_pick_takes_off_what_was_followed_from_f1_and_undo_brings_it_back() {
        // Changed in F1, each to a value of its own; the launcher follows the first ones, and the
        // two after them are its own rows.
        const FOLLOWED: [(&str, &str, &str); 4] =
            [("start.full_reflections", "full_reflections", "1"), ("start.hair_tile_shadows", "hair_tile_shadows", "0"), ("start.aniso16", "aniso16", "0"), ("start.texture_sharpness", "texture_sharpness", "soft")];
        const CHOSEN: [(&str, &str, &str); 2] = [("ini.vignette", "vignette", "off"), ("ini.rain_fix", "rain_fix", "off")];
        const OTHERS: [(&str, &str); 14] = [
            ("rr_raw", "0"),
            ("dlss_int8", "m-int8"),
            ("xess_fg", "2"),
            ("neural_rendering", "on"),
            ("neural_rendering_style", "f1s"),
            ("upscaler_mode", "ultra performance"),
            ("upscaler_sharpening", "0.5"),
            ("frame_generation", "off"),
            ("reflex", "boost"),
            ("ray_reconstruction", "on"),
            ("ray_tracing", "0"),
            ("mirror_quality", "ultra"),
            ("film_grain", "off"),
            ("motion_blur", "off"),
        ];
        let (settings, _) = f1_keys();
        let dir = tempfile::tempdir().unwrap();
        let write = |title: &Path, key: &str, value: &str| {
            let file = title.join(if settings.contains(key) { "settings.ini" } else { "menu_style.ini" });
            let mut lines: Vec<String> = fs::read_to_string(&file).unwrap().lines().filter(|l| l.split('=').next().unwrap().trim() != key).map(str::to_owned).collect();
            lines.push(format!("{key} = {value}"));
            fs::write(&file, lines.join("\r\n") + "\r\n").unwrap();
        };
        let picture = |title: &Path| {
            let mut rows = rows_of(title);
            rows.retain(|k, v| {
                let key = k.split_once(':').unwrap().1;
                key != "preset_before" && !cmac::PLAYERS_ROWS.contains(&key) && v != "default" && !(key == "texture_detail" && v == "full")
            });
            rows
        };
        for card in [Card::Rtx4050WithDll, Card::Radeon] {
            for from in [LOW, HIGH] {
                for n in [LOW, MEDIUM, ULTRA] {
                    let what = format!("{card:?} {from} > {n}");
                    // One start with `from`; F1 changed or not; the launcher opened; then the pick.
                    let played = |changed: bool| {
                        let (home, title) = played_home("");
                        LIST.with_borrow_mut(|l| *l = List::default());
                        let mut c = card.choices(dir.path());
                        picked(home.path(), &mut c, Action::Pick(from), from);
                        cmac::started(&c, home.path());
                        if changed {
                            for (_, key, value) in FOLLOWED {
                                write(&title, key, value);
                            }
                            for (key, value) in OTHERS {
                                write(&title, key, value);
                            }
                            write(&title, "yellow_cast", "50");
                            assert!(cmac::follow_menu(&mut c, home.path()), "{what}");
                            for (row, key, value) in CHOSEN {
                                set(&mut c, row, value);
                                write(&title, key, value);
                            }
                            for (row, _, value) in FOLLOWED.into_iter().chain(CHOSEN) {
                                assert_eq!(extra(&c, row), Some(value), "{what}: {row}");
                            }
                        }
                        (home, title, c)
                    };
                    let (home, title, mut c) = played(false);
                    picked(home.path(), &mut c, Action::Pick(n), n);
                    cmac::started(&c, home.path());
                    let clean = picture(&title);

                    let (home, title, mut c) = played(true);
                    let before = c.clone();
                    picked(home.path(), &mut c, Action::Pick(n), n);
                    LIST.with_borrow(|l| assert_eq!(in_use(l, &c), (n, false), "{what}"));
                    assert_eq!(look_word(&c), IDS[n], "{what}");
                    cmac::started(&c, home.path());
                    assert_eq!(picture(&title), clean, "{what}");
                    assert_eq!((extra(&c, "start.yellow_cast"), rows_of(&title)["menu_style.ini:yellow_cast"].as_str()), (Some("50"), "50"), "{what}: the player's own");
                    for key in ["vignette", "film_grain", "motion_blur"] {
                        assert_eq!(rows_of(&title)[&format!("settings.ini:{key}")], "off", "{what}: {key}, the player's own");
                    }
                    // Undo after that start: each is there again, in the launcher and in F1's files.
                    assert!(undone(home.path(), &mut c), "{what}");
                    for key in layers() {
                        assert_eq!(extra(&c, key).unwrap_or(""), extra(&before, key).unwrap_or(""), "{what}: {key}");
                    }
                    cmac::started(&c, home.path());
                    for (_, key, value) in FOLLOWED.into_iter().chain(CHOSEN) {
                        assert!(rows_of(&title).iter().any(|(k, v)| k.split_once(':').unwrap().1 == key && v == value), "{what}: {key} after Undo");
                    }
                    // Undo before any start leaves them as F1 had them.
                    let (home, title, mut c) = played(true);
                    picked(home.path(), &mut c, Action::Pick(n), n);
                    assert!(undone(home.path(), &mut c), "{what}");
                    cmac::started(&c, home.path());
                    for (_, key, value) in FOLLOWED.into_iter().chain(CHOSEN).chain([("", "mirror_quality", "ultra"), ("", "film_grain", "off")]) {
                        assert!(rows_of(&title).iter().any(|(k, v)| k.split_once(':').unwrap().1 == key && v == value), "{what}: {key} kept by Undo");
                    }
                }
            }
        }
        forget_undo();
    }

    /// 2026-12-29: a preset takes off every row of the picture that is kept in Extra as F1's own, and
    /// one of them set after it is a change of the preset, never of a saved profile; the warm tint
    /// is the player's own.
    #[test]
    fn a_row_kept_as_f1s_own_is_a_change_of_the_preset() {
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            for n in 0..CUSTOM {
                let mut plain = Choices { maker, ..Choices::default() };
                let mut list = List::default();
                preset(&mut plain, n);
                list.base = key_at(&list, n);
                assert_eq!(in_use(&list, &plain), (n, false), "{maker:?} {n}: untouched");
                for key in cmac::picked_rows() {
                    let (name, value) = match (cmac::test_build::row(key), cmac::experimental::field(key)) {
                        (Some(row), _) => (format!("start.{key}"), row.values[1].0),
                        (_, Some(f)) if key != "ray_reconstruction" => (pro_key(key), *f.values.iter().find(|v| extra(&plain, &pro_key(key)) != Some(**v)).unwrap()),
                        _ => continue,
                    };
                    let mut c = plain.clone();
                    set(&mut c, &name, value);
                    assert_eq!((in_use(&list, &c), look_word(&c)), ((n, true), "own"), "{maker:?} {n}: {name}");
                    preset(&mut c, n);
                    assert_eq!(extra(&c, &name), extra(&plain, &name), "{maker:?} {n}: {name}");
                }
                let mut c = plain.clone();
                set(&mut c, "start.yellow_cast", "50");
                assert_eq!(in_use(&list, &c), (n, false), "{maker:?} {n}");
                preset(&mut c, n);
                assert_eq!(extra(&c, "start.yellow_cast"), Some("50"), "{maker:?} {n}");
                // A saved profile, in use with one of them set.
                list.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: Picture::capture(&plain) });
                list.base = key_at(&list, CUSTOM + 1);
                set(&mut c, "start.full_reflections", "1");
                assert_eq!(in_use(&list, &c), (CUSTOM + 1, false), "{maker:?} {n}");
            }
        }
    }

    /// Whether a preset waits in `root` to be written whole at the next start.
    fn waits(root: &Path) -> bool {
        cmac::F1_FOR_TEST.set(Some(root.to_owned()));
        let waits = cmac::pick_waits();
        cmac::F1_FOR_TEST.set(None);
        waits
    }

    /// 2026-12-29: the buttons themselves ([`settle`], all `perform` does for them once nothing is
    /// left to ask): Pick and Use of a preset and Reset all have it written whole at the next
    /// start, a saved profile and an imported one do not; Undo after Reset all takes it back,
    /// whatever was done before it.
    #[test]
    fn every_button_says_whether_the_next_start_writes_the_preset_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (home, _title) = played_home("");
        let root = home.path();
        let other = Picture::capture(&on(Card::Radeon, dir.path(), HIGH));
        LIST.with_borrow_mut(|l| {
            *l = List::default();
            l.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: other.clone() });
        });
        let mut c = Card::Radeon.choices(dir.path());
        let press = |c: &mut Choices, a: Action| settle(root, c, a, matches!(a, Action::Import).then_some(&other)).unwrap();
        cmac::started(&c, root);
        for (a, writes) in [
            (Action::Pick(LOW), true),
            (Action::Import, false),
            (Action::Use(MEDIUM), true),
            (Action::Pick(CUSTOM + 1), false),
            (Action::ResetAll, true),
            (Action::Use(CUSTOM + 1), false),
        ] {
            assert!(press(&mut c, a));
            assert_eq!(waits(root), writes, "after {}", writes_whole(a));
        }
        cmac::started(&c, root);
        // Reset all over an action with an Undo of its own, one that says nothing of a pick, or none.
        for before in ["pick", "saved", "import", "custom", "console", "none"] {
            press(&mut c, Action::Pick(LOW));
            cmac::started(&c, root);
            forget_undo();
            match before {
                "pick" => drop(press(&mut c, Action::Pick(MEDIUM))),
                "saved" => drop(press(&mut c, Action::Pick(CUSTOM + 1))),
                "import" => drop(press(&mut c, Action::Import)),
                "custom" => drop(press(&mut c, Action::Pick(CUSTOM))),
                "console" => keep_for_undo(&c),
                _ => {}
            }
            assert!(press(&mut c, Action::ResetAll) && waits(root), "{before}");
            assert_eq!(press(&mut c, Action::Undo), before != "none", "{before}");
            assert_eq!(waits(root), before == "none", "{before}: Undo");
            cmac::started(&c, root);
            assert!(!waits(root), "{before}: written");
        }
        // A pick that waited before a change with an Undo, then Reset all: it waits again.
        press(&mut c, Action::Pick(LOW));
        keep_for_undo(&c);
        press(&mut c, Action::ResetAll);
        press(&mut c, Action::Undo);
        assert!(waits(root) && look_word(&c) == IDS[LOW]);
        // Two picks, written by a start, then Reset all: what waited before the start is over.
        press(&mut c, Action::Pick(LOW));
        press(&mut c, Action::Pick(MEDIUM));
        cmac::started(&c, root);
        press(&mut c, Action::ResetAll);
        press(&mut c, Action::Undo);
        assert!(!waits(root), "a start came between");
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-29: between a pick and the start after it F1's files hold what was there before the
    /// pick: the launcher opened again takes none of it over, but what F1 has of the player's own;
    /// after the start it follows F1 as ever.
    #[test]
    fn f1s_old_values_are_not_followed_while_a_pick_waits() {
        let dir = tempfile::tempdir().unwrap();
        // What the launcher can refuse at first (its upscaler or rays off) and would take after the pick.
        const REFUSED: [(&str, &str, &str); 7] = [
            ("settings.ini", "upscaler_mode", "ultra performance"),
            ("settings.ini", "frame_generation", "4x"),
            ("settings.ini", "neural_rendering", "on"),
            ("settings.ini", "ray_reconstruction", "on"),
            ("settings.ini", "reflex", "boost"),
            ("menu_style.ini", "full_reflections", "1"),
            ("menu_style.ini", "thin_scheduler", "cmac"),
        ];
        let write = |title: &Path, file: &str, key: &str, value: &str| {
            let file = title.join(file);
            let mut lines: Vec<String> = fs::read_to_string(&file).unwrap().lines().filter(|l| l.split('=').next().unwrap().trim() != key).map(str::to_owned).collect();
            lines.push(format!("{key} = {value}"));
            fs::write(&file, lines.join("\r\n") + "\r\n").unwrap();
        };
        for card in [Card::Rtx4050WithDll, Card::Radeon] {
            for n in [LOW, MEDIUM, ULTRA] {
                let what = format!("{card:?} {n}");
                let (home, title) = played_home("");
                LIST.with_borrow_mut(|l| *l = List::default());
                let mut c = card.choices(dir.path());
                (c.fsr, c.framegen, c.ray_tracing) = (0, false, false);
                cmac::started(&c, home.path());
                for (file, key, value) in REFUSED {
                    write(&title, file, key, value);
                }
                picked(home.path(), &mut c, Action::Pick(n), n);
                let chosen = c.clone();
                assert!(!cmac::follow_menu(&mut c, home.path()), "{what}");
                assert_eq!(c, chosen, "{what}");
                // The player's own, changed in F1, is followed all the same, and the pick still waits.
                write(&title, "menu_style.ini", "yellow_cast", "50");
                assert!(cmac::follow_menu(&mut c, home.path()), "{what}");
                assert_eq!(extra(&c, "start.yellow_cast"), Some("50"), "{what}");
                assert_eq!(c.fsr, chosen.fsr, "{what}");
                assert!(waits(home.path()), "{what}");
                // After the start: nothing to follow, then F1's next change is.
                cmac::started(&c, home.path());
                let started = c.clone();
                assert!(!cmac::follow_menu(&mut c, home.path()), "{what}");
                assert_eq!(c, started, "{what}");
                write(&title, "settings.ini", "upscaler_mode", "ultra performance");
                write(&title, "menu_style.ini", "full_reflections", "1");
                assert!(cmac::follow_menu(&mut c, home.path()), "{what}");
                assert_eq!((c.fsr, extra(&c, "start.full_reflections")), (ULTRA_PERFORMANCE, Some("1")), "{what}");
            }
        }
        forget_undo();
    }

    /// 2026-12-29: while a pick waits, Settings shows what the preset gives a row of F1's, not F1's
    /// old value, and a value chosen there reaches F1's file, the old one too.
    #[test]
    fn settings_shows_the_preset_and_keeps_a_choice_while_a_pick_waits() {
        use settings::{Id, catalog};
        let dir = tempfile::tempdir().unwrap();
        let field = |key: &str| cmac::experimental::field(key).unwrap();
        let (home, title) = played_home("reflection_quality = ultra\r\nmirror_quality = low\r\nray_reconstruction = on\r\n");
        let root = home.path();
        cmac::F1_FOR_TEST.set(Some(root.to_owned()));
        LIST.with_borrow_mut(|l| *l = List::default());
        let mut c = Card::Rtx4050WithDll.choices(dir.path());
        set(&mut c, "ini.mirror_quality", "");
        cmac::started(&c, root);
        let shown = |c: &Choices, key: &'static str| field(key).values[catalog::options(Id::Ini(key), c).1];
        let at = |key: &str, value: &str| field(key).values.iter().position(|v| *v == value).unwrap();
        assert_eq!((shown(&c, "reflection_quality"), shown(&c, "mirror_quality")), ("ultra", "low"), "F1's");

        settle(root, &mut c, Action::Pick(MEDIUM), None).unwrap();
        let own = field("reflection_quality").values[cmac::experimental::own_at("reflection_quality")];
        assert!(own != "ultra");
        assert_eq!(shown(&c, "reflection_quality"), own, "the game's own, as Balanced has it");
        assert!(!in_use_now(&c).1);
        // Balanced's own value of it chosen is no change; F1's old one is, and it is kept.
        catalog::set(Id::Ini("reflection_quality"), at("reflection_quality", own), &mut c);
        assert_eq!(extra(&c, "ini.reflection_quality"), None);
        catalog::set(Id::Ini("reflection_quality"), at("reflection_quality", "ultra"), &mut c);
        assert_eq!((extra(&c, "ini.reflection_quality"), shown(&c, "reflection_quality")), (Some("ultra"), "ultra"));
        // Chosen a second time it stays.
        catalog::set(Id::Ini("reflection_quality"), at("reflection_quality", "ultra"), &mut c);
        assert_eq!(extra(&c, "ini.reflection_quality"), Some("ultra"));
        // Ray Reconstruction off, whatever F1 had.
        catalog::set(Id::Ini("ray_reconstruction"), at("ray_reconstruction", "off"), &mut c);
        assert!(!more_better::ray_reconstruction_on(&c));
        cmac::started(&c, root);
        let rows = rows_of(&title);
        assert_eq!(rows["settings.ini:reflection_quality"], "ultra");
        assert_ne!(rows["settings.ini:mirror_quality"], "low");
        assert_ne!(rows["settings.ini:ray_reconstruction"], "on");

        // Best picture's levels that the launcher has no value for.
        settle(root, &mut c, Action::Pick(ULTRA), None).unwrap();
        assert_eq!((extra(&c, "ini.bvh_quality"), shown(&c, "bvh_quality")), (None, "ultra"));
        // After the start F1's file says it again.
        cmac::started(&c, root);
        assert_eq!(shown(&c, "bvh_quality"), "ultra");
        let text = fs::read_to_string(title.join("settings.ini")).unwrap();
        fs::write(title.join("settings.ini"), text.replace("bvh_quality = ultra", "bvh_quality = low")).unwrap();
        assert_eq!(shown(&c, "bvh_quality"), "low");

        // Custom while a pick waits: a row's Reset and Reset all take the player's own choice off.
        settle(root, &mut c, Action::Pick(MEDIUM), None).unwrap();
        settle(root, &mut c, Action::Pick(CUSTOM), None).unwrap();
        let id = Id::Ini("reflection_quality");
        for all in [false, true] {
            catalog::set(id, at("reflection_quality", "ultra"), &mut c);
            assert!(cmac::pick_waits() && extra(&c, "ini.reflection_quality") == Some("ultra"));
            let rest = catalog::default_of(id, &catalog::defaults(&c));
            assert_eq!(field("reflection_quality").values[rest], own, "the default");
            if all {
                settings::reset(&mut c, None).unwrap();
            } else {
                catalog::set(id, rest, &mut c);
            }
            assert_eq!((extra(&c, "ini.reflection_quality"), shown(&c, "reflection_quality")), (None, own), "all: {all}");
        }
        cmac::F1_FOR_TEST.set(None);
        forget_undo();
    }

    fn read_only(file: &Path, on: bool) {
        let mut p = fs::metadata(file).unwrap().permissions();
        p.set_readonly(on);
        fs::set_permissions(file, p).unwrap();
    }

    /// 2026-12-29: a pick one of whose files could not be written, then a saved profile: no level of
    /// the preset stays in F1's files, after one start or two, and whichever was in use before.
    #[test]
    fn a_pick_half_written_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let mine = Picture::capture(&on(Card::Radeon, dir.path(), MEDIUM));
        // F1's rows at the end, where `held` can not be written at the first start.
        let ends = |before: Option<usize>, n: usize, held: Option<&str>, starts: usize| {
            let (home, title) = played_home("");
            let root = home.path();
            LIST.with_borrow_mut(|l| {
                *l = List::default();
                l.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: mine.clone() });
            });
            let mut c = Card::Radeon.choices(dir.path());
            if let Some(before) = before {
                settle(root, &mut c, Action::Pick(before), None).unwrap();
                cmac::started(&c, root);
            }
            settle(root, &mut c, Action::Pick(n), None).unwrap();
            for start in 0..starts {
                let held = held.filter(|_| start == 0);
                if let Some(held) = held {
                    read_only(&title.join(held), true);
                }
                cmac::started(&c, root);
                if let Some(held) = held {
                    read_only(&title.join(held), false);
                }
                assert_eq!(waits(root), held.is_some(), "{n} {held:?}");
            }
            settle(root, &mut c, Action::Pick(CUSTOM + 1), None).unwrap();
            cmac::started(&c, root);
            let mut rows = rows_of(&title);
            // (A row a saved profile leaves as it is when every file was written, too.)
            rows.retain(|k, v| k != "settings.ini:frame_generator" && v != "default" && !v.is_empty());
            rows
        };
        for (before, n) in [(None, ULTRA), (None, POTATO), (Some(ULTRA), POTATO)] {
            let clean = ends(before, n, None, 1);
            for held in ["settings.ini", "menu_style.ini"] {
                for starts in [1, 2] {
                    assert_eq!(ends(before, n, Some(held), starts), clean, "{before:?} {n} {held} {starts}");
                }
            }
        }
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-29: a file kept read-only: the start after the pick and one more write the preset,
    /// then F1's changes in the other file stay.
    #[test]
    fn a_file_kept_read_only_ends_the_pick_after_two_starts() {
        let dir = tempfile::tempdir().unwrap();
        for (held, free, key) in [("settings.ini", "menu_style.ini", "occlusion_avx512"), ("menu_style.ini", "settings.ini", "reflection_test")] {
            for n in [POTATO, ULTRA] {
                let c = on(Card::Radeon, dir.path(), n);
                let (home, title) = played_home("");
                cmac::preset_picked(home.path(), true);
                read_only(&title.join(held), true);
                for start in 0..5 {
                    let text = fs::read_to_string(title.join(free)).unwrap();
                    let other: Vec<&str> = text.lines().filter(|l| !l.starts_with(key)).collect();
                    fs::write(title.join(free), other.join("\r\n") + &format!("\r\n{key} = f1s\r\n")).unwrap();
                    cmac::started(&c, home.path());
                    let stays = rows_of(&title).get(&format!("{free}:{key}")).is_some_and(|v| v == "f1s");
                    assert_eq!((stays, waits(home.path())), (start > 1, start == 0), "{n} {held}: start {start}");
                }
                read_only(&title.join(held), false);
            }
        }
    }

    /// 2026-12-29: a file or the settings store that can not be written at a start leaves the pick
    /// waiting, and the next start writes it all.
    #[test]
    fn a_pick_that_could_not_be_written_waits_for_the_next_start() {
        use mudskipper_menu::store::{CMAC, Store};
        let dir = tempfile::tempdir().unwrap();
        for n in [LOW, ULTRA] {
            let mut c = on(Card::Radeon, dir.path(), n);
            c.preset = IDS[n];
            let (clean, clean_title) = played_home("");
            cmac::started(&c, clean.path());
            let first = rows_of(&clean_title);
            for held in ["settings.ini", "menu_style.ini"] {
                let (home, title) = played_home("");
                fs::write(title.join("settings.ini"), "mirror_quality = f1s\r\nreflection_test = f1s\r\nupscaler_mode = f1s\r\n").unwrap();
                fs::write(title.join("menu_style.ini"), "full_reflections = f1s\r\nray_tracing = f1s\r\n").unwrap();
                cmac::preset_picked(home.path(), true);
                let file = title.join(held);
                let read_only = |on: bool| {
                    let mut p = fs::metadata(&file).unwrap().permissions();
                    p.set_readonly(on);
                    fs::set_permissions(&file, p).unwrap();
                };
                read_only(true);
                cmac::started(&c, home.path());
                read_only(false);
                assert!(waits(home.path()), "{n}: {held}");
                cmac::started(&c, home.path());
                assert!(!waits(home.path()), "{n}: {held}");
                let now = rows_of(&title);
                assert!(!now.values().any(|v| v == "f1s"), "{n} {held}: {now:?}");
                for (key, value) in first.iter().filter(|(k, _)| cmac::presets_row(k.split_once(':').unwrap().1)) {
                    assert_eq!(now.get(key), Some(value), "{n} {held}: {key}");
                }
            }
            // The store: its new file can not be made while a folder has the name.
            let (home, _title) = played_home("");
            let store = Store::at(home.path());
            store.write(CMAC, "upscaler_mode = f1s\r\n").unwrap();
            cmac::preset_picked(home.path(), true);
            let fresh = store.path().with_extension("ini.new");
            fs::create_dir(&fresh).unwrap();
            cmac::started_in_store(&c, home.path(), &store);
            fs::remove_dir(&fresh).unwrap();
            assert!(waits(home.path()) && store.read(CMAC).unwrap().contains("f1s"), "{n}: the store");
            cmac::started_in_store(&c, home.path(), &store);
            assert!(!waits(home.path()) && !store.read(CMAC).unwrap().contains("f1s"), "{n}: the store");
        }
    }

    /// 2026-12-29: the question about a preset's new settings has a space between its sentences, in
    /// every language (five had none).
    #[test]
    fn the_new_settings_question_has_a_space_after_each_sentence() {
        for (language, text) in [
            ("en", include_str!("../../../../../crates/mudskipper-core/locales/en.json")),
            ("de", include_str!("../../../../../crates/mudskipper-core/locales/de.json")),
            ("es", include_str!("../../../../../crates/mudskipper-core/locales/es.json")),
            ("fr", include_str!("../../../../../crates/mudskipper-core/locales/fr.json")),
            ("pl", include_str!("../../../../../crates/mudskipper-core/locales/pl.json")),
            ("pt-BR", include_str!("../../../../../crates/mudskipper-core/locales/pt-BR.json")),
            ("tr", include_str!("../../../../../crates/mudskipper-core/locales/tr.json")),
            ("zh-CN", include_str!("../../../../../crates/mudskipper-core/locales/zh-CN.json")),
            ("zh-TW", include_str!("../../../../../crates/mudskipper-core/locales/zh-TW.json")),
        ] {
            for key in ["\"launcher.pop.renew.best\"", "\"launcher.pop.renew.potato\"", "\"launcher.pop.renew.faster\"", "\"launcher.pop.renew.finer\"", "\"launcher.pop.renew.sharper\""] {
                let line = text.lines().find_map(|l| l.trim().strip_prefix(key)).unwrap_or_else(|| panic!("{language}: no {key}"));
                let letters: Vec<char> = line.chars().collect();
                assert!(!letters.windows(2).any(|w| w[0] == '.' && (w[1].is_alphabetic() || w[1] == '¿')), "{language}: {line}");
            }
        }
    }

    /// F1's rows of the picture's effects.
    const EFFECT_ROWS: [&str; 10] = [
        "motion_blur",
        "motion_blur_limit",
        "motion_blur_scale",
        "depth_of_field",
        "vignette",
        "aim_vignette",
        "dark_edges",
        "film_grain",
        "lens_flares",
        "heat_haze",
    ];

    /// 2026-12-31: the picture's effects are the player's. Turned off or on, each stays through a
    /// pick of every preset on every card, in the launcher and in F1's files, and through Reset all
    /// and Undo after it; and none makes the preset a changed one.
    #[test]
    fn no_preset_touches_an_effect() {
        let dir = tempfile::tempdir().unwrap();
        for (small, large) in SIZES {
            SMALL_FOR_TEST.set(small);
            LARGE_FOR_TEST.set(large);
            for card in CARDS {
                for on in [false, true] {
                    let value = |key: &str| match key {
                        "ini.vignette" => if on { "on" } else { "off" },
                        "ini.motion_blur_limit" => if on { "32" } else { "4" },
                        "ini.motion_blur_scale" => if on { "2" } else { "0.25" },
                        _ => if on { "1" } else { "0" },
                    };
                    LIST.with_borrow_mut(|l| *l = List::default());
                    let (home, title) = played_home("");
                    let root = home.path();
                    let mut c = card.choices(dir.path());
                    for key in EFFECTS {
                        set(&mut c, key, value(key));
                    }
                    let was = effects(&c);
                    cmac::started(&c, root);
                    // Each changed in F1 since.
                    let ini = title.join("settings.ini");
                    let text = fs::read_to_string(&ini).unwrap();
                    let other = text.lines().filter(|l| !EFFECT_ROWS.contains(&l.split('=').next().unwrap().trim())).map(str::to_owned);
                    let rows: Vec<String> = other.chain(EFFECT_ROWS.map(|key| format!("{key} = f1s"))).collect();
                    fs::write(&ini, rows.join("\r\n") + "\r\n").unwrap();
                    for n in 0..CUSTOM {
                        let what = format!("{card:?} small={small} large={large} on={on} {}", IDS[n]);
                        picked(root, &mut c, Action::Pick(n), n);
                        assert_eq!(effects(&c), was, "{what}");
                        LIST.with_borrow(|l| assert_eq!(in_use(l, &c), (n, false), "{what}"));
                        assert_eq!(look_word(&c), IDS[n], "{what}");
                        cmac::started(&c, root);
                        let now = rows_of(&title);
                        for key in EFFECT_ROWS {
                            assert_eq!(now[&format!("settings.ini:{key}")], "f1s", "{what}: {key} in F1's file");
                        }
                        // Changed after the pick: still the preset, and neither button takes it back.
                        let mut after = c.clone();
                        for key in EFFECTS {
                            set(&mut after, key, "");
                        }
                        let left = effects(&after);
                        LIST.with_borrow(|l| assert_eq!(in_use(l, &after), (n, false), "{what}: changed after it"));
                        reset_all(root, &mut after).unwrap();
                        assert_eq!(effects(&after), left, "{what}: Reset all");
                        assert!(undone(root, &mut after), "{what}");
                        assert_eq!(effects(&after), left, "{what}: Undo");
                    }
                }
            }
        }
        SMALL_FOR_TEST.set(false);
        LARGE_FOR_TEST.set(false);
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-31: what an earlier launcher's Potato or Performance turned off stays off after the
    /// update, and its player is still in that preset. A saved profile still brings back the blur it
    /// carried, and its Undo what was there.
    #[test]
    fn effects_an_earlier_preset_turned_off_stay_off() {
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            for (n, off) in [(POTATO, &EFFECTS[..5]), (LOW, &EFFECTS[..2])] {
                let mut c = Choices { maker, ..Choices::default() };
                preset(&mut c, n);
                for key in off {
                    set(&mut c, key, "0");
                }
                let l = List { base: key_at(&List::default(), n), ..List::default() };
                assert_eq!(in_use(&l, &c), (n, false), "{maker:?} {n}");
                let was = effects(&c);
                for other in 0..CUSTOM {
                    preset(&mut c, other);
                    assert_eq!(effects(&c), was, "{maker:?} {n} > {other}");
                }
            }
            // A saved profile with the blur off, over one with it on.
            let on = Choices { maker, ..Choices::default() };
            let mut off = on.clone();
            set(&mut off, "CMAC_MOTION_BLUR", "0");
            let mut c = on.clone();
            Picture::capture(&off).apply(&mut c);
            assert_eq!(extra(&c, "CMAC_MOTION_BLUR"), Some("0"), "{maker:?}");
            Undo::of(&on, &c).apply(&mut c);
            assert_eq!(extra(&c, "CMAC_MOTION_BLUR"), None, "{maker:?}: Undo");
        }
    }

    /// 2026-12-31: an "off" of motion blur in F1's file, F1's own or one the launcher wrote before
    /// (its mark has the row), stays through every pick and plain start; Settings' On and Off reach
    /// the file, On over that "off" too.
    #[test]
    fn motion_blur_goes_by_the_player_and_not_by_a_pick() {
        use settings::{Id, catalog};
        let dir = tempfile::tempdir().unwrap();
        let id = Id::Key("CMAC_MOTION_BLUR");
        for card in CARDS {
            for by_launcher in [false, true] {
                let what = format!("{card:?} by the launcher: {by_launcher}");
                let (home, title) = played_home(if by_launcher { "" } else { "motion_blur = off\r\n" });
                let start = |c: &Choices| {
                    cmac::started(c, home.path());
                    rows_of(&title)["settings.ini:motion_blur"].clone()
                };
                let mut c = card.choices(dir.path());
                if by_launcher {
                    set(&mut c, "CMAC_MOTION_BLUR", "0");
                    assert_eq!(start(&c), "off", "{what}");
                    set(&mut c, "CMAC_MOTION_BLUR", "");
                }
                for n in 0..CUSTOM {
                    picked(home.path(), &mut c, Action::Pick(n), n);
                    assert_eq!((start(&c), start(&c)), ("off".to_owned(), "off".to_owned()), "{what}: {n}");
                }
                for (at, value) in [(1, "on"), (0, "off"), (1, "on")] {
                    catalog::set(id, at, &mut c);
                    assert_eq!((catalog::options(id, &c).1, start(&c).as_str()), (at, value), "{what}");
                    picked(home.path(), &mut c, Action::Pick(POTATO), POTATO);
                    assert_eq!((catalog::options(id, &c).1, start(&c).as_str()), (at, value), "{what}: Potato picked");
                }
            }
        }
        forget_undo();
    }

    /// 2026-12-31: an effect F1 has off reads Off in Settings, and On there reaches F1's file, not
    /// the engine's switch. Turned off again in F1, Settings shows that and the next start leaves
    /// it; Off in Settings, where F1 has it off, is no choice of the launcher's.
    #[test]
    fn an_effect_f1_has_off_can_be_turned_on_in_settings() {
        use settings::{Id, catalog};
        let dir = tempfile::tempdir().unwrap();
        let effects = [("CMAC_MOTION_BLUR", "motion_blur"), ("CMAC_DEPTH_OF_FIELD", "depth_of_field"), ("CMAC_AIM_VIGNETTE", "aim_vignette"), ("CMAC_DARK_EDGES", "dark_edges"), ("CMAC_HEAT_HAZE", "heat_haze")];
        for card in CARDS {
            for (switch, row) in effects {
                let what = format!("{card:?} {switch}");
                let id = Id::Key(switch);
                let (home, title) = played_home(&format!("{row} = off\r\n"));
                cmac::F1_FOR_TEST.set(Some(home.path().to_owned()));
                let shown = |c: &Choices| (extra(c, switch).map(str::to_owned), catalog::options(id, c).1);
                let start = |c: &Choices| {
                    assert_eq!(cmac::started(c, home.path()).0.get(switch), None, "{what}");
                    rows_of(&title)[&format!("settings.ini:{row}")].clone()
                };
                let mut c = card.choices(dir.path());
                // (These choices have one of the five off by its switch.)
                set(&mut c, switch, "");
                assert_eq!((shown(&c), start(&c).as_str()), ((None, 0), "off"), "{what}: F1's");
                for _ in 0..2 {
                    catalog::set(id, 1, &mut c);
                    assert_eq!(shown(&c), (Some("1".to_owned()), 1), "{what}");
                    catalog::set(id, 0, &mut c);
                    assert_eq!(shown(&c), (None, 0), "{what}");
                    catalog::set(id, 1, &mut c);
                    assert_eq!((start(&c), start(&c)), ("on".to_owned(), "on".to_owned()), "{what}");
                    assert_eq!(shown(&c), (Some("1".to_owned()), 1), "{what}");
                    assert!(!cmac::follow_menu(&mut c, home.path()), "{what}: nothing changed in F1");
                    // Off in F1.
                    let ini = title.join("settings.ini");
                    let text = fs::read_to_string(&ini).unwrap();
                    fs::write(&ini, text.replace(&format!("{row} = on"), &format!("{row} = off"))).unwrap();
                    assert!(cmac::follow_menu(&mut c, home.path()), "{what}");
                    assert_eq!((shown(&c), start(&c).as_str()), ((None, 0), "off"), "{what}: F1's again");
                }
            }
        }
        cmac::F1_FOR_TEST.set(None);
    }

    /// 2026-12-29: what the buttons do to a preset waiting to be written whole: Pick, Use (its
    /// Reset) and Reset all say so; a saved profile picked or imported takes it back, Custom
    /// leaves it; Undo puts it as it was before, but never after a start.
    #[test]
    fn the_buttons_say_when_a_preset_is_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (home, title) = played_home("");
        let root = home.path();
        let ini = title.join("settings.ini");
        let other = Picture::capture(&on(Card::Radeon, dir.path(), HIGH));
        LIST.with_borrow_mut(|l| {
            *l = List::default();
            l.saved.push(Named { path: PathBuf::from("a.mudprofile"), name: "Mine".into(), picture: other.clone() });
        });
        let mut c = Card::Radeon.choices(dir.path());
        // Whether the next start writes over a level changed in F1, one Potato alone gives a value.
        let writes = |c: &Choices| {
            let text = fs::read_to_string(&ini).unwrap();
            let f1: Vec<&str> = text.lines().filter(|l| !l.starts_with("water_refraction_quality")).collect();
            fs::write(&ini, f1.join("\r\n") + "\r\nwater_refraction_quality = ultra\r\n").unwrap();
            cmac::started(c, root);
            rows_of(&title)["settings.ini:water_refraction_quality"] != "ultra"
        };
        let saved = CUSTOM + 1;
        cmac::started(&c, root);
        assert!(!writes(&c), "nothing picked");

        // A preset picked, and its Reset; once each.
        for a in [Action::Pick(LOW), Action::Use(LOW), Action::Pick(ULTRA), Action::Use(MEDIUM)] {
            let (Action::Pick(n) | Action::Use(n)) = a else { unreachable!() };
            picked(root, &mut c, a, n);
            assert!(writes(&c), "{n}");
            assert!(!writes(&c), "{n}: once");
        }
        // Reset all.
        mark_whole(root, Action::ResetAll);
        assert!(writes(&c) && !writes(&c));
        // Custom keeps the settings and what waits.
        picked(root, &mut c, Action::Pick(LOW), LOW);
        picked(root, &mut c, Action::Pick(CUSTOM), CUSTOM);
        assert!(writes(&c));
        // A saved profile, picked or put back (Discard), and an imported one.
        for a in [Action::Pick(saved), Action::Use(saved)] {
            picked(root, &mut c, Action::Pick(LOW), LOW);
            picked(root, &mut c, a, saved);
            assert_eq!(Picture::capture(&c), other);
            assert!(!writes(&c), "a saved profile after a preset");
        }
        picked(root, &mut c, Action::Pick(LOW), LOW);
        imported(root, &mut c, &other);
        assert_eq!(Picture::capture(&c), other);
        assert!(!writes(&c), "an imported profile after a preset");

        // Undo before a start: as it was before the action.
        picked(root, &mut c, Action::Pick(LOW), LOW);
        assert!(undone(root, &mut c) && !undone(root, &mut c));
        assert!(!writes(&c), "nothing was picked before it");
        for back in [Action::Pick(MEDIUM), Action::Pick(saved), Action::Import] {
            picked(root, &mut c, Action::Pick(LOW), LOW);
            match back {
                Action::Pick(n) => picked(root, &mut c, back, n),
                _ => imported(root, &mut c, &other),
            }
            undone(root, &mut c);
            assert_eq!(look_word(&c), IDS[LOW]);
            assert!(writes(&c), "Performance waits again");
        }
        // And after a start: never, so F1's changes since stay.
        for then in [Action::Pick(MEDIUM), Action::Pick(saved), Action::Import] {
            picked(root, &mut c, Action::Pick(LOW), LOW);
            match then {
                Action::Pick(n) => picked(root, &mut c, then, n),
                _ => imported(root, &mut c, &other),
            }
            cmac::started(&c, root);
            undone(root, &mut c);
            assert_eq!(look_word(&c), IDS[LOW]);
            assert!(!writes(&c), "a start came between");
        }
        LIST.with_borrow_mut(|l| *l = List::default());
    }

    /// 2026-12-29: an RTX card is offered Off, Low and High; its saved Medium is High, in a
    /// profile and in the launcher's file, and hands the engine the same. Other cards keep four.
    #[test]
    fn an_rtx_cards_medium_rays_are_high() {
        let dir = tempfile::tempdir().unwrap();
        for card in CARDS {
            let mut c = card.choices(dir.path());
            (c.ray_tracing, c.rt_level) = (true, RT_MEDIUM);
            let (names, at) = c.rt_row();
            let want: (&[&str], usize) = if card.rtx() { (&["Off", "Low", "High"], 2) } else { (&["Off", "Low", "Medium", "High"], 2) };
            assert_eq!((names.as_slice(), at), want, "{card:?}");
            let level = if card.rtx() { 3 } else { 2 };
            let text = Picture::capture(&c).encode("old");
            let mut back = card.choices(dir.path());
            Picture::decode(&text).unwrap().1.apply(&mut back);
            assert_eq!(back.rt_level, level, "{card:?}");
            // `launcher.txt`, as an earlier launcher kept it.
            for (word, kept) in [("off", 0), ("low", 1), ("medium", level), ("high", 3)] {
                let read = Choices::read_on(Choices { maker: card.maker(), ..Choices::default() }, &format!("nv_rt={word}\n"), "");
                assert_eq!((read.rt_level, read.ray_tracing), (kept, kept > 0), "{card:?}: {word}");
            }
            c.rt_pick(at);
            assert_eq!((c.ray_tracing, c.rt_level), (true, level), "{card:?}");
            c.rt_pick(0);
            assert_eq!((c.ray_tracing, c.rt_level), (false, 0), "{card:?}");
        }
    }

    /// 2026-12-24: an earlier launcher's Custom settings (`custom.mudprofile`) and its presets
    /// saved over (`profiles\presets`) become saved profiles of their own, named with "(old)",
    /// their settings as they were; a file that is no profile stays where it is.
    #[test]
    fn an_earlier_launchers_custom_and_presets_become_saved_profiles() {
        let home = tempfile::tempdir().unwrap();
        let (dir, presets) = (home.path().join("profiles"), home.path().join("profiles").join("presets"));
        fs::create_dir_all(&presets).unwrap();
        let mut custom = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut custom, LOW);
        custom.draw = 2;
        let mut balanced = Choices { maker: Maker::Amd, ..Choices::default() };
        preset(&mut balanced, HIGH);
        fs::write(home.path().join("custom.mudprofile"), Picture::capture(&custom).encode("Custom")).unwrap();
        fs::write(presets.join("balanced.mudprofile"), Picture::capture(&balanced).encode("Balanced")).unwrap();
        fs::write(presets.join("broken.mudprofile"), "not a profile").unwrap();
        move_old_profiles(home.path());
        let mut found: Vec<(String, Picture)> = fs::read_dir(&dir).unwrap().flatten().filter_map(|e| read_profile(&e.path())).collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(found, vec![("Balanced (old)".to_owned(), Picture::capture(&balanced)), ("Custom (old)".to_owned(), Picture::capture(&custom))]);
        assert!(!home.path().join("custom.mudprofile").exists() && !presets.join("balanced.mudprofile").exists());
        assert!(presets.join("broken.mudprofile").exists(), "no profile: left as it is");
        // Once only: nothing left to move, nothing made twice.
        move_old_profiles(home.path());
        assert_eq!(fs::read_dir(&dir).unwrap().flatten().filter(|e| read_profile(&e.path()).is_some()).count(), 2);
    }
}
