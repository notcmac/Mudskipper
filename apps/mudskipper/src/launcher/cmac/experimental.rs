//! 2026-12-18. The title's settings whose effect on this host is not known
//! (cmac's F1 "Untested" page, `cmac-game` `settings.rs` `untested(...)`),
//! offered in Settings > Experimental as vodka 0.7.7 offers them
//! (launcher/src/controls.ts, its `advanced` fields grouped by
//! `advancedGroup`; skuza-oss/vodka, GPL-3.0-or-later). None has a switch:
//! a value chosen is kept in the launcher's Extra settings as
//! `ini.<key>=<value>` and handed to cmac's `settings.ini` at Play
//! ([`super::cmac_env`]), as the ray tracing levels are. Unset, the title
//! keeps its own value and F1 can change it. The table is cmac's own keys,
//! labels and values, copied from that file; its two "(unused)" rows are
//! left out.

/// Where a row stands in the Experimental group (vodka's `advancedGroup`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Sub {
    Shadows,
    Lighting,
    Water,
    Detail,
    World,
    /// Settings > Advanced's learning rows on an AMD card (2026-12-23, the learning plan's A5;
    /// not of Experimental, so not in [`Sub::ALL`]).
    Learning,
    /// The same rows on an NVIDIA RTX card: off until tested there.
    Testing,
    /// The same rows on any other card: off until tested there.
    TestingOther,
}

impl Sub {
    pub(crate) const ALL: [Sub; 5] = [Sub::Shadows, Sub::Lighting, Sub::Water, Sub::Detail, Sub::World];

    /// Its heading (vodka's group names, shortened).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Sub::Shadows => "Shadows and ray tracing",
            Sub::Lighting => "Lighting",
            Sub::Water => "Water and reflections",
            Sub::Detail => "Detail and streaming",
            Sub::World => "World, vehicles and people",
            Sub::Learning => mudskipper_core::i18n::text("launcher.learning.section"),
            Sub::Testing => mudskipper_core::i18n::text("launcher.learning.section_nv"),
            Sub::TestingOther => mudskipper_core::i18n::text("launcher.learning.section_other"),
        }
    }
}

/// One of the title's settings: its key in `settings.ini`, label, what it
/// does, where it stands, and the values cmac offers for it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Field {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) about: &'static str,
    pub(crate) sub: Sub,
    pub(crate) values: &'static [&'static str],
}

const QUALITY: &[&str] = &["low", "medium", "high", "ultra"];
const SWITCH: &[&str] = &["off", "on"];

const fn x(key: &'static str, label: &'static str, about: &'static str, sub: Sub, values: &'static [&'static str]) -> Field {
    Field { key, label, about, sub, values }
}

/// 2026-12-20 (the owner: "all the experimentyal settings are still defaulting to low"): what a
/// row not set in F1's file stands at, the title's own values as cmac reads them from its
/// settings block at start ("the title's own values:" in a run's log, the console's, build
/// 1.0.2.1), then cmac's own settings' defaults (cmac_game::settings). A value the menu does
/// not offer (custom, special: above ultra) stands at the last.
/// (2026-12-22: `rain_fix=on`, cmac's default since that day, as vodka 6cbc42c has it.)
const OWN: &str = "resolution=3840x2160, frame_rate=30, scaling_mode=1/1, taa=2, motion_blur=on, motion_blur_limit=16, motion_blur_scale=1, gamma=15, sync_interval=2, ambient_lighting_quality=medium, desired_fps=30, directional_shadow_quality=high, global_illumination_quality=medium, graphics_quality_preset=0, hair_quality=high, lighting_quality=medium, local_shadow_quality=high, mirror_quality=high, particle_quality=medium, reflection_quality=low, subsurface_scatter_quality=medium, tessellation=high, texture_quality=high, volumetrics_quality=custom, water_quality=custom, async_compute_enabled=on, alpha_transmission=high, bvh_quality=high, damage_models_enabled=on, decal_quality=high, decoration_texture_shift=0, deepsurface_quality=high, directional_screen_space_shadow_quality=0, fur_display_quality=medium, grass_lod=1, hair_gpu_memory_budget=high, hair_simulation_quality=high, object_detail_distance=1, texture_distance_all=1, texture_distance_high_mat=0.25, texture_distance_medium_mat=0.5, texture_distance_low_mat=1, texture_distance_buildings=1, texture_distance_objects=1, texture_distance_hd_models=1, texture_distance_lone_hd=1, texture_distance_distant=2, texture_distance_far_1=4, texture_distance_far_2=8, texture_distance_far_3=16, texture_distance_far_4=32, small_cull_threshold=1, texture_upgrades_a_frame=5, texture_streaming_quality=medium, lens_flares_screen_res_div_exponent=2, particle_lighting_quality=high, people_texture_limit=ultra, people_props_texture_limit=ultra, pom_quality=medium, rt_directional_shadows=low, rt_local_shadows=low, rt_lod_light_shadows=off, rt_dynamic_shadows=on, scattering_volume_quality=medium, shadow_alpha_shadow_quality=medium, shadow_alpha_tinted_shadows=on, shadow_grass_shadows=medium, shadow_long_shadows=off, shadow_particle_shadows=on, shadow_soft_shadows=high, sharpen_intensity=1, ssro_sample_count=2, terrain_quality=medium, terrain_shadow_quality=medium, transfer_queues_enabled=on, tree_quality=medium, tree_tessellation_enabled=off, imposter_quality=medium, vehicle_lod_bias=0, vehicle_texture_limit=ultra, vehicle_hd_count=2, volumetrics_lighting_quality=medium, volumetrics_raymarch_resolution_unclamped=off, water_lighting_quality=high, water_reflection_res_x=512, water_reflection_res_y=256, water_reflection_ssr=on, water_reflection_quality=medium, water_refraction_quality=medium, water_simulation_quality=high, water_surface_wave_sim_quality=high, water_tessellation_quality=low, weapon_texture_limit=medium, world_height_shadow_quality=0, map_msaa=off, vrs_enabled=off, timecycle_quality=medium, texture_level_bias=0, vignette=on, perf_alerts=auto, rain_fix=on, first_person=off, fov_first_on_foot=80, fov_first_vehicle=80, left_stick_sensitivity=100%, left_stick_curve=linear, right_stick_sensitivity=100%, right_stick_curve=linear, frame_warp=off, frame_warp_reach=1.9";

/// Where key's row stands when F1's file does not set it ([OWN]).
pub(crate) fn own_at(key: &str) -> usize {
    let Some(f) = field(key) else { return 0 };
    let own = OWN.split(", ").find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v));
    match own {
        Some(v) => f.values.iter().position(|x| x.eq_ignore_ascii_case(v)).unwrap_or(f.values.len().saturating_sub(1)),
        None => 0,
    }
}

/// The prefix of a kept value in the Extra settings.
pub(crate) const PREFIX: &str = "ini.";

/// Every one, in cmac's order.
pub(crate) const ALL: &[Field] = &[
    x("ambient_lighting_quality", "Ambient lighting quality", "Quality of the sky's and bounced light over the world.", Sub::Lighting, QUALITY),
    x("directional_shadow_quality", "Sun shadow quality", "Quality of the sun's shadows.", Sub::Shadows, QUALITY),
    x("global_illumination_quality", "Global illumination quality", "Quality of the global illumination.", Sub::Lighting, QUALITY),
    x("hair_quality", "Hair quality", "Quality of hair.", Sub::World, QUALITY),
    x("lighting_quality", "Lighting quality", "Quality of the lighting.", Sub::Lighting, QUALITY),
    x("local_shadow_quality", "Local shadow quality", "Quality of the shadows of local lights.", Sub::Shadows, QUALITY),
    x("mirror_quality", "Mirror quality", "Quality of mirror reflections.", Sub::Water, QUALITY),
    x("particle_quality", "Particle quality", "Quality of particles.", Sub::World, QUALITY),
    x("reflection_quality", "Reflection quality", "Quality of reflections.", Sub::Water, QUALITY),
    x("subsurface_scatter_quality", "Subsurface scattering", "Quality of subsurface scattering (skin and the like).", Sub::Lighting, QUALITY),
    x("tessellation", "Tessellation", "Tessellation level.", Sub::World, QUALITY),
    x("texture_quality", "Texture quality", "Texture quality; no reader of it was found.", Sub::Detail, QUALITY),
    x("volumetrics_quality", "Volumetrics quality", "Quality of volumetric effects (fog, light shafts).", Sub::Lighting, QUALITY),
    x("water_quality", "Water quality", "Quality of water.", Sub::Water, QUALITY),
    x("async_compute_enabled", "Asynchronous compute", "Lets the title run work on its asynchronous compute queue.", Sub::World, SWITCH),
    x("alpha_transmission", "Light through thin surfaces", "Quality of light through thin surfaces (leaves, cloth).", Sub::Lighting, QUALITY),
    // ("ultra+" is LARP More Better's High-End PC preset's, 2026-12-22.)
    x("bvh_quality", "Ray-tracing structure quality", "Quality of the ray-tracing structures.", Sub::Shadows, &["low", "medium", "high", "ultra", "ultra+"]),
    x("damage_models_enabled", "Damage models", "Damage models of vehicles and objects.", Sub::World, SWITCH),
    x("decal_quality", "Decal quality", "Quality of decals.", Sub::World, QUALITY),
    x("decoration_texture_shift", "Decoration texture shift", "Resolution of decoration textures, as a power-of-two shift down.", Sub::Detail, &["0", "1", "2", "3"]),
    x("deepsurface_quality", "Deep surface quality", "Quality of deep surfaces (snow, mud, sand that deforms).", Sub::World, QUALITY),
    x("directional_screen_space_shadow_quality", "Sun screen-space shadows", "Quality of the sun's screen-space shadows.", Sub::Shadows, &["0", "1", "2", "3"]),
    x("fur_display_quality", "Fur display quality", "Quality of fur.", Sub::World, QUALITY),
    x("grass_lod", "Grass detail distance", "Distance scale of grass detail.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("hair_gpu_memory_budget", "Hair memory budget", "Memory budget of hair on the card.", Sub::World, QUALITY),
    x("hair_simulation_quality", "Hair simulation quality", "Quality of the hair simulation.", Sub::World, QUALITY),
    x("object_detail_distance", "Object detail distance", "Distance scale of object detail.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_all", "Texture distance, all", "Texture detail distance scale, all textures.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_high_mat", "Texture distance, high mat.", "Texture detail distance scale, high-detail materials.", Sub::Detail, &["0.0625", "0.125", "0.1875", "0.25", "0.375", "0.5", "1"]),
    x("texture_distance_medium_mat", "Texture distance, medium mat.", "Texture detail distance scale, medium-detail materials.", Sub::Detail, &["0.125", "0.25", "0.375", "0.5", "0.75", "1", "2"]),
    x("texture_distance_low_mat", "Texture distance, low mat.", "Texture detail distance scale, low-detail materials.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_buildings", "Texture distance, buildings", "Texture detail distance scale, buildings.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_objects", "Texture distance, objects", "Texture detail distance scale, objects.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_hd_models", "Texture distance, HD models", "Texture detail distance scale, high-detail models.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_lone_hd", "Texture distance, lone HD", "Texture detail distance scale, high-detail models without a parent.", Sub::Detail, &["0.25", "0.5", "0.75", "1", "1.5", "2", "4"]),
    x("texture_distance_distant", "Texture distance, distant", "Texture detail distance scale, distant models.", Sub::Detail, &["0.5", "1", "1.5", "2", "3", "4", "8"]),
    x("texture_distance_far_1", "Texture distance, far 1", "Texture detail distance scale, far models, level 1.", Sub::Detail, &["1", "2", "3", "4", "6", "8", "16"]),
    x("texture_distance_far_2", "Texture distance, far 2", "Texture detail distance scale, far models, level 2.", Sub::Detail, &["2", "4", "6", "8", "12", "16", "32"]),
    x("texture_distance_far_3", "Texture distance, far 3", "Texture detail distance scale, far models, level 3.", Sub::Detail, &["4", "8", "12", "16", "24", "32", "64"]),
    x("texture_distance_far_4", "Texture distance, far 4", "Texture detail distance scale, far models, level 4.", Sub::Detail, &["8", "16", "24", "32", "48", "64", "128"]),
    x("small_cull_threshold", "Small object cull size", "Size under which small objects are not drawn.", Sub::Detail, &["0", "0.5", "1", "2", "4"]),
    x("texture_upgrades_a_frame", "Texture upgrades a frame", "Texture detail upgrades the streamer makes a frame at most.", Sub::Detail, &["1", "2", "5", "10", "20", "40"]),
    x("texture_streaming_quality", "Texture streaming quality", "Quality of texture streaming.", Sub::Detail, QUALITY),
    x("lens_flares_screen_res_div_exponent", "Lens flare resolution shift", "Resolution of lens flares, as a power-of-two division of the screen.", Sub::Lighting, &["0", "1", "2", "3", "4"]),
    x("particle_lighting_quality", "Particle lighting quality", "Quality of the lighting of particles.", Sub::Lighting, QUALITY),
    x("people_texture_limit", "People texture limit", "Highest texture quality of people.", Sub::Detail, QUALITY),
    x("people_props_texture_limit", "People props texture limit", "Highest texture quality of people's props.", Sub::Detail, QUALITY),
    x("pom_quality", "Parallax occlusion quality", "Quality of parallax occlusion mapping.", Sub::World, QUALITY),
    x("rt_directional_shadows", "Ray-traced sun shadows", "Ray-traced shadows of the sun.", Sub::Shadows, QUALITY),
    x("rt_lod_light_shadows", "Ray-traced distant lights", "Ray-traced shadows of distant lights.", Sub::Shadows, SWITCH),
    x("rt_dynamic_shadows", "Ray-traced moving shadows", "Ray-traced shadows of moving objects.", Sub::Shadows, SWITCH),
    x("scattering_volume_quality", "Scattering volume quality", "Quality of the volumes light scatters in.", Sub::Lighting, QUALITY),
    x("shadow_alpha_shadow_quality", "See-through shadow quality", "Quality of shadows of see-through surfaces.", Sub::Shadows, QUALITY),
    x("shadow_alpha_tinted_shadows", "Tinted see-through shadows", "Tinted shadows of see-through surfaces.", Sub::Shadows, SWITCH),
    x("shadow_grass_shadows", "Grass shadows", "Quality of grass shadows.", Sub::Shadows, QUALITY),
    x("shadow_long_shadows", "Long shadows", "Long shadows.", Sub::Shadows, SWITCH),
    x("shadow_particle_shadows", "Particle shadows", "Shadows of particles.", Sub::Shadows, SWITCH),
    x("shadow_soft_shadows", "Soft shadows", "Soft shadows.", Sub::Shadows, QUALITY),
    x("ssro_sample_count", "Screen-space samples", "Samples of the screen-space reflection and occlusion.", Sub::Water, &["1", "2", "4", "8"]),
    x("terrain_quality", "Terrain quality", "Quality of the terrain.", Sub::World, QUALITY),
    x("terrain_shadow_quality", "Terrain shadow quality", "Quality of the terrain's shadows.", Sub::Shadows, QUALITY),
    x("transfer_queues_enabled", "Transfer queues", "Lets the title use its transfer queues.", Sub::World, SWITCH),
    x("tree_quality", "Tree quality", "Quality of trees.", Sub::World, QUALITY),
    x("tree_tessellation_enabled", "Tree tessellation", "Tessellation of trees.", Sub::World, SWITCH),
    x("imposter_quality", "Imposter quality", "Quality of imposters (flat stand-ins for distant objects).", Sub::Detail, QUALITY),
    x("vehicle_lod_bias", "Vehicle detail bias", "Detail bias of vehicles.", Sub::Detail, &["-1", "-0.5", "0", "0.5", "1"]),
    x("vehicle_texture_limit", "Vehicle texture limit", "Highest texture quality of vehicles.", Sub::Detail, QUALITY),
    x("vehicle_hd_count", "High-detail vehicles", "Vehicles in high detail at once.", Sub::World, &["0", "1", "2", "3", "4", "6", "8"]),
    x("volumetrics_lighting_quality", "Volumetric lighting quality", "Quality of the lighting of volumetric effects.", Sub::Lighting, QUALITY),
    x("volumetrics_raymarch_resolution_unclamped", "Volumetric full resolution", "Ray marching of volumetric effects at an unclamped resolution.", Sub::Lighting, SWITCH),
    x("water_lighting_quality", "Water lighting quality", "Quality of the lighting of water.", Sub::Water, QUALITY),
    x("water_reflection_res_x", "Water reflection width", "Width of the water reflection.", Sub::Water, &["256", "512", "1024", "2048"]),
    x("water_reflection_res_y", "Water reflection height", "Height of the water reflection.", Sub::Water, &["128", "256", "512", "1024"]),
    x("water_reflection_ssr", "Water screen-space reflection", "Screen-space reflections on water.", Sub::Water, SWITCH),
    x("water_reflection_quality", "Water reflection quality", "Quality of reflections on water.", Sub::Water, QUALITY),
    x("water_refraction_quality", "Water refraction quality", "Quality of what is seen through water.", Sub::Water, QUALITY),
    x("water_simulation_quality", "Water simulation quality", "Quality of the water simulation.", Sub::Water, QUALITY),
    x("water_surface_wave_sim_quality", "Water wave simulation", "Quality of the water surface wave simulation.", Sub::Water, QUALITY),
    x("water_tessellation_quality", "Water tessellation", "Tessellation of water.", Sub::Water, QUALITY),
    x("weapon_texture_limit", "Weapon texture limit", "Highest texture quality of weapons.", Sub::Detail, QUALITY),
    x("world_height_shadow_quality", "Height-map shadow quality", "Quality of the world height-map shadows.", Sub::Shadows, &["0", "1", "2", "3"]),
    x("map_msaa", "Map multisampling", "Multisampling of the map.", Sub::World, SWITCH),
    x("vrs_enabled", "Variable-rate shading", "Variable-rate shading.", Sub::World, SWITCH),
    x("timecycle_quality", "Time-of-day quality", "Quality of the time-of-day effects.", Sub::Lighting, QUALITY),
    x("texture_level_bias", "Texture level bias", "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", Sub::Detail, &["-2", "-1", "-0.5", "0", "0.5", "1"]),
];

/// The title's picture settings with no switch of their own that vodka's
/// Advanced fields offer (cmac's F1 Picture page): kept and handed over as
/// the Experimental ones are. (Its render scale, `scaling_mode`, is left
/// out: DLSS and FSR set the render size themselves.)
pub(crate) const PICTURE: &[Field] = &[
    x("taa", "Temporal anti-aliasing", "The game's own TAA. Under DLSS or FSR leave it at the game's own.", Sub::World, &["0", "1", "2"]),
    x("motion_blur_limit", "Motion blur limit", "The longest blur (the game's own is 16).", Sub::World, &["4", "8", "12", "16", "24", "32"]),
    x("motion_blur_scale", "Motion blur strength", "How long the blur is (the game's own is 1).", Sub::World, &["0.25", "0.5", "0.75", "1", "1.5", "2"]),
    x("sync_interval", "Sync interval", "Screen refreshes a frame; it sets the frame rate only while uncapped.", Sub::World, &["1", "2", "3", "4"]),
];

const FIRST_FOV: &[&str] = &["70", "75", "80", "85", "90", "95", "100", "105", "110", "115", "120"];
const STICK: &[&str] = &["25%", "50%", "60%", "70%", "80%", "90%", "100%", "110%", "120%", "130%", "140%", "150%", "175%", "200%"];
const STICK_CURVE: &[&str] = &["linear", "quadratic"];
const FRAME_WARP_REACH: &[&str] = &["1.0", "1.5", "1.9", "2.5", "3.0", "4.0"];

/// 2026-12-19. The player's own F1 rows that vodka 0.8.1's launcher offers
/// in its Graphics, Display, Game and Controls sections (launcher/src/pages/
/// settings/sections.ts; skuza-oss/vodka, GPL-3.0-or-later), each a cmac
/// `settings.ini` key with no switch of its own: kept and handed over as
/// the Experimental ones are, by cmac's own value names (`cmac-game`
/// `settings.rs`). The first-person views' widths are a stepper's share of
/// cmac's 70 to 120 degrees.
pub(crate) const PLAYER: &[Field] = &[
    x("vignette", "Vignette", "Darkens the corners of the screen.", Sub::World, SWITCH),
    x("gamma", "Gamma", "Higher values look darker. The game's own is 15.", Sub::World, &["0", "3", "6", "9", "12", "15", "18", "21", "24", "27", "30"]),
    x("perf_alerts", "Performance alerts", "Auto warns when video memory, memory or shader building lowers the frame rate. Always shows what holds it back.", Sub::World, &["auto", "always", "off"]),
    x("rain_fix", "Rain fix", "Brings back missing rain in free roam. Missions and cutscenes keep their own rain.", Sub::World, SWITCH),
    x("first_person", "First-person view", "Your character's view on foot and in vehicles. F7 switches views while you play. Game build 1.0.2.1 only.", Sub::World, SWITCH),
    x("fov_first_on_foot", "First-person field of view, on foot", "How wide the first-person view is on foot, in degrees at 16:9.", Sub::World, FIRST_FOV),
    x("fov_first_vehicle", "First-person field of view, in vehicles", "How wide the first-person view is in a vehicle, in degrees at 16:9.", Sub::World, FIRST_FOV),
    x("left_stick_sensitivity", "Left stick sensitivity", "Below 100% also lowers movement speed and steering at full tilt.", Sub::World, STICK),
    x("left_stick_curve", "Left stick response", "Quadratic gives finer control near the centre of the stick.", Sub::World, STICK_CURVE),
    x("right_stick_sensitivity", "Right stick sensitivity", "Below 100% also lowers the top turn speed.", Sub::World, STICK),
    x("right_stick_curve", "Right stick response", "Quadratic gives finer control near the centre of the stick.", Sub::World, STICK_CURVE),
    // NVIDIA Reflex 2 Frame Warp and its reach (`cmac-gpu` `framewarp.rs`, from vodka
    // 0.8.1; 2026-12-19): F1's two Upscaling > Latency rows, off and 1.9 by default.
    x("frame_warp", "Reflex 2 Frame Warp", "Warps the last frame to your latest mouse or stick movement just before it's shown, so aiming feels more responsive. Needs Reflex.", Sub::World, SWITCH),
    x("frame_warp_reach", "Frame Warp reach", "The most Frame Warp may turn a frame, in degrees. Above 1.9 the screen's edges can smear.", Sub::World, FRAME_WARP_REACH),
    // 2026-12-19: DLSS Ray Reconstruction (cmac `cmac-gpu` `rr`, ported from
    // vodka 0.8.1's Image quality row; its default off). Settings greys it
    // without DLSS, ray tracing or Ready Check's component.
    x(
        "ray_reconstruction",
        "Ray Reconstruction",
        "Uses DLSS to clean up noise and shimmer in ray-traced reflections, shadows and lighting. Uses more video memory.",
        Sub::World,
        SWITCH,
    ),
];

/// The field of `key`.
pub(crate) fn field(key: &str) -> Option<&'static Field> {
    ALL.iter().chain(PICTURE).chain(PLAYER).find(|f| f.key == key)
}

/// The values kept in `extra` (`ini.<key>=<value>`) that cmac offers, by
/// their static keys, in the table's order: what Play hands to `settings.ini`.
pub(crate) fn chosen(extra: &str) -> Vec<(&'static str, String)> {
    let kept: Vec<(String, String)> = extra
        .split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .filter_map(|(k, v)| Some((k.trim().strip_prefix(PREFIX)?.to_ascii_lowercase(), v.trim().to_owned())))
        .collect();
    ALL.iter()
        .chain(PICTURE)
        .chain(PLAYER)
        .filter_map(|f| {
            let (_, v) = kept.iter().rev().find(|(k, _)| k == f.key)?;
            f.values.contains(&v.as_str()).then(|| (f.key, v.clone()))
        })
        .collect()
}

/// The prefix of a start option kept in the Extra settings
/// (`start.<key>=<value>`): one of cmac's menu-file start rows that has no
/// switch of its own (its command-line option goes first, which the
/// launcher never passes), read by `cmac run` before the title starts.
pub(crate) const START_PREFIX: &str = "start.";

/// Those start options and their values (cmac-hle `settings/extra.rs`
/// `STARTS`): the title's streamed memory and the card memory counted on,
/// in MB. vodka's Advanced "stream budget" and "card budget". And the
/// achievements' three options, which its F1 menu keeps in the same file
/// (2026-12-22, cmac-hle `settings/sheet/awards.rs` `OPTIONS`).
pub(crate) const STARTS: [(&str, &[&str]); 5] = [
    // (3600 is LARP More Better's Low Spec 8 GB preset's, 2026-12-22.)
    ("stream_budget", &["2000", "3000", "3600", "4000", "5000", "6000"]),
    ("card_budget", &["4096", "6144", "8192", "10240", "12288"]),
    ("achievement_popup", &["0", "1"]),
    ("achievement_sound", &["0", "1"]),
    ("achievement_notes", &["0", "1"]),
];

/// Whether the start option `key` is on where nothing is set, for those that
/// are on or off (2026-12-22: the achievements' options, as the engine has
/// them); `None` for the others.
pub(crate) fn start_usual(key: &str) -> Option<bool> {
    match key {
        "achievement_popup" | "achievement_sound" => Some(true),
        "achievement_notes" => Some(false),
        _ => None,
    }
}

/// The start options kept in `extra` that cmac offers: what Play hands to
/// `menu_style.ini`.
pub(crate) fn starts(extra: &str) -> Vec<(&'static str, String)> {
    let kept: Vec<(String, String)> = extra
        .split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .filter_map(|(k, v)| Some((k.trim().strip_prefix(START_PREFIX)?.to_ascii_lowercase(), v.trim().to_owned())))
        .collect();
    STARTS
        .iter()
        .filter_map(|(key, values)| {
            let (_, v) = kept.iter().rev().find(|(k, _)| k == key)?;
            values.contains(&v.as_str()).then(|| (*key, v.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_values_are_read_back_and_unknown_ones_dropped() {
        let extra = "CMAC_VSYNC=1; ini.bvh_quality=high; ini.water_quality=silly; ini.nothing=1; ini.bvh_quality=ultra";
        assert_eq!(chosen(extra), [("bvh_quality", "ultra".to_owned())]);
        let mut keys: Vec<&str> = ALL.iter().map(|f| f.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), ALL.len(), "each key once");
        assert!(ALL.iter().all(|f| f.values.len() >= 2 && !f.label.is_empty()));
        assert_eq!(starts("start.stream_budget=4000; start.card_budget=7"), [("stream_budget", "4000".to_owned())]);
    }

    /// The player's rows are cmac's own keys, each once across every table,
    /// and are handed over as the others are.
    #[test]
    fn player_rows_are_kept_and_handed_over() {
        let mut keys: Vec<&str> = ALL.iter().chain(PICTURE).chain(PLAYER).map(|f| f.key).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "each key once");
        let extra = "ini.perf_alerts=always; ini.left_stick_sensitivity=75%; ini.right_stick_curve=quadratic; ini.gamma=15";
        assert_eq!(
            chosen(extra),
            [("gamma", "15".to_owned()), ("perf_alerts", "always".to_owned()), ("right_stick_curve", "quadratic".to_owned())]
        );
    }

    /// 2026-12-22. The rain fix's row stands at On where nothing is set (cmac's default since
    /// that day, vodka 6cbc42c), and a chosen Off is still handed to cmac's `settings.ini`.
    #[test]
    fn the_rain_fix_stands_at_on_unset_and_off_is_handed_over() {
        let row = field("rain_fix").expect("the rain fix's row");
        assert_eq!(row.values[own_at("rain_fix")], "on");
        assert_eq!(chosen("ini.rain_fix=off"), [("rain_fix", "off".to_owned())]);
        assert_eq!(chosen("ini.rain_fix=on"), [("rain_fix", "on".to_owned())]);
        assert!(chosen("").is_empty(), "nothing set: nothing handed over, cmac's own default stands");
    }
}