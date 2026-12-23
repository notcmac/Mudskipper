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
}

impl Tab {
    /// Every tab, in order.
    pub const ALL: [Tab; 16] = [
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
    (
        Tab::Display,
        &[
            // 2026-12-18: F1 follows the available picture controls in
            // vodka v0.7.7 (commit 6a4f304, GPL-3.0-or-later).
            // Keep presentation separate from HUD, effects and maintenance.
            // cmac's four rows of the third test build, first of all: each turns a whole group of
            // new switches off (`cmac_hle::settings::groups`; 2026-12-22). Mudskipper has none of
            // them: passed over there.
            ("look.section.test_build", &["+new_speed_work", "+new_picture_work", "+new_streaming_work", "+newest_speed_work"]),
            (
                "look.section.display",
                &[
                    "+display_mode",
                    "resolution",
                    "frame_rate",
                    // A frame-rate cap typed as a number, under the cap's own
                    // choices, on both engines (2026-12-12, the to-do list: "fps
                    // cap, allow user input in f1 settings under frame rate cap
                    // in display"): cmac's `look::Item::TypedCap`, Mudskipper's
                    // `shared_menu` row of the same key.
                    "*frame_cap_typed",
                    // cmac's VSync row, after the frame-rate cap (vodka 9ce1d88's
                    // explicit VSync, skuza-oss/vodka, GPL-3.0-or-later; added
                    // 2026-12-10). A row the engine does not have is passed over.
                    "+vsync",
                    "sync_interval",
                    // cmac's frame-rate cap while the game's window is not in front (LARP More
                    // Better v0.8.1's background cap, GPL-3.0-or-later; added 2026-12-22, off by
                    // default). Mudskipper has no such row: passed over there.
                    "+background_fps",
                    // cmac's even frame times (vodka v0.9.0; added 2026-12-22): passed over in Mudskipper.
                    "+frame_pacing",
                    "+stretch",
                    // cmac's Ultrawide rows (VI-Ultrawide by outcome, by way of vodka
                    // 0e0b3ca, skuza-oss/vodka, GPL-3.0-or-later; added 2026-12-10).
                    "+ultrawide",
                    // cmac's black bars row (vodka a5c12d3; added 2026-12-22). Mudskipper has
                    // no such row: passed over there, and the rows after keep their order.
                    "+no_letterbox",
                    "*text",
                    // cmac's menu animations row (the animated F1 painter, 2026-12-22).
                    // Mudskipper has no such row: passed over there.
                    "+menu_motion",
                    // Which edge cmac's menu pulls out from (2026-12-22). Mudskipper has no such row.
                    "+menu_side",
                    "language",
                ],
            ),
            ("look.section.image", &["gamma", "exposure"]),
        ],
    ),
    (
        Tab::Effects,
        &[
            // 2026-12-18: keep every camera angle, then group blur and screen
            // effects so players can adjust them without browsing quality levels.
            ("look.section.fov", &["fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle"]),
            ("look.section.blur", &["motion_blur", "motion_blur_limit", "motion_blur_scale"]),
            // LarpCity v1.3.1's screen effects, field of view and weather fix
            // (merged 2026-12-09; its HDR rows are not, HDR stays removed).
            // vodka's screen effects after them (skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1
            // and c8f4ca2, after Darner, VIda and ZiZc3's VI-Patch; added 2026-12-10).
            ("look.section.effects", &["vignette", "film_grain", "lens_flares", "depth_of_field", "aim_vignette", "dark_edges", "heat_haze"]),
            // 2026-12-18: vodka v0.7.7's live rain choice and alert threshold
            // are separate from the existing startup fixes and diagnostics.
            // cmac's varied weather row after the weather fix (LARP More Better v0.8.1's
            // `larp-weather`, GPL-3.0-or-later; added 2026-12-22). Mudskipper has no such
            // row: passed over there.
            ("look.section.weather", &["rain_fix", "weather_fix", "varied_weather"]),
            ("look.section.panels", &["perf_alerts"]),
        ],
    ),
    (
        Tab::Controls,
        &[
            // 2026-12-18: physical stick controls follow vodka F10. The
            // backend skips unsupported keys on engines without shaping.
            ("look.section.pad", &["left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve"]),
            // "Mouse & Keyboard", with keyboard driving (2026-12-09, the user:
            // "move keyboard driving to mouse and rename mouse to Mouse &
            // Keyboard"; it was a "Vehicle" section of its own).
            ("look.section.mouse_keyboard", &["+sensitivity", "+invert_y", "+wheel_invert", "*keyboard_driving"]),
            ("look.section.camera", &["first_person", "+vehicle_auto_center"]),
            // Upstream LarpCity's controls choice and DualSense rows (trigger
            // strength, light bar, haptics; the R5-3 merge, 2026-12-07). A row
            // the engine does not have is passed over.
            (
                "look.section.pad",
                &[
                    "+controls",
                    "+prompts",
                    "+ds_triggers",
                    "+ds_trigger_strength",
                    // cmac's pull resistance row (its own curve on a pulled trigger where the title sets no
                    // effect; added 2026-12-22). Mudskipper has no such row: passed over there.
                    "+ds_trigger_pull",
                    // cmac's trigger rumble row (its Off is LARP More Better v0.8.1's, 82a3657,
                    // GPL-3.0-or-later; added 2026-12-22). Mudskipper has no such row: passed over there.
                    "+ds_trigger_rumble",
                    "+ds_lightbar",
                    "+ds_haptics",
                    "+haptics_gain",
                    // cmac's six rows of LARP More Better v0.8.1's PS5 controller work (82a3657,
                    // GPL-3.0-or-later; added 2026-12-22). Mudskipper has none: passed over there.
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
    (
        Tab::Hud,
        &[
            // 2026-12-18: keep HUD position and scale above optional counters.
            // 2026-12-18: let players see more of the scene through the
            // new floating panel without changing their saved opacity.
            ("look.tab.hud", &["hud_placement", "hud_scale", "+ultrawide_hud", "*see"]),
            ("look.section.indicators", &["+perf_overlay", "+fps_counter", "+advisor"]),
            // Upstream LarpCity's panel rows (the R5-3 merge, 2026-12-07).
            ("look.section.panels", &["+panel_shown", "+panel_corner", "+panel_beside", "+panel_scale", "+panel_opacity", "+panel_color"]),
            ("look.section.panel_small", &["+panel_small_detail"]),
        ],
    ),
    // Mudskipper's rows on cmac as start rows (2026-12-07, plan UI-7): the
    // pipeline wait and F2's pictures. On cmac's "Memory & Tools" page with
    // the memory rows since 2026-12-09.
    // cmac's rows of single new pieces after them, under "Experimental" in this folded group
    // (vodka v0.9.0's and LARP More Better v0.8.1's, GPL-3.0-or-later; laid out for good
    // 2026-12-22). Mudskipper has no such rows: passed over there.
    (Tab::Engine, &[
        ("look.section.perf_pipelines", &["+pipeline_wait", "+shader_translator"]),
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
    (Tab::Tools, &[
        // 2026-12-18: group configuration actions with the existing tools.
        ("look.section.menu", &["*recommend", "*export", "*import", "*console", "+show_vars", "*restart", "*exit"]),
        ("look.section.indicators", &["+rec_pictures"]),
    ]),
    (Tab::Memory, &[("look.section.memory", &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"])]),
    (
        Tab::Upscaling,
        &[
            // cmac's FSR version row (2026-12-07, plan UI-7; not shown on an
            // NVIDIA card since 2026-12-09, cmac's menu decides).
            // 2026-12-18: display the filter beside the sharpening amount,
            // and keep native anti-aliasing with the image reconstruction options.
            // 2026-12-19: DLSS INT8 (RTX 20/30) with the other DLSS rows; cmac
            // shows it only where its runtime is installed.
            // 2026-12-19: DLSS Ray Reconstruction (cmac, from vodka 0.8.1's
            // Image quality section) after the DLSS rows.
            // 2026-12-22: DLSS 5's eight live controls after its two rows, in
            // vodka's order (cmac, from vodka 10616aa; the AMD engine has no
            // such rows and passes them over).
            ("look.section.upscaler", &["upscaler", "upscaler_mode", "scaling_mode", "taa", "upscaler_sharpening", "+upscaler_sharpener", "+dlss_preset", "+dlss_int8", "ray_reconstruction", "reflection_test", "+fsr_version", "neural_rendering", "neural_rendering_scale", "neural_rendering_passes", "neural_rendering_style", "neural_rendering_strength", "neural_rendering_detail", "neural_rendering_local_tone", "neural_rendering_skin_detail", "neural_rendering_auto_mask", "neural_rendering_preset"]),
            // The frames rows on the Upscaling page (2026-12-09, the user: "put
            // all of the frames section in upscaling"), multi-frame generation
            // on RTX 30/40 under the frame generator with no heading of its own
            // ("doesnt need its own heading"), the pacing row not shown
            // ("remove frame gen pacing").
            // 2026-12-18: the existing XeSS FG path owns its swap chain
            // from startup and has a separate multiplier.
            // 2026-12-19: Streamline's backend shown again, under the frame
            // generator, where its folder is there (cmac's menu decides).
            // 2026-12-22: which camera frame generation is given, after the generator's own rows
            // (cmac, LARP More Better v0.8.1; Mudskipper has no such row: passed over there).
            ("look.section.generation", &["frame_generation", "frame_generator", "+fg_backend", "+xess_fg", "+mfg_unlocker", "+fg_camera", "+sl_hudless"]),
            // AMD Anti-Lag 2 beside Reflex (2026-12-10, cmac on an AMD card; as
            // upstream LarpCity's AMD releases place it). Not shown on an NVIDIA
            // card: cmac's menu decides, as for the FSR version.
            ("look.section.latency", &["reflex", "frame_warp", "frame_warp_reach", "antilag2"]),
        ],
    ),
    (
        Tab::Quality,
        &[
            // 2026-12-18: core quality and world controls precede experimental fields.
            // cmac's ray tracing quality row, Off or Crisp (LARP More Better v0.8.1's `crisp`,
            // `cmac_hle::rtguards`; added 2026-12-22). Mudskipper has no such row: passed over
            // there, and the rows after keep their order.
            // cmac's 16x filtering row (`CMAC_ANISO`: the one switch and the one row of it) and its
            // hair shadows row (LARP More Better v0.8.1, GPL-3.0-or-later; added 2026-12-22).
            // Mudskipper has no such rows: passed over there.
            // (2026-12-22, the Beer RR merge: Beer RR's own row right after ray tracing quality, then the rest of More
            // Better's ray tracing module in its notes' order. Ray Reconstruction's reflection test stands after its row.)
            ("look.tab.quality", &["graphics_preset", "texture_detail", "+texture_sharpness", "+ray_tracing", "+rt_quality", "+rr_raw", "+full_reflections", "+rt_gi_ultra", "+rt_experimental", "+rt_q3_probes", "+rt_probe_atlas_32", "+rr_denoiser", "+rt_gi_ultra_hold", "+aniso16", "+hair_tile_shadows", "+yellow_cast"]),
            // vodka's world rows: draw distance, crowds and traffic, live (skuza-oss/vodka,
            // GPL-3.0-or-later, 225e47f, after larpcity/larp #2563; added 2026-12-10).
            ("look.section.world_detail", &["draw_scale", "crowd_density", "traffic_density"]),
        ],
    ),
];

/// 2026-12-18: keep obsolete menu controls hidden. The experimental page
/// includes all writable fields in vodka v0.7.7, including the four whose
/// effect cannot be verified. Their descriptions flag the missing readers.
// (`+fg_backend` shown again on 2026-12-19, where Streamline is installed.)
pub const HIDDEN: &[&str] = &[
    "*style",
];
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
