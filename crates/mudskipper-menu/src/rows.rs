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
                    // cmac's VSync row, after the frame-rate cap (vodka 9ce1d88's explicit VSync,
                    // skuza-oss/vodka, GPL-3.0-or-later; added 2026-12-10).
                    "+vsync",
                    // Even frame times (vodka v0.9.0; added 2026-12-22).
                    "+frame_pacing",
                    // The cap while the game's window is not in front (LARP More Better v0.8.1's
                    // background cap, GPL-3.0-or-later; added 2026-12-22, off by default).
                    "+background_fps",
                ],
            ),
            (
                "look.section.image",
                &[
                    "gamma",
                    "exposure",
                    // The Ultrawide rows (VI-Ultrawide by outcome, by way of vodka 0e0b3ca,
                    // skuza-oss/vodka, GPL-3.0-or-later; added 2026-12-10), and the black bars
                    // (vodka a5c12d3; added 2026-12-22).
                    "+ultrawide",
                    "+no_letterbox",
                    "+stretch",
                ],
            ),
            // The menu itself: its letters, its side of the screen (2026-12-22), its language.
            ("look.section.menu", &["*text", "+menu_side", "language"]),
        ],
    ),
    (
        Tab::Upscaling,
        &[
            // The FSR version's row on an AMD card alone (cmac's menu decides, 2026-12-09), DLSS
            // INT8 (RTX 20/30, 2026-12-19) only where its runtime is installed. The title's own
            // two ways of drawing smaller last: they do nothing under an upscaler.
            (
                "look.section.upscaler",
                &["upscaler", "upscaler_mode", "upscaler_sharpening", "+upscaler_sharpener", "+dlss_preset", "+dlss_int8", "+fsr_version", "scaling_mode", "taa"],
            ),
            // The frames rows with the upscaler (2026-12-09, the user: (words left out)
            //), multi-frame generation under the frame generator with no
            // heading of its own. XeSS FG owns its swap chain from the start and has a multiplier
            // of its own (2026-12-18). The camera frame generation is given: LARP More Better
            // v0.8.1 (2026-12-22).
            ("look.section.generation", &["frame_generation", "frame_generator", "+fg_backend", "+xess_fg", "+mfg_unlocker", "+fg_camera", "+sl_hudless"]),
            // AMD Anti-Lag 2 beside Reflex (2026-12-10, on an AMD card alone; as upstream
            // LarpCity's AMD releases place it).
            ("look.section.latency", &["reflex", "frame_warp", "frame_warp_reach", "antilag2"]),
        ],
    ),
    (
        Tab::Neural,
        // DLSS 5 and its live controls, in vodka's order (from vodka 10616aa, GPL-3.0-or-later;
        // 2026-12-22): a group, closed until it is wanted.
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
                &["graphics_preset", "lighting_quality", "volumetrics_quality", "particle_quality", "water_quality", "tessellation", "hair_quality"],
            ),
            // 16x filtering is `CMAC_ANISO`'s one switch and row (LARP More Better v0.8.1,
            // GPL-3.0-or-later; added 2026-12-22), as are the hair's shadows in the sun below.
            ("look.tab.textures", &["texture_detail", "+texture_sharpness", "+aniso16", "texture_streaming_quality"]),
            ("look.tab.shadows", &["directional_shadow_quality", "local_shadow_quality", "shadow_soft_shadows", "shadow_grass_shadows", "+hair_tile_shadows"]),
            // vodka's world rows: draw distance, crowds and traffic, live (skuza-oss/vodka,
            // GPL-3.0-or-later, 225e47f, after larpcity/larp #2563; added 2026-12-10).
            ("look.section.world_detail", &["draw_scale", "object_detail_distance", "grass_lod", "tree_quality", "crowd_density", "traffic_density"]),
        ],
    ),
    (
        Tab::RayTracing,
        &[
            // All of it in one place, as in the launcher (the owner: (words left out)
            //). Ray Reconstruction
            // is from vodka 0.8.1; ray tracing quality (`crisp`, `cmac_hle::rtguards`), Beer RR and
            // the rest of the module are from LARP More Better v0.8.1 (GPL-3.0-or-later; 2026-12-22).
            (
                "look.section.ray_tracing",
                &["+ray_tracing", "ray_reconstruction", "+rr_raw", "+rt_quality", "+full_reflections", "global_illumination_quality", "reflection_quality"],
            ),
            (
                "look.section.experimental_work",
                &["reflection_test", "+rt_gi_ultra", "+rt_experimental", "+rt_q3_probes", "+rt_probe_atlas_32", "+rr_denoiser", "+rt_gi_ultra_hold"],
            ),
        ],
    ),
    (
        Tab::Effects,
        &[
            // Every camera angle, then blur and the screen's effects (2026-12-18).
            ("look.section.camera", &["first_person", "fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle"]),
            ("look.section.blur", &["motion_blur", "motion_blur_limit", "motion_blur_scale"]),
            // LarpCity v1.3.1's screen effects, field of view and weather fix (merged 2026-12-09;
            // its HDR rows are not, HDR stays removed). vodka's screen effects after them
            // (skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1 and c8f4ca2, after Darner, VIda and
            // ZiZc3's VI-Patch; added 2026-12-10).
            ("look.section.effects", &["depth_of_field", "vignette", "aim_vignette", "dark_edges", "film_grain", "lens_flares", "heat_haze", "+yellow_cast"]),
            // vodka v0.7.7's live rain choice; the varied weather is LARP More Better v0.8.1's
            // `larp-weather` (GPL-3.0-or-later; added 2026-12-22).
            ("look.section.weather", &["rain_fix", "weather_fix", "varied_weather"]),
        ],
    ),
    (
        Tab::Hud,
        &[
            // The HUD's place and size, then the counters (2026-12-18), then the performance
            // panel's rows (upstream LarpCity's, the R5-3 merge, 2026-12-07).
            ("look.tab.hud", &["hud_placement", "hud_scale", "+ultrawide_hud", "*see"]),
            ("look.section.indicators", &["+fps_counter", "+perf_overlay", "perf_alerts", "+advisor"]),
            ("look.section.panels", &["+panel_shown", "+panel_corner", "+panel_beside", "+panel_scale", "+panel_opacity", "+panel_color", "+panel_small_detail"]),
        ],
    ),
    (
        Tab::Controls,
        &[
            // 2026-12-18: physical stick controls follow vodka F10. The backend skips the keys it
            // does not shape; what the page shows is `look::other_parts`'s own list.
            ("look.section.pad", &["left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve"]),
            // "Mouse & Keyboard", with keyboard driving (2026-12-09, the user: (words left out)
            //).
            ("look.section.mouse_keyboard", &["+sensitivity", "+invert_y", "+wheel_invert", "*keyboard_driving"]),
            ("look.section.camera", &["+vehicle_auto_center"]),
            // Upstream LarpCity's controls choice and DualSense rows (the R5-3 merge, 2026-12-07);
            // the pull resistance is ours, the trigger rumble's Off and the six from the PS5 feel on
            // are LARP More Better v0.8.1's (82a3657, GPL-3.0-or-later; added 2026-12-22).
            (
                "look.section.feedback",
                &[
                    "+controls",
                    "+prompts",
                    "+ds_triggers",
                    "+ds_trigger_strength",
                    "+ds_trigger_pull",
                    "+ds_trigger_rumble",
                    "+ds_lightbar",
                    "+ds_haptics",
                    "+haptics_gain",
                    "+ds_ps5_feel",
                    "+ds_speaker",
                    "+ds_speaker_gain",
                    "+ds_police_radio",
                    "+ds_rumble_hum",
                    "+ds_bt_haptics",
                ],
            ),
            // (The mod menu's key and pad chord left with the menu itself on
            // 2026-12-18: VISE's menu opens with Insert or RB + d-pad left.)
        ],
    ),
    // The Advanced page's groups: the tools, the memory, the engine.
    (Tab::Tools, &[
        // 2026-12-18: group configuration actions with the existing tools.
        ("look.section.menu", &["*recommend", "*export", "*import", "*console", "+show_vars", "*restart", "*exit"]),
        ("look.section.indicators", &["+rec_pictures"]),
    ]),
    (Tab::Memory, &[("look.section.memory", &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"])]),
    // The pipeline wait (2026-12-07, plan UI-7), and cmac's rows of single new pieces under
    // "Experimental" (vodka v0.9.0's and LARP More Better v0.8.1's, GPL-3.0-or-later; laid out
    // for good 2026-12-22).
    (Tab::Engine, &[
        ("look.section.perf_pipelines", &["+pipeline_wait", "+shader_translator"]),
        ("look.section.perf_frames", &["sync_interval"]),
        ("look.section.experimental_work", &[
            "+thin_scheduler",
            "+thin_threads",
            "+thread_roles",
            "+job_futex",
            "+sysdep_queue_wake",
            "+lock_shard",
            "+occlusion_avx512",
            "+tls_direct",
            "+next_heap_ahead",
            "+inline_compute_v2",
            "+rt_nvapi_native",
            "+driver_background",
            "+cache_cleanup",
        ]),
    ]),
];
/// 2026-12-18: keep obsolete menu controls hidden. The experimental page
/// includes all writable fields in vodka v0.7.7, including the four whose
/// effect cannot be verified. Their descriptions flag the missing readers.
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
        // (Upstream LarpCity's object detail row, the R5-3 merge, 2026-12-07.)
        || key == "object_detail_distance"
    {
        Tab::Textures
    } else {
        Tab::Quality
    }
}

/// Where the layout puts `key`: its tab and section.
pub fn place(key: &str) -> Option<(Tab, &'static str)> {
    LAYOUT.iter().find_map(|(tab, sections)| {
        sections.iter().find_map(|(section, keys)| keys.contains(&key).then_some((*tab, *section)))
    })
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
        for (_, sections) in LAYOUT {
            for (_, keys) in *sections {
                for k in *keys {
                    assert!(seen.insert(*k), "{k} placed twice");
                }
            }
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
