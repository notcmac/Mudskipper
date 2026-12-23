//! The new look's rows for what the layer reads at its start from
//! elsewhere than the settings file: the start options kept in the menu's
//! own file (read by `cmac run` before the title starts, the environment
//! and the command line going first), the mouse and camera lines of
//! `controls.ini` (read by `crate::modules::gameinput`), and NVIDIA's
//! shader heap (read at the start, set by `cmac nv-profile` as
//! Administrator).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::modules::gameinput::mouse;

use super::State;
use super::menu;

/// Where a row gets and sets its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Store {
    /// The menu's own file, by its key.
    Menu,
    /// Live controls, shared with key rebinds and mouse hotkeys.
    Sensitivity,
    InvertY,
    WheelInvert,
    VehicleAutoCenter,
}

/// A row backed by the menu file or the live controls store.
pub(super) struct Start {
    pub(super) key: &'static str,
    pub(super) store: Store,
    /// Its values as kept and the message key of each one's name (or the
    /// name itself when it has no key); the first is the default.
    pub(super) values: &'static [(&'static str, &'static str)],
    /// The variable or option of the command line that goes first.
    pub(super) first: Option<&'static str>,
}

const OFF_ON: &[(&str, &str)] = &[("0", "menu.choice.off"), ("1", "menu.choice.on")];
const ON_OFF: &[(&str, &str)] = &[("1", "menu.choice.on"), ("0", "menu.choice.off")];

/// Every start option, by its key in `LAYOUT` (`+key`).
pub(super) const STARTS: &[Start] = &[
    // "New engine features" (2026-12-22): four rows, each a group of new switches (`super::groups`
    // has what is in which, and who wins). On first: off is what the build before did.
    Start { key: "new_speed_work", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NEW_SPEED_WORK") },
    Start { key: "new_picture_work", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NEW_PICTURE_WORK") },
    Start { key: "new_streaming_work", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NEW_STREAMING_WORK") },
    Start { key: "newest_speed_work", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NEWEST_SPEED_WORK") },
    // How sharp textures are sampled under an upscaler (`cmac_gpu::sampler`): the title's own
    // bias whole, softened by one level, or left out as in test build 2. Read once.
    Start {
        key: "texture_sharpness",
        store: Store::Menu,
        values: &[("sharp", "look.start.texture_sharpness.sharp"), ("soft", "look.start.texture_sharpness.soft"), ("off", "menu.choice.off")],
        first: Some("CMAC_SECONDARY_MIP_BIAS"),
    },
    // Ray-traced reflections traced for every pixel (`crate::rtguards`): another way to the
    // same picture as Beer RR's raw rays, and dearer, so off first.
    Start { key: "full_reflections", store: Store::Menu, values: OFF_ON, first: Some("CMAC_FULL_REFLECTIONS") },
    // What the driver may do with shaders while the game runs (`cmac_gpu` `driverwork.rs`).
    Start {
        key: "driver_background",
        store: Store::Menu,
        values: &[
            ("", "look.start.driver_background.normal"),
            ("no-work", "look.start.driver_background.no_work"),
            ("no-profiling", "look.start.driver_background.no_profiling"),
        ],
        first: Some("CMAC_D3D12_BG_MODE"),
    },
    // Old files of the pipeline cache deleted at the end of a preparation (`cmac_gpu`
    // `cache_gc.rs`): on since 2026-12-22 (the owner).
    Start {
        key: "cache_cleanup",
        store: Store::Menu,
        values: &[("1", "menu.choice.on"), ("list", "look.start.cache_cleanup.list"), ("0", "menu.choice.off")],
        first: Some("CMAC_CACHE_GC"),
    },
    // Rows the ports of vodka v0.9.0 and LARP More Better v0.8.1 asked for (2026-12-22), each
    // read once at the start by the switch it names; the first value is the engine's own.
    // Two pictures of the interface for Streamline's frame generation (`cmac_gpu` `slfg.rs`).
    Start {
        key: "sl_hudless",
        store: Store::Menu,
        values: &[("", "look.start.sl_hudless.standard"), ("title", "look.start.sl_hudless.clean")],
        first: Some("CMAC_SL_HUDLESS"),
    },
    Start { key: "frame_pacing", store: Store::Menu, values: ON_OFF, first: Some("CMAC_FRAME_PACING") },
    Start {
        key: "yellow_cast",
        store: Store::Menu,
        values: &[
            ("0", "menu.choice.off"),
            ("10", "10%"),
            ("20", "20%"),
            ("30", "30%"),
            ("40", "40%"),
            ("50", "50%"),
            ("60", "60%"),
            ("70", "70%"),
            ("80", "80%"),
            ("90", "90%"),
            ("100", "100%"),
        ],
        first: Some("CMAC_COLOR_FILTER"),
    },
    Start {
        key: "thin_scheduler",
        store: Store::Menu,
        values: &[("vodka", "vodka"), ("cmac", "Mudskipper 2.1")],
        first: Some("CMAC_THIN_SCHEDULER"),
    },
    Start {
        key: "occlusion_avx512",
        store: Store::Menu,
        values: &[("1", "menu.choice.on"), ("avx2", "AVX2"), ("0", "menu.choice.off")],
        first: Some("CMAC_OCCLUSION_AVX512"),
    },
    Start { key: "next_heap_ahead", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NEXT_HEAP_AHEAD") },
    Start { key: "tls_direct", store: Store::Menu, values: ON_OFF, first: Some("CMAC_TLS_DIRECT") },
    Start { key: "job_futex", store: Store::Menu, values: ON_OFF, first: Some("CMAC_JOB_FUTEX") },
    Start { key: "sysdep_queue_wake", store: Store::Menu, values: ON_OFF, first: Some("CMAC_SYSDEP_QUEUE_WAKE") },
    Start { key: "lock_shard", store: Store::Menu, values: ON_OFF, first: Some("CMAC_LOCK_SHARD") },
    Start { key: "rt_nvapi_native", store: Store::Menu, values: ON_OFF, first: Some("CMAC_RT_NVAPI_NATIVE") },
    Start { key: "inline_compute_v2", store: Store::Menu, values: ON_OFF, first: Some("CMAC_INLINE_COMPUTE_V2") },
    // The learning library and the self-tuning shaders (2026-12-23, the learning plan's §0b and A5;
    // `cmac_gpu::new_work` decides each part). On first: what shows while a part is held off on
    // this card (`groups::NOT_YET_ON_AMD`, `NOT_YET_ON_NVIDIA`) or the launcher's "Adaptive
    // Engine" is off is its off value, by `groups::held_back`. The launcher's twins:
    // `launcher::cmac::test_build` `ROWS`.
    Start { key: "library", store: Store::Menu, values: ON_OFF, first: Some("CMAC_LIBRARY") },
    Start { key: "library_prefetch", store: Store::Menu, values: ON_OFF, first: Some("CMAC_LIBRARY_PREFETCH") },
    Start {
        key: "shader_tuning",
        store: Store::Menu,
        values: &[("1", "menu.choice.on"), ("saved", "look.start.shader_tuning.saved"), ("0", "menu.choice.off")],
        first: Some("CMAC_TUNE"),
    },
    Start { key: "const_learn", store: Store::Menu, values: ON_OFF, first: Some("CMAC_CONST_LEARN") },
    Start { key: "lds_auto_trim", store: Store::Menu, values: ON_OFF, first: Some("CMAC_LDS_AUTO_TRIM") },
    // The PS5 controller's part of LARP More Better v0.8.1 (its section "controls").
    Start {
        key: "ds_ps5_feel",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("on", "menu.choice.on"), ("off", "menu.choice.off")],
        first: Some("CMAC_DS_PS5_FEEL"),
    },
    // (Off first since 2026-12-23: phone calls came out of the owner's controller unasked.)
    Start { key: "ds_speaker", store: Store::Menu, values: OFF_ON, first: Some("CMAC_DS_SPEAKER") },
    Start {
        key: "ds_speaker_gain",
        store: Store::Menu,
        values: &[
            ("0", "0 dB"),
            ("-12", "-12 dB"),
            ("-9", "-9 dB"),
            ("-6", "-6 dB"),
            ("-3", "-3 dB"),
            ("3", "+3 dB"),
            ("6", "+6 dB"),
            ("9", "+9 dB"),
            ("12", "+12 dB"),
        ],
        first: Some("CMAC_DS_SPEAKER_GAIN_DB"),
    },
    Start { key: "ds_police_radio", store: Store::Menu, values: ON_OFF, first: Some("CMAC_DS_POLICE_RADIO") },
    Start { key: "ds_rumble_hum", store: Store::Menu, values: ON_OFF, first: Some("CMAC_DS_RUMBLE_HUM") },
    Start { key: "ds_bt_haptics", store: Store::Menu, values: ON_OFF, first: Some("CMAC_DS_BT_HAPTICS") },
    Start {
        key: "vehicle_auto_center",
        store: Store::VehicleAutoCenter,
        values: &[("1", "menu.choice.on"), ("auto", "menu.choice.auto"), ("0", "menu.choice.off")],
        first: None,
    },
    Start {
        key: "sensitivity",
        store: Store::Sensitivity,
        values: &[("1", "1"), ("0.25", "0.25"), ("0.5", "0.5"), ("0.75", "0.75"), ("1.25", "1.25"), ("1.5", "1.5"), ("2", "2"), ("3", "3")],
        first: None,
    },
    Start { key: "invert_y", store: Store::InvertY, values: OFF_ON, first: None },
    Start { key: "wheel_invert", store: Store::WheelInvert, values: OFF_ON, first: None },
    Start {
        key: "controls",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("mnk", "look.controls.mnk"), ("pad", "look.controls.pad")],
        first: Some("CMAC_CONTROLS"),
    },
    Start {
        key: "prompts",
        store: Store::Menu,
        // From LarpCity (larpcity/larp, GPL-3.0-or-later) #5444 (abf69ac8, HolyRoses): Nintendo prompt labels and paired Joy-Con detection (2026-12-11, round 5 upstream sync).
        values: &[("auto", "menu.choice.auto"), ("xbox", "Xbox"), ("playstation", "PlayStation"), ("nintendo", "Nintendo"), ("keys", "look.prompts.keys")],
        first: Some("CMAC_PROMPTS"),
    },
    Start {
        key: "ds_triggers",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("1", "menu.choice.on"), ("0", "menu.choice.off")],
        first: Some("CMAC_DS_TRIGGERS"),
    },
    Start {
        key: "ds_trigger_strength",
        store: Store::Menu,
        values: &[
            ("strong", "look.intensity.strong"),
            ("medium", "look.intensity.medium"),
            ("weak", "look.intensity.weak"),
            ("off", "menu.choice.off"),
        ],
        first: Some("CMAC_DS_TRIGGER_STRENGTH"),
    },
    // 2026-12-22: the two parts of a DualSense's trigger feedback that are not
    // the title's own PS5 effects, each with a choice. The pull is this engine's
    // own resistance where the title sets none (`gameinput/playstation/pull.rs`):
    // Auto is what it did before the row (it follows the trial), Off is LARP More
    // Better v0.8.1's and vodka's behaviour, which have no such curve. Trigger
    // rumble is the trigger levels of the title's `SetRumble`; its Off is LARP
    // More Better v0.8.1's "DualSense trigger rumble" row (82a3657,
    // GPL-3.0-or-later). Both are read when a pad's reader starts: at the next start.
    Start {
        key: "ds_trigger_pull",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("1", "menu.choice.on"), ("0", "menu.choice.off")],
        first: Some("CMAC_DS_TRIGGER_PULL"),
    },
    Start { key: "ds_trigger_rumble", store: Store::Menu, values: ON_OFF, first: Some("CMAC_DS_TRIGGER_RUMBLE") },
    Start {
        key: "ds_lightbar",
        store: Store::Menu,
        values: &[
            ("dynamic", "look.lightbar.dynamic"),
            ("off", "menu.choice.off"),
            ("blue", "look.lightbar.blue"),
            ("red", "look.lightbar.red"),
            ("amber", "look.lightbar.amber"),
            ("magenta", "look.lightbar.magenta"),
            ("white", "look.lightbar.white"),
        ],
        first: Some("CMAC_DS_LIGHTBAR"),
    },
    Start {
        key: "ds_haptics",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("1", "menu.choice.on"), ("0", "menu.choice.off")],
        first: Some("CMAC_DS_HAPTICS"),
    },
    Start {
        key: "haptics_gain",
        store: Store::Menu,
        values: &[
            ("8", "+8 dB"),
            ("0", "0 dB"),
            ("4", "+4 dB"),
            ("6", "+6 dB"),
            ("10", "+10 dB"),
            ("12", "+12 dB"),
            ("14", "+14 dB"),
        ],
        first: Some("CMAC_HAPTICS_GAIN_DB"),
    },
    // A third-party unlocker, at the player's own risk; shown only where it
    // is installed (`look.rs`), loaded only with Streamline (2026-12-19).
    Start { key: "mfg_unlocker", store: Store::Menu, values: OFF_ON, first: Some("CMAC_MFG_UNLOCKER") },
    // 2026-12-19: DLSS INT8 acceleration for RTX 20 and 30 (vodka 0.7.7,
    // skuza-oss/vodka, GPL-3.0-or-later, its `dlssInt8` choice), read at the
    // start; shown only where its runtime is installed (`look.rs`).
    Start {
        key: "dlss_int8",
        store: Store::Menu,
        values: &[
            ("off", "menu.choice.off"),
            ("auto-precision", "look.int8.auto_precision"),
            ("auto-performance", "look.int8.auto_performance"),
            ("m-int8", "look.int8.m_precision"),
            ("m-perf", "look.int8.m_performance"),
            ("l-int8", "look.int8.l_precision"),
            ("l-perf", "look.int8.l_performance"),
        ],
        first: Some("CMAC_DLSS_INT8"),
    },
    Start {
        key: "fg_backend",
        store: Store::Menu,
        values: &[("ngx", "look.fg_backend.cmac"), ("streamline", "Streamline")],
        first: Some("CMAC_FG_BACKEND"),
    },
    Start {
        key: "perf_overlay",
        store: Store::Menu,
        // (Large since 2026-12-22, after the others: the saved words before it mean what they did.)
        values: &[("0", "menu.choice.off"), ("mini", "look.perf.small"), ("1", "look.perf.medium"), ("large", "look.perf.large")],
        first: Some("CMAC_PERF_OVERLAY"),
    },
    // The darner_cmac_merge tree's RAYS row (`cmac_gpu::rt`, `CMAC_RT=off`).
    Start { key: "ray_tracing", store: Store::Menu, values: ON_OFF, first: Some("CMAC_RT") },
    // What else `crate::rtguards` offers beside ray tracing quality (the row below): the
    // Ultra GI layer, the experimental layer and the reflection denoiser that follows DLSS
    // Ray Reconstruction. From LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later), which
    // has a row for the first (`LARP_RT_GI_ULTRA`) and only switches for the next four
    // (`LARP_RT_EXPERIMENTAL`, `LARP_RT_Q3_PROBES`, `LARP_RT_PROBE_ATLAS_32`,
    // `LARP_RR_DENOISER`); each off or the title's own unless chosen, as there. The last,
    // the hold, is the source's own behaviour with the first row off; here it is asked for
    // (`gi_ultra_held` in `crate::settings`). Rows here, 2026-12-22. In no preset.
    Start { key: "rt_gi_ultra", store: Store::Menu, values: OFF_ON, first: Some("CMAC_RT_GI_ULTRA") },
    Start { key: "rt_experimental", store: Store::Menu, values: OFF_ON, first: Some("CMAC_RT_EXPERIMENTAL") },
    Start { key: "rt_q3_probes", store: Store::Menu, values: &[("32", "32"), ("16", "16"), ("8", "8")], first: Some("CMAC_RT_Q3_PROBES") },
    Start { key: "rt_probe_atlas_32", store: Store::Menu, values: OFF_ON, first: Some("CMAC_RT_PROBE_ATLAS_32") },
    Start {
        key: "rr_denoiser",
        store: Store::Menu,
        values: &[("stock", "launcher.value.game_own"), ("light", "Light"), ("raw", "Raw")],
        first: Some("CMAC_RR_DENOISER"),
    },
    Start { key: "rt_gi_ultra_hold", store: Store::Menu, values: OFF_ON, first: Some("CMAC_RT_GI_ULTRA_HOLD") },
    // The title's own ray tracing tuned (`crate::rtguards`, `CMAC_RT_QUALITY`), read at
    // the start, at a cost in frame rate. From LARP More Better v0.8.1 (82a3657,
    // GPL-3.0-or-later), its "Ray tracing quality" row with all its values in its
    // order; a row here, 2026-12-22. Off, the default, writes nothing. In no preset.
    Start {
        key: "rt_quality",
        store: Store::Menu,
        values: &[
            ("off", "menu.choice.off"),
            ("auto", "menu.choice.auto"),
            ("crisp", "Crisp"),
            ("max", "Max"),
            ("raw", "Raw"),
            ("rr", "RR"),
        ],
        first: Some("CMAC_RT_QUALITY"),
    },
    // Beer RR (Raw Reflections), 2026-12-22: the reflection rays go to DLSS Ray
    // Reconstruction as they are traced. From LARP More Better v0.8.1 (82a3657,
    // GPL-3.0-or-later), its `rr_raw` row; by Beer, as credited there. On, the default (off
    // there; the owner's word, 2026-12-22): `super::beer_rr` sets its two variables at the next
    // start, and only with DLSS and Ray Reconstruction on. Off sets nothing.
    Start { key: "rr_raw", store: Store::Menu, values: ON_OFF, first: Some("CMAC_RR_RAW") },
    // Which translator makes the host's shaders on an NVIDIA card, read at the start
    // (`cmac_gpu::lmb081`, `CMAC_SHADER_TRANSLATOR=lmb081`): the engine's usual one, or LARP
    // More Better v0.8.1's (82a3657, GPL-3.0-or-later), a trial. Every shader is translated
    // again at the first start with it, before the world appears. A row here, 2026-12-22; the
    // launcher hands its own row's choice here and takes this one's back.
    Start {
        key: "shader_translator",
        store: Store::Menu,
        values: &[("standard", "look.start.shader_translator.standard"), ("lmb081", "LARP More Better 0.8.1")],
        first: Some(TRANSLATOR),
    },
    Start { key: "advisor", store: Store::Menu, values: ON_OFF, first: Some("CMAC_NO_ADVISOR") },
    Start {
        key: "panel_shown",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("mini", "look.perf.small"), ("1", "look.perf.medium"), ("large", "look.perf.large")],
        first: None,
    },
    Start {
        key: "panel_scale",
        store: Store::Menu,
        // 2026-12-18: include all vodka F10 scales, retaining saved in-between choices.
        values: &[("50", "50%"), ("60", "60%"), ("70", "70%"), ("75", "75%"), ("80", "80%"), ("90", "90%"), ("100", "100%"),
                  ("110", "110%"), ("120", "120%"), ("125", "125%"), ("130", "130%"), ("140", "140%"), ("150", "150%"), ("200", "200%")],
        first: Some("CMAC_PANEL_SCALE"),
    },
    Start {
        key: "panel_corner",
        store: Store::Menu,
        values: &[
            ("top-left", "look.corner.top_left"),
            ("top-right", "look.corner.top_right"),
            ("bottom-left", "look.corner.bottom_left"),
            ("bottom-right", "look.corner.bottom_right"),
            // (2026-12-22: the middle of the top, a place of LARP More Better v0.8.1's HUD.)
            ("top", "look.corner.top"),
        ],
        first: Some("CMAC_PANEL_CORNER"),
    },
    // F3's card stays on while F1 is open where the menu leaves it room (2026-12-22, as LARP
    // More Better v0.8.1's HUD does beside its menu). Off by default: that F1 takes the panels
    // away is the owner's rule of 2026-12-09.
    Start { key: "panel_beside", store: Store::Menu, values: OFF_ON, first: Some("CMAC_PANEL_BESIDE") },
    Start {
        key: "panel_opacity",
        store: Store::Menu,
        values: &[("50", "50%"), ("0", "0%"), ("25", "25%"), ("75", "75%"), ("100", "100%")],
        first: Some("CMAC_PANEL_OPACITY"),
    },
    Start {
        key: "panel_color",
        store: Store::Menu,
        values: &[("black", "look.color.black"), ("plum", "look.color.plum"), ("graphite", "look.color.graphite"), ("navy", "look.color.navy"), ("petrol", "look.color.petrol"), ("forest", "look.color.forest"), ("wine", "look.color.wine"), ("violet", "look.color.violet"), ("brown", "look.color.brown"), ("midnight", "look.color.midnight")],
        first: Some("CMAC_PANEL_COLOR"),
    },
    Start { key: "panel_small_detail", store: Store::Menu, values: ON_OFF, first: Some("CMAC_PANEL_SMALL_DETAIL") },
    Start {
        key: "display_mode",
        store: Store::Menu,
        values: &[("windowed", "look.display.windowed"), ("borderless", "look.display.borderless")],
        first: Some("CMAC_DISPLAY_MODE"),
    },
    Start { key: "stretch", store: Store::Menu, values: OFF_ON, first: Some("CMAC_STRETCH") },
    // Explicit VSync (`cmac_gpu::set_vsync`, `CMAC_VSYNC`): at once, and kept
    // for the next starts. From vodka (skuza-oss/vodka, GPL-3.0-or-later)
    // 9ce1d88, its launcher's VSync toggle (issue #145); a row here, 2026-12-10.
    Start { key: "vsync", store: Store::Menu, values: OFF_ON, first: Some("CMAC_VSYNC") },
    // Ultrawide output by VI-Ultrawide's edits (`apps/cmac` `ultrawide.rs`,
    // `CMAC_ULTRAWIDE`, `CMAC_ULTRAWIDE_HUD`), read at the start. From vodka
    // (skuza-oss/vodka, GPL-3.0-or-later) 0e0b3ca, its launcher's Ultrawide
    // toggle and VI-Ultrawide's `hud_scale` option; rows here, 2026-12-10.
    Start { key: "ultrawide", store: Store::Menu, values: OFF_ON, first: Some("CMAC_ULTRAWIDE") },
    Start {
        key: "ultrawide_hud",
        store: Store::Menu,
        values: &[("", "100%"), ("0.8", "80%"), ("0.9", "90%"), ("1.1", "110%"), ("1.2", "120%"), ("1.5", "150%"), ("2", "200%")],
        first: Some("CMAC_ULTRAWIDE_HUD"),
    },
    // The black bars of cutscenes and the idle camera left out (`apps/cmac`
    // `hooks::letterbox`, `CMAC_NO_LETTERBOX`), read at the start. From vodka
    // (skuza-oss/vodka, GPL-3.0-or-later) a5c12d3, its launcher's toggle; a
    // row here, 2026-12-22. Off, the default, is the picture as it was.
    Start { key: "no_letterbox", store: Store::Menu, values: OFF_ON, first: Some("CMAC_NO_LETTERBOX") },
    // Four rows of LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later; `larp-settings-core`
    // `registry.rs`: background_fps, aniso_16, hair_tile_shadows, fg_camera), 2026-12-22. The first
    // value is the engine's own; two of them are not the source's (30 and projection there).
    Start {
        key: "background_fps",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("15", "15"), ("30", "30"), ("60", "60"), ("120", "120")],
        first: Some("CMAC_UNFOCUSED_FPS"),
    },
    Start { key: "aniso16", store: Store::Menu, values: &[("16", "menu.choice.on"), ("0", "menu.choice.off")], first: Some("CMAC_ANISO") },
    Start { key: "hair_tile_shadows", store: Store::Menu, values: ON_OFF, first: Some("CMAC_HAIR_TILE_SHADOWS") },
    Start {
        key: "fg_camera",
        store: Store::Menu,
        values: &[("real", "look.fg_camera.real"), ("projection", "look.fg_camera.projection")],
        first: Some("CMAC_FG_CAMERA"),
    },
    // How many threads of the engine translate the drawing the title recorded (`cmac_gpu` `list::thin`),
    // 2026-12-22. Its own count is half the processors, 8 at most; LARP More Better v0.8.1 keeps to 4 on
    // 16 processors so that the title's own threads have room (its `list/thin.rs`, `threads_for`).
    Start {
        key: "thin_threads",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("3", "3"), ("4", "4"), ("5", "5"), ("6", "6")],
        first: Some("CMAC_THIN_THREADS"),
    },
    // The title's recording and render threads before its job workers (`modules::placement::roles`;
    // review, 2026-12-22). On first, as LARP More Better v0.8.1 has it (the owner, 2026-12-22:
    // everything on); not measured on this engine yet, so it is a row.
    Start { key: "thread_roles", store: Store::Menu, values: ON_OFF, first: Some("CMAC_THREAD_ROLES") },
    // Mudskipper's rows on cmac (2026-12-07, plan UI-7): the pipeline wait and
    // F2's pictures, as start rows (cmac reads their switches once); the
    // default is cmac's own. (HDR paper white, here too, removed by Round 5's
    // R5-5 the same day: both engines show SDR.)
    Start {
        key: "pipeline_wait",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("0", "0 ms"), ("100", "100 ms"), ("250", "250 ms"), ("500", "500 ms"), ("1000", "1000 ms")],
        first: Some("CMAC_PIPELINE_WAIT_MS"),
    },
    Start { key: "rec_pictures", store: Store::Menu, values: OFF_ON, first: Some("CMAC_REC_PICTURES") },
    // Mudskipper's FPS counter (2026-12-07, plan UI-8).
    Start { key: "fps_counter", store: Store::Menu, values: OFF_ON, first: Some("CMAC_FPS_COUNTER") },
    // Mudskipper's FSR version, Cheats tab and variable names as start rows
    // (2026-12-07, plan UI-7): the twins of MUD_FSR_VERSION and MUD_CHEATS,
    // and of its menu's Advanced details. Auto sets nothing (the runtime's
    // own version, as before); the Cheats tab's row is gone (2026-12-11, below).
    Start {
        key: "fsr_version",
        store: Store::Menu,
        values: &[("", "menu.choice.auto"), ("3.1", "FSR 3.1"), ("4", "FSR 4")],
        first: Some("CMAC_FSR_VERSION"),
    },
    // 2026-12-18: expose installed XeSS FG via its existing startup switch.
    // Its multiplier is independent of the DLSS / FSR generator selection.
    Start {
        key: "xess_fg",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("2", "2x"), ("3", "3x"), ("4", "4x")],
        first: Some("CMAC_XESS_FG"),
    },
    // 2026-12-18: DLSS filter selection as in vodka v0.7.7 (commit
    // 6a4f304, GPL-3.0-or-later), with CMAC's additional NIS filter and NGX
    // presets. Both are read once at start. First entries preserve CMAC's
    // NVIDIA defaults and clear any saved override when selected.
    Start {
        key: "upscaler_sharpener",
        store: Store::Menu,
        values: &[("rcas", "RCAS"), ("cas", "CAS"), ("nis", "NIS")],
        first: Some("CMAC_SHARPENER"),
    },
    Start {
        key: "dlss_preset",
        store: Store::Menu,
        values: &[
            // (Auto, no line and no switch, since 2026-12-22: by the mode and the card, as vodka v0.9.0.)
            ("", "look.start.dlss_preset.auto"), ("M", "M"), ("K", "K"), ("L", "L"), ("N", "N"), ("O", "O"), ("0", "NGX"),
            ("A", "A"), ("B", "B"), ("C", "C"), ("D", "D"), ("E", "E"),
            ("F", "F"), ("G", "G"), ("H", "H"), ("I", "I"), ("J", "J"),
        ],
        first: Some("CMAC_DLSS_PRESET"),
    },
    // (The Cheats tab's start row, `cheats`, is gone with the tab:
    // F1 has no Cheats section, 2026-12-11, the user: "also remvoe cheat
    // section on f1". The F11 mod menu that had them went on 2026-12-18.)
    Start { key: "show_vars", store: Store::Menu, values: OFF_ON, first: Some("CMAC_MENU_VARS") },
    Start {
        key: "stream_budget",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("2000", "2000 MB"), ("3000", "3000 MB"), ("3600", "3600 MB"), ("4000", "4000 MB"), ("5000", "5000 MB"), ("6000", "6000 MB")],
        first: Some("--stream-budget"),
    },
    Start {
        key: "card_budget",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("4096", "4096 MB"), ("6144", "6144 MB"), ("8192", "8192 MB"), ("10240", "10240 MB"), ("12288", "12288 MB")],
        first: Some("--card-budget"),
    },
    Start {
        key: "graphics_preset",
        store: Store::Menu,
        values: &[
            ("performance", "menu.choice.performance"),
            ("restore", "look.preset.performance.restore"),
        ],
        first: None,
    },

    // Which side of the screen the animated F1 menu pulls out from (2026-12-22, `super::sheet`;
    // the right one is LARP More Better v0.8.1's place, the middle where the menu was before).
    // Read at each showing. (The "Menu animations" row, whose Off was the menu from before, went on 2026-12-23.)
    Start {
        key: "menu_side",
        store: Store::Menu,
        values: &[("right", "look.menu_side.right"), ("left", "look.menu_side.left"), ("centre", "look.menu_side.centre")],
        first: None,
    },
];

/// Whether F1 shows the Cheats tab (a start row until 2026-12-11; 2026-12-07, plan
/// UI-7, the twin of Mudskipper's `MUD_CHEATS`).
pub(super) fn cheats_tab() -> bool {
    // Never since 2026-12-11 (the user: "also remvoe cheat section on f1"):
    // F1 has no Cheats section on any engine (the F11 mod menu that had
    // them went on 2026-12-18; VISE's menu is the mod menu now).
    false
}

/// The start rows name their variables (`CMAC_MENU_VARS=1`; 2026-12-07, plan
/// UI-7, as Mudskipper's menu does with its Advanced details).
pub(super) fn show_vars() -> bool {
    matches!(std::env::var("CMAC_MENU_VARS").as_deref().map(str::trim), Ok("1"))
}

pub(super) fn start(key: &str) -> Option<usize> {
    STARTS.iter().position(|s| s.key == key)
}

/// A value's name as shown.
pub(super) fn name(text: &'static str) -> &'static str {
    cmac_core::i18n::lookup(text).unwrap_or(text)
}

/// The restart hint for a vehicle edit depends on whether its hook was installed.
///
/// The one rule for "applies now" or "after a restart" of a start row since
/// 2026-12-22 (the F1 plan's step 4): the menu's `look::waits_for_restart`
/// kept a list of its own, and the two disagreed about VSync, which every
/// present reads ([`set`]; vodka 9ce1d88, 2026-12-10).
pub(super) fn live_now(o: &Start) -> bool {
    match o.store {
        Store::VehicleAutoCenter => crate::vehicle::auto_center_hook_active(),
        Store::Sensitivity | Store::InvertY | Store::WheelInvert => true,
        // (2026-12-22: the FPS counter with them; the overlay reads an atomic now, [`set`].)
        Store::Menu => matches!(
            o.key,
            "display_mode"
                | "graphics_preset"
                | "ds_trigger_strength"
                | "ds_lightbar"
                | "haptics_gain"
                | "vsync"
                | "fps_counter"

                | "menu_side"
        ) || o.key.starts_with("panel_")
            || (o.key == "ds_haptics" && crate::modules::gameinput::dualsense_haptics_live()),
    }
}

/// Whether a start row's change waits for the next start (2026-12-22, the
/// row's mark): a row of the menu's own file that is not applied at once
/// ([`live_now`]) nor fixed elsewhere, whose value is no longer the one this
/// run started with. Set back to that, it waits no more.
pub(super) fn waiting(s: &State, i: usize) -> bool {
    let o = &STARTS[i];
    // Nothing of the menu's file was changed in this run: nothing waits (and
    // the file is not read for the asking).
    let Some(started) = menu::started(s) else { return false };
    if o.store != Store::Menu || live_now(o) || fixed(i) {
        return false;
    }
    // By the value's place among the row's values: nothing kept and the
    // default written out are the same value. One that is none of them (set
    // by hand) is told by its text.
    let at = |kept: Option<String>, unset: usize| match kept {
        None => Ok(unset),
        Some(k) => o.values.iter().position(|v| v.0 == k).ok_or(k),
    };
    at(menu::value(s, o.key), resting(o, |k| menu::value(s, k)))
        != at(started.get(o.key).cloned(), resting(o, |k| started.get(k).cloned()))
}

/// The value a row has while its own line is not in the menu's file, by what
/// that file has (`kept`): [`unkept`], or a group row's off value while that
/// group is off ([`super::groups`], 2026-12-22).
fn resting(o: &Start, kept: impl Fn(&str) -> Option<String>) -> usize {
    resting_by(o, &kept)
}

fn resting_by(o: &Start, kept: &dyn Fn(&str) -> Option<String>) -> usize {
    // (The loading ahead follows the library, as `cmac_gpu::new_work` decides it: with no line
    // of its own it shows the library's value, kept or resting. Review waves 0-2.)
    if o.key == "library_prefetch"
        && let Some(i) = start("library")
    {
        let lib = &STARTS[i];
        let given = if fixed(i) { lib.first.and_then(first_raw).and_then(|w| match_first_value(lib, &w)) } else { kept(lib.key).and_then(|k| lib.values.iter().position(|v| v.0 == k)) };
        let n = given.unwrap_or_else(|| resting_by(lib, kept));
        return o.values.iter().position(|v| v.0 == lib.values[n].0).unwrap_or_else(|| unkept(o));
    }
    let off = super::groups::of_row(o.key).and_then(|(group, value)| {
        let i = start(group.row())?;
        let word = if fixed(i) { first_raw(group.switch()) } else { kept(group.row()) };
        word.is_some_and(|w| super::groups::off_word(&w)).then_some(value)
    });
    // (Or what an AMD card has not on yet, 2026-12-23.)
    let off = off.or_else(|| super::groups::held_back(o.first));
    off.and_then(|value| o.values.iter().position(|v| v.0 == value)).unwrap_or_else(|| unkept(o))
}

/// What a row goes back to: [`resting`] by the menu's file as it is now.
pub(super) fn rest_of(s: &State, i: usize) -> usize {
    resting(&STARTS[i], |k| menu::value(s, k))
}

/// The value a start row had when this run started, by its name as the row
/// shows its values (for the note of a row that waits, [`waiting`]).
pub(super) fn started_name(s: &State, i: usize) -> String {
    let o = &STARTS[i];
    let started = menu::started(s);
    match started.and_then(|v| v.get(o.key)) {
        None => name(o.values[resting(o, |k| started.and_then(|v| v.get(k).cloned()))].1).to_owned(),
        Some(k) => o.values.iter().find(|v| v.0 == *k).map_or_else(|| k.clone(), |v| name(v.1).to_owned()),
    }
}

pub(super) struct Selection {
    /// Where to open the chooser, even when the live value falls between presets.
    pub(super) index: usize,
    pub(super) custom: Option<f32>,
}

impl Selection {
    pub(super) fn selected(&self, index: usize) -> bool {
        self.custom.is_none() && self.index == index
    }
}

/// Read the active value once for both the label and the chooser.
pub(super) fn selection(s: &State, i: usize) -> Selection {
    let o = &STARTS[i];
    if fixed(i)
        && let Some(raw) = o.first.and_then(first_raw)
        && let Some(index) = match_first_value(o, &raw)
    {
        return Selection { index, custom: None };
    }
    let index = match o.store {
        Store::Sensitivity => {
            let sens = mouse::look_sensitivity();
            let (index, distance) = o.values.iter().enumerate()
                .map(|(i, (value, _))| (i, (value.parse::<f32>().expect("numeric sensitivity choice") - sens).abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .expect("sensitivity presets");
            return Selection { index, custom: (distance != 0.0).then_some(sens) };
        }
        Store::InvertY => usize::from(mouse::look_invert_y()),
        Store::WheelInvert => usize::from(mouse::wheel_invert()),
        Store::VehicleAutoCenter => {
            let value = mouse::vehicle_auto_center_mode().ini_value();
            o.values.iter().position(|&(v, _)| v == value).unwrap_or(0)
        }
        Store::Menu if o.key == "graphics_preset" => usize::from(performance_backup_available(s)),
        Store::Menu if o.key == "panel_shown" => cmac_gpu::overlay::perf::size() as usize,
        Store::Menu => menu::value(s, o.key)
            .and_then(|k| o.values.iter().position(|(v, _)| *v == k))
            .unwrap_or_else(|| rest_of(s, i)),
    };
    Selection { index, custom: None }
}

/// The value a row of the menu's file has while the file keeps none: [`default_of`], but for the
/// haptics gain, which is the engine's own start value. That is +8 dB, or 0 dB with the PS5
/// feel's gain in the title's code (`gameinput/haptics/more.rs`, LARP More Better v0.8.1's
/// default), so the row's first value is not always it (2026-12-22, the review of that port: the
/// row said +8 dB while the pad played at 0 dB, and +8 dB chosen there was not kept, so the next
/// start was at 0 dB again). [`set`] keeps every value but this one.
fn unkept(o: &Start) -> usize {
    if o.key == "haptics_gain" {
        return gain_index(o, crate::modules::gameinput::dualsense_haptics_start_gain_db());
    }
    default_of(o)
}

/// The row's value of `db` decibels; the usual default where it has none.
fn gain_index(o: &Start, db: f32) -> usize {
    o.values.iter().position(|(v, _)| v.parse::<f32>().is_ok_and(|v| v == db)).unwrap_or_else(|| default_of(o))
}

/// The preset index used by menu navigation and settings import/export.
pub(super) fn current(s: &State, i: usize) -> usize {
    selection(s, i).index
}

/// The raw value supplied by the command line or environment for `first`, if any.
fn first_raw(first: &str) -> Option<String> {
    if first.starts_with("--") {
        cli_arg_value(std::env::args(), first)
    } else {
        std::env::var(first).ok().filter(|v| !v.trim().is_empty())
    }
}

/// Extracts the value of `--flag=VALUE` or `--flag VALUE` from an argument list.
fn cli_arg_value<I: IntoIterator<Item = String>>(args: I, flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if let Some(rest) = arg.strip_prefix(&prefix) {
            return Some(rest.to_owned());
        }
        if arg == flag {
            return it.next();
        }
    }
    None
}

/// Maps a raw environment-variable or command-line value for `o` onto its index
/// in `o.values`, handling the aliases accepted by the option's runtime reader.
fn match_first_value(o: &Start, raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let find = |needle: &str| o.values.iter().position(|(v, _)| v.eq_ignore_ascii_case(needle));

    // `CMAC_NO_ADVISOR` is inverted relative to the `advisor` on/off row.
    if o.key == "advisor" {
        return match lower.as_str() {
            "1" | "true" | "on" | "yes" => find("0"),
            "0" | "false" | "off" | "no" => find("1"),
            _ => None,
        };
    }

    if let Some(idx) = find(&lower) {
        return Some(idx);
    }

    match o.key {
        // 2026-12-18: NGX also accepts 1 through 15 for presets A through
        // O. Reflect numeric launcher overrides on the locked F1 row.
        "xess_fg" => find(lower.trim_end_matches('x')),
        "dlss_preset" if lower == "auto" => find(""),
        "dlss_preset" => match lower.parse::<u8>().ok()? {
            0 => find("0"),
            n @ 1..=15 => find(&char::from(b'A' + n - 1).to_string()),
            _ => None,
        },
        "fg_backend" => match lower.as_str() {
            "sl" => find("streamline"),
            "cmac" => find("ngx"),
            _ => None,
        },
        "perf_overlay" => match lower.as_str() {
            "medium" | "on" | "true" | "yes" => find("1"),
            "small" => find("mini"),
            "off" | "false" | "no" => find("0"),
            _ => None,
        },
        "controls" => match lower.as_str() {
            "kbm" | "mouse" | "keyboard" => find("mnk"),
            "gamepad" | "controller" => find("pad"),
            _ => None,
        },
        "prompts" => match lower.as_str() {
            "switch" | "switch-pro" => find("nintendo"),
            "ps" | "ps5" | "dualsense" => find("playstation"),
            "mnk" | "kbm" | "keyboard" => find("keys"),
            _ => None,
        },
        // 2026-12-22: `wall` is trigger rumble on, in its other style; `none` is one of its off words.
        "ds_trigger_rumble" => match lower.as_str() {
            "true" | "on" | "yes" | "wall" => find("1"),
            "false" | "off" | "no" | "none" => find("0"),
            _ => None,
        },
        // `CMAC_RT_QUALITY` takes these as off too (`crate::rtguards`, 2026-12-22).
        "rt_quality" => match lower.as_str() {
            "0" | "false" | "no" | "stock" | "keep" => find("off"),
            _ => None,
        },
        "rr_denoiser" => match lower.as_str() {
            "off" | "0" => find("stock"),
            _ => None,
        },
        // The words `cmac_gpu` takes for these (`sampler::parse_aniso`, `frame::parse_background`,
        // `dlssfg::parse_fg_camera`; 2026-12-22).
        "aniso16" => match lower.as_str() {
            "1" | "on" => find("16"),
            "off" => find("0"),
            _ => None,
        },
        // The words `cmac_gpu` takes for these (`sampler::UpscalerBias::parse`, `driverwork.rs`).
        "texture_sharpness" => match lower.as_str() {
            "1" | "on" | "true" | "yes" => find("sharp"),
            "0" | "false" | "no" => find("off"),
            _ => None,
        },
        "driver_background" => match lower.as_str() {
            "default" | "0" | "off" => find(""),
            _ => None,
        },
        "sl_hudless" => match lower.as_str() {
            "1" | "on" | "0" | "off" => find(""),
            _ => None,
        },
        "ds_ps5_feel" => match lower.as_str() {
            "1" | "true" | "yes" => find("on"),
            "0" | "false" | "no" => find("off"),
            _ => None,
        },
        // (`grid` is the same on another way, `crate::rtguards`.)
        "full_reflections" if lower == "grid" => find("1"),
        "background_fps" => match lower.as_str() {
            "off" | "false" | "no" => find("0"),
            _ => None,
        },
        "thin_threads" => match lower.as_str() {
            "0" | "" => find("auto"),
            _ => None,
        },
        "fg_camera" => match lower.as_str() {
            "synced" | "gpu" | "0" | "off" => find("projection"),
            _ => None,
        },
        // 2026-12-22: the launcher's RTX default, and this tree's own (`cmac_gpu::lmb081`).
        "shader_translator" => match lower.as_str() {
            "vodka077" | "cmac" => find("standard"),
            _ => None,
        },
        "panel_scale" | "panel_opacity" => find(lower.trim_end_matches('%').trim()),
        "panel_corner" => find(&lower.replace('_', "-")),
        "sensitivity" => {
            let parsed = lower.parse::<f32>().ok()?;
            o.values
                .iter()
                .position(|(v, _)| v.parse::<f32>().ok().is_some_and(|cand| (cand - parsed).abs() < 1e-4))
        }
        _ => match lower.as_str() {
            "true" | "on" | "yes" => find("1"),
            "false" | "off" | "no" => find("0"),
            _ => None,
        },
    }
}

/// The value an option has when the file has none: the first, but for the panels' size, whose
/// default (100 %) is in the middle so that smaller sizes come before it.
pub(super) fn default_of(o: &Start) -> usize {
    if o.key == "panel_scale" { o.values.iter().position(|(v, _)| *v == "100").unwrap_or(0) } else { 0 }
}

/// Whether what goes first (the environment, the command line) fixes the option.
pub(super) fn fixed(i: usize) -> bool {
    match STARTS[i].first {
        // (2026-12-22: the launcher's own choice, which the row says too.)
        Some(TRANSLATOR) if TRANSLATOR_FREE.load(Relaxed) => false,
        Some(first) if first.starts_with("--") => std::env::args().any(|a| a == first || a.starts_with(&format!("{first}="))),
        Some(var) => env_chooses(std::env::var_os(var).as_deref()) && !SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).contains(&var),
        None => false,
    }
}

/// Whether a start option's variable, of the value `value`, chooses for it:
/// set and not blank. Every reader of these variables takes a blank value
/// (cmd keeps the space of `set CMAC_CONTROLS= && ...`) as unset, so it
/// neither fixes the option here nor keeps `cmac run` from taking the
/// menu's choice. A value that is not text (`to_str` fails: invalid UTF-8,
/// or on Windows unpaired surrogates) chooses nothing either, as the
/// `env::var` readers take it as unset -- lossily decoding it would fix the
/// row from junk (e.g. `CMAC_FG_BACKEND=\xFF`) the runtime never reads.
pub fn env_chooses(value: Option<&std::ffi::OsStr>) -> bool {
    value.and_then(|v| v.to_str()).is_some_and(|v| !v.trim().is_empty())
}

/// The variable of the shader translator's row.
const TRANSLATOR: &str = "CMAC_SHADER_TRANSLATOR";

/// Whether that row is the player's although its variable is set ([`free_translators_row`]).
static TRANSLATOR_FREE: AtomicBool = AtomicBool::new(false);

/// 2026-12-22. Whether the variable of the translator's row, set to `set` at the start, says
/// what the row's kept choice `kept` says: the launcher sets it for every RTX card (its
/// default mode's, or LMB's where that is chosen in its Settings or here), so that alone does
/// not fix the row. Another value, or one against the kept choice, was typed: it does.
fn translator_is_the_rows(kept: Option<&str>, set: &str) -> bool {
    match set.trim() {
        "lmb081" => kept == Some("lmb081"),
        "vodka077" => kept != Some("lmb081"),
        _ => false,
    }
}

/// Asked once at the start, with the row's kept choice: leaves the row to the player where the
/// variable says the same ([`translator_is_the_rows`]).
pub fn free_translators_row(kept: Option<&str>) {
    if std::env::var(TRANSLATOR).is_ok_and(|set| translator_is_the_rows(kept, &set)) {
        TRANSLATOR_FREE.store(true, Relaxed);
    }
}

/// The variable for a run started again from the menu, where the row is the player's: what the
/// row says now, the usual one by the launcher's name for it. `set`: what this run was given;
/// `promoted`: whether the launcher's default mode is on, which is where the usual one is vodka
/// 0.7.7's (elsewhere it sets none).
fn translator_for_restart(kept: Option<&str>, set: &str, promoted: bool) -> Option<&'static str> {
    if kept == Some("lmb081") {
        return Some("lmb081");
    }
    (set.trim() == "vodka077" || promoted).then_some("vodka077")
}

/// The variables `cmac run` set from the menu's file (not fixed by the user).
static SET_BY_MENU: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Notes that `var` was set from the menu's file at the start.
pub fn set_by_menu(var: &'static str) {
    SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).push(var);
}

/// A start option set to its value `to` and kept.
pub(super) fn set(s: &mut State, i: usize, to: usize) {
    let o = &STARTS[i];
    let value = o.values[to].0;
    if o.key == "panel_shown" {
        // At once and not kept: the panel at the start is `perf_overlay`'s.
        cmac_gpu::overlay::perf::set_size(cmac_gpu::overlay::perf::Size::of(to as u32));
        println!("settings       menu: panel_shown -> {}", name(o.values[to].1));
        return;
    }
    let saved = match o.store {
        Store::Sensitivity => Some(mouse::set_sensitivity(value.parse().expect("numeric sensitivity choice"))),
        Store::InvertY => Some(mouse::set_invert_y(value == "1")),
        Store::WheelInvert => Some(mouse::set_wheel_invert(value == "1")),
        Store::VehicleAutoCenter => Some(mouse::set_vehicle_auto_center_mode(
            mouse::AutoCenterMode::parse(value).expect("vehicle auto-center choice"),
        )),
        Store::Menu => None,
    };
    if let Some(result) = saved {
        match result {
            Ok(_) => println!(
                "settings       menu: {} -> {}{}", o.key, name(o.values[to].1),
                if live_now(o) { "" } else { " at the next start" }
            ),
            Err(e) => {
                let note = format!("Could not save controls.ini ({e}).");
                println!("settings       menu: {note}");
                s.menu.note = Some(note);
            }
        }
        return;
    }
    // (2026-12-22: the translator's usual one by its name, not by no entry: the launcher follows
    // a choice it finds, and would hand its own back for one that is gone.)
    // (And a value the row would have anyway is no line, so that a group row still speaks for it.)
    let said = to != rest_of(s, i) || o.key == "shader_translator";
    menu::set_value(s, o.key, (said && !value.is_empty()).then_some(value));
    if o.key.starts_with("panel_") {
        // At once: the panels read it at their next painting.
        cmac_gpu::overlay::panels::set(o.key, value);
        println!("settings       menu: {} -> {}", o.key, name(o.values[to].1));
        return;
    }

    if o.key == "display_mode" {
        // Also at once, as Alt+Enter does.
        let now = cmac_gpu::set_borderless(value == "borderless");
        println!("settings       menu: display_mode -> {}{}", name(o.values[to].1), if now { "" } else { " at the next start" });
        return;
    }
    if o.key == "vsync" {
        // At once: every present reads it (vodka 9ce1d88's VSync, 2026-12-10).
        cmac_gpu::set_vsync(value == "1");
        println!("settings       menu: vsync -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "fps_counter" {
        // At once, 2026-12-22: the counter was read from the environment once for the run, so
        // the row did nothing until the next start (`cmac_gpu::overlay::perf::set_counter`).
        cmac_gpu::overlay::perf::set_counter(value == "1");
        println!("settings       menu: fps_counter -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "ds_trigger_strength" {
        crate::modules::gameinput::set_dualsense_trigger_intensity(value);
        println!("settings       menu: ds_trigger_strength -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "ds_lightbar" {
        crate::modules::gameinput::set_dualsense_lightbar((value != "dynamic").then_some(value));
        println!("settings       menu: ds_lightbar -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "ds_haptics" {
        let now = crate::modules::gameinput::set_dualsense_haptics(value);
        println!(
            "settings       menu: ds_haptics -> {}{}",
            name(o.values[to].1),
            if now { "" } else { " at the next start" }
        );
        return;
    }
    if o.key == "haptics_gain" {
        if let Ok(db) = value.parse::<f32>() {
            crate::modules::gameinput::set_dualsense_haptics_gain_db(db);
        }
        println!("settings       menu: haptics_gain -> {}", name(o.values[to].1));
        return;
    }
    println!("settings       menu: {} at the next start -> {}", o.key, name(o.values[to].1));
}

/// Alt+Enter switched the window (`cmac_gpu::on_alt_enter`): the display
/// mode is kept as the menu's row keeps it, so the row shows what is on the
/// screen and the next start opens in it. Nothing is kept while the
/// environment or the command line fixes the option, as it goes first at the
/// next start anyway.
pub(super) fn alt_enter_switched(s: &mut State, borderless: bool) {
    let Some(i) = STARTS.iter().position(|o| o.key == "display_mode") else {
        return;
    };
    if fixed(i) {
        return;
    }
    let o = &STARTS[i];
    let wanted = if borderless { "borderless" } else { "windowed" };
    let to = o.values.iter().position(|(v, _)| *v == wanted).unwrap_or(0);
    if current(s, i) == to {
        return;
    }
    menu::set_value(s, o.key, (to != 0).then_some(o.values[to].0));
    println!("settings       Alt+Enter: display_mode -> {} (kept for the next start)", name(o.values[to].1));
}

const PERFORMANCE_SETTINGS: &[(&str, &str)] = &[
    ("upscaler_mode", "ultra performance"),
    ("texture_detail", "2 levels down"),
];
const PERFORMANCE_BACKUP_MARKER: &str = "performance_preset_backup";

fn performance_backup_key(key: &str) -> String {
    format!("{PERFORMANCE_BACKUP_MARKER}_{key}")
}

pub(super) fn performance_backup_available(s: &State) -> bool {
    menu::value(s, PERFORMANCE_BACKUP_MARKER).as_deref() == Some("1")
}

/// Apply only the two graphics options with a documented, direct performance
/// trade-off. Save their previous values in menu_style.ini for later restore.
pub(super) fn apply_performance_preset(s: &mut State) {
    let had_backup = performance_backup_available(s);
    let targets: Vec<(usize, &str, super::Pick)> = PERFORMANCE_SETTINGS
        .iter()
        .filter_map(|&(key, value)| {
            let index = s.opts.iter().position(|o| o.def.key == key)?;
            let opt = &s.opts[index];
            if opt.env.is_some() {
                return None;
            }
            Some((index, key, super::parse(opt.def, value)?))
        })
        .collect();

    if targets.is_empty() {
        s.menu.note = Some(cmac_core::i18n::text("look.preset.performance.fixed").to_owned());
        return;
    }

    if !had_backup {
        for &(index, key, _) in &targets {
            let opt = &s.opts[index];
            let previous = opt.wanted.map_or_else(
                || "default".to_owned(),
                |i| opt.def.choices[i].text.to_owned(),
            );
            menu::set_value(s, &performance_backup_key(key), Some(&previous));
        }
        menu::set_value(s, PERFORMANCE_BACKUP_MARKER, Some("1"));
    }

    for (index, _, value) in targets {
        menu::change(s, index, value);
    }
    s.menu.note = Some(cmac_core::i18n::text("look.preset.performance.applied").to_owned());
}

/// Restore the exact values captured before the first preset application.
pub(super) fn restore_performance_preset(s: &mut State) {
    if !performance_backup_available(s) {
        s.menu.note = Some(cmac_core::i18n::text("look.preset.performance.no_backup").to_owned());
        return;
    }

    let previous: Vec<(usize, super::Pick)> = PERFORMANCE_SETTINGS
        .iter()
        .filter_map(|&(key, _)| {
            let value = menu::value(s, &performance_backup_key(key))?;
            let index = s.opts.iter().position(|o| o.def.key == key)?;
            Some((index, super::parse(s.opts[index].def, &value)?))
        })
        .collect();

    for (index, value) in previous {
        menu::change(s, index, value);
    }
    for &(key, _) in PERFORMANCE_SETTINGS {
        menu::set_value(s, &performance_backup_key(key), None);
    }
    menu::set_value(s, PERFORMANCE_BACKUP_MARKER, None);
    s.menu.note = Some(cmac_core::i18n::text("look.preset.performance.restored").to_owned());
}

pub(super) fn toggle_performance_preset(s: &mut State) {
    if performance_backup_available(s) {
        restore_performance_preset(s);
    } else {
        apply_performance_preset(s);
    }
}

// ---------------------------------------------------------------- restart

/// Starts cmac again with the same command line and ends this run. The
/// variables `cmac run` set from the menu's file are left out, so the new
/// run reads that file again. False if the new run could not be started.
pub(super) fn restart(s: &mut State) -> bool {
    // What the menu has not written yet is, before the new run reads the
    // files (2026-12-22: the menu writes after a short pause, `menu::flush`).
    menu::flush(s);
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1));
    for var in SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        cmd.env_remove(var);
    }
    // 2026-12-22. The launcher's variable for the translator would else hold the new run to
    // the choice of the start.
    if TRANSLATOR_FREE.load(Relaxed) {
        let set = std::env::var(TRANSLATOR).unwrap_or_default();
        let promoted = std::env::var("CMAC_PROMOTE_BINDINGS").is_ok_and(|v| v.trim() == "1");
        match translator_for_restart(menu::value(s, "shader_translator").as_deref(), &set, promoted) {
            Some(name) => cmd.env(TRANSLATOR, name),
            None => cmd.env_remove(TRANSLATOR),
        };
    }
    match cmd.spawn() {
        Ok(_) => {
            println!("settings       menu: restarting");
            // A normal end: the tuning's end marker says so (review waves 0-2, extra.rs:1192).
            cmac_gpu::tune::end_clean();
            crate::playtime::checkpoint();
            crate::modules::gameinput::shutdown();
            std::process::exit(0);
        }
        Err(e) => {
            println!("settings       menu: restart not started ({e})");
            false
        }
    }
}

/// Ends the game from the menu (2026-12-22, the "Exit game" row): what the menu has not written
/// yet is, and the rest is a restart's way out ([`restart`]) without the new run.
pub(super) fn exit(s: &mut State) {
    menu::flush(s);
    println!("settings       menu: the game is ended");
    cmac_gpu::tune::end_clean();
    crate::playtime::checkpoint();
    crate::modules::gameinput::shutdown();
    std::process::exit(0);
}

// ------------------------------------------------------------ shader heap

/// NVIDIA's shader heap for cmac.exe as read at the start: none if it
/// could not be read (no NVIDIA driver), else the profile's size in MiB
/// (none: the driver's default, 512).
static HEAP: Mutex<Option<Option<u32>>> = Mutex::new(None);

/// The shader heap as `cmac run` read it at the start; said in the log, as
/// device-removed reports need it (the driver's 512 MiB default is a known
/// cause of 0x887A0005, #2925).
pub fn shader_heap_is(read: Option<Option<u32>>) {
    if let Some(line) = heap_line(read) {
        println!("nvidia         {line}");
    }
    *HEAP.lock().unwrap_or_else(|e| e.into_inner()) = read;
}

/// The log's line for the heap read at the start (`None`: no NVIDIA driver,
/// nothing to say).
fn heap_line(read: Option<Option<u32>>) -> Option<String> {
    Some(match read? {
        None => "shader heap: 512 MiB, the driver's default".to_owned(),
        Some(mb) => format!("shader heap: {mb} MiB, from the driver profile"),
    })
}

pub(super) fn heap() -> Option<Option<u32>> {
    *HEAP.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sizes `cmac nv-profile` sets.
pub(super) const HEAPS: [u32; 2] = [1024, 2048];

/// The heap's size asked of `cmac nv-profile` in this run, if any.
static ASKED: Mutex<Option<u32>> = Mutex::new(None);

pub(super) fn asked() -> Option<u32> {
    *ASKED.lock().unwrap_or_else(|e| e.into_inner())
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

/// Runs `cmac nv-profile --mb <mb>` as Administrator (Windows asks first)
/// for cmac.exe and the title's executable. True if it was started.
pub(super) fn set_heap(mb: u32) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut params = format!("nv-profile --mb {mb}");
    // `cmac run <title exe> ...`: the title's executable by its name.
    if let Some(title) = std::env::args().nth(2).as_deref().and_then(|a| std::path::Path::new(a).file_name().map(|n| n.to_string_lossy().into_owned()))
        && title.to_ascii_lowercase().ends_with(".exe")
    {
        params.push_str(&format!(" --exe \"{title}\""));
    }
    let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file, params) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&params));
    // SAFETY: zero-ended strings that live through the call; no window.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), 0) };
    let started = r > 32;
    if started {
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(mb);
    }
    println!("settings       menu: shader heap {mb} MiB {}", if started { "asked as Administrator" } else { "not asked (refused)" });
    started
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty or blank variable chooses nothing, as its readers take it:
    /// the menu's choice is used at the start and the row is not shown as
    /// fixed by the environment.
    #[test]
    fn a_blank_variable_leaves_the_choice_to_the_menu() {
        use std::ffi::OsStr;
        for value in [None, Some(""), Some(" "), Some("\t"), Some(" \r")] {
            assert!(!env_chooses(value.map(OsStr::new)), "{value:?}");
        }
        for value in ["pad", " mnk ", "0"] {
            assert!(env_chooses(Some(OsStr::new(value))), "{value:?}");
        }
    }

    /// Non-text garbage chooses nothing, as the `env::var` readers take it
    /// as unset (and `switch::on` reads it as off): lossily decoding
    /// `b"\xFF"` would otherwise fix the row from junk no reader sees.
    #[cfg(unix)]
    #[test]
    fn a_variable_that_is_not_utf8_leaves_the_choice_to_the_menu() {
        use std::os::unix::ffi::OsStrExt;
        for bytes in [&b"\xFF"[..], b"0\xFF", b"pad\xFF", b" \xFF"] {
            let value = OsStr::from_bytes(bytes);
            assert!(value.to_str().is_none(), "{bytes:?} is not text");
            assert!(!env_chooses(Some(value)), "{bytes:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_variable_that_is_not_utf16_text_leaves_the_choice_to_the_menu() {
        use std::os::windows::ffi::OsStringExt;
        // `0` with a lone surrogate in it, a lone surrogate alone, and
        // `pad` with a lone surrogate.
        for wide in [&[0x30, 0xD800][..], &[0xD800][..], &[0x70, 0x61, 0x64, 0xD800][..]] {
            let value = std::ffi::OsString::from_wide(wide);
            assert!(value.to_str().is_none(), "{wide:?} is not text");
            assert!(!env_chooses(Some(&value)), "{wide:?}");
        }
    }

    /// The heap's size reaches the log at the start (#2925), and nothing is
    /// said without an NVIDIA driver.
    #[test]
    fn heap_line_says_the_size_and_nothing_without_an_nvidia_driver() {
        assert_eq!(heap_line(None), None);
        assert_eq!(
            heap_line(Some(None)).as_deref(),
            Some("shader heap: 512 MiB, the driver's default")
        );
        assert_eq!(heap_line(Some(Some(2048))).as_deref(), Some("shader heap: 2048 MiB, from the driver profile"));
    }

    #[test]
    fn performance_preset_only_uses_known_picture_settings() {
        for &(key, value) in PERFORMANCE_SETTINGS {
            let setting = cmac_game::settings::SETTINGS
                .iter()
                .find(|setting| setting.key == key)
                .unwrap();
            assert_eq!(
                setting.page,
                cmac_game::settings::Page::Picture,
                "{key} must remain a tested picture setting"
            );
            assert!(super::super::parse(setting, value).is_some(), "{key} must offer {value}");
        }
    }

    /// Alt+Enter keeps the mode it switched to in the menu's file, the way
    /// the menu's row does: borderless written, windowed (the default) taken
    /// out, and a switch to what is already kept writes nothing.
    #[test]
    fn alt_enter_keeps_the_display_mode_for_the_next_start() {
        if fixed(STARTS.iter().position(|o| o.key == "display_mode").expect("display_mode")) {
            return; // CMAC_DISPLAY_MODE set where the tests run: the option is fixed
        }
        let dir = std::env::temp_dir().join(format!("cmac-extra-alt-enter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        let kept = |s: &State| menu::value(s, "display_mode");
        alt_enter_switched(&mut s, true);
        let after_on = kept(&s);
        let file_on = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        alt_enter_switched(&mut s, true);
        let after_again = kept(&s);
        alt_enter_switched(&mut s, false);
        let after_off = kept(&s);
        let file_off = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after_on.as_deref(), Some("borderless"));
        assert!(file_on.contains("display_mode = borderless"), "{file_on:?}");
        assert_eq!(after_again.as_deref(), Some("borderless"));
        assert_eq!(after_off, None);
        assert!(!file_off.contains("display_mode"), "{file_off:?}");
    }

    /// A row the next start reads waits from its first change, says what this
    /// run started with, and waits no more once it is set back to that; a row
    /// applied at once (VSync, which every present reads) never waits
    /// (2026-12-22, the F1 plan's step 4: one rule, and the mark on the row).
    #[test]
    fn a_changed_start_row_waits_until_it_is_set_back() {
        let _env = FG_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("cmac-extra-waiting-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        let mut seen = Vec::new();
        // (Rows whose change is kept and nothing else: no device is asked.)
        for key in ["fg_backend", "ray_tracing", "dlss_preset", "upscaler_sharpener", "stream_budget"] {
            let i = start(key).unwrap_or_else(|| panic!("missing start {key}"));
            if fixed(i) {
                continue; // its variable is set where the tests run
            }
            let o = &STARTS[i];
            let was = current(&s, i);
            let before = waiting(&s, i);
            set(&mut s, i, (was + 1) % o.values.len());
            let changed = waiting(&s, i);
            let named = started_name(&s, i) == name(o.values[was].1);
            set(&mut s, i, was);
            seen.push((key, live_now(o), before, changed, named, waiting(&s, i)));
        }
        let vsync = start("vsync").expect("vsync");
        menu::set_value(&mut s, "vsync", Some("1"));
        let vsync_waits = waiting(&s, vsync);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(live_now(&STARTS[vsync]) && !vsync_waits, "vsync is applied at once");
        for (key, live, before, changed, named, back) in seen {
            assert!(!live, "{key} is applied at once");
            assert!(!before, "{key} waits before a change");
            assert!(changed, "{key} changed and does not wait");
            assert!(named, "{key}: not the value this run started with");
            assert!(!back, "{key} set back still waits");
        }
    }

    #[test]
    fn every_start_option_has_a_default_first_and_distinct_values() {
        for o in STARTS {
            let mut seen: Vec<&str> = Vec::new();
            for (v, _) in o.values {
                assert!(!seen.contains(v), "{}: {v} twice", o.key);
                seen.push(v);
            }
        }
    }

    /// Review waves 0-2 (test_build.rs:268): the loading ahead with no line of its own shows the
    /// library's value, as the engine runs it; each learning part rests at its group's off value
    /// while its group is off (`groups::ROWS`).
    #[test]
    fn the_loading_ahead_rests_at_the_librarys_value() {
        let o = &STARTS[start("library_prefetch").expect("library_prefetch")];
        let lib = start("library").expect("library");
        if fixed(lib) {
            return; // set where the tests run
        }
        for word in ["1", "0"] {
            assert_eq!(o.values[resting(o, |k| (k == "library").then(|| word.to_owned()))].0, word);
        }
        assert_eq!(o.values[resting(o, |_| None)].0, STARTS[lib].values[resting(&STARTS[lib], |_| None)].0);
        for key in ["library", "shader_tuning", "const_learn", "lds_auto_trim"] {
            assert!(super::super::groups::of_row(key).is_some_and(|(_, v)| v == "0"), "{key} follows its group");
        }
    }

    /// The learning parts' rows (2026-12-23): each part's switch is a row's first, with its words,
    /// and the tuning's `saved` (`session` is the launcher's alone, never a row).
    #[test]
    fn the_learning_rows_are_the_parts_switches() {
        use cmac_gpu::new_work::Part;
        for (key, part) in [
            ("library", Part::Library),
            ("library_prefetch", Part::LibraryPrefetch),
            ("shader_tuning", Part::Tune),
            ("const_learn", Part::ConstLearn),
            ("lds_auto_trim", Part::LdsTrim),
        ] {
            let o = &STARTS[start(key).unwrap_or_else(|| panic!("{key} start"))];
            assert_eq!((o.store, o.first), (Store::Menu, Some(part.switch())), "{key}");
            assert_eq!(o.values[0].0, "1", "{key}: on first, held by `groups::held_back`");
            for part in ["label", "about"] {
                let key = format!("look.start.{key}.{part}");
                assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
            }
        }
        let tune = &STARTS[start("shader_tuning").expect("shader_tuning")];
        assert_eq!(match_first_value(tune, " SAVED "), Some(1));
        assert_eq!(match_first_value(tune, "session"), None);
        assert_ne!(cmac_core::i18n::text("look.start.shader_tuning.saved"), "look.start.shader_tuning.saved");
    }

    #[test]
    fn env_and_cli_values_map_to_start_option_choices() {
        let by_key = |k: &str| &STARTS[start(k).unwrap_or_else(|| panic!("missing start {k}"))];
        let val = |k: &str, raw: &str| {
            let o = by_key(k);
            match_first_value(o, raw).map(|idx| o.values[idx].0)
        };

        // 2026-12-18: launch overrides and explicit menu choices must agree.
        assert_eq!(val("upscaler_sharpener", " NIS "), Some("nis"));
        assert_eq!(val("xess_fg", "3X"), Some("3"));
        assert_eq!(val("xess_fg", "5"), None);
        assert_eq!(val("upscaler_sharpener", "off"), None);
        assert_eq!(val("dlss_preset", "k"), Some("K"));
        assert_eq!(val("dlss_preset", "13"), Some("M"));
        assert_eq!(val("dlss_preset", "16"), None);
        assert_eq!(val("fg_backend", "streamline"), Some("streamline"));
        assert_eq!(val("fg_backend", " STREAMLINE "), Some("streamline"));
        assert_eq!(val("fg_backend", "sl"), Some("streamline"));
        assert_eq!(val("fg_backend", "ngx"), Some("ngx"));
        assert_eq!(val("fg_backend", "cmac"), Some("ngx"));
        assert_eq!(val("fg_backend", "unknown"), None);

        for raw in ["nintendo", "switch", "switch-pro", " SWITCH-PRO "] {
            assert_eq!(val("prompts", raw), Some("nintendo"), "{raw}");
        }
        assert_eq!(val("prompts", "auto"), Some("auto"));
        assert_eq!(val("prompts", "xbox"), Some("xbox"));
        assert_eq!(val("prompts", "ps5"), Some("playstation"));
        assert_eq!(val("prompts", "keyboard"), Some("keys"));

        assert_eq!(val("advisor", "1"), Some("0"));
        assert_eq!(val("advisor", "true"), Some("0"));
        assert_eq!(val("advisor", "0"), Some("1"));
        assert_eq!(val("advisor", "off"), Some("1"));

        assert_eq!(val("mfg_unlocker", "1"), Some("1"));
        assert_eq!(val("mfg_unlocker", "true"), Some("1"));
        assert_eq!(val("perf_overlay", "medium"), Some("1"));
        assert_eq!(val("perf_overlay", "small"), Some("mini"));
        assert_eq!(val("panel_scale", "120%"), Some("120"));
        assert_eq!(val("perf_overlay", " LARGE "), Some("large"));
        assert_eq!(val("panel_corner", "top_right"), Some("top-right"));
        assert_eq!(val("panel_corner", "top"), Some("top"));
        assert_eq!(val("panel_beside", "on"), Some("1"));
        assert_eq!(val("sensitivity", "1.0"), Some("1"));
        assert_eq!(val("stream_budget", "4000"), Some("4000"));

        let args = |s: &[&str]| s.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            cli_arg_value(args(&["cmac", "run", "--stream-budget=4000"]), "--stream-budget").as_deref(),
            Some("4000")
        );
        assert_eq!(
            cli_arg_value(args(&["cmac", "run", "--card-budget", "8192"]), "--card-budget").as_deref(),
            Some("8192")
        );
    }

    /// The haptics gain row with nothing kept (2026-12-22): the engine's start value, which is
    /// 0 dB with the PS5 feel's gain in the title and +8 dB without, and every other row its usual
    /// default. `cmac run` hands each of the row's values on, +8 dB too, so one that is kept
    /// because it is not the start value is what the next start plays at.
    #[test]
    fn the_haptics_gain_row_shows_the_engine_s_start_value() {
        let o = &STARTS[start("haptics_gain").expect("haptics_gain start")];
        assert_eq!((o.values[0].0, o.values[1].0, o.first), ("8", "0", Some("CMAC_HAPTICS_GAIN_DB")));
        assert_eq!((gain_index(o, 8.0), gain_index(o, 0.0)), (0, 1));
        // A start value the row has no value for (there is none today): its first.
        assert_eq!(gain_index(o, 3.0), default_of(o));
        // No test of this crate puts the feel into a title: +8 dB, the row's first value.
        assert_eq!(crate::modules::gameinput::dualsense_haptics_start_gain_db(), 8.0);
        assert_eq!(unkept(o), 0);
        assert!(live_now(o));
        for other in STARTS.iter().filter(|other| other.key != "haptics_gain") {
            assert_eq!(unkept(other), default_of(other), "{}", other.key);
        }
    }

    /// The pull curve's and trigger rumble's rows (2026-12-22): each has what the
    /// engine did before the row first, so a menu file without them changes nothing;
    /// each follows its variable where that is set; neither is applied at once; and
    /// each has its words in the catalog.
    #[test]
    fn the_trigger_pull_and_rumble_rows_keep_what_was_first_and_follow_their_variables() {
        let pull = &STARTS[start("ds_trigger_pull").expect("ds_trigger_pull start")];
        assert_eq!((pull.values[0].0, pull.first, pull.store), ("auto", Some("CMAC_DS_TRIGGER_PULL"), Store::Menu));
        assert_eq!(default_of(pull), 0);
        for (raw, shown) in [("auto", Some("auto")), ("1", Some("1")), (" ON ", Some("1")), ("true", Some("1")), ("0", Some("0")), ("off", Some("0")), ("no", Some("0")), ("2", None)] {
            assert_eq!(match_first_value(pull, raw).map(|i| pull.values[i].0), shown, "{raw}");
        }
        let rumble = &STARTS[start("ds_trigger_rumble").expect("ds_trigger_rumble start")];
        assert_eq!((rumble.values[0].0, rumble.first, rumble.store), ("1", Some("CMAC_DS_TRIGGER_RUMBLE"), Store::Menu));
        assert_eq!(default_of(rumble), 0);
        for (raw, shown) in [("wall", Some("1")), (" WALL ", Some("1")), ("1", Some("1")), ("on", Some("1")), ("0", Some("0")), ("off", Some("0")), ("false", Some("0")), ("none", Some("0")), ("loud", None)] {
            assert_eq!(match_first_value(rumble, raw).map(|i| rumble.values[i].0), shown, "{raw}");
        }
        for o in [pull, rumble] {
            assert!(!live_now(o), "{} is read when a pad's reader starts", o.key);
            for part in ["label", "about"] {
                let key = format!("look.start.{}.{part}", o.key);
                assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
            }
        }
    }

    /// LARP More Better v0.8.1's four rows and the translator threads' (2026-12-22): each has the engine's own value
    /// first, so a menu file without them changes nothing; each follows its variable as `cmac_gpu`
    /// or [`crate::hairshadow`] reads it; none is applied at once; each has its words. (Their
    /// places in F1 are the shared layout table's, `mudskipper_menu::rows`.)
    #[test]
    fn the_more_better_rows_keep_what_was_first_and_follow_their_variables() {
        let rows: [(&str, &str, &str, &[(&str, Option<&str>)]); 5] = [
            ("background_fps", "0", "CMAC_UNFOCUSED_FPS", &[("30", Some("30")), (" 60 ", Some("60")), ("off", Some("0")), ("0", Some("0")), ("45", None)]),
            ("aniso16", "16", "CMAC_ANISO", &[("16", Some("16")), ("1", Some("16")), ("ON", Some("16")), ("0", Some("0")), ("off", Some("0")), ("8", None)]),
            ("hair_tile_shadows", "1", "CMAC_HAIR_TILE_SHADOWS", &[("on", Some("1")), ("off", Some("0")), ("0", Some("0")), ("maybe", None)]),
            ("fg_camera", "real", "CMAC_FG_CAMERA", &[("real", Some("real")), ("Projection", Some("projection")), ("synced", Some("projection")), ("0", Some("projection")), ("title", None)]),
            ("thin_threads", "auto", "CMAC_THIN_THREADS", &[("4", Some("4")), (" 6 ", Some("6")), ("0", Some("auto")), ("auto", Some("auto")), ("12", None)]),
        ];
        for (key, first, var, raws) in rows {
            let o = &STARTS[start(key).unwrap_or_else(|| panic!("{key} start"))];
            assert_eq!((o.values[0].0, o.first, o.store, default_of(o)), (first, Some(var), Store::Menu, 0), "{key}");
            assert!(!live_now(o), "{key} is read once at the start");
            assert!(mudskipper_menu::rows::place(&format!("+{key}")).is_some(), "{key} has no place in F1");
            for (raw, shown) in raws {
                assert_eq!(match_first_value(o, raw).map(|i| o.values[i].0), *shown, "{key}: {raw}");
            }
            for part in ["label", "about"] {
                let key = format!("look.start.{key}.{part}");
                assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
            }
            for (_, name) in o.values.iter().filter(|v| v.1.contains('.')) {
                assert_ne!(cmac_core::i18n::text(name), *name, "{name} has no text");
            }
        }
    }

    /// The thread priorities' row (review, 2026-12-22): on first, as `modules::placement::roles` is
    /// with nothing set; it follows `CMAC_THREAD_ROLES`, is read once at the start, and has its words.
    #[test]
    fn the_thread_priorities_row_is_on_first_and_follows_its_variable() {
        let o = &STARTS[start("thread_roles").expect("thread_roles start")];
        assert_eq!((o.values[0].0, o.first, o.store, default_of(o)), ("1", Some("CMAC_THREAD_ROLES"), Store::Menu, 0));
        assert!(!live_now(o), "read once at the start");
        for (raw, shown) in [("1", Some("1")), (" ON ", Some("1")), ("true", Some("1")), ("yes", Some("1")), ("0", Some("0")), ("off", Some("0")), ("2", None)] {
            assert_eq!(match_first_value(o, raw).map(|i| o.values[i].0), shown, "{raw}");
        }
        for part in ["label", "about"] {
            let key = format!("look.start.thread_roles.{part}");
            assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
        }
    }

    /// The third test build's rows (2026-12-22): each has a place in F1 and its words, and none is
    /// applied at once.
    #[test]
    fn the_third_test_builds_rows_have_a_place_and_words() {
        for key in [
            "new_speed_work", "new_picture_work", "new_streaming_work", "newest_speed_work", "texture_sharpness", "full_reflections",
            "driver_background", "cache_cleanup", "sl_hudless", "frame_pacing", "yellow_cast", "thin_scheduler", "occlusion_avx512",
            "next_heap_ahead", "tls_direct", "job_futex", "sysdep_queue_wake", "lock_shard", "rt_nvapi_native", "inline_compute_v2",
            "ds_ps5_feel", "ds_speaker", "ds_speaker_gain", "ds_police_radio", "ds_rumble_hum", "ds_bt_haptics",
        ] {
            let o = &STARTS[start(key).unwrap_or_else(|| panic!("{key} start"))];
            assert!(!live_now(o) && o.store == Store::Menu && o.first.is_some(), "{key}");
            assert!(mudskipper_menu::rows::place(&format!("+{key}")).is_some(), "{key} has no place in F1");
            for part in ["label", "about"] {
                let key = format!("look.start.{key}.{part}");
                assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
            }
            // (A key has no space: "Mudskipper 2.1" is a name shown as it is.)
            for (_, name) in o.values.iter().filter(|v| v.1.contains('.') && !v.1.contains(' ')) {
                assert_ne!(cmac_core::i18n::text(name), *name, "{name} has no text");
            }
        }
    }

    /// A row that a group turns off shows the group's off value while the group is off and it has
    /// no line of its own; else its default (2026-12-22, `super::super::groups`).
    #[test]
    fn a_row_rests_at_its_groups_off_value_while_the_group_is_off() {
        for &(key, group, value) in super::super::groups::ROWS {
            let o = &STARTS[start(key).expect("a row")];
            if start(group.row()).is_some_and(fixed) {
                continue; // set where the tests run
            }
            // (A part held on this card rests at the same off value with its group on.)
            let on = if super::super::groups::held_back(o.first).is_some() { o.values.iter().position(|v| v.0 == value).expect("its off value") } else { default_of(o) };
            assert_eq!(resting(o, |_| None), on, "{key}");
            assert_eq!(resting(o, |k| (k == group.row()).then(|| "1".to_owned())), on, "{key}");
            assert_eq!(o.values[resting(o, |k| (k == group.row()).then(|| "0".to_owned()))].0, value, "{key}");
        }
        let gain = &STARTS[start("haptics_gain").expect("haptics_gain")];
        assert_eq!(resting(gain, |_| Some("0".to_owned())), unkept(gain), "in no group: the engine's start value");
    }

    /// The black bars' row (2026-12-22, vodka a5c12d3): off first, the picture as it
    /// was, placed on the Display page after Ultrawide with its words in the catalog;
    /// where `CMAC_NO_LETTERBOX` fixes it, it shows what `apps/cmac` `hooks::letterbox` does.
    #[test]
    fn the_black_bars_row_is_off_first_and_follows_its_variable() {
        let o = &STARTS[start("no_letterbox").expect("no_letterbox start")];
        assert_eq!((o.values[0].0, o.first), ("0", Some("CMAC_NO_LETTERBOX")));
        assert_eq!(default_of(o), 0);
        assert_eq!(
            mudskipper_menu::rows::place("+no_letterbox"),
            Some((mudskipper_menu::rows::Tab::Display, "look.section.display"))
        );
        for (raw, shown) in [("1", Some("1")), (" ON ", Some("1")), ("true", Some("1")), ("yes", Some("1")), ("0", Some("0")), ("off", Some("0")), ("2", None)] {
            assert_eq!(match_first_value(o, raw).map(|i| o.values[i].0), shown, "{raw}");
        }
        for part in ["label", "about"] {
            let key = format!("look.start.no_letterbox.{part}");
            assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
        }
    }

    /// The rows beside ray tracing quality (2026-12-22, the rest of LARP More Better
    /// v0.8.1's `rtultra.rs`): each off, or the source's default, first; read at the
    /// next start from the switch the engine reads; its words in the catalog, with the
    /// game version where it writes game memory, the cost where there is one, and the
    /// source's warning about the finer probes in that row's own help. (Their places in
    /// F1 are the shared layout table's, `mudskipper_menu::rows`.)
    #[test]
    fn the_other_ray_tracing_rows_are_off_first_and_say_what_they_do() {
        let english = include_str!("../../../../../../locales/en.json");
        let rows: [(&str, &str, &[&str], &[&str]); 6] = [
            ("rt_gi_ultra", "CMAC_RT_GI_ULTRA", &["0", "1"], &["Set Global illumination to ultra as well", "video memory", "frame rate", "1.0.2.1"]),
            ("rt_experimental", "CMAC_RT_EXPERIMENTAL", &["0", "1"], &["32 steps", "Ultra ray-traced lighting", "frame rate", "1.0.2.1"]),
            ("rt_q3_probes", "CMAC_RT_Q3_PROBES", &["32", "16", "8"], &["32 is the usual choice", "frame rate"]),
            ("rt_probe_atlas_32", "CMAC_RT_PROBE_ATLAS_32", &["0", "1"], &["Warning: it breaks mirror reflections indoors", "pink and blue", "1.0.2.1"]),
            ("rr_denoiser", "CMAC_RR_DENOISER", &["stock", "light", "raw"], &["only while Ray tracing quality is off", "1.0.2.1"]),
            ("rt_gi_ultra_hold", "CMAC_RT_GI_ULTRA_HOLD", &["0", "1"], &["the game uses high instead", "Off: ultra stays ultra"]),
        ];
        for (key, var, values, words) in rows {
            let o = &STARTS[start(key).unwrap_or_else(|| panic!("{key}: no start"))];
            assert_eq!(o.values.iter().map(|v| v.0).collect::<Vec<_>>(), values, "{key}");
            assert_eq!((o.store == Store::Menu, o.first, default_of(o)), (true, Some(var), 0), "{key}");
            assert!(!live_now(o), "{key}: read once at the start");
            for (k, (value, shown)) in o.values.iter().enumerate() {
                assert_eq!(match_first_value(o, value), Some(k), "{key}={value}");
                assert!(!shown.contains('.') || cmac_core::i18n::text(shown) != *shown, "{key}: {shown} has no text");
            }
            let label = format!("look.start.{key}.label");
            assert_ne!(cmac_core::i18n::text(&label), label, "{key} has no name");
            let line = english.lines().find(|l| l.contains(&format!("\"look.start.{key}.about\""))).expect("the English help");
            for word in words {
                assert!(line.contains(word), "{key}: {word}: {line}");
            }
            assert!(line.contains("Takes effect at the next start."), "{key}");
        }
        let ultra = &STARTS[start("rt_gi_ultra").unwrap()];
        for (raw, shown) in [("on", "1"), ("true", "1"), ("off", "0"), ("no", "0")] {
            assert_eq!(match_first_value(ultra, raw).map(|k| ultra.values[k].0), Some(shown), "{raw}");
        }
        assert_eq!(match_first_value(&STARTS[start("rr_denoiser").unwrap()], "off"), Some(0));
    }

    /// The ray tracing quality row (2026-12-22, LARP More Better v0.8.1's,
    /// `crate::rtguards`): off first, so nothing is written until it is chosen; it
    /// follows `CMAC_RT_QUALITY` as that module reads it; a preset is kept in the menu's
    /// file for the next start (`apps/cmac` `run::menu_choices`) and never applied at
    /// once, as in the source; its words are in the catalog and say what it costs.
    /// (Its place in F1 is the shared layout table's, `mudskipper_menu::rows`.)
    #[test]
    fn the_ray_tracing_quality_row_is_off_first_kept_and_read_at_the_next_start() {
        let i = start("rt_quality").expect("rt_quality start");
        let o = &STARTS[i];
        assert_eq!(o.values.iter().map(|v| v.0).collect::<Vec<_>>(), ["off", "auto", "crisp", "max", "raw", "rr"]);
        assert_eq!((o.store == Store::Menu, o.first, default_of(o)), (true, Some("CMAC_RT_QUALITY"), 0));
        assert!(!live_now(o), "read once at the start");
        // Its place in F1: the shared table lists it on the Quality page, after ray tracing.
        assert_eq!(
            mudskipper_menu::rows::place("+rt_quality"),
            Some((mudskipper_menu::rows::Tab::Quality, "look.tab.quality"))
        );
        for (raw, shown) in [
            ("crisp", Some("crisp")),
            (" CRISP ", Some("crisp")),
            ("off", Some("off")),
            ("0", Some("off")),
            ("false", Some("off")),
            ("no", Some("off")),
            ("Auto", Some("auto")),
            ("max", Some("max")),
            ("raw", Some("raw")),
            ("rr", Some("rr")),
            // Off too; they also keep `CMAC_RR_DENOISER` out, which the row does not show.
            ("stock", Some("off")),
            ("keep", Some("off")),
            // On is not a quality.
            ("1", None),
        ] {
            assert_eq!(match_first_value(o, raw).map(|k| o.values[k].0), shown, "{raw}");
        }
        for part in ["label", "about"] {
            let key = format!("look.start.rt_quality.{part}");
            assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
        }
        // The help says what it does and what it costs: read from the English catalog's
        // file, as another test may have another language chosen at this moment.
        let english = include_str!("../../../../../../locales/en.json");
        let about = english.lines().find(|l| l.contains("\"look.start.rt_quality.about\"")).expect("the English help");
        assert!(about.contains("farther") && about.contains("frame rate"), "{about}");
        for part in ["Off:", "Crisp:", "Auto:", "Max:", "Raw and RR:"] {
            assert!(about.contains(part), "{part} is not explained: {about}");
        }
        if fixed(i) {
            return; // CMAC_RT_QUALITY set where the tests run: the row is fixed
        }
        let dir = std::env::temp_dir().join(format!("cmac-extra-rt-quality-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        let shown_first = current(&s, i);
        let crisp = o.values.iter().position(|v| v.0 == "crisp").expect("Crisp");
        set(&mut s, i, crisp);
        let (kept_on, shown_on, waits_on) = (menu::value(&s, "rt_quality"), current(&s, i), waiting(&s, i));
        let file_on = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        set(&mut s, i, 0);
        let (kept_off, waits_off) = (menu::value(&s, "rt_quality"), waiting(&s, i));
        let file_off = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(shown_first, 0, "off until chosen");
        assert_eq!((kept_on.as_deref(), shown_on), (Some("crisp"), crisp));
        assert!(file_on.contains("rt_quality = crisp"), "{file_on:?}");
        assert!(waits_on, "Crisp waits for the next start");
        assert_eq!(kept_off, None, "off is the default: taken out of the file");
        assert!(!file_off.contains("rt_quality"), "{file_off:?}");
        assert!(!waits_off, "set back, it waits no more");
    }

    /// The Beer RR row (2026-12-22, LARP More Better v0.8.1's `rr_raw`): on first, so
    /// only Off is written; kept in the menu's file for the next start
    /// (`super::beer_rr`) and never applied at once, as in the source; its words are in the
    /// catalog and say what it needs. The note under its help stands only while it is on and
    /// what it runs on is not chosen.
    /// (Its place in F1 is the shared layout table's, `mudskipper_menu::rows`.)
    #[test]
    fn the_beer_rr_row_is_on_first_kept_and_read_at_the_next_start() {
        let i = start("rr_raw").expect("rr_raw start");
        let o = &STARTS[i];
        assert_eq!(o.values.iter().map(|v| v.0).collect::<Vec<_>>(), ["1", "0"]);
        assert_eq!((o.store == Store::Menu, o.first, default_of(o)), (true, Some("CMAC_RR_RAW"), 0));
        assert!(!live_now(o), "read once at the start");
        for part in ["label", "about", "needs"] {
            let key = format!("look.start.rr_raw.{part}");
            assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
        }
        let english = include_str!("../../../../../../locales/en.json");
        let about = english.lines().find(|l| l.contains("\"look.start.rr_raw.about\"")).expect("the English help");
        assert!(about.contains("Ray Reconstruction") && about.contains("next start") && about.contains("Beer"), "{about}");
        if fixed(i) || ["CMAC_UPSCALER", "CMAC_RR", "CMAC_RT"].iter().any(|v| std::env::var_os(v).is_some()) {
            return; // set where the tests run: the rows are fixed
        }
        let dir = std::env::temp_dir().join(format!("cmac-extra-rr-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("settings.ini");
        let state = |text: &str| {
            let file = super::super::file::File::parse(text);
            State {
                opts: super::super::startup_options(&path, &file),
                path: path.clone(),
                file,
                menu: super::super::menu::Menu::default(),
                manager: None,
                live: false,
                applied: false,
            }
        };
        let mut s = state("[picture]\nupscaler = dlss\nray_reconstruction = on\n");
        let first = (current(&s, i), super::super::beer_rr::idle(&s));
        set(&mut s, i, 1);
        let off = (current(&s, i), waiting(&s, i), super::super::beer_rr::idle(&s));
        let file_off = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        // The row on with something missing: the note.
        let mut idle = Vec::new();
        for text in ["", "[picture]\nupscaler = fsr\nray_reconstruction = on\n", "[picture]\nupscaler = dlss\nray_reconstruction = off\n"] {
            let mut other = state(text);
            set(&mut other, i, 0);
            idle.push(super::super::beer_rr::idle(&other));
        }
        set(&mut s, i, 0);
        let on = (current(&s, i), waiting(&s, i), super::super::beer_rr::idle(&s));
        let file_on = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first, (0, false), "on until turned off, and nothing is said");
        assert_eq!(off, (1, true, false), "off, it waits for the next start");
        assert!(file_off.contains("rr_raw = 0"), "{file_off:?}");
        assert_eq!(idle, [true; 3], "something it runs on is missing");
        assert_eq!(on, (0, false, false), "set back, it waits no more");
        assert!(!file_on.contains("rr_raw"), "on is the default: {file_on:?}");
    }

    /// The translator's row (2026-12-22, `cmac_gpu::lmb081`): the usual one first, so nothing
    /// is set until the other is chosen; kept for the next start; free where the launcher set
    /// its variable to what the row says, fixed where someone typed another.
    #[test]
    fn the_translators_row_is_the_usual_one_first_and_free_under_the_launchers_default() {
        let o = &STARTS[start("shader_translator").expect("shader_translator start")];
        assert_eq!(o.values.iter().map(|v| v.0).collect::<Vec<_>>(), ["standard", "lmb081"]);
        assert_eq!((o.store == Store::Menu, o.first, default_of(o)), (true, Some("CMAC_SHADER_TRANSLATOR"), 0));
        assert!(!live_now(o), "read once at the start");
        for (raw, shown) in [("lmb081", Some("lmb081")), ("vodka077", Some("standard")), ("cmac", Some("standard")), ("larp", None)] {
            assert_eq!(match_first_value(o, raw).map(|k| o.values[k].0), shown, "{raw}");
        }
        for (kept, set, free) in [
            (None, "vodka077", true),
            (Some("standard"), "vodka077", true),
            (Some("lmb081"), "lmb081", true),
            (Some("lmb081"), "vodka077", false),
            (None, "lmb081", false),
            (None, "cmac", false),
        ] {
            assert_eq!(translator_is_the_rows(kept, set), free, "{kept:?} {set}");
        }
        // Started again from the menu: the row's choice of now, whatever the launcher had set.
        for (kept, set, promoted, next) in [
            (Some("lmb081"), "vodka077", true, Some("lmb081")),
            (Some("lmb081"), "lmb081", true, Some("lmb081")),
            (Some("standard"), "lmb081", true, Some("vodka077")),
            (Some("standard"), "lmb081", false, None),
            (Some("standard"), "vodka077", true, Some("vodka077")),
            (None, "vodka077", true, Some("vodka077")),
        ] {
            assert_eq!(translator_for_restart(kept, set, promoted), next, "{kept:?} {set} {promoted}");
        }
        for part in ["label", "about", "standard"] {
            let key = format!("look.start.shader_translator.{part}");
            assert_ne!(cmac_core::i18n::text(&key), key, "{key} has no text");
        }
    }

    /// 2026-12-22. Held by the test that sets `CMAC_FG_BACKEND` for a moment and by the one that
    /// asks whether that variable fixes its row: run together on a loaded PC, the second saw the
    /// first's variable between its own check and its change ("fg_backend changed and does not
    /// wait"). The run's own environment does not change while the game runs.
    static FG_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn current_shows_env_override_when_fixed_by_environment() {
        let _env = FG_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fg_idx = start("fg_backend").expect("fg_backend");
        let dir = std::env::temp_dir().join(format!("cmac-extra-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };

        let prev = std::env::var_os("CMAC_FG_BACKEND");
        // SAFETY: isolated single-var test, restored before returning.
        unsafe { std::env::set_var("CMAC_FG_BACKEND", "streamline") };
        let shown = STARTS[fg_idx].values[current(&s, fg_idx)].0;
        let is_fixed = fixed(fg_idx);
        match prev {
            Some(v) => unsafe { std::env::set_var("CMAC_FG_BACKEND", v) },
            None => unsafe { std::env::remove_var("CMAC_FG_BACKEND") },
        }
        let _ = std::fs::remove_dir_all(&dir);

        assert!(is_fixed);
        assert_eq!(shown, "streamline");
    }

    // Upstream #4570's test (release/v1.3.1 rc.4, taken 2026-12-10).
    #[test]
    fn store_controls_matches_numeric_sensitivity_and_updates_live_store() {
        let sens_idx = start("sensitivity").expect("sensitivity start");
        let inv_idx = start("invert_y").expect("invert_y start");
        let wheel_idx = start("wheel_invert").expect("wheel_invert start");
        let ac_idx = start("vehicle_auto_center").expect("vehicle_auto_center start");

        let _guard = mouse::isolate_store_for_test("extra-live");
        let mut s = State {
            path: std::env::temp_dir().join("cmac-extra-live-dummy.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };

        // `1.50` written by `mouse::set_sensitivity` must match `"1.5"` in STARTS.
        // (2026-12-11, round 3 upstream sync: upstream #2626, Youness El Alami,
        // 792dc65c, reads the row through `selection`, and its
        // `sensitivity_value_index` is gone; the match is checked there.)
        for (live, shown) in [(1.50, "1.5"), (1.00, "1")] {
            mouse::set_sensitivity(live).expect("saved");
            let picked = selection(&s, sens_idx);
            assert_eq!(STARTS[sens_idx].values[picked.index].0, shown);
            assert_eq!(picked.custom, None);
        }
        let pick_15 = STARTS[sens_idx].values.iter().position(|(v, _)| *v == "1.5").unwrap();
        set(&mut s, sens_idx, pick_15);
        assert!((mouse::look_sensitivity() - 1.5).abs() < 1e-4);
        assert_eq!(current(&s, sens_idx), pick_15);

        set(&mut s, inv_idx, 1);
        assert!(mouse::look_invert_y());
        assert_eq!(current(&s, inv_idx), 1);

        set(&mut s, wheel_idx, 1);
        assert!(mouse::wheel_invert());
        assert_eq!(current(&s, wheel_idx), 1);

        let pick_auto = STARTS[ac_idx].values.iter().position(|(v, _)| *v == "auto").unwrap();
        set(&mut s, ac_idx, pick_auto);
        assert_eq!(mouse::vehicle_auto_center_mode(), mouse::AutoCenterMode::Auto);
        assert_eq!(current(&s, ac_idx), pick_auto);
    }
}
