//! The menu's rows for both engines (plan UI-3, made 2026-12-07): the
//! tabs in their order, where each row goes (tab and section), what a row
//! is, and what each engine's backend answers about its rows.
//!
//! The placement was cmac's `LAYOUT` and `untested_tab` (`cmac-hle`
//! `settings\look.rs`), moved here unchanged but for the tab names, which
//! are now [`Tab`]s, so that Mudskipper's menu (UI-5) places its rows by
//! the same table. Cmac's backend is in `look.rs` (`CmacRows`).

/// The menu's tabs. The engine chooses the page order and skips empty tabs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Tab {
    Display,
    Controls,
    Upscaling,
    Frames,
    Quality,
    Shadows,
    Textures,
    Water,
    Lighting,
    Memory,
    Hud,
    Engine,
    Tools,
    Cheats,
    Performance,
    // 2026-12-18: keep existing tab IDs while giving camera controls and
    // effects a page outside the nested graphics settings.
    Effects,
    // 2026-12-26: the pages of the launcher (the owner: (words left out)
    //): ray tracing on a page of its own, DLSS 5's rows in a group.
    RayTracing,
    Neural,
}

impl Tab {
    /// Every tab, in order.
    pub const ALL: [Tab; 18] = [
        Tab::Display,
        Tab::Controls,
        Tab::Upscaling,
        Tab::Frames,
        Tab::Quality,
        Tab::Shadows,
        Tab::Textures,
        Tab::Water,
        Tab::Lighting,
        Tab::Memory,
        Tab::Hud,
        Tab::Engine,
        Tab::Tools,
        Tab::Cheats,
        Tab::Performance,
        Tab::Effects,
        Tab::RayTracing,
        Tab::Neural,
    ];

    /// Its name's message key.
    pub fn key(self) -> &'static str {
        match self {
            Tab::Display => "look.tab.display",
            Tab::Controls => "look.tab.controls",
            Tab::Upscaling => "look.tab.upscaling",
            Tab::Frames => "look.tab.frames",
            Tab::Quality => "look.tab.quality",
            Tab::Shadows => "look.tab.shadows",
            Tab::Textures => "look.tab.textures",
            Tab::Water => "look.tab.water",
            Tab::Lighting => "look.tab.lighting",
            Tab::Memory => "look.tab.memory",
            Tab::Hud => "look.tab.hud",
            Tab::Engine => "look.tab.engine",
            Tab::Tools => "look.tab.tools",
            Tab::Cheats => "look.tab.cheats",
            Tab::Performance => "look.tab.performance",
            Tab::Effects => "look.page.effects",
            Tab::RayTracing => "look.section.ray_tracing",
            Tab::Neural => "setting.neural_rendering.label",
        }
    }

    /// The tab whose name's message key is `key`.
    pub fn of_key(key: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// The places of the rows: tab, then its sections (a message key) and their
/// keys. A key that is not a row of the engine is passed over. `*name` is
/// one of the menu's own rows (its style, text size, ...), `+name` a choice
/// taken at the start (cmac's `extra::STARTS`).
pub const LAYOUT: &[(Tab, &[(&str, &[&str])])] = &[
    // 2026-12-26, laid out anew by the launcher's own pages (the owner: (words left out)
    // 
    //). The rows and their credits are those of before; a row that belongs to a page of
    // the launcher's Settings stands on the page of the same name here.
    (
        Tab::Display,
        &[
            (
                "look.section.display",
                &[
                    "+display_mode",
                    "resolution",
                    "frame_rate",
                    // A frame-rate cap typed as a number, under the cap's own choices (2026-12-12, the
                    // to-do list: "fps cap, allow user input in f1 settings under frame rate cap in
                    // display"): cmac's `look::Item::TypedCap`.
                    "*frame_cap_typed",
                    // cmac's VSync row, after the frame-rate cap.
                    "+vsync",
                    // The cap while the game's window is not in front.
                    "+background_fps",
                ],
            ),
            (
                "look.section.image",
                &[
                    "gamma",
                    "exposure",
                    // The Ultrawide rows, and the black bars.
                    "+ultrawide",
                    "+no_letterbox",
                    "+stretch",
                ],
            ),
            // The menu itself: its letters, how much is seen through it, its side of the screen
            // (2026-12-22), its language.
            ("look.section.menu", &["*text", "*see", "+menu_side", "language"]),
        ],
    ),
    (
        Tab::Upscaling,
        &[
            // The FSR version's row on an AMD card alone (cmac's menu decides, 2026-12-09).
            ("look.section.upscaler", &["upscaler", "upscaler_mode", "upscaler_sharpening", "+dlss_preset", "+fsr_version"]),
            // The frames rows with the upscaler (2026-12-09, the user: (words left out)
            //).
            ("look.section.generation", &["frame_generation", "frame_generator"]),
            // AMD Anti-Lag 2 beside Reflex.
            ("look.section.latency", &["reflex", "antilag2", "frame_warp"]),
        ],
    ),
    (
        Tab::Neural,
        // DLSS 5 and its live controls, in the order: a group, closed until it is wanted.
        &[(
            "setting.neural_rendering.label",
            &[
                "neural_rendering",
                "neural_rendering_scale",
                "neural_rendering_passes",
                "neural_rendering_style",
                "neural_rendering_strength",
                "neural_rendering_detail",
                "neural_rendering_local_tone",
                "neural_rendering_skin_detail",
                "neural_rendering_auto_mask",
                "neural_rendering_preset",
            ],
        )],
    ),
    (
        Tab::Quality,
        &[
            // The settings a game's own graphics menu has, by the launcher's Quality page (its
            // `CUSTOM_MENU`); the rest of the title's fields stay on the Experimental page.
            (
                "launcher.custom.quality",
                &["graphics_preset", "lighting_quality", "volumetrics_quality", "particle_quality", "water_quality", "hair_quality"],
            ),
            // 16x filtering is `CMAC_ANISO`'s one switch and row.
            ("look.tab.textures", &["texture_detail", "+aniso16"]),
            ("look.tab.shadows", &["directional_shadow_quality", "local_shadow_quality", "shadow_soft_shadows", "shadow_grass_shadows"]),
            // World rows: draw distance, crowds and traffic, live.
            ("look.section.world_detail", &["draw_scale", "object_detail_distance", "grass_lod", "tree_quality", "crowd_density", "traffic_density"]),
        ],
    ),
    (
        Tab::RayTracing,
        &[
            // All of it in one place, as in the launcher (the owner: (words left out)
            //).
            (
                "look.section.ray_tracing",
                &["+ray_tracing", "ray_reconstruction", "+rr_raw", "+rt_quality", "+full_reflections", "global_illumination_quality", "reflection_quality"],
            ),
        ],
    ),
    (
        Tab::Effects,
        &[
            // Every camera angle, then blur and the screen's effects (2026-12-18).
            ("look.section.camera", &["first_person", "fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle"]),
            ("look.section.effects", &["motion_blur", "depth_of_field", "vignette", "aim_vignette", "film_grain", "lens_flares", "heat_haze"]),
            ("look.section.weather", &["varied_weather"]),
        ],
    ),
    (
        Tab::Hud,
        &[
            // The HUD's place and size, then the counters, then the performance panel's
            // rows.
            ("look.tab.hud", &["hud_placement", "hud_scale", "+ultrawide_hud"]),
            ("look.section.indicators", &["+fps_counter", "+perf_overlay"]),
            ("look.section.panels", &["+panel_shown", "+panel_corner", "+panel_scale"]),
        ],
    ),
    (
        Tab::Controls,
        &[
            // 2026-12-18: physical stick controls follow another port F10. The backend skips the
            // keys it does not shape, and the page shows none of the input's own rows
            // (cmac's `look::shown_key`).
            ("look.section.pad", &["+prompts", "left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve"]),
            // "Mouse & Keyboard", with keyboard driving (2026-12-09, the user: (words left out)
            //).
            ("look.section.mouse_keyboard", &["+sensitivity", "+invert_y", "+wheel_invert", "*keyboard_driving"]),
            ("look.section.camera", &["+vehicle_auto_center"]),
            (
                "look.section.feedback",
                &["+controls", "+ds_triggers", "+ds_trigger_strength", "+ds_haptics", "+haptics_gain", "+ds_speaker", "+ds_speaker_gain", "+ds_lightbar"],
            ),
            // (The mod menu's key and pad chord left with the menu itself on
            // 2026-12-18: VISE's menu opens with Insert or RB + d-pad left.)
        ],
    ),
    // The Advanced page: what is done with the settings and the game, then the groups of the
    // memory and the engine.
    (Tab::Tools, &[("look.tab.tools", &["*recommend", "*export", "*import", "*console", "*restart", "*exit"])]),
    (Tab::Memory, &[("look.section.memory", &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"])]),
    // The pipeline wait (2026-12-07, plan UI-7).
    (Tab::Engine, &[
        ("look.section.perf_pipelines", &["+pipeline_wait", "+shader_translator", "+driver_background", "+cache_cleanup"]),
        ("look.section.perf_frames", &["sync_interval"]),
    ]),
];

/// The rows few players need, and those on trial: each page's at its end, folded behind one row,
/// [`MORE_NAME`] (2026-12-30, the owner: (words left out)). Tabs, sections and keys as in [`LAYOUT`];
/// a key stands in one of the two.
pub const MORE: &[(Tab, &[(&str, &[&str])])] = &[
    (
        Tab::Upscaling,
        &[
            // DLSS INT8 (RTX 20/30, 2026-12-19) only where its runtime is installed. The title's
            // own two ways of drawing smaller last: they do nothing under an upscaler.
            ("look.section.upscaler", &["+upscaler_sharpener", "+dlss_int8", "scaling_mode", "taa"]),
            // XeSS FG owns its swap chain from the start and has a multiplier of its own
            // (2026-12-18). The camera frame generation is given: another port.
            ("look.section.generation", &["+fg_backend", "+xess_fg", "+mfg_unlocker", "+fg_camera", "+sl_hudless"]),
            ("look.section.latency", &["frame_warp_reach"]),
        ],
    ),
    // The hair's shadows in the sun are one switch and row of cmac's own.
    (
        Tab::Quality,
        &[
            ("look.tab.textures", &["+texture_sharpness", "texture_streaming_quality"]),
            ("look.section.detail", &["tessellation", "+hair_tile_shadows"]),
        ],
    ),
    (
        Tab::RayTracing,
        &[(
            "look.section.experimental_work",
            &["reflection_test", "+rt_gi_ultra", "+rt_gi_ultra_hold", "+rt_q3_probes", "+rt_probe_atlas_32", "+rr_denoiser", "+rt_experimental"],
        )],
    ),
    (
        Tab::Effects,
        &[
            ("look.section.blur", &["motion_blur_limit", "motion_blur_scale"]),
            ("look.section.effects", &["dark_edges", "+yellow_cast"]),
            ("look.section.weather", &["rain_fix", "weather_fix"]),
        ],
    ),
    (
        Tab::Hud,
        &[
            ("look.section.panels", &["+panel_opacity", "+panel_color", "+panel_small_detail", "+panel_beside"]),
            ("look.section.indicators", &["perf_alerts", "+advisor"]),
        ],
    ),
    (
        Tab::Controls,
        &[("look.section.feedback", &["+ds_trigger_pull", "+ds_trigger_rumble", "+ds_rumble_hum", "+ds_bt_haptics", "+ds_ps5_feel", "+ds_police_radio"])],
    ),
    // cmac's logs and records stand with these (its `look::TOOL_SECTIONS`).
    (Tab::Tools, &[("menu.section.recording", &["+rec_pictures"]), ("look.section.menu", &["+show_vars"])]),
    // The engine's single new pieces.
    (
        Tab::Engine,
        &[
            ("look.section.threads", &["+thin_scheduler", "+thin_threads", "+thread_roles", "+job_futex", "+sysdep_queue_wake", "+tls_direct"]),
            ("look.section.drawing", &["+occlusion_avx512", "+lock_shard", "+next_heap_ahead", "+inline_compute_v2", "+rt_nvapi_native"]),
        ],
    ),
];
/// The name of the row [`MORE`]'s are folded behind.
pub const MORE_NAME: &str = "look.group.more";

/// 2026-12-18: keep obsolete menu controls hidden. The experimental page includes all
/// writable fields, including the four whose effect cannot be verified. Their
/// descriptions flag the missing readers.
// (`+fg_backend` shown again on 2026-12-19, where Streamline is installed.)
pub const HIDDEN: &[&str] = &[];
// ------------------------------------------------ the Graphics page's simple view (2026-12-13)
//
// 2026-12-13, the user's request: the F1 menu's Graphics page shows by
// default only three graphics presets (Low, Medium, Console) and an
// "Advanced" switch, "so people dont have graphical issues and it just
// works"; only with Advanced on are the individual graphics settings shown.
// Both engines' F1 reads these, so the simple view is one choice for both:
// the preset buttons and the switch stand at the top of the Graphics page
// (their own section, not a group), the per-quality rows (the Quality,
// Shadows, Textures, Water and Lighting groups) are hidden while Advanced is
// off. Ray tracing on or off and which of its effects stay shown, as they are
// no quality level of the game's. Nothing hidden here loses its kept value: it
// still applies, as for [`HIDDEN`].

/// The section of the Graphics page's preset buttons and its Advanced switch,
/// shown at the top of the page, outside its groups (2026-12-13).
pub const PRESET_SECTION: &str = "look.section.preset";
/// The section the rows [`SIMPLE_KEEP`] names stand in while Advanced is off
/// (shown outside the groups too, as their group is hidden; 2026-12-13).
pub const RAY_TRACING_SECTION: &str = "look.section.ray_tracing";

/// One of the simple view's preset buttons (2026-12-13): its row key, the
/// value it keeps under the launcher's `graphics` key (the launcher's preset,
/// the game's own quality levels the next start begins with), and its label's
/// and help's message keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub key: &'static str,
    pub saved: &'static str,
    pub label: &'static str,
    pub about: &'static str,
}

/// The three presets of the simple view, lightest first (2026-12-13). The
/// launcher's fourth, High, stays reachable with Advanced on, as the full
/// graphics preset row; it is left out here as it can fill the game's fixed
/// memory for its shadows and textures on some cards.
pub const PRESETS: [Preset; 3] = [
    Preset { key: "*preset.low", saved: "low", label: "menu.choice.low", about: "look.preset.low.about" },
    Preset { key: "*preset.medium", saved: "medium", label: "menu.choice.medium", about: "look.preset.medium.about" },
    Preset { key: "*preset.console", saved: "console", label: "menu.choice.console", about: "look.preset.console.about" },
];

/// The Advanced switch's row key (2026-12-13).
pub const ADVANCED: &str = "*graphics_advanced";
/// The key the Advanced switch is kept under (`on` or `off`; off unless kept
/// on), beside the menu's other kept values (2026-12-13).
pub const ADVANCED_SAVED: &str = "graphics_advanced";

/// The Graphics page's tabs that hold per-quality settings: shown only with
/// Advanced on (2026-12-13). The Performance group's figures are not
/// settings, so it stays shown.
pub const ADVANCED_TABS: [Tab; 5] = [Tab::Quality, Tab::Shadows, Tab::Textures, Tab::Water, Tab::Lighting];

/// Rows of [`ADVANCED_TABS`] still shown with Advanced off, as they are no
/// quality level (2026-12-13): ray tracing on or off (Mudskipper's
/// `*ray_tracing`, cmac's start row `+ray_tracing`) and which of its effects
/// are traced (Mudskipper's `*rt_parts`). The presets leave them as they are.
pub const SIMPLE_KEEP: &[&str] = &["*ray_tracing", "+ray_tracing", "*rt_parts"];

/// Whether row `key` of tab `tab` is shown while the Advanced switch is
/// `advanced` (2026-12-13): every row with it on; with it off, rows outside
/// [`ADVANCED_TABS`], the preset buttons, the switch itself and
/// [`SIMPLE_KEEP`].
pub fn shown_in_view(tab: Tab, key: &str, advanced: bool) -> bool {
    advanced
        || !ADVANCED_TABS.contains(&tab)
        || key == ADVANCED
        || PRESETS.iter().any(|p| p.key == key)
        || SIMPLE_KEEP.contains(&key)
}

/// The section of a row whose effect on this host is not known yet.
pub const UNTESTED: &str = "look.section.untested";
/// The section of a tested row the layout does not name (in the first tab).
pub const OTHER: &str = "look.section.other";

/// The tab of a row whose effect is not known yet, by its key.
pub fn untested_tab(key: &str) -> Tab {
    if key.contains("shadow") || key.starts_with("rt_") {
        Tab::Shadows
    } else if key.starts_with("water") || key.starts_with("volumetrics") {
        Tab::Water
    // 2026-12-18: separate light and reflection controls from world detail.
    } else if key.contains("lighting") || key.contains("illumination") || key.contains("reflection")
        || matches!(key, "mirror_quality" | "alpha_transmission" | "subsurface_scatter_quality")
    {
        Tab::Lighting
    } else if key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("texture")
        || key.contains("mip")
        || key.contains("cull")
        || key.contains("decoration")
        || key == "object_detail_distance"
    {
        Tab::Textures
    } else {
        Tab::Quality
    }
}

/// Every key of the layout, those of [`MORE`] too, with its tab and section.
pub fn placed() -> impl Iterator<Item = (Tab, &'static str, &'static str)> {
    let rows = |(tab, sections): &'static (Tab, &'static [(&'static str, &'static [&'static str])])| {
        sections.iter().flat_map(|(section, keys)| keys.iter().map(|key| (*tab, *section, *key)))
    };
    LAYOUT.iter().chain(MORE).flat_map(rows)
}

/// Where the layout puts `key`: its tab and section.
pub fn place(key: &str) -> Option<(Tab, &'static str)> {
    placed().find(|&(_, _, k)| k == key).map(|(tab, section, _)| (tab, section))
}

/// When a row's change takes effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    Now,
    /// At once, by the title making its renderer's resources again.
    Reset,
    NextStart,
}

/// A row's control.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Switch,
    /// One of these values.
    Choice(Vec<String>),
    /// A number from `min` to `max` in steps of `step`, shown with `unit`.
    Number { min: f32, max: f32, step: f32, unit: String },
    /// A figure to read, not to change.
    Readout,
}

/// One row of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    pub tab: Tab,
    /// The section's message key.
    pub section: &'static str,
    pub label: String,
    pub help: String,
    pub kind: Kind,
    /// The value the code gives it.
    pub default: String,
    pub effect: Effect,
}

/// Whether a row is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    Shown,
    /// Shown dimmed, with why ("Fixed by CMAC_...", "Only with an upscaler").
    Dimmed(String),
    Hidden,
}

/// What an engine answers about its rows.
pub trait Backend {
    /// Its rows, each placed.
    fn rows(&self) -> Vec<Row>;
    /// A row's value as its text.
    fn get(&self, key: &str) -> Option<String>;
    /// Sets a row to the value with text `value`; false if it cannot be.
    fn set(&mut self, key: &str, value: &str) -> bool;
    fn availability(&self, key: &str) -> Availability;
    /// The variable that fixes the row, if one does.
    fn fixed_by(&self, key: &str) -> Option<String>;
    /// A figure the row shows beside its value (a render size, a count).
    fn readout(&self, key: &str) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untested_rows_go_to_their_tabs() {
        // As cmac's `untested_tab` placed them before the move.
        assert_eq!(untested_tab("shadow_soft_shadows"), Tab::Shadows);
        assert_eq!(untested_tab("rt_local_shadows"), Tab::Shadows);
        assert_eq!(untested_tab("water_quality"), Tab::Water);
        assert_eq!(untested_tab("tex_lod_scale_hd"), Tab::Textures);
        assert_eq!(untested_tab("lighting_quality"), Tab::Lighting);
    }

    #[test]
    fn every_tab_has_its_key_and_the_order_is_the_plans() {
        for (i, t) in Tab::ALL.into_iter().enumerate() {
            assert_eq!(Tab::of_key(t.key()), Some(t));
            assert_eq!(t as usize, i);
        }
        assert_eq!(Tab::ALL[0], Tab::Display);
        assert_eq!(Tab::ALL[14], Tab::Performance);
        assert_eq!(Tab::ALL[17], Tab::Neural);
    }

    #[test]
    fn the_layout_places_each_key_once() {
        let mut seen = std::collections::HashSet::new();
        for (_, _, k) in placed() {
            assert!(seen.insert(k), "{k} placed twice");
        }
        assert_eq!(place("upscaler"), Some((Tab::Upscaling, "look.section.upscaler")));
        // (Output is Display since the F1 rework, 2026-12-09.)
        assert_eq!(place("+display_mode"), Some((Tab::Display, "look.section.display")));
        // AMD Anti-Lag 2 beside Reflex (2026-12-10).
        assert_eq!(place("antilag2"), Some((Tab::Upscaling, "look.section.latency")));
        // A row no longer shown has no place, so it is not under "Other" either.
        for k in HIDDEN {
            assert_eq!(place(k), None, "{k}");
        }
        assert_eq!(place("nothing"), None);
    }

    /// The rows of the menu before it was tidied (2026-12-30), page by page: every one still has
    /// its place, on the same page, and none came with it. Few in a section, and what is folded
    /// away is folded once a page.
    #[test]
    fn tidying_took_no_row_out() {
        #[rustfmt::skip]
        const BEFORE: &[(Tab, &[&str])] = &[
            (Tab::Display, &["+display_mode", "resolution", "frame_rate", "*frame_cap_typed", "+vsync", "+background_fps", "gamma", "exposure",
                "+ultrawide", "+no_letterbox", "+stretch", "*text", "+menu_side", "language",
                // (From the HUD page: it is the menu's own.)
                "*see"]),
            (Tab::Upscaling, &["upscaler", "upscaler_mode", "upscaler_sharpening", "+upscaler_sharpener", "+dlss_preset", "+dlss_int8",
                "+fsr_version", "scaling_mode", "taa", "frame_generation", "frame_generator", "+fg_backend", "+xess_fg", "+mfg_unlocker",
                "+fg_camera", "+sl_hudless", "reflex", "frame_warp", "frame_warp_reach", "antilag2"]),
            (Tab::Neural, &["neural_rendering", "neural_rendering_scale", "neural_rendering_passes", "neural_rendering_style",
                "neural_rendering_strength", "neural_rendering_detail", "neural_rendering_local_tone", "neural_rendering_skin_detail",
                "neural_rendering_auto_mask", "neural_rendering_preset"]),
            (Tab::Quality, &["graphics_preset", "lighting_quality", "volumetrics_quality", "particle_quality", "water_quality",
                "tessellation", "hair_quality", "texture_detail", "+texture_sharpness", "+aniso16", "texture_streaming_quality",
                "directional_shadow_quality", "local_shadow_quality", "shadow_soft_shadows", "shadow_grass_shadows", "+hair_tile_shadows",
                "draw_scale", "object_detail_distance", "grass_lod", "tree_quality", "crowd_density", "traffic_density"]),
            (Tab::RayTracing, &["+ray_tracing", "ray_reconstruction", "+rr_raw", "+rt_quality", "+full_reflections",
                "global_illumination_quality", "reflection_quality", "reflection_test", "+rt_gi_ultra", "+rt_experimental", "+rt_q3_probes",
                "+rt_probe_atlas_32", "+rr_denoiser", "+rt_gi_ultra_hold"]),
            (Tab::Effects, &["first_person", "fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle",
                "motion_blur", "motion_blur_limit", "motion_blur_scale", "depth_of_field", "vignette", "aim_vignette", "dark_edges",
                "film_grain", "lens_flares", "heat_haze", "+yellow_cast", "rain_fix", "weather_fix", "varied_weather"]),
            (Tab::Hud, &["hud_placement", "hud_scale", "+ultrawide_hud", "+fps_counter", "+perf_overlay", "perf_alerts", "+advisor",
                "+panel_shown", "+panel_corner", "+panel_beside", "+panel_scale", "+panel_opacity", "+panel_color", "+panel_small_detail"]),
            (Tab::Controls, &["left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve", "+sensitivity",
                "+invert_y", "+wheel_invert", "*keyboard_driving", "+vehicle_auto_center", "+controls", "+prompts", "+ds_triggers",
                "+ds_trigger_strength", "+ds_trigger_pull", "+ds_trigger_rumble", "+ds_lightbar", "+ds_haptics", "+haptics_gain",
                "+ds_ps5_feel", "+ds_speaker", "+ds_speaker_gain", "+ds_police_radio", "+ds_rumble_hum", "+ds_bt_haptics"]),
            (Tab::Tools, &["*recommend", "*export", "*import", "*console", "+show_vars", "*restart", "*exit", "+rec_pictures"]),
            (Tab::Memory, &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"]),
            (Tab::Engine, &["+pipeline_wait", "+shader_translator", "sync_interval", "+thin_scheduler", "+thin_threads", "+thread_roles",
                "+job_futex", "+sysdep_queue_wake", "+lock_shard", "+occlusion_avx512", "+tls_direct", "+next_heap_ahead",
                "+inline_compute_v2", "+rt_nvapi_native", "+driver_background", "+cache_cleanup"]),
        ];
        let mut before: Vec<(Tab, &str)> = BEFORE.iter().flat_map(|(tab, keys)| keys.iter().map(|k| (*tab, *k))).collect();
        let mut now: Vec<(Tab, &str)> = placed().map(|(tab, _, key)| (tab, key)).collect();
        before.sort_unstable();
        now.sort_unstable();
        assert_eq!(now, before);
        // (A section of eight is the haptic feedback's, two of them shown nowhere.)
        for (tab, sections) in LAYOUT.iter().chain(MORE) {
            for (section, keys) in *sections {
                assert!((1..=8).contains(&keys.len()) || *tab == Tab::Neural, "{section} of {tab:?}: {} rows", keys.len());
            }
        }
        for (n, (tab, _)) in MORE.iter().enumerate() {
            assert!(LAYOUT.iter().any(|(t, _)| t == tab) && !MORE[..n].iter().any(|(t, _)| t == tab), "{tab:?}");
        }
    }

    /// The Graphics page's simple view (2026-12-13): with Advanced off only
    /// the presets, the switch and ray tracing of the graphics tabs; every
    /// row with it on; other pages as they are either way.
    #[test]
    fn the_simple_view_hides_the_quality_rows_until_advanced() {
        let saved: Vec<&str> = PRESETS.iter().map(|p| p.saved).collect();
        assert_eq!(saved, ["low", "medium", "console"]);
        for p in PRESETS {
            assert!(shown_in_view(Tab::Quality, p.key, false));
            assert_eq!(place(p.key), None, "the presets are no row of the shared layout");
        }
        assert!(shown_in_view(Tab::Quality, ADVANCED, false));
        for key in SIMPLE_KEEP {
            assert!(shown_in_view(Tab::Quality, key, false), "{key}");
        }
        for (tab, key) in [(Tab::Quality, "graphics_preset"), (Tab::Quality, "texture_detail"), (Tab::Shadows, "rt_local_shadows"), (Tab::Water, "water_quality"), (Tab::Lighting, "MUD_AMBIENT")] {
            assert!(!shown_in_view(tab, key, false), "{key}");
            assert!(shown_in_view(tab, key, true), "{key}");
        }
        for (tab, key) in [(Tab::Performance, "*perf.0"), (Tab::Display, "resolution"), (Tab::Upscaling, "frame_generation")] {
            assert!(shown_in_view(tab, key, false), "{key}");
        }
    }
}
