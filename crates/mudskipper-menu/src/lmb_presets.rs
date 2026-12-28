// Ported from LARP More Better v0.8.1 (commit 82a3657), GPL-3.0-or-later:
// `crates/larp-settings-core/src/presets.rs` (`BUILTIN_PRESETS`, `builtin`, `HIGH_END_GAME`,
// `PS5_PRO_GAME`). Its "Beer RR (Raw Reflections)" is by Beer, as credited by larp-more-better.
//! LARP More Better's five graphics presets (2026-12-22), as values of cmac's
//! `graphics_preset` row: one table for the launcher and for cmac's F1 menu.
//!
//! The values are the source's, under the names cmac gives the same rows
//! (`cmac-game` `settings.rs`). What the source sets on a row cmac does not
//! have is in [`NOT_CARRIED`], so that nothing is left out unsaid; the two
//! levels of the sun's shadows no preset sets here are in [`KEPT_LOW`]. Cmac's own
//! presets (low, medium, console, high) are not in here and are as they were.
//! Mudskipper's own engine has none of these: the launcher offers them only
//! where cmac plays.

/// One preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    /// Its name in the source, and the value of cmac's `graphics_preset`.
    pub key: &'static str,
    /// Its name as shown, the same in every language.
    pub name: &'static str,
    /// The console it plays as (the source's `[meta] console`).
    pub series_s: bool,
    /// The upscaler's mode; the upscaler itself is DLSS in all five.
    pub upscaler_mode: &'static str,
    /// DLSS Ray Reconstruction, and with it Ray tracing quality "Crisp" and
    /// Beer RR (the source ties the three: `beer_rr`).
    pub ray_reconstruction: bool,
    /// Reflex with its boost, else Reflex alone.
    pub boost: bool,
    /// The title's streamed memory in MB; `None` the title's own.
    pub stream_budget: Option<&'static str>,
    /// The game's quality levels it raises or lowers by name. Every other level
    /// goes back to the game's own, as in the source, but for tree tessellation
    /// ([Preset::all_levels]).
    pub levels: &'static [(&'static str, &'static str)],
}

/// The number of the first of these in cmac's `graphics_preset` row, after
/// its own four; the others follow in the order of [`ALL`].
pub const FIRST: usize = 4;

/// The five, in the source's order.
pub const ALL: [Preset; 5] = [
    Preset { key: "ps5_pro", name: "PS5 Pro (More Better)", series_s: false, upscaler_mode: "balanced", ray_reconstruction: true, boost: true, stream_budget: None, levels: PS5_PRO_GAME },
    Preset { key: "series_x", name: "Series X (More Better)", series_s: false, upscaler_mode: "quality", ray_reconstruction: false, boost: true, stream_budget: None, levels: &[] },
    Preset { key: "series_s", name: "Series S (More Better)", series_s: true, upscaler_mode: "balanced", ray_reconstruction: false, boost: false, stream_budget: None, levels: &[] },
    Preset { key: "low_spec_8gb", name: "Low Spec 8 GB (More Better)", series_s: true, upscaler_mode: "quality", ray_reconstruction: false, boost: false, stream_budget: Some("3600"), levels: &[] },
    Preset { key: "high_end_pc", name: "High-End PC (More Better)", series_s: false, upscaler_mode: "balanced", ray_reconstruction: true, boost: true, stream_budget: None, levels: HIGH_END_GAME },
];

/// The preset of a value of the row (any case).
pub fn by_key(key: &str) -> Option<&'static Preset> {
    ALL.iter().find(|p| p.key.eq_ignore_ascii_case(key.trim()))
}

/// The preset of a number of the row (its choice's value).
pub fn by_value(value: usize) -> Option<&'static Preset> {
    ALL.get(value.checked_sub(FIRST)?)
}

/// What the source sets and cmac has no row for: the source's key, its value
/// and why it is not carried.
pub const NOT_CARRIED: &[(&str, &str, &str)] = &[
    ("low_memory", "on in low_spec_8gb, else auto", "cmac has no low-memory mode row"),
    ("vram_limit", "85 in low_spec_8gb, else off", "cmac has no limit in percent of the card; its card budget is in MB"),
    ("aniso_16", "on", "cmac has no row for it"),
    ("hair_tile_shadows", "on", "cmac has no row for it"),
    ("water_disturber_order", "on", "cmac has no row for it"),
    ("ui_half", "default", "cmac has no row for it"),
    ("rr_mode", "default", "cmac has no Ray Reconstruction size of its own: it follows the upscaler's mode"),
    ("rr_rt_blend", "off", "cmac has no such blend, so it is off already"),
    ("fg_backend", "auto", "cmac's row has no auto: the player's choice stays"),
    ("mfg_unlocker", "auto", "cmac's row has no auto: the player's choice stays"),
];

/// The one level of the game's all five set, beside [Preset::levels]: the source
/// holds tree tessellation off throughout, for it makes trees flicker.
const EVERY: (&str, &str) = ("tree_tessellation_enabled", "off");

/// The two levels of the sun's shadows no preset sets, whatever the source's
/// table has for them (2026-12-22, the owner's decision): cmac keeps them low
/// on NVIDIA cards, where higher ones draw the sun's shadows in square blocks
/// (the launcher's `SUN_SHADOW_FIX`, 2026-12-08: screen-space sun shadows 0,
/// soft shadows low), and the source's PS5 Pro and High-End PC would raise
/// them to 2 and high, 3 and ultra. They are rows the preset says nothing of:
/// where cmac's fix is in, it stays (the launcher's `hand_preset`, F1's
/// `put_in`), elsewhere they are at the game's own like every other level a
/// preset does not name. The source's values stay in the tables below, for
/// the record; [Preset::all_levels] leaves them out.
pub const KEPT_LOW: [&str; 2] = ["directional_screen_space_shadow_quality", "shadow_soft_shadows"];

/// A level no preset sets though the source's PS5 Pro and High-End PC turn it on (2026-12-26):
/// "Volumetric full resolution". The game's own is off; with it on, players saw blocky bands
/// in the light of lamps, and it takes card time. The row is still there to turn on by hand.
pub const LEFT_OUT: &str = "volumetrics_raymarch_resolution_unclamped";

/// Whether a preset sets the level `key` its table names.
fn is_set(key: &str) -> bool {
    key != LEFT_OUT && !KEPT_LOW.contains(&key)
}

impl Preset {
    /// Every level of the game's it sets: [Preset::levels] without
    /// [KEPT_LOW] and [LEFT_OUT], and [EVERY].
    pub fn all_levels(&self) -> Vec<(&'static str, &'static str)> {
        self.levels.iter().copied().filter(|level| is_set(level.0)).chain([EVERY]).collect()
    }

    /// What it sets on cmac's rows kept in `settings.ini`, beside the levels:
    /// the row's key and value (`default`: the row's own default). `dlss`:
    /// whether this card can run it; without it the row stays at its default,
    /// which is FSR there (the source falls back in the same way).
    pub fn options(&self, dlss: bool) -> Vec<(&'static str, &'static str)> {
        let on = |b: bool| if b { "on" } else { "off" };
        vec![
            ("upscaler", if dlss { "dlss" } else { "default" }),
            ("upscaler_mode", self.upscaler_mode),
            ("frame_generation", "2x"),
            ("reflex", if self.boost { "boost" } else { "on" }),
            ("ray_reconstruction", on(self.ray_reconstruction)),
            ("weather_fix", "on"),
            ("rain_fix", "on"),
            // The source's other quality rows go back to their defaults, by
            // their own words where the launcher follows the row.
            ("upscaler_sharpening", "off"),
            ("texture_detail", "full"),
            ("heat_haze", "default"),
            // (One row with Reflex in the source: latency_mode.)
            ("frame_warp", "default"),
            ("scaling_mode", "default"),
            ("taa", "default"),
            ("motion_blur_limit", "default"),
            ("neural_rendering", "off"),
            ("neural_rendering_scale", "100%"),
            ("neural_rendering_passes", "1x"),
            ("neural_rendering_style", "natural"),
            ("neural_rendering_strength", "100%"),
            ("neural_rendering_detail", "100%"),
            ("neural_rendering_local_tone", "0%"),
            ("neural_rendering_skin_detail", "auto"),
            ("neural_rendering_auto_mask", "on"),
            ("neural_rendering_preset", "auto"),
        ]
    }

    /// What it sets on cmac's rows kept in `menu_style.ini`, which are read
    /// at the next start: the row's key and value (empty: the row's default).
    pub fn starts(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = vec![
            ("rt_quality", if self.ray_reconstruction { "crisp" } else { "" }),
            // (On is the row's default; it does nothing where Ray Reconstruction is off.)
            ("rr_raw", ""),
            ("stream_budget", self.stream_budget.unwrap_or("")),
            ("dlss_preset", ""),
            ("upscaler_sharpener", ""),
            // The source's Ultra GI row, off in all five.
            ("rt_gi_ultra", ""),
        ];
        if self.ray_reconstruction {
            // Ray Reconstruction cleans up ray-traced light: it needs it on.
            out.push(("ray_tracing", ""));
        }
        out
    }
}

const HIGH_END_GAME: &[(&str, &str)] = &[
    ("lighting_quality", "ultra"),
    ("particle_quality", "ultra"),
    ("subsurface_scatter_quality", "ultra"),
    ("tessellation", "ultra"),
    ("texture_quality", "ultra"),
    ("volumetrics_quality", "ultra"),
    ("water_quality", "high"),
    ("async_compute_enabled", "off"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "ultra"),
    ("decoration_texture_shift", "0"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "ultra"),
    ("hair_gpu_memory_budget", "ultra"),
    ("hair_simulation_quality", "ultra"),
    ("texture_distance_all", "4"),
    ("texture_distance_high_mat", "1"),
    ("texture_distance_medium_mat", "2"),
    ("texture_distance_low_mat", "2"),
    ("texture_distance_buildings", "2"),
    ("texture_distance_objects", "2"),
    ("texture_distance_hd_models", "4"),
    ("texture_distance_lone_hd", "4"),
    ("texture_distance_distant", "8"),
    ("texture_distance_far_1", "16"),
    ("texture_distance_far_2", "32"),
    ("texture_distance_far_3", "64"),
    ("texture_distance_far_4", "128"),
    ("small_cull_threshold", "4"),
    ("texture_upgrades_a_frame", "40"),
    ("texture_streaming_quality", "ultra"),
    ("people_texture_limit", "ultra"),
    ("people_props_texture_limit", "ultra"),
    ("pom_quality", "ultra"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "ultra"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("ssro_sample_count", "8"),
    ("vehicle_lod_bias", "-0.5"),
    ("vehicle_texture_limit", "ultra"),
    ("vehicle_hd_count", "8"),
    ("volumetrics_lighting_quality", "ultra"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "ultra"),
    ("water_simulation_quality", "ultra"),
    ("water_surface_wave_sim_quality", "ultra"),
    ("water_tessellation_quality", "ultra"),
    ("weapon_texture_limit", "ultra"),
    ("map_msaa", "on"),
    ("vrs_enabled", "off"),
    ("timecycle_quality", "ultra"),
    ("texture_level_bias", "0"),
    ("bvh_quality", "ultra+"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "ultra"),
    ("mirror_quality", "ultra"),
    ("directional_shadow_quality", "ultra"),
    ("local_shadow_quality", "ultra"),
    ("shadow_soft_shadows", "ultra"),
    ("directional_screen_space_shadow_quality", "3"),
];

const PS5_PRO_GAME: &[(&str, &str)] = &[
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "high"),
    ("water_quality", "high"),
    ("async_compute_enabled", "off"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("decoration_texture_shift", "0"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("texture_upgrades_a_frame", "20"),
    ("texture_streaming_quality", "high"),
    ("people_texture_limit", "ultra"),
    ("people_props_texture_limit", "ultra"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("vehicle_texture_limit", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_texture_limit", "high"),
    ("map_msaa", "on"),
    ("vrs_enabled", "off"),
    ("timecycle_quality", "medium"),
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "medium"),
    ("shadow_soft_shadows", "high"),
    ("directional_screen_space_shadow_quality", "2"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The five of the source, each once, found by their key and by their
    /// number after cmac's own four.
    #[test]
    fn the_five_presets_follow_cmacs_own_four() {
        assert_eq!(ALL.map(|p| p.key), ["ps5_pro", "series_x", "series_s", "low_spec_8gb", "high_end_pc"]);
        for (n, p) in ALL.iter().enumerate() {
            assert_eq!(by_value(FIRST + n), Some(p));
            assert_eq!(by_key(&p.key.to_uppercase()), Some(p));
        }
        for own in 0..FIRST {
            assert_eq!(by_value(own), None, "cmac's own preset {own}");
        }
        assert_eq!(by_value(FIRST + ALL.len()), None);
        assert_eq!(by_key("high"), None);
    }

    /// The source's `beer_rr`: PS5 Pro and High-End PC turn on Ray
    /// Reconstruction, Crisp and Beer RR together, the other three none of it.
    #[test]
    fn two_presets_turn_on_the_whole_of_beer_rr_and_three_none_of_it() {
        for p in ALL {
            let beer = matches!(p.key, "ps5_pro" | "high_end_pc");
            let option = |key: &str| p.options(true).into_iter().find(|o| o.0 == key).map(|o| o.1);
            let start = |key: &str| p.starts().into_iter().find(|o| o.0 == key).map(|o| o.1);
            assert_eq!(option("upscaler"), Some("dlss"), "{}", p.key);
            assert_eq!(option("ray_reconstruction"), Some(if beer { "on" } else { "off" }), "{}", p.key);
            assert_eq!(start("rt_quality"), Some(if beer { "crisp" } else { "" }), "{}", p.key);
            assert_eq!(start("rr_raw"), Some(""), "{}: on by default", p.key);
            assert_eq!(start("ray_tracing"), beer.then_some(""), "{}", p.key);
            assert_eq!(option("frame_generation"), Some("2x"), "{}", p.key);
            // Tree tessellation off, once, in all five; the source's levels but
            // for the two cmac keeps low.
            let trees: Vec<_> = p.all_levels().into_iter().filter(|l| l.0 == EVERY.0).collect();
            let kept_low = p.levels.iter().filter(|l| !is_set(l.0)).count();
            assert_eq!((trees, p.all_levels().len()), (vec![EVERY], p.levels.len() - kept_low + 1), "{}", p.key);
        }
        assert_eq!(ALL[3].stream_budget, Some("3600"));
    }

    /// The clamp (2026-12-22): no preset sets the sun's screen-space shadows or
    /// soft shadows, so none raises them above where cmac keeps them on NVIDIA
    /// cards. The source's two that would (PS5 Pro: 2 and high; High-End PC: 3
    /// and ultra) still have them in their tables, so this is the clamp's doing
    /// and not a table that lost two lines; every other level they name is set.
    #[test]
    fn no_preset_sets_the_two_sun_shadow_levels_cmac_keeps_low() {
        for p in ALL {
            let set = p.all_levels();
            for key in KEPT_LOW {
                assert!(set.iter().all(|l| l.0 != key), "{} sets {key}", p.key);
            }
            assert!(set.iter().all(|l| l.0 != LEFT_OUT), "{} sets {LEFT_OUT}", p.key);
            for level in p.levels.iter().filter(|l| is_set(l.0)) {
                assert!(set.contains(level), "{} lost {}", p.key, level.0);
            }
        }
        let source = |p: &Preset, key: &str| p.levels.iter().find(|l| l.0 == key).map(|l| l.1);
        assert_eq!(KEPT_LOW.map(|key| source(&ALL[0], key)), [Some("2"), Some("high")]);
        assert_eq!(KEPT_LOW.map(|key| source(&ALL[4], key)), [Some("3"), Some("ultra")]);
        assert_eq!([source(&ALL[0], LEFT_OUT), source(&ALL[4], LEFT_OUT)], [Some("on"); 2]);
        for p in &ALL[1..4] {
            assert_eq!(KEPT_LOW.map(|key| source(p, key)), [None, None], "{}", p.key);
        }
    }
}
