//! The title's graphics settings the layer offers the player (the
//! settings file and the menu over the game, `cmac_hle::settings`):
//! where each lies in the title's settings block, its type, the values
//! offered, and when a change reaches the picture.
//!
//! The block (0x6F8 bytes) is the one `frame_settings_mgr_apply` takes
//! and makes current: a profile part at +0x10 and the system part at
//! +0x450, whose graphics part is at +0x460, its advanced graphics part
//! at +0x4E0 and its video part at +0x628. Offsets here are of the
//! block, as read in the title's code.

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// What an option sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A field of the title's settings block, at this offset.
    Field { at: usize, kind: Kind },
    /// The render size while an upscaler of ours answers the title's, as
    /// a part of the output size (`apps/cmac` `fsr_render_size`).
    UpscalerScale,
    /// The driver's low latency mode (`cmac_gpu::reflex`): 0 off, 1 on,
    /// 2 on with boost.
    Reflex,
    /// NVIDIA Reflex 2 Frame Warp (`cmac_gpu::framewarp`): 0 off (the default), 1 on.
    /// From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), 2026-12-19.
    FrameWarp,
    /// The most Frame Warp turns a frame, in degrees (`cmac_gpu::framewarp::set_reach`).
    FrameWarpReach,
    /// AMD Radeon Anti-Lag 2 (`cmac_gpu::antilag`): 0 off, 1 on. Taken in
    /// from upstream LarpCity's AMD releases (`release/amd-v1.3.1`, 2026-12-10)
    /// for cmac on an AMD card (the Mudskipper launcher's Engine choice).
    AntiLag2,
    /// What answers the title's upscaler (`cmac_gpu::dlss`): 0 the
    /// title's own, 1 DLSS, 2 FSR.
    Upscaler,
    /// The upscaled picture's sharpening (`cmac_gpu::sharpen`): 0 off
    /// to 1.
    Sharpening,
    /// DLSS 5 neural rendering (`cmac_gpu::dlss::nr`): 0 off, 1 on (vodka
    /// 0.7.7, 2026-12-19).
    NeuralRendering,
    /// The size the DLSS 5 model works at, as a part of each side: 1, 0.75,
    /// 0.5 or 0.25.
    NeuralRenderingScale,
    // DLSS 5's eight live picture controls. From vodka (skuza-oss/vodka,
    // GPL-3.0-or-later) 10616aa, after @amazedturnip (vodka #2531);
    // 2026-12-22.
    /// Number of stacked DLSS 5 passes per frame (`cmac_gpu::dlss::nr::ask_passes`):
    /// 1 (default), 2 or 3.
    NeuralRenderingPasses,
    /// DLSS 5 style (`cmac_gpu::dlss::nr::ask_style`): 0 standard, 1 natural
    /// (default), 2 cinematic.
    NeuralRenderingStyle,
    /// DLSS 5 linear-light blend strength (`cmac_gpu::dlss::nr::ask_strength`):
    /// 0.2 to 1.0.
    NeuralRenderingStrength,
    /// DLSS 5 local structure / micro-contrast (`cmac_gpu::dlss::nr::ask_detail`):
    /// 0.0 to 1.0.
    NeuralRenderingDetail,
    /// DLSS 5 local tone strength (`cmac_gpu::dlss::nr::ask_local_tone`):
    /// 0.0 (default) to 1.0.
    NeuralRenderingLocalTone,
    /// DLSS 5 skin detail strength (`cmac_gpu::dlss::nr::ask_skin_detail`):
    /// -1.0 (auto) or 0.0 to 1.0.
    NeuralRenderingSkinDetail,
    /// DLSS 5 automatic character/foreground mask (`cmac_gpu::dlss::nr::ask_auto_mask`):
    /// 1 on (default), 0 off.
    NeuralRenderingAutoMask,
    /// DLSS 5 model preset (`cmac_gpu::dlss::nr::ask_preset`): 0 auto, 1 A, 2 B.
    NeuralRenderingPreset,
    /// DLSS Ray Reconstruction in place of Super Resolution
    /// (`cmac_gpu::rr`): 0 off, 1 on (vodka 0.8.1, 2026-12-19).
    RayReconstruction,
    /// Which corrections of what Ray Reconstruction is told of reflections are
    /// left out (`cmac_gpu::rr::ReflectionTest`): 0 none, 1 the water's, 2 the
    /// distance's, 3 the highlights', 4 all; 5 none, and wet surfaces told as the
    /// film of water on them (2026-12-22).
    ReflectionTest,
    /// Live exposure brightness offset in EV (`cmac_gpu::planes`): -2.0 to +2.0.
    Exposure,
    /// HDR10 output (`cmac_gpu::hdr`): 0 off, 1 on.
    HdrOutput,
    /// The SDR picture's white on an HDR10 output, in nits
    /// (`cmac_gpu::hdr`): 80 to 500.
    HdrPaperWhite,
    /// The peak luminance the title is told the display has, in nits
    /// (`cmac_gpu::hdr`): 200 to 10000.
    HdrPeakNits,
    HudPlacement,
    HudScale,
    /// The pictures frame generation makes to each of the title's frames
    /// (`cmac_gpu::dlssfg`): 0 none, 1 to 3.
    FrameGeneration,
    /// What generates them (`cmac_gpu::dlssfg`): 1 DLSS, 2 FSR.
    FrameGenerator,
    /// The levels below the title's choice every streamed texture is asked
    /// for (`cmac_gpu::cardmem` `ask_texture_drop`): 0 to 2.
    TextureDetail,
    /// Opt-in NVAPI CPU-Visible VRAM (CVV) for NVIDIA GPUs with Resizable BAR /
    /// expanded BAR1 (> 256 MiB) when D3D12 `GPU_UPLOAD` is unavailable: 0 off, 1 on.
    NvapiCvv,
    /// HDR10 where the display is in HDR mode (`cmac_gpu::hdr`): 0 off, 1
    /// on (the default).
    Hdr,
    /// The title's first-person view (`cmac_hle::firstperson`): 0 off,
    /// 1 on.
    FirstPerson,
    /// A graphics preset (`cmac_hle::settings`, [`GRAPHICS_PRESETS`]): it
    /// sets the quality levels it names, and puts the others it covers
    /// back to the title's own; 0 low, 1 medium, 2 the console's own, 3
    /// high.
    GraphicsPreset,
    /// The title's vignette (`cmac_hle::screenfx`): 0 left out, 1 as the
    /// title draws it.
    Vignette,
    /// The title's film grain (`cmac_hle::screenfx`): 0 left out, 1 as the
    /// title draws it.
    FilmGrain,
    /// The title's lens flares (`cmac_hle::screenfx`): 0 left out, 1 as
    /// the title draws them.
    LensFlares,
    // 2026-12-18: physical controller response in F1. As in vodka 0.7.7
    // (vodka 6a4f304, GPL-3.0-or-later), this only scales gameplay axes.
    StickSensitivity(Stick),
    StickCurve(Stick),
    /// The gameplay camera's horizontal field of view at 16:9 in one view,
    /// degrees (`cmac_hle::fov`).
    Fov(FovView),
    /// The title's stuck weather put right (`cmac_hle::weather`): 0 off,
    /// 1 on.
    WeatherFix,
    /// Varied weather and its strength (`cmac-hle`'s `weather::varied`; 2026-12-22).
    VariedWeather,
    /// 2026-12-18: live free-roam rain restoration and performance warnings
    /// (vodka v0.7.7, 6a4f304, GPL-3.0-or-later). Both opt in.
    RainFix,
    PerfAlerts,
    /// Display language for the layer's menu, overlay and advisor
    /// (`cmac_core::i18n`): index into `LANGUAGE_TAGS`, or `None` for auto.
    Language,
    /// A size, two u32 fields of the title's settings block: the width at
    /// `width_at`, the height at `height_at`. Its choices' values are
    /// [`size`]'s.
    OutputSize { width_at: usize, height_at: usize },
    /// One of the screen effects left out by a strip of the title's shaders
    /// (`cmac_gpu::shader_cache`) or a patch of its code (`apps/cmac` `hooks.rs`
    /// `aim_vignette`), read once at the start: 0 left out, 1 as the title
    /// draws it. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and
    /// c8f4ca2 (2026-12-10).
    ScreenEffect(ScreenEffect),
    /// Composite draw distance scale (`object_detail_distance`, `grass_lod`,
    /// and the inverse of `small_cull_threshold` below 100%) applied to the
    /// fields left at the title's own (`cmac_hle::settings`). From vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) 225e47f, after larpcity/larp #2563
    /// (2026-12-10).
    DrawScale,
    /// Live ambient and scenario pedestrian density multiplier
    /// (`cmac_hle::population`). From vodka 225e47f (2026-12-10).
    CrowdDensity,
    /// Live road and parked vehicle density multiplier
    /// (`cmac_hle::population`). From vodka 225e47f (2026-12-10).
    TrafficDensity,
}

/// A screen effect of the title's that a strip of its shaders or a patch of
/// its code leaves out ([`Target::ScreenEffect`]). From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and c8f4ca2, after Darner
/// (TrustNo1), VIda and ZiZc3's VI-Patch (2026-12-10). Our `vignette` row
/// stays the live one ([`Target::Vignette`]); vodka's shader vignette strip
/// has no row here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenEffect {
    /// The depth of field blur (`cmac_gpu::shader_cache::ask_depth_of_field`).
    DepthOfField,
    /// The darker vignette when aiming or moving fast (`apps/cmac` `hooks.rs`
    /// `aim_vignette`; game build 1.0.2.1 only).
    AimVignette,
    /// The screen gradient that darkens the top, bottom and sides
    /// (`cmac_gpu::shader_cache::ask_dark_edges`).
    DarkEdges,
    /// The heat shimmer distortion (`cmac_gpu::shader_cache::ask_heat_haze`).
    HeatHaze,
}

/// 2026-12-18: keep movement and camera independent on the same controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stick {
    Left,
    Right,
}

impl Target {
    /// The text of what the layer does with one of its own options left
    /// at default; `None` for a field of the title's, whose default is the
    /// title's value.
    pub const fn layer_default(self) -> Option<&'static str> {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => None,
            Target::Upscaler => Some("DLSS where the card has it, else FSR"),
            Target::UpscalerScale => Some("performance"),
            Target::Sharpening => Some("off"),
            Target::NeuralRendering => Some("off"),
            Target::NeuralRenderingScale => Some("100%"),
            // As vodka 10616aa has them: one natural pass at full strength.
            Target::NeuralRenderingPasses => Some("1x"),
            Target::NeuralRenderingStyle => Some("natural"),
            Target::NeuralRenderingStrength => Some("100%"),
            Target::NeuralRenderingDetail => Some("100%"),
            Target::NeuralRenderingLocalTone => Some("0%"),
            Target::NeuralRenderingSkinDetail => Some("auto"),
            Target::NeuralRenderingAutoMask => Some("on"),
            Target::NeuralRenderingPreset => Some("auto"),
            Target::RayReconstruction => Some("off"),
            Target::ReflectionTest => Some("all new"),
            Target::Exposure => Some("0.0 EV"),
            Target::HdrOutput => Some("off"),
            Target::HdrPaperWhite => Some("150 nits"),
            Target::HdrPeakNits => Some("the display's own"),
            Target::HudPlacement => Some("centered"),
            Target::HudScale => Some("100%"),
            // 2026-12-18: untouched or reset controllers retain their raw input.
            Target::StickSensitivity(_) => Some("100%"),
            Target::StickCurve(_) => Some("linear"),
            Target::Reflex => Some("on"),
            Target::FrameWarp => Some("off"),
            Target::FrameWarpReach => Some("1.9"),
            Target::AntiLag2 => Some("off"),
            Target::FrameGeneration => Some("off"),
            Target::FrameGenerator => Some("DLSS where the card has it, else FSR"),
            Target::TextureDetail => Some("full"),
            Target::NvapiCvv => Some("off"),
            Target::Hdr => Some("on where the display is in HDR mode"),
            Target::Language => Some("auto"),
            Target::FirstPerson => Some("off"),
            Target::GraphicsPreset => Some("console"),
            Target::Vignette | Target::FilmGrain | Target::LensFlares => Some("on"),
            Target::Fov(_) => Some("the title's own"),
            Target::WeatherFix => Some("off"),
            // On since 2026-12-22, at the reference's own strength.
            Target::VariedWeather => Some("high"),
            // 2026-12-22: the rain fix on unless switched off, as vodka
            // (skuza-oss/vodka, GPL-3.0-or-later, 6cbc42c) and LARP More
            // Better have it.
            Target::RainFix => Some("on"),
            Target::PerfAlerts => Some("off"),
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and 225e47f: the
            // effects kept, the world at the title's own density (2026-12-10).
            Target::ScreenEffect(_) => Some("on"),
            Target::DrawScale | Target::CrowdDensity | Target::TrafficDensity => Some("100%"),
        }
    }

    /// Whether it sets fields of the title's settings block (else it is one
    /// of the layer's own options).
    pub const fn in_block(self) -> bool {
        match self {
            // The draw distance scale writes fields of the block (from vodka,
            // skuza-oss/vodka, GPL-3.0-or-later, 225e47f; 2026-12-10).
            Target::Field { .. } | Target::OutputSize { .. } | Target::DrawScale => true,
            Target::UpscalerScale
            | Target::Reflex
            | Target::FrameWarp
            | Target::FrameWarpReach
            | Target::AntiLag2
            | Target::Upscaler
            | Target::Sharpening
            | Target::NeuralRendering
            | Target::NeuralRenderingScale
            | Target::NeuralRenderingPasses
            | Target::NeuralRenderingStyle
            | Target::NeuralRenderingStrength
            | Target::NeuralRenderingDetail
            | Target::NeuralRenderingLocalTone
            | Target::NeuralRenderingSkinDetail
            | Target::NeuralRenderingAutoMask
            | Target::NeuralRenderingPreset
            | Target::RayReconstruction
            | Target::ReflectionTest
            | Target::HudPlacement
            | Target::HudScale
            | Target::Exposure
            | Target::HdrOutput
            | Target::HdrPaperWhite
            | Target::HdrPeakNits
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::WeatherFix
            | Target::VariedWeather
            | Target::RainFix
            | Target::PerfAlerts
            | Target::NvapiCvv
            | Target::Hdr
            | Target::FirstPerson
            | Target::GraphicsPreset
            | Target::Vignette
            | Target::FilmGrain
            | Target::LensFlares
            // 2026-12-18: controller axes are never title settings fields.
            | Target::StickSensitivity(_)
            | Target::StickCurve(_)
            | Target::Fov(_)
            | Target::Language
            // (From vodka 16cf2f1 and 225e47f, 2026-12-10.)
            | Target::ScreenEffect(_)
            | Target::CrowdDensity
            | Target::TrafficDensity => false,
        }
    }
}

/// The quality levels the preset `graphics_preset` covers, by option key
/// (the untested fields of [`SETTINGS`], each a choice of `QUALITY`).
/// Mudskipper's launcher presets (`apps/mudskipper` `launcher/choices.rs`,
/// `MUD_TITLE_QUALITY`) on cmac's block: its offsets there are cmac's less
/// 0x450. Its hair and particle-lighting levels have no option here and
/// are left out.
pub const PRESET_KEYS: [&str; 10] = [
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
];

/// Each preset's levels, in the order of [`PRESET_KEYS`]: `None` the
/// title's own (the console's). Low: everything at 0 but the sun's
/// shadows at 1 (its levels go 1536, 1280, 2048, 4096 a cascade: 1 is the
/// smallest); medium: 1, but the textures the title's own; console: the
/// title's own; high: 3 where the console has 2, volumetrics and water as
/// the console has them.
///
/// Medium's textures at the title's own since 2026-12-08 (they were 1), as
/// Mudskipper's launcher already gives its Medium the console's textures
/// (`console_textures`): the launcher's default preset must not lower the
/// textures (a friend's RTX 3060 Ti, "game looks like ps1"; the user: "make
/// sure this will never happen again, needs to be like cmac and better").
/// Only Low, chosen, lowers them.
pub const GRAPHICS_PRESETS: [[Option<u32>; 10]; 4] = [
    [Some(1), Some(0), Some(0), Some(0), Some(0), Some(0), Some(0), Some(0), Some(0), Some(0)],
    [Some(1), Some(1), Some(1), Some(1), None, Some(1), Some(1), Some(1), Some(1), Some(1)],
    [None; 10],
    [Some(3), Some(3), Some(3), Some(3), Some(3), None, None, Some(3), Some(3), Some(3)],
];

/// The preset High's index in [`GRAPHICS_PRESETS`].
pub const HIGH_PRESET: usize = 3;

/// The other quality levels the preset High raises to [`RAISED_TO`] (high,
/// not ultra) where the title has them lower, beside [`PRESET_KEYS`]
/// (2026-12-12, the to-do list: "graphics preset high but all graphics stay on
/// console style": High covered the ten levels above only, so the lighting,
/// reflections, terrain, trees and the rest stayed at the console's medium or
/// low). The other presets give them the title's own, so Console after High
/// brings them back. Left out: the ray-traced shadows (above low they draw
/// square blocks on NVIDIA cards, the launcher keeps them low there), and
/// anything the console already has at high or above (never lowered: a level
/// the title has at high or more is left as it is, `cmac_hle` `preset_picks`).
/// Not in Mudskipper's own engine's presets (`MUD_TITLE_QUALITY` has none of
/// these levels): the AMD engine is left as it is.
pub const HIGH_RAISES: [&str; 20] = [
    "ambient_lighting_quality",
    "global_illumination_quality",
    "lighting_quality",
    "particle_quality",
    "reflection_quality",
    "subsurface_scatter_quality",
    "fur_display_quality",
    "texture_streaming_quality",
    "pom_quality",
    "terrain_quality",
    "terrain_shadow_quality",
    "tree_quality",
    "imposter_quality",
    "volumetrics_lighting_quality",
    "timecycle_quality",
    "shadow_alpha_shadow_quality",
    "shadow_grass_shadows",
    "scattering_volume_quality",
    "water_reflection_quality",
    "water_refraction_quality",
];

/// The level [`HIGH_RAISES`] are raised to: high (2), not ultra (ultra global
/// illumination drew triangles on cars, `cmac_hle` `recommend`).
pub const RAISED_TO: u32 = 2;

/// The gameplay views that each have a field of view of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FovView {
    ThirdOnFoot,
    ThirdVehicle,
    FirstOnFoot,
    FirstVehicle,
}

/// A size as one number, a [`Choice`]'s value for [`Target::OutputSize`]:
/// width x 65536 + height. Both sides are below 65536, so the number is
/// below 2^32 and an f64 holds it exactly; [`size_of`] gives the two back.
pub const fn size(width: u32, height: u32) -> f64 {
    (width as u64 * 65536 + height as u64) as f64
}

/// The width and the height of a number made by [`size`].
pub fn size_of(v: f64) -> (u32, u32) {
    let n = v as u64;
    ((n >> 16) as u32, (n & 0xFFFF) as u32)
}

/// When a changed value reaches the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While it runs: the title does not list the field among those
    /// whose change needs a restart (`frame_settings_needs_restart_cmp`),
    /// and the change goes the way the title's own changes go (its
    /// settings manager's set, then its commit at the manager's update).
    Now,
    /// While it runs, by the title's frame reset: the title lists the
    /// field among those whose change it keeps apart
    /// (`frame_settings_needs_restart_cmp`). Its settings manager's set
    /// puts such a change into its restart-pending block and asks for a
    /// frame reset; at the next frame boundary the render thread commits
    /// the block, gives the alias pool back, runs the 48 callbacks that
    /// make the targets, pools and passes again from the current
    /// settings, and builds the pool anew (the frame reset).
    /// The change goes to the same set as one that takes
    /// effect at once.
    Reset,
    /// At the next start, for the reason given: the field's only reader
    /// runs once.
    Start(&'static str),
}

/// The page of the menu and the section of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Fields whose effect was read in the title's code, and the layer's
    /// own option.
    Picture,
    /// Fields the title reads whose effect on this host is not known.
    Untested,
}

/// One value offered: its text in the file and the menu, and the number
/// stored (as the field's kind; for one of the layer's own options, as its
/// [`Target`] says).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub text: &'static str,
    pub value: f64,
}

/// One option of the file and the menu.
#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// The file's key (ours, not the title's).
    pub key: &'static str,
    pub page: Page,
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    pub target: Target,
    pub choices: &'static [Choice],
    pub when: When,
    /// An environment variable that sets the same thing and wins over
    /// the file.
    pub env: Option<&'static str>,
}

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

const SWITCH: &[Choice] = &[c("off", 0.0), c("on", 1.0)];
/// The title's quality levels offered in the file and menu. Its enum table
/// (`0x146D70D18`) also has `Custom` (4) and `Special` (5), kept in
/// [`QUALITY_EXTRA`] so they are named when read from the title without
/// being offered as selectable choices.
const QUALITY: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0), c("ultra", 3.0)];
// Upstream LarpCity #5393 (5253e0d9, by ruoye; taken 2026-12-10): the title's two quality
// values the menu does not offer, named where the title's own value is shown.
const QUALITY_EXTRA: &[Choice] = &[c("custom", 4.0), c("special", 5.0)];
// Ported from LARP More Better v0.8.1 (commit 82a3657), crates/larp-game/src/settings.rs
// `QUALITY_BVH`, GPL-3.0-or-later (2026-12-22): the ray-tracing structures have one level
// above ultra, "ultra+", which uses full-detail geometry. Its High-End PC preset sets it.
const QUALITY_BVH: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0), c("ultra", 3.0), c("ultra+", 4.0)];

impl Setting {
    /// Text of a value this setting's field can carry in the title's own
    /// settings block even though it is not offered in [`Self::choices`].
    pub fn title_only_choice(&self, value: f64) -> Option<&'static str> {
        if self.choices == QUALITY || self.choices == QUALITY_BVH {
            QUALITY_EXTRA
                .iter()
                .find(|c| (c.value - value).abs() < 1e-4)
                .map(|c| c.text)
        } else {
            None
        }
    }
}

/// The draw distance scale's steps. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 225e47f (2026-12-10).
const DRAW_SCALE: &[Choice] = &[
    c("20%", 0.20),
    c("30%", 0.30),
    c("40%", 0.40),
    c("50%", 0.50),
    c("60%", 0.60),
    c("70%", 0.70),
    c("80%", 0.80),
    c("90%", 0.90),
    c("100%", 1.0),
    c("125%", 1.25),
    c("150%", 1.50),
];
/// The crowd and traffic density steps. From vodka 225e47f (2026-12-10).
const DENSITY_SCALE: &[Choice] = &[
    c("0%", 0.0),
    c("10%", 0.10),
    c("25%", 0.25),
    c("40%", 0.40),
    c("50%", 0.50),
    c("65%", 0.65),
    c("75%", 0.75),
    c("85%", 0.85),
    c("100%", 1.0),
    c("125%", 1.25),
    c("150%", 1.50),
];

// 2026-12-18: same per-stick ranges and file spelling as vodka 0.7.7,
// crates/larp-game/src/settings.rs (vodka 6a4f304, GPL-3.0-or-later).
const STICK_SCALES: &[Choice] = &[
    c("25%", 0.25), c("50%", 0.5), c("60%", 0.6), c("70%", 0.7), c("80%", 0.8),
    c("90%", 0.9), c("100%", 1.0), c("110%", 1.1), c("120%", 1.2), c("130%", 1.3),
    c("140%", 1.4), c("150%", 1.5), c("175%", 1.75), c("200%", 2.0),
];
const STICK_CURVES: &[Choice] = &[c("linear", 0.0), c("quadratic", 1.0)];
const STICK_CURVE_HELP: &str = "Quadratic softens small movements while keeping full travel. Linear follows the stick directly.";

/// Horizontal degrees at 16:9 for the two third-person cameras.
const FOV: &[Choice] = &[
    c("80", 80.0),
    c("85", 85.0),
    c("90", 90.0),
    c("95", 95.0),
    c("100", 100.0),
    c("105", 105.0),
    c("110", 110.0),
    c("115", 115.0),
    c("120", 120.0),
];

// 2026-12-18: match the first-person choices in vodka v0.7.7's
// larp-game/settings.rs for both of Mudskipper's first-person views.
macro_rules! fov_degrees {
    ($($degree:literal),*) => { &[$(c(stringify!($degree), $degree as f64)),*] };
}
const FIRST_PERSON_FOV: &[Choice] = fov_degrees![
    70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89,
    90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109,
    110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120
];

const fn fov(key: &'static str, label: &'static str, about: &'static str, view: FovView) -> Setting {
    let choices = match view {
        FovView::FirstOnFoot | FovView::FirstVehicle => FIRST_PERSON_FOV,
        _ => FOV,
    };
    Setting { key, page: Page::Picture, label, about, target: Target::Fov(view), choices, when: When::Now, env: None }
}

const fn field(at: usize, kind: Kind) -> Target {
    Target::Field { at, kind }
}

const fn untested(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting { key, page: Page::Untested, label, about, target: field(at, kind), choices, when, env: None }
}

/// Keys of options renamed so that the file's key spells the menu's label
/// (old key, current key). A settings file with an old key still loads: the
/// line is read, and saved again, under the current key.
pub const RENAMED_KEYS: &[(&str, &str)] = &[
    ("lod_scale", "object_detail_distance"),
    ("tex_lod_scale_global", "texture_distance_all"),
    ("tex_lod_scale_mat_high", "texture_distance_high_mat"),
    ("tex_lod_scale_mat_med", "texture_distance_medium_mat"),
    ("tex_lod_scale_mat_low", "texture_distance_low_mat"),
    ("tex_lod_scale_buildings", "texture_distance_buildings"),
    ("tex_lod_scale_objects", "texture_distance_objects"),
    ("tex_lod_scale_hd", "texture_distance_hd_models"),
    ("tex_lod_scale_orphan_hd", "texture_distance_lone_hd"),
    ("tex_lod_scale_lod", "texture_distance_distant"),
    ("tex_lod_scale_slod1", "texture_distance_far_1"),
    ("tex_lod_scale_slod2", "texture_distance_far_2"),
    ("tex_lod_scale_slod3", "texture_distance_far_3"),
    ("tex_lod_scale_slod4", "texture_distance_far_4"),
    ("max_tex_upgrades_per_frame", "texture_upgrades_a_frame"),
    ("decoration_resolution_shift", "decoration_texture_shift"),
    ("manual_mip_bias", "texture_level_bias"),
    ("ped_max_texture_quality", "people_texture_limit"),
    ("ped_prop_max_texture_quality", "people_props_texture_limit"),
    ("vehicle_max_texture_quality", "vehicle_texture_limit"),
    ("weapon_max_texture_quality", "weapon_texture_limit"),
];

/// The current key of a renamed option's old key; none for any other key.
pub fn renamed_key(key: &str) -> Option<&'static str> {
    RENAMED_KEYS.iter().find(|(old, _)| *old == key).map(|&(_, new)| new)
}

/// Every option, in the order of the file and the menu. Left out of the
/// title's graphics, advanced graphics and video parts: what the layer's
/// presentation decides on this host (adapter and output, the other
/// resolutions, refresh rate, the window, triple buffering) and the HDR
/// fields (the title is told of an HDR display by the layer, `hdr` below,
/// not by its settings block).
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        page: Page::Picture,
        label: "Language",
        about: "Display language for the menu, performance overlay and advisor. Takes effect immediately.",
        target: Target::Language,
        choices: &[
            c("en", 0.0),
            c("de", 1.0),
            c("fr", 2.0),
            c("pl", 3.0),
            c("tr", 4.0),
            c("zh-CN", 5.0),
            c("zh-TW", 6.0),
            c("es", 7.0),
            c("pt-BR", 8.0),
            c("ru", 9.0),
            c("it", 10.0),
        ],
        when: When::Now,
        env: Some("CMAC_LANGUAGE"),
    },
    Setting {
        key: "resolution",
        page: Page::Picture,
        label: "Resolution",
        about: "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it).",
        // video.resolutionFullscreen: frame_settings_fill_device_cfg copies
        // it into the device config and takes the mode of that size from
        // the title's own fixed list (these five sizes; one not in it
        // becomes a listed one there, while the frame resets take the
        // setting as it is). rdev_init makes the window and the back
        // buffers at the config's size, once; nothing makes the back
        // buffers again for a changed size.
        target: Target::OutputSize { width_at: 0x654, height_at: 0x658 },
        choices: &[
            // (The common sizes of every shape, vodka v0.9.0's list and 3840x1200, 2026-12-22:
            // those the title does not list go in by the any-size edits, `output_sizes`.)
            c("5120x2160", size(5120, 2160)),
            c("5120x1440", size(5120, 1440)),
            c("3840x2400", size(3840, 2400)),
            c("3840x2160", size(3840, 2160)),
            c("3840x1600", size(3840, 1600)),
            c("3840x1200", size(3840, 1200)),
            c("3840x1080", size(3840, 1080)),
            c("3440x1440", size(3440, 1440)),
            c("2880x1920", size(2880, 1920)),
            c("2880x1800", size(2880, 1800)),
            c("2560x1600", size(2560, 1600)),
            c("2560x1440", size(2560, 1440)),
            c("2560x1080", size(2560, 1080)),
            c("2160x1440", size(2160, 1440)),
            c("1920x1200", size(1920, 1200)),
            c("1920x1080", size(1920, 1080)),
            c("1680x1050", size(1680, 1050)),
            c("1664x936", size(1664, 936)),
            c("1600x1200", size(1600, 1200)),
            c("1600x900", size(1600, 900)),
            c("1440x1080", size(1440, 1080)),
            c("1440x900", size(1440, 900)),
            c("1280x960", size(1280, 960)),
            c("1280x800", size(1280, 800)),
            c("1280x720", size(1280, 720)),
        ],

        when: When::Start("the title makes its window and back buffers at this size once, at start"),
        env: Some("CMAC_RESOLUTION"),
    },
    Setting {
        key: "frame_rate",
        page: Page::Picture,
        label: "Frame-rate cap",
        // (Frame generation counts in the cap since 2026-12-08: the user's
        // "if the cap is 60 and frame gen is on 2x then we can only get 30
        // real and rest fake, same for 3x and 4x".)
        about: "Frames a second shown. With frame generation the generated frames count in it: 60 with 2x renders 30, with 3x 20, with 4x 15, so choose a higher cap or uncapped with it. Also the least step of the title's game clock. Cmac's frame clock holds it (`cmac_gpu::frame::cap`).",
        // video.frameRateLimit: frame_settings_apply_display_q makes the
        // target interval and the game timer's least step from it at
        // every apply; 0 (as 1000 or more) is the title's own "no limit"
        // (a frame time of 1 ms).
        target: field(0x660, Kind::U32),
        choices: &[
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 968eb93, issue #144: a 20 FPS
            // cap for the slowest machines (2026-12-10).
            c("20", 20.0),
            c("30", 30.0),
            c("40", 40.0),
            c("60", 60.0),
            c("90", 90.0),
            c("120", 120.0),
            c("144", 144.0),
            c("uncapped", 0.0),
        ],
        when: When::Now,
        env: Some("CMAC_FRAME_RATE"),
    },
    Setting {
        key: "upscaler",
        page: Page::Picture,
        label: "Upscaler",
        about: "What upscales the picture: NVIDIA DLSS, AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1), DittoSR (its folder dittosr beside cmac.exe, or CMAC_DITTOSR_PATH) or Intel XeSS (libxess.dll from the XeSS add-on in Ready Check, or CMAC_XESS_PATH), in place of the title's own, which renders at two thirds of the output size (off).",
        target: Target::Upscaler,
        choices: &[c("off", 0.0), c("dlss", 1.0), c("fsr", 2.0), c("dittosr", 3.0), c("xess", 4.0)],
        when: When::Reset,
        env: Some("CMAC_UPSCALER"),
    },
    Setting {
        key: "upscaler_mode",
        page: Page::Picture,
        label: "Upscaler mode",
        about: "Render size while DLSS, FSR or DittoSR upscales, each side as a part of the output's: native 1 (anti-aliasing alone), ultra quality 0.77, quality 0.667, balanced 0.58, performance 0.5, ultra performance 0.333, to the nearest multiple of 16 pixels.",
        target: Target::UpscalerScale,
        choices: &[
            c("native", 1.0),
            c("ultra quality", 0.77),
            c("quality", 2.0 / 3.0),
            c("balanced", 0.58),
            c("performance", 0.5),
            c("ultra performance", 1.0 / 3.0),
        ],
        when: When::Reset,
        env: Some("CMAC_UPSCALER_SCALE"),
    },
    Setting {
        key: "upscaler_sharpening",
        page: Page::Picture,
        label: "Upscaler sharpening",
        // (AMD RCAS under DLSS since 2026-12-11: vodka 69079db's filter, `CMAC_SHARPENER`'s default; it was NVIDIA Image Scaling.)
        about: "Sharpening of the upscaled picture: FSR's own under FSR, AMD RCAS under DLSS, none with the title's own upscaler. DittoSR sharpens by its own dittosr.ini (sharpness). The title's own sharpening never runs with an upscaler.",
        target: Target::Sharpening,
        choices: &[
            c("off", 0.0),
            c("0.1", 0.1),
            c("0.2", 0.2),
            c("0.3", 0.3),
            c("0.4", 0.4),
            c("0.5", 0.5),
            c("0.6", 0.6),
            c("0.7", 0.7),
            c("0.8", 0.8),
            c("0.9", 0.9),
            c("1", 1.0),
        ],
        when: When::Now,
        env: Some("CMAC_SHARPENING"),
    },
    Setting {
        key: "hud_placement",
        page: Page::Picture,
        label: "HUD placement",
        about: "Experimental radar placement on native ultrawide output.",
        target: Target::HudPlacement,
        choices: &[c("centered", 0.0), c("screen edges", 1.0)],
        when: When::Now,
        env: Some("CMAC_HUD_PLACEMENT"),
    },
    Setting {
        key: "hud_scale",
        page: Page::Picture,
        label: "HUD scale",
        about: "Experimental radar size, anchored at the bottom left.",
        target: Target::HudScale,
        choices: &[c("50%", 0.5), c("75%", 0.75), c("100%", 1.0), c("125%", 1.25), c("150%", 1.5)],
        when: When::Now,
        env: Some("CMAC_HUD_SCALE"),
    },
    Setting {
        key: "exposure",
        page: Page::Picture,
        label: "Exposure (EV)",
        about: "Live brightness offset in EV for the finished picture (-2.0 to +2.0 EV). Works immediately without restarting.",
        target: Target::Exposure,
        choices: &[
            c("-2.0", -2.0),
            c("-1.5", -1.5),
            c("-1.0", -1.0),
            c("-0.75", -0.75),
            c("-0.5", -0.5),
            c("-0.25", -0.25),
            c("0.0", 0.0),
            c("+0.25", 0.25),
            c("+0.5", 0.5),
            c("+0.75", 0.75),
            c("+1.0", 1.0),
            c("+1.5", 1.5),
            c("+2.0", 2.0),
        ],
        when: When::Now,
        env: Some("CMAC_EXPOSURE"),
    },
    // (LarpCity's v1.3.1 HDR rows, hdr, hdr_paper_white and hdr_peak_nits,
    // are left out in the merge of 2026-12-09: HDR stays removed on both
    // engines, Round 5 R5-5, 2026-12-07. cmac_gpu::hdr::ask_* do nothing.)
    // DLSS 5 neural rendering (vodka 0.7.7, skuza-oss/vodka,
    // GPL-3.0-or-later, 2026-12-19): the owner, "we need all optional
    // stuff in the settings both launcher and f1 menu to enable it".
    Setting {
        key: "neural_rendering",
        page: Page::Picture,
        label: "Neural Rendering (DLSS 5)",
        about: "Experimental, off by default. NVIDIA's DLSS 5 model redraws the finished picture. Needs DLSS upscaling and the DLSS 5 component from Ready Check. RTX 50 uses NVIDIA's signed model; RTX 20, 30 and 40 use the community openNR build. Costs frame rate.",
        target: Target::NeuralRendering,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_scale",
        page: Page::Picture,
        label: "Neural Rendering resolution",
        about: "The size DLSS 5's model works at. Lower is faster but loses fine detail; the picture's own size stays the same.",
        target: Target::NeuralRenderingScale,
        choices: &[c("100%", 1.0), c("75%", 0.75), c("50%", 0.5), c("25%", 0.25)],
        when: When::Now,
        env: None,
    },
    // DLSS 5's eight live picture controls. From vodka (skuza-oss/vodka,
    // GPL-3.0-or-later) 10616aa, after @amazedturnip (vodka #2531);
    // 2026-12-22. No variable: F1, settings.ini and the launcher share them.
    Setting {
        key: "neural_rendering_passes",
        page: Page::Picture,
        label: "Neural Rendering passes",
        about: "Extra passes cost GPU time and VRAM. Cards with 8 GB or low available memory run at 1x even when you choose 2x or 3x.",
        target: Target::NeuralRenderingPasses,
        choices: &[c("1x", 1.0), c("2x", 2.0), c("3x", 3.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_style",
        page: Page::Picture,
        label: "Neural Rendering style",
        about: "Natural keeps the game's exposure and colours. Standard and cinematic add stronger contrast and shadow darkening.",
        target: Target::NeuralRenderingStyle,
        choices: &[c("natural", 1.0), c("standard", 0.0), c("cinematic", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_strength",
        page: Page::Picture,
        label: "Neural Rendering strength",
        about: "Blends the neural picture with the game's own picture in linear light. Lower values keep more of the original lighting.",
        target: Target::NeuralRenderingStrength,
        choices: &[c("100%", 1.0), c("80%", 0.8), c("60%", 0.6), c("40%", 0.4), c("20%", 0.2)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_detail",
        page: Page::Picture,
        label: "Neural Rendering detail",
        about: "Fine surface detail and micro-contrast added by DLSS 5. Lower values reduce sharpening without lowering resolution.",
        target: Target::NeuralRenderingDetail,
        choices: &[c("100%", 1.0), c("75%", 0.75), c("50%", 0.5), c("25%", 0.25), c("0%", 0.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_local_tone",
        page: Page::Picture,
        label: "Neural Rendering local tone",
        about: "Local contrast and tone mapping strength applied by DLSS 5 (default 0%). Updates live without recreating the model.",
        target: Target::NeuralRenderingLocalTone,
        choices: &[c("0%", 0.0), c("25%", 0.25), c("50%", 0.5), c("75%", 0.75), c("100%", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_skin_detail",
        page: Page::Picture,
        label: "Neural Rendering skin detail",
        about: "Detail strength on character skin: Auto follows the model default, or set 0% to 100% live without recreating the model.",
        target: Target::NeuralRenderingSkinDetail,
        choices: &[c("auto", -1.0), c("0%", 0.0), c("25%", 0.25), c("50%", 0.5), c("75%", 0.75), c("100%", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_auto_mask",
        page: Page::Picture,
        label: "Neural Rendering auto mask",
        about: "Lets DLSS 5 automatically mask characters and foreground elements (default on). Updates live.",
        target: Target::NeuralRenderingAutoMask,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "neural_rendering_preset",
        page: Page::Picture,
        label: "Neural Rendering preset",
        about: "Model variant: Auto lets the driver choose, A is the main model, and B is the lighter, faster model.",
        target: Target::NeuralRenderingPreset,
        choices: &[c("auto", 0.0), c("A", 1.0), c("B", 2.0)],
        when: When::Now,
        env: None,
    },
    // DLSS Ray Reconstruction (vodka 0.8.1, skuza-oss/vodka,
    // GPL-3.0-or-later, `crates/larp-game/src/settings.rs`, 2026-12-19): the
    // owner, "Ray reconstruction should already be in there because that
    // was an optional add-on". Off by default, as there.
    Setting {
        key: "ray_reconstruction",
        page: Page::Picture,
        label: "Ray Reconstruction",
        about: "Uses DLSS to clean up noise and shimmer in ray-traced reflections, shadows and lighting. Needs DLSS upscaling, ray tracing on, a GeForce RTX card and the DLSS Ray Reconstruction component from Ready Check. Uses more video memory.",
        target: Target::RayReconstruction,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("CMAC_RR"),
    },
    // 2026-12-22, for the light shimmer the owner sees on wet and reflecting
    // surfaces: each pick puts one correction back to how it was before, at the
    // next frame, so an eye can tell which of them the shimmer hangs on. "wet
    // roads" is one more to try, not yet seen in the game. A test row: "all new"
    // is the default, and the variable is for the measure rig.
    Setting {
        key: "reflection_test",
        page: Page::Picture,
        label: "Reflection test",
        about: "For finding a shimmer on wet and reflecting surfaces. All new is normal. Each other pick puts one part back to how it was before this version: what Ray Reconstruction knows about water, about how far away a reflection is, and about small bright spots. Wet roads tries something new on top: it is told that a wet road is smooth. Changes at once.",
        target: Target::ReflectionTest,
        choices: &[c("all new", 0.0), c("old water", 1.0), c("old distance", 2.0), c("old highlights", 3.0), c("all old", 4.0), c("wet roads", 5.0)],
        when: When::Now,
        env: Some("CMAC_RR_TEST"),
    },
    Setting {
        key: "frame_generation",
        page: Page::Picture,
        label: "Frame generation",
        // 5x and 6x from LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later,
        // `crates/larp-game/src/settings.rs` `frame_generation`), 2026-12-22:
        // the two values are there to choose; what is generated is held to what
        // the card and its driver give (`cmac_gpu::dlssfg`, `cmac_gpu::slfg`).
        about: "Pictures generated between the title's frames: one to five to each (2x to 6x; FSR and DittoSR make one). Where the card or its driver gives fewer than chosen, the most it gives is used. Needs DLSS, FSR or DittoSR upscaling.",
        target: Target::FrameGeneration,
        choices: &[c("off", 0.0), c("2x", 1.0), c("3x", 2.0), c("4x", 3.0), c("5x", 4.0), c("6x", 5.0)],
        when: When::Now,
        env: Some("CMAC_FRAME_GENERATION"),
    },
    Setting {
        key: "frame_generator",
        page: Page::Picture,
        label: "Frame generator",
        about: "What generates the pictures between the title's frames: NVIDIA DLSS frame generation (the default where it can), GDFG, Mudskipper's own (any card, up to 4x; the default elsewhere), MVFG, the layer's own (any card, up to 4x), or DittoSR's (its ini's frame_gen=1). Each works with each upscaler.",
        target: Target::FrameGenerator,
        choices: &[c("dlss", 1.0), c("fsr", 2.0), c("mvfg", 3.0), c("ditto", 4.0), c("gdfg", 5.0)],
        when: When::Now,
        env: Some("CMAC_FRAME_GENERATOR"),
    },
    Setting {
        key: "reflex",
        page: Page::Picture,
        label: "NVIDIA Reflex",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. Boost also holds the card at its highest clock. NVIDIA cards.",
        target: Target::Reflex,
        choices: &[c("off", 0.0), c("on", 1.0), c("boost", 2.0)],
        when: When::Now,
        env: Some("CMAC_REFLEX"),
    },
    // NVIDIA Reflex 2 Frame Warp and its reach, from vodka 0.8.1 (skuza-oss/vodka,
    // GPL-3.0-or-later; 2026-12-19): off by default, as there. Settings only (no
    // switch of its own), as there; the reach's `CMAC_FRAME_WARP_MAX_DEG` wins.
    Setting {
        key: "frame_warp",
        page: Page::Picture,
        label: "Reflex 2 Frame Warp",
        about: "Warps the last frame to your latest mouse or stick movement just before it's shown, so aiming feels more responsive. Needs Reflex. RTX cards with the Frame Warp add-on; pauses while frame generation is on.",
        target: Target::FrameWarp,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "frame_warp_reach",
        page: Page::Picture,
        label: "Frame Warp reach",
        about: "The most Frame Warp may turn a frame, in degrees (less in third person, in vehicles and at low frame rates). Above 1.9 the screen's edges can smear.",
        target: Target::FrameWarpReach,
        choices: &[c("1.0", 1.0), c("1.5", 1.5), c("1.9", 1.9), c("2.5", 2.5), c("3.0", 3.0), c("4.0", 4.0)],
        when: When::Now,
        env: Some("CMAC_FRAME_WARP_MAX_DEG"),
    },
    // AMD Anti-Lag 2 (upstream LarpCity's AMD releases, 2026-12-10): off by
    // default; on an NVIDIA card or a driver without it, a no-op that says so.
    Setting {
        key: "antilag2",
        page: Page::Picture,
        label: "AMD Anti-Lag 2",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. AMD cards. Off by itself while frame generation runs.",
        target: Target::AntiLag2,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("CMAC_ANTILAG2"),
    },
    Setting {
        key: "texture_detail",
        page: Page::Picture,
        label: "Texture detail",
        about: "Streamed textures one or two levels coarser than the title asks for, at every distance: each level down takes about three quarters off the nearest textures' memory on the card. For a card whose memory fills (the VRAM row of the panel, F9).",
        target: Target::TextureDetail,
        choices: &[c("full", 0.0), c("1 level down", 1.0), c("2 levels down", 2.0)],
        when: When::Now,
        env: Some("CMAC_TEXTURE_DETAIL"),
    },
    Setting {
        key: "nvapi_cvv",
        page: Page::Picture,
        label: "NVAPI CPU-Visible VRAM (CVV)",
        about: "Opt-in NVIDIA NVAPI CPU-visible VRAM for NVIDIA GPUs with Resizable BAR / expanded BAR1 (> 256 MiB) when D3D12 GPU_UPLOAD is unavailable (e.g. RTX 20 Turing or Windows 10 / pre-24H2 RTX 30/40/50). Off by default; takes effect on next start.",
        target: Target::NvapiCvv,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Start("host GPU upload buffers are chosen once at device startup"),
        env: Some("CMAC_CVV"),
    },
    // (The `hdr` row, here until 2026-12-07, removed by Round 5's R5-5: both
    // engines show SDR. `Target::Hdr` stays for the code kept compiled; an
    // `hdr` line left in settings.ini is no row's and is not read.)
    Setting {
        key: "first_person",
        page: Page::Picture,
        label: "First-person view",
        about: "The view from the character's eyes, on foot and driving (the title has it, no control of its reaches it). F7 switches it too, or View and a click of the right stick together on a controller (Create and R3 on PlayStation). Game build 1.0.2.1 only.",
        target: Target::FirstPerson,
        choices: SWITCH,
        when: When::Now,
        env: Some("CMAC_FIRST_PERSON"),
    },
    fov("fov_third_on_foot", "FOV: third person, on foot", "Width of the view behind the character on foot, in horizontal degrees at 16:9. Default is the title's own. Game build 1.0.2.1 only. The number is exact for the title's normal view; where its camera is wider or tighter, so is yours.", FovView::ThirdOnFoot),
    fov("fov_third_vehicle", "FOV: third person, vehicle", "Width of the view behind a vehicle you are in, in horizontal degrees at 16:9. Default is the title's own. Game build 1.0.2.1 only. The number is exact for the title's normal view; where its camera is wider or tighter, so is yours.", FovView::ThirdVehicle),
    fov("fov_first_on_foot", "FOV: first person, on foot", "Width of the first-person view on foot, in horizontal degrees at 16:9. Default is the title's own. Game build 1.0.2.1 only. The number is exact for the title's normal view; where its camera is wider or tighter, so is yours.", FovView::FirstOnFoot),
    fov("fov_first_vehicle", "FOV: first person, vehicle", "Width of the first-person view in a vehicle, in horizontal degrees at 16:9. Default is the title's own. Game build 1.0.2.1 only. The number is exact for the title's normal view; where its camera is wider or tighter, so is yours.", FovView::FirstVehicle),
    // 2026-12-18: save per-stick preferences in [picture], as in vodka 0.7.7.
    // All four take effect at the next physical pad poll without a restart.
    Setting {
        key: "left_stick_sensitivity",
        page: Page::Picture,
        label: "Left stick sensitivity",
        about: "Adjust movement and steering. Below 100%, even full travel gives less input.",
        target: Target::StickSensitivity(Stick::Left),
        choices: STICK_SCALES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "left_stick_curve",
        page: Page::Picture,
        label: "Left stick curve",
        about: STICK_CURVE_HELP,
        target: Target::StickCurve(Stick::Left),
        choices: STICK_CURVES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "right_stick_sensitivity",
        page: Page::Picture,
        label: "Right stick sensitivity",
        about: "Adjust camera speed. Below 100%, even full travel turns the camera more slowly.",
        target: Target::StickSensitivity(Stick::Right),
        choices: STICK_SCALES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "right_stick_curve",
        page: Page::Picture,
        label: "Right stick curve",
        about: STICK_CURVE_HELP,
        target: Target::StickCurve(Stick::Right),
        choices: STICK_CURVES,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "vignette",
        page: Page::Picture,
        label: "Vignette",
        about: "The darkened corners and edges of the picture, also when aiming or moving fast. Off removes them. Game build 1.0.2.1 only.",
        target: Target::Vignette,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "film_grain",
        page: Page::Picture,
        label: "Film grain",
        about: "Experimental: the noise the title lays over the picture. Off removes it. Not yet confirmed in game. Game build 1.0.2.1 only.",
        target: Target::FilmGrain,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "lens_flares",
        page: Page::Picture,
        label: "Lens flares",
        about: "Experimental: the flares bright lights and the sun leave on the lens. Off removes them. Not yet confirmed in game. Game build 1.0.2.1 only.",
        target: Target::LensFlares,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and c8f4ca2, after Darner
    // (TrustNo1), VIda, ZiZc3's VI-Patch and gamingwithhomie/larp PR #591: four more screen
    // effects, each kept unless asked, read once at the start (2026-12-10).
    Setting {
        key: "depth_of_field",
        page: Page::Picture,
        label: "Depth of field",
        about: "Experimental. Off: no depth-of-field blur, everything stays in focus.",
        target: Target::ScreenEffect(ScreenEffect::DepthOfField),
        choices: SWITCH,
        when: When::Start("the title's shaders are translated with it once, at start"),
        env: Some("CMAC_DEPTH_OF_FIELD"),
    },
    Setting {
        key: "aim_vignette",
        page: Page::Picture,
        label: "Aim and speed vignette",
        about: "Experimental, game build 1.0.2.1 only. Off: no dark vignette when aiming or moving fast; the exposure then stays as it is too.",
        target: Target::ScreenEffect(ScreenEffect::AimVignette),
        choices: SWITCH,
        when: When::Start("the title's code is patched for it once, before it runs"),
        env: Some("CMAC_AIM_VIGNETTE"),
    },
    Setting {
        key: "dark_edges",
        page: Page::Picture,
        label: "Dark screen edges",
        about: "Experimental, partial: if square blocks show, turn it back on. Off: the top, bottom and sides are not darkened.",
        target: Target::ScreenEffect(ScreenEffect::DarkEdges),
        choices: SWITCH,
        when: When::Start("the title's shaders are translated with it once, at start"),
        env: Some("CMAC_DARK_EDGES"),
    },
    Setting {
        key: "heat_haze",
        page: Page::Picture,
        label: "Heat haze",
        about: "Experimental. Off: skips the heat shimmer distortion while keeping the sky and atmosphere intact.",
        target: Target::ScreenEffect(ScreenEffect::HeatHaze),
        choices: SWITCH,
        when: When::Start("the title's shaders are translated with it once, at start"),
        env: Some("CMAC_HEAT_HAZE"),
    },
    Setting {
        key: "rain_fix",
        page: Page::Picture,
        label: "Restore rain",
        about: "Restore missing rain in wet weather during free roam. Missions and cutscenes keep their own weather.",
        target: Target::RainFix,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "perf_alerts",
        page: Page::Picture,
        label: "Performance alerts",
        about: "Auto warns about sustained memory pressure or shader compilation. Always shows the likely frame rate limit.",
        target: Target::PerfAlerts,
        choices: &[c("auto", 1.0), c("always", 2.0), c("off", 0.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "weather_fix",
        page: Page::Picture,
        label: "Weather fix",
        about: "Experimental: puts right the title's stuck weather: expired weather holds, weather locks that scripts leave behind, and the season of the story chapter reached. Weather still changes slowly, by the title's own schedule. Game build 1.0.2.1 only.",
        target: Target::WeatherFix,
        choices: SWITCH,
        when: When::Start("the hook is placed once, before the title starts"),
        env: Some("CMAC_WEATHER_FIX"),
    },
    // 2026-12-22. From LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later): its `LARP_WEATHER=varied` and the
    // strengths of its `LARP_WEATHER_VARIANCE`, whose own is high.
    Setting {
        key: "varied_weather",
        page: Page::Picture,
        label: "Varied weather",
        about: "More kinds of weather, more often: fair spells take turns with clouds, rain and storms. The value is how much it varies; High is the usual one. Missions keep their own weather, and a weather picked with a mod stays. The weather fix is left out while this is on. Game build 1.0.2.1 only.",
        target: Target::VariedWeather,
        choices: &[c("off", 0.0), c("low", 1.0), c("medium", 2.0), c("high", 3.0), c("extreme", 4.0)],
        when: When::Start("the hook is placed once, before the title starts"),
        env: Some("CMAC_VARIED_WEATHER"),
    },
    Setting {
        key: "graphics_preset",
        page: Page::Picture,
        label: "Graphics preset",
        // (High raises every quality level to high at least since 2026-12-12,
        // `HIGH_RAISES`: the to-do list's "graphics preset high but all
        // graphics stay on console style".)
        // (LARP More Better v0.8.1's five after them since 2026-12-22, by their names there:
        // `mudskipper_menu::lmb_presets` has what each sets, `cmac_hle` `settings/lmb_presets.rs`
        // puts it in and takes it back. The first four are as they were.)
        about: "The game's quality levels at once: Low and Medium lighter for the card, Console the game's own, High every level at high or above (ray-traced shadows aside). Each level stays changeable on its own after. The five More Better presets also set the upscaler, frame generation and Reflex; PS5 Pro and High-End PC turn on Ray Reconstruction and Beer RR. Choosing another preset brings back what was there before. Game build 1.0.2.1 only.",
        target: Target::GraphicsPreset,
        choices: &[
            c("low", 0.0),
            c("medium", 1.0),
            c("console", 2.0),
            c("high", 3.0),
            c("ps5_pro", 4.0),
            c("series_x", 5.0),
            c("series_s", 6.0),
            c("low_spec_8gb", 7.0),
            c("high_end_pc", 8.0),
        ],
        when: When::Now,
        env: Some("CMAC_GRAPHICS_PRESET"),
    },
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 225e47f, after larpcity/larp #2563: the
    // world's draw distance, crowds and traffic, live (2026-12-10).
    Setting {
        key: "draw_scale",
        page: Page::Picture,
        label: "Draw distance scale",
        about: "Scales object and grass detail distances, and below 100% raises small-object culling, to cut CPU draw calls. Fields set on their own keep their values.",
        target: Target::DrawScale,
        choices: DRAW_SCALE,
        when: When::Now,
        env: Some("CMAC_DRAW_SCALE"),
    },
    Setting {
        key: "crowd_density",
        page: Page::Picture,
        label: "Crowd density",
        about: "Scales ambient pedestrian and scenario spawn density (0% to 150%) to cut CPU AI and draw load. Game build 1.0.2.1 only.",
        target: Target::CrowdDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("CMAC_CROWD_DENSITY"),
    },
    Setting {
        key: "traffic_density",
        page: Page::Picture,
        label: "Traffic density",
        about: "Scales road and parked vehicle spawn density (0% to 150%) to cut CPU simulation and draw load. Game build 1.0.2.1 only.",
        target: Target::TrafficDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("CMAC_TRAFFIC_DENSITY"),
    },
    Setting {
        key: "scaling_mode",
        page: Page::Picture,
        label: "Render scale (title's)",
        about: "The title's own render size as a part of the output size; while DLSS or FSR upscales its size is used instead.",
        // advancedGraphics.scalingMode: frame_render_ratio_by_mode_q.
        target: field(0x594, Kind::I32),
        choices: &[
            c("1/1", 0.0),
            c("1/2", 1.0),
            c("2/3", 2.0),
            c("3/4", 3.0),
            c("4/5", 4.0),
            c("5/6", 5.0),
            c("7/8", 6.0),
            c("9/10", 7.0),
            c("11/12", 8.0),
            c("14/15", 9.0),
            c("29/30", 10.0),
        ],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "taa",
        page: Page::Picture,
        label: "Temporal anti-aliasing",
        about: "The title's temporal anti-aliasing: 0 turns it off, above 0 on. Under DLSS, FSR and DittoSR the title already runs its FidelityFX path instead of its own TAA2 pass, so leave it at default (the title's own value).",
        // graphics.taa: frame_settings_apply_sharpen_taa_fsr (> 0, == 1).
        target: field(0x4CC, Kind::I32),
        choices: &[c("0", 0.0), c("1", 1.0), c("2", 2.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur",
        page: Page::Picture,
        label: "Motion blur",
        about: "The title's motion blur.",
        // advancedGraphics.motionBlur: frame_settings_apply_motion_blur.
        target: field(0x56C, Kind::Bool),
        choices: SWITCH,
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur_limit",
        page: Page::Picture,
        label: "Motion blur limit",
        about: "Longest blur, the limit of the motion blur's length (the title's default is 16).",
        // advancedGraphics.motionBlurLimit: read every frame by
        // frame_settings_apply_motion_blur.
        target: field(0x570, Kind::F32),
        choices: &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "motion_blur_scale",
        page: Page::Picture,
        label: "Motion blur scale",
        about: "Strength of the motion blur, a factor on its length (the title's default is 1).",
        target: field(0x574, Kind::F32),
        choices: &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "gamma",
        page: Page::Picture,
        label: "Gamma",
        about: "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6).",
        // graphics.gamma: frame_render_settings_init_q at the renderer's
        // start, and frame_settings_listener_gamma_q, a listener of the
        // settings manager's, at every apply that changes it.
        target: field(0x490, Kind::U32),
        choices: &[
            c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("5", 5.0), c("6", 6.0), c("7", 7.0),
            c("8", 8.0), c("9", 9.0), c("10", 10.0), c("11", 11.0), c("12", 12.0), c("13", 13.0), c("14", 14.0),
            c("15", 15.0), c("16", 16.0), c("17", 17.0), c("18", 18.0), c("19", 19.0), c("20", 20.0), c("21", 21.0),
            c("22", 22.0), c("23", 23.0), c("24", 24.0), c("25", 25.0), c("26", 26.0), c("27", 27.0), c("28", 28.0),
            c("29", 29.0), c("30", 30.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "sync_interval",
        page: Page::Picture,
        label: "Sync interval",
        about: "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0.",
        // video.vSync: frame_settings_target_fps.
        target: field(0x664, Kind::U32),
        choices: &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)],
        when: When::Reset,
        env: None,
    },
    // This row, the preset's and the second sharpening's write fields no
    // reader was found for: named so (they were "Desired frame rate",
    // "Graphics quality preset", "Sharpening strength (adv.)"; master plan
    // UI-0, 2026-12-07).
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("ambient_lighting_quality", "Ambient lighting quality", "Quality of the sky's and bounced light over the world.", 0x494, Kind::I32, QUALITY, When::Now),
    untested("desired_fps", "Title frame-rate field (unused)", "A frame rate the title keeps beside the cap; no reader of it was found.", 0x49c, Kind::U32, &[c("30", 30.0), c("40", 40.0), c("60", 60.0)], When::Now),
    untested("directional_shadow_quality", "Sun shadow quality", "Quality of the sun's shadows.", 0x4a0, Kind::I32, QUALITY, When::Reset),
    untested("global_illumination_quality", "Global illumination quality", "Quality of the global illumination.", 0x4a8, Kind::I32, QUALITY, When::Reset),
    untested("graphics_quality_preset", "Title preset field (unused)", "The title's graphics preset number; no reader of it was found.", 0x4ac, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("hair_quality", "Hair quality", "Quality of hair.", 0x4b0, Kind::I32, QUALITY, When::Now),
    untested("lighting_quality", "Lighting quality", "Quality of the lighting.", 0x4b4, Kind::I32, QUALITY, When::Now),
    untested("local_shadow_quality", "Local shadow quality", "Quality of the shadows of local lights.", 0x4b8, Kind::I32, QUALITY, When::Reset),
    untested("mirror_quality", "Mirror quality", "Quality of mirror reflections.", 0x4bc, Kind::I32, QUALITY, When::Reset),
    untested("particle_quality", "Particle quality", "Quality of particles.", 0x4c0, Kind::I32, QUALITY, When::Now),
    untested("reflection_quality", "Reflection quality", "Quality of reflections.", 0x4c4, Kind::I32, QUALITY, When::Reset),
    untested("subsurface_scatter_quality", "Subsurface scattering", "Quality of subsurface scattering (skin and the like).", 0x4c8, Kind::I32, QUALITY, When::Reset),
    untested("tessellation", "Tessellation", "Tessellation level.", 0x4d0, Kind::I32, QUALITY, When::Now),
    untested("texture_quality", "Texture quality", "Texture quality; no reader of it was found.", 0x4d4, Kind::I32, QUALITY, When::Now),
    untested("volumetrics_quality", "Volumetrics quality", "Quality of volumetric effects (fog, light shafts).", 0x4d8, Kind::I32, QUALITY, When::Now),
    untested("water_quality", "Water quality", "Quality of water.", 0x4dc, Kind::I32, QUALITY, When::Now),
    untested("async_compute_enabled", "Asynchronous compute", "Lets the title run work on its asynchronous compute queue.", 0x4f0, Kind::Bool, SWITCH, When::Now),
    untested("alpha_transmission", "Light through thin surfaces", "Quality of light through thin surfaces (leaves, cloth).", 0x4f4, Kind::I32, QUALITY, When::Now),
    untested("bvh_quality", "Ray-tracing structure quality", "Quality of the ray-tracing structures.", 0x4f8, Kind::I32, QUALITY_BVH, When::Now),
    untested("damage_models_enabled", "Damage models", "Damage models of vehicles and objects.", 0x4fc, Kind::Bool, SWITCH, When::Now),
    untested("decal_quality", "Decal quality", "Quality of decals.", 0x500, Kind::I32, QUALITY, When::Now),
    untested("decoration_texture_shift", "Decoration texture shift", "Resolution of decoration textures, as a power-of-two shift down.", 0x504, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Reset),
    untested("deepsurface_quality", "Deep surface quality", "Quality of deep surfaces (snow, mud, sand that deforms).", 0x508, Kind::I32, QUALITY, When::Reset),
    untested("directional_screen_space_shadow_quality", "Sun screen-space shadows", "Quality of the sun's screen-space shadows.", 0x50c, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("fur_display_quality", "Fur display quality", "Quality of fur.", 0x514, Kind::I32, QUALITY, When::Now),
    untested("grass_lod", "Grass detail distance", "Distance scale of grass detail.", 0x518, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("hair_gpu_memory_budget", "Hair memory budget", "Memory budget of hair on the card.", 0x51c, Kind::I32, QUALITY, When::Now),
    untested("hair_simulation_quality", "Hair simulation quality", "Quality of the hair simulation.", 0x520, Kind::I32, QUALITY, When::Now),
    untested("object_detail_distance", "Object detail distance", "Distance scale of object detail.", 0x524, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_all", "Texture distance, all", "Texture detail distance scale, all textures.", 0x528, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_high_mat", "Texture distance, high mat.", "Texture detail distance scale, high-detail materials.", 0x52c, Kind::F32, &[c("0.0625", 0.0625), c("0.125", 0.125), c("0.1875", 0.1875), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("texture_distance_medium_mat", "Texture distance, medium mat.", "Texture detail distance scale, medium-detail materials.", 0x530, Kind::F32, &[c("0.125", 0.125), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("2", 2.0)], When::Now),
    untested("texture_distance_low_mat", "Texture distance, low mat.", "Texture detail distance scale, low-detail materials.", 0x534, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_buildings", "Texture distance, buildings", "Texture detail distance scale, buildings.", 0x538, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_objects", "Texture distance, objects", "Texture detail distance scale, objects.", 0x53c, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_hd_models", "Texture distance, HD models", "Texture detail distance scale, high-detail models.", 0x540, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_lone_hd", "Texture distance, lone HD", "Texture detail distance scale, high-detail models without a parent.", 0x544, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_distant", "Texture distance, distant", "Texture detail distance scale, distant models.", 0x548, Kind::F32, &[c("0.5", 0.5), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("texture_distance_far_1", "Texture distance, far 1", "Texture detail distance scale, far models, level 1.", 0x54c, Kind::F32, &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("16", 16.0)], When::Now),
    untested("texture_distance_far_2", "Texture distance, far 2", "Texture detail distance scale, far models, level 2.", 0x550, Kind::F32, &[c("2", 2.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("32", 32.0)], When::Now),
    untested("texture_distance_far_3", "Texture distance, far 3", "Texture detail distance scale, far models, level 3.", 0x554, Kind::F32, &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("64", 64.0)], When::Now),
    untested("texture_distance_far_4", "Texture distance, far 4", "Texture detail distance scale, far models, level 4.", 0x558, Kind::F32, &[c("8", 8.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("48", 48.0), c("64", 64.0), c("128", 128.0)], When::Now),
    untested("small_cull_threshold", "Small object cull size", "Size under which small objects are not drawn.", 0x55c, Kind::F32, &[c("0", 0.0), c("0.5", 0.5), c("1", 1.0), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_upgrades_a_frame", "Texture upgrades a frame", "Texture detail upgrades the streamer makes a frame at most.", 0x560, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("5", 5.0), c("10", 10.0), c("20", 20.0), c("40", 40.0)], When::Now),
    untested("texture_streaming_quality", "Texture streaming quality", "Quality of texture streaming.", 0x564, Kind::I32, QUALITY, When::Now),
    untested("lens_flares_screen_res_div_exponent", "Lens flare resolution shift", "Resolution of lens flares, as a power-of-two division of the screen.", 0x568, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)], When::Now),
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("particle_lighting_quality", "Particle lighting quality", "Quality of the lighting of particles.", 0x578, Kind::I32, QUALITY, When::Now),
    untested("people_texture_limit", "People texture limit", "Highest texture quality of people.", 0x57c, Kind::I32, QUALITY, When::Now),
    untested("people_props_texture_limit", "People props texture limit", "Highest texture quality of people's props.", 0x580, Kind::I32, QUALITY, When::Now),
    untested("pom_quality", "Parallax occlusion quality", "Quality of parallax occlusion mapping.", 0x584, Kind::I32, QUALITY, When::Now),
    untested("rt_directional_shadows", "Ray-traced sun shadows", "Ray-traced shadows of the sun.", 0x588, Kind::I32, QUALITY, When::Now),
    // Not When::Now: the title's set takes the field (it is not on the
    // title's restart list, so no frame reset is asked for), but the
    // picture keeps the old level until the renderer's resources are
    // made again. Seen on an RTX 5080: ultra set in the menu left the
    // shadows as they were, ultra from the start drew them blocky.
    // (Upstream #5260, ported 2026-12-10.)
    untested("rt_local_shadows", "Ray-traced local shadows", "Ray-traced shadows of local lights.", 0x58c, Kind::I32, QUALITY, When::Start("the title takes the value while it runs, but draws with it only once its renderer's resources are made again")),
    untested("rt_lod_light_shadows", "Ray-traced distant lights", "Ray-traced shadows of distant lights.", 0x590, Kind::Bool, SWITCH, When::Now),
    untested("rt_dynamic_shadows", "Ray-traced moving shadows", "Ray-traced shadows of moving objects.", 0x591, Kind::Bool, SWITCH, When::Now),
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("scattering_volume_quality", "Scattering volume quality", "Quality of the volumes light scatters in.", 0x598, Kind::I32, QUALITY, When::Now),
    untested("shadow_alpha_shadow_quality", "See-through shadow quality", "Quality of shadows of see-through surfaces.", 0x59c, Kind::I32, QUALITY, When::Now),
    // (At the next start since 2026-12-25: turned on while the title ran, it drew into a texture that it only makes as it starts, and
    // stopped. Yotikz v4.3, GPL-3.0-or-later, 743854c.)
    untested("shadow_alpha_tinted_shadows", "Tinted see-through shadows", "Tinted shadows of see-through surfaces.", 0x5a0, Kind::Bool, SWITCH, When::Start("the title makes the texture for them once, as it starts")),
    untested("shadow_grass_shadows", "Grass shadows", "Quality of grass shadows.", 0x5a4, Kind::I32, QUALITY, When::Now),
    untested("shadow_long_shadows", "Long shadows", "Long shadows.", 0x5a8, Kind::Bool, SWITCH, When::Now),
    untested("shadow_particle_shadows", "Particle shadows", "Shadows of particles.", 0x5a9, Kind::Bool, SWITCH, When::Now),
    untested("shadow_soft_shadows", "Soft shadows", "Soft shadows.", 0x5ac, Kind::I32, QUALITY, When::Reset),
    untested("sharpen_intensity", "Title sharpening field (unused)", "A second sharpening strength, of the advanced part; no reader of it was found.", 0x5b4, Kind::F32, &[c("0", 0.0), c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.25", 1.25), c("1.5", 1.5), c("2", 2.0)], When::Now),
    untested("ssro_sample_count", "Screen-space samples", "Samples of the screen-space reflection and occlusion.", 0x5b8, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)], When::Now),
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("terrain_quality", "Terrain quality", "Quality of the terrain.", 0x5bc, Kind::I32, QUALITY, When::Now),
    untested("terrain_shadow_quality", "Terrain shadow quality", "Quality of the terrain's shadows.", 0x5c0, Kind::I32, QUALITY, When::Now),
    untested("transfer_queues_enabled", "Transfer queues", "Lets the title use its transfer queues.", 0x5c4, Kind::Bool, SWITCH, When::Now),
    untested("tree_quality", "Tree quality", "Quality of trees.", 0x5c8, Kind::I32, QUALITY, When::Now),
    untested("tree_tessellation_enabled", "Tree tessellation", "Tessellation of trees.", 0x5cc, Kind::Bool, SWITCH, When::Now),
    untested("imposter_quality", "Imposter quality", "Quality of imposters (flat stand-ins for distant objects).", 0x5d0, Kind::I32, QUALITY, When::Now),
    untested("vehicle_lod_bias", "Vehicle detail bias", "Detail bias of vehicles.", 0x5d4, Kind::F32, &[c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("vehicle_texture_limit", "Vehicle texture limit", "Highest texture quality of vehicles.", 0x5d8, Kind::I32, QUALITY, When::Now),
    untested("vehicle_hd_count", "High-detail vehicles", "Vehicles in high detail at once.", 0x5dc, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0)], When::Now),
    untested("volumetrics_lighting_quality", "Volumetric lighting quality", "Quality of the lighting of volumetric effects.", 0x5e0, Kind::I32, QUALITY, When::Reset),
    untested("volumetrics_raymarch_resolution_unclamped", "Volumetric full resolution", "Ray marching of volumetric effects at an unclamped resolution.", 0x5e8, Kind::Bool, SWITCH, When::Reset),
    untested("water_lighting_quality", "Water lighting quality", "Quality of the lighting of water.", 0x5ec, Kind::I32, QUALITY, When::Reset),
    untested("water_reflection_res_x", "Water reflection width", "Width of the water reflection.", 0x5f0, Kind::I32, &[c("256", 256.0), c("512", 512.0), c("1024", 1024.0), c("2048", 2048.0)], When::Now),
    untested("water_reflection_res_y", "Water reflection height", "Height of the water reflection.", 0x5f4, Kind::I32, &[c("128", 128.0), c("256", 256.0), c("512", 512.0), c("1024", 1024.0)], When::Now),
    untested("water_reflection_ssr", "Water screen-space reflection", "Screen-space reflections on water.", 0x5f8, Kind::Bool, SWITCH, When::Now),
    // From Mudskipper's levels (the shared field table, 2026-12-07, plan UI-6).
    untested("water_reflection_quality", "Water reflection quality", "Quality of reflections on water.", 0x5fc, Kind::I32, QUALITY, When::Now),
    untested("water_refraction_quality", "Water refraction quality", "Quality of what is seen through water.", 0x600, Kind::I32, QUALITY, When::Now),
    untested("water_simulation_quality", "Water simulation quality", "Quality of the water simulation.", 0x604, Kind::I32, QUALITY, When::Reset),
    untested("water_surface_wave_sim_quality", "Water wave simulation", "Quality of the water surface wave simulation.", 0x608, Kind::I32, QUALITY, When::Now),
    untested("water_tessellation_quality", "Water tessellation", "Tessellation of water.", 0x60c, Kind::I32, QUALITY, When::Now),
    untested("weapon_texture_limit", "Weapon texture limit", "Highest texture quality of weapons.", 0x610, Kind::I32, QUALITY, When::Now),
    untested("world_height_shadow_quality", "Height-map shadow quality", "Quality of the world height-map shadows.", 0x614, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("map_msaa", "Map multisampling", "Multisampling of the map.", 0x618, Kind::Bool, SWITCH, When::Now),
    untested("vrs_enabled", "Variable-rate shading", "Variable-rate shading.", 0x619, Kind::Bool, SWITCH, When::Now),
    untested("timecycle_quality", "Time-of-day quality", "Quality of the time-of-day effects.", 0x61c, Kind::I32, QUALITY, When::Now),
    untested("texture_level_bias", "Texture level bias", "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", 0x620, Kind::F32, &[c("-2", -2.0), c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every level a preset sets is a quality field of the table, at
    /// Mudskipper's offset of the same member plus 0x450, and one of its
    /// choices.
    #[test]
    fn the_presets_name_quality_fields_at_mudskippers_offsets() {
        const MUDSKIPPER: [usize; 10] = [0x50, 0x68, 0x6c, 0x80, 0x84, 0x88, 0x8c, 0xb0, 0x19c, 0x1b4];
        for (key, mud) in PRESET_KEYS.iter().zip(MUDSKIPPER) {
            let s = SETTINGS.iter().find(|s| s.key == *key).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(s.target, field(mud + 0x450, Kind::I32), "{key}");
            assert_eq!(s.choices, QUALITY, "{key}");
        }
        for preset in GRAPHICS_PRESETS {
            assert!(preset.iter().flatten().all(|l| QUALITY.iter().any(|c| c.value == f64::from(*l))));
        }
        // LARP More Better's five follow these four (2026-12-22), by the shared table's
        // names and numbers.
        let p = SETTINGS.iter().find(|s| s.key == "graphics_preset").unwrap();
        let (own, theirs) = p.choices.split_at(GRAPHICS_PRESETS.len());
        assert_eq!(own.iter().map(|c| c.text).collect::<Vec<_>>(), ["low", "medium", "console", "high"]);
        assert_eq!(theirs.iter().map(|c| c.text).collect::<Vec<_>>(), mudskipper_menu::lmb_presets::ALL.map(|p| p.key));
        assert!(p.choices.iter().enumerate().all(|(n, c)| c.value == n as f64));
        assert_eq!(mudskipper_menu::lmb_presets::FIRST, GRAPHICS_PRESETS.len());
    }

    /// Everything LARP More Better's presets set in `settings.ini` is a row of
    /// the table with a value it offers (2026-12-22): the levels fields of the
    /// title, each once, the rest the layer's own rows and the Picture page's.
    #[test]
    fn more_betters_presets_name_rows_and_values_of_the_table() {
        let row = |key: &str| SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{key} is no row"));
        for p in mudskipper_menu::lmb_presets::ALL {
            let mut seen = Vec::new();
            for (key, value) in p.all_levels() {
                let s = row(key);
                assert_eq!(s.page, Page::Untested, "{key}");
                assert!(s.choices.iter().any(|c| c.text == value), "{}: {key} = {value}", p.key);
                assert!(!seen.contains(&key), "{}: {key} twice", p.key);
                seen.push(key);
            }
            for dlss in [true, false] {
                for (key, value) in p.options(dlss) {
                    let s = row(key);
                    assert_eq!(s.page, Page::Picture, "{key}");
                    assert!(value == "default" || s.choices.iter().any(|c| c.text == value), "{}: {key} = {value}", p.key);
                }
            }
        }
    }

    /// Only Low, chosen by the player, lowers the textures: Medium (the
    /// launcher's default), Console and High leave them at the title's own
    /// or raise them (2026-12-08: a friend's RTX 3060 Ti showed flat
    /// textures; the user, "make sure this will never happen again").
    #[test]
    fn no_preset_but_low_lowers_the_textures() {
        let at = PRESET_KEYS.iter().position(|k| *k == "texture_quality").expect("texture_quality is a preset key");
        for (n, preset) in GRAPHICS_PRESETS.iter().enumerate().skip(1) {
            assert!(preset[at].is_none_or(|l| l >= 2), "preset {n} lowers the textures to {:?}", preset[at]);
        }
    }

    /// The shared field table (`mudskipper_menu::fields`, plan UI-6,
    /// 2026-12-07): each of its fields is a row here at its offset plus
    /// 0x450, of its kind and with its values, and each field row here is
    /// one of it.
    #[test]
    fn the_fields_are_the_shared_table() {
        use mudskipper_menu::fields::{self, FIELDS, CMAC_BLOCK};
        let kind = |k: fields::Kind| match k {
            fields::Kind::Bool => Kind::Bool,
            fields::Kind::U32 => Kind::U32,
            fields::Kind::I32 => Kind::I32,
            fields::Kind::F32 => Kind::F32,
        };
        for f in FIELDS {
            // Upstream renamed some keys (`RENAMED_KEYS`, read under either
            // name); the shared table keeps the old ones (R5-3 merge, 2026-12-07).
            let key = renamed_key(f.key).unwrap_or(f.key);
            let s = SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{}", f.key));
            assert_eq!(s.target, field(f.offset + CMAC_BLOCK, kind(f.kind)), "{}", f.key);
            let ours: Vec<(&str, f64)> = s.choices.iter().map(|c| (c.text, c.value)).collect();
            // One value of this engine's alone: the ray-tracing structures' "ultra+"
            // (LARP More Better v0.8.1, 2026-12-22).
            let shared = if f.key == "bvh_quality" {
                assert_eq!(ours.last(), Some(&("ultra+", 4.0)));
                &ours[..ours.len() - 1]
            } else {
                &ours[..]
            };
            assert_eq!(shared, f.choices, "{}", f.key);
        }
        // Each untested field row is one of the table; the table's other
        // rows are the Picture page's motion blur (2026-12-18).
        let picture = ["motion_blur", "motion_blur_limit", "motion_blur_scale"];
        let untested = SETTINGS.iter().filter(|s| s.page == Page::Untested).count();
        assert_eq!(untested + picture.len(), FIELDS.len());
        for key in picture {
            assert_eq!(SETTINGS.iter().find(|s| s.key == key).map(|s| s.page), Some(Page::Picture), "{key}");
        }
    }
}

#[cfg(test)]
mod picture_effect_tests {
    use super::{Kind, SETTINGS, Setting, Target, When};

    fn option(key: &str) -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{key} is no option"))
    }

    // 2026-12-18: protect live pad controls against a changed default or binding.
    #[test]
    fn stick_controls_start_neutral_and_remain_independent() {
        use super::{STICK_CURVES, STICK_SCALES, Stick};

        for (key, target, choices, default) in [
            ("left_stick_sensitivity", Target::StickSensitivity(Stick::Left), STICK_SCALES, "100%"),
            ("left_stick_curve", Target::StickCurve(Stick::Left), STICK_CURVES, "linear"),
            ("right_stick_sensitivity", Target::StickSensitivity(Stick::Right), STICK_SCALES, "100%"),
            ("right_stick_curve", Target::StickCurve(Stick::Right), STICK_CURVES, "linear"),
        ] {
            let s = option(key);
            assert_eq!(s.target, target);
            assert_eq!(s.target.layer_default(), Some(default));
            assert!(!s.target.in_block());
            assert!(s.env.is_none() && matches!(s.when, When::Now));
            assert!(s.choices.iter().map(|c| (c.text, c.value)).eq(choices.iter().map(|c| (c.text, c.value))));
        }
    }

    #[test]
    fn the_screen_effects_are_switches_of_the_menu_and_the_file_with_no_variable() {
        for (key, target) in
            [("vignette", Target::Vignette), ("film_grain", Target::FilmGrain), ("lens_flares", Target::LensFlares)]
        {
            let s = option(key);
            assert_eq!(s.target, target);
            // F10 and settings.ini only: no variable for a look of the title's.
            assert_eq!(s.env, None);
            assert_eq!(s.when, When::Now);
            assert_eq!(s.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(), [("off", 0.0), ("on", 1.0)]);
            // Left at default, the effect is as the title draws it.
            assert_eq!(target.layer_default(), Some("on"));
            assert!(!target.in_block());
        }
    }

    /// vodka's screen effects (skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1 and c8f4ca2;
    /// 2026-12-10): switches with a variable each, kept by default, read at the start.
    #[test]
    fn vodkas_screen_effects_are_switches_read_at_start_with_a_variable() {
        use super::ScreenEffect;
        for (key, effect, var) in [
            ("depth_of_field", ScreenEffect::DepthOfField, "CMAC_DEPTH_OF_FIELD"),
            ("aim_vignette", ScreenEffect::AimVignette, "CMAC_AIM_VIGNETTE"),
            ("dark_edges", ScreenEffect::DarkEdges, "CMAC_DARK_EDGES"),
            ("heat_haze", ScreenEffect::HeatHaze, "CMAC_HEAT_HAZE"),
        ] {
            let s = option(key);
            assert_eq!(s.target, Target::ScreenEffect(effect), "{key}");
            assert_eq!(s.env, Some(var), "{key}");
            assert!(matches!(s.when, When::Start(_)), "{key}");
            assert_eq!(s.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(), [("off", 0.0), ("on", 1.0)]);
            assert_eq!(s.target.layer_default(), Some("on"));
            assert!(!s.target.in_block());
        }
    }

    /// vodka's world sliders (225e47f, 2026-12-10): live, 100% by default; only
    /// the draw distance writes the block.
    #[test]
    fn the_world_sliders_are_live_and_at_the_titles_own_by_default() {
        for (key, target, var, least, most) in [
            ("draw_scale", Target::DrawScale, "CMAC_DRAW_SCALE", 0.2, 1.5),
            ("crowd_density", Target::CrowdDensity, "CMAC_CROWD_DENSITY", 0.0, 1.5),
            ("traffic_density", Target::TrafficDensity, "CMAC_TRAFFIC_DENSITY", 0.0, 1.5),
        ] {
            let s = option(key);
            assert_eq!(s.target, target);
            assert_eq!(s.env, Some(var));
            assert_eq!(s.when, When::Now);
            assert_eq!(s.target.layer_default(), Some("100%"));
            assert_eq!(s.target.in_block(), target == Target::DrawScale);
            assert_eq!(s.choices.first().map(|c| c.value), Some(least));
            assert_eq!(s.choices.last().map(|c| c.value), Some(most));
            assert!(s.choices.iter().any(|c| c.text == "100%" && c.value == 1.0));
        }
    }

    /// The 20 FPS cap (vodka 968eb93, issue #144; 2026-12-10) is the lowest choice.
    #[test]
    fn the_frame_rate_cap_offers_twenty() {
        let s = option("frame_rate");
        assert_eq!(s.choices.first().map(|c| (c.text, c.value)), Some(("20", 20.0)));
    }

    #[test]
    fn motion_blur_is_the_titles_own_field_and_has_no_variable() {
        let s = option("motion_blur");
        assert_eq!(s.target, Target::Field { at: 0x56C, kind: Kind::Bool });
        assert_eq!(s.env, None);
        // A field's default is the title's value.
        assert_eq!(s.target.layer_default(), None);
    }

    /// DLSS 5's eight controls (vodka 10616aa, 2026-12-22): live rows of the
    /// picture page with no variable, each default one of its own choices.
    #[test]
    fn neural_rendering_controls_are_live_picture_settings_with_no_environment_lock() {
        use super::Page;
        for (key, default) in [
            ("neural_rendering_passes", "1x"),
            ("neural_rendering_style", "natural"),
            ("neural_rendering_strength", "100%"),
            ("neural_rendering_detail", "100%"),
            ("neural_rendering_local_tone", "0%"),
            ("neural_rendering_skin_detail", "auto"),
            ("neural_rendering_auto_mask", "on"),
            ("neural_rendering_preset", "auto"),
        ] {
            let s = option(key);
            assert_eq!((s.page, s.when, s.env), (Page::Picture, When::Now, None), "{key}");
            assert_eq!(s.target.layer_default(), Some(default), "{key}");
            assert!(s.choices.iter().any(|c| c.text == default), "{key}");
            assert!(!s.target.in_block(), "{key}");
        }
    }
}

#[cfg(test)]
mod weather_fix_tests {
    use super::{SETTINGS, Target, When};

    #[test]
    fn the_weather_fix_is_a_switch_of_the_menu_the_file_and_its_variable_read_at_start() {
        let s = SETTINGS.iter().find(|s| s.key == "weather_fix").expect("weather_fix is no option");
        assert_eq!((s.target, s.env), (Target::WeatherFix, Some("CMAC_WEATHER_FIX")));
        assert_eq!(s.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(), [("off", 0.0), ("on", 1.0)]);
        // The hook is placed before the title runs, or not at all.
        assert!(matches!(s.when, When::Start(_)));
        // The layer's own: nothing of it goes into the title's settings block.
        assert!(!s.target.in_block());
        assert!(s.target.layer_default().is_some());
    }
}

#[cfg(test)]
mod when_tests {
    use super::{SETTINGS, When};

    #[test]
    fn ray_traced_local_shadows_do_not_claim_to_take_effect_at_once() {
        // A change made in the menu did not reach the picture until a
        // restart (or another row's frame reset), so the menu must not
        // say "at once" for it.
        let s = SETTINGS.iter().find(|s| s.key == "rt_local_shadows").expect("the option is there");
        assert!(matches!(s.when, When::Start(_)), "{:?}", s.when);
    }

    /// Turned on while the title runs they stop it: their texture is made as it starts.
    #[test]
    fn tinted_shadows_wait_for_the_next_start() {
        let s = SETTINGS.iter().find(|s| s.key == "shadow_alpha_tinted_shadows").expect("the option is there");
        assert!(matches!(s.when, When::Start(_)), "{:?}", s.when);
    }
}

#[cfg(test)]
mod renamed_tests {
    use super::{RENAMED_KEYS, SETTINGS, renamed_key};

    #[test]
    fn a_renamed_key_leads_to_an_option_and_its_old_key_is_no_option() {
        for &(old, new) in RENAMED_KEYS {
            assert!(SETTINGS.iter().any(|s| s.key == new), "{new} is no option");
            assert!(SETTINGS.iter().all(|s| s.key != old), "{old} is still an option");
            assert_eq!(renamed_key(old), Some(new));
        }
        assert_eq!(renamed_key("texture_distance_all"), None);
    }

    #[test]
    fn a_texture_distance_key_spells_its_label() {
        // "Texture distance, high mat." is texture_distance_high_mat.
        for s in SETTINGS.iter().filter(|s| s.label.starts_with("Texture distance, ")) {
            let tail: String = s.label["Texture distance, ".len()..]
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                .collect();
            let tail = tail.trim_matches('_');
            assert_eq!(s.key, format!("texture_distance_{tail}"), "{}", s.label);
        }
    }

    #[test]
    fn quality_settings_name_title_only_custom_and_special() {
        let volumetrics = SETTINGS.iter().find(|s| s.key == "volumetrics_quality").unwrap();
        let water = SETTINGS.iter().find(|s| s.key == "water_quality").unwrap();
        for s in [volumetrics, water] {
            assert_eq!(s.title_only_choice(3.0), None);
            assert_eq!(s.title_only_choice(4.0), Some("custom"));
            assert_eq!(s.title_only_choice(5.0), Some("special"));
            assert_eq!(s.title_only_choice(6.0), None);
        }
        // Numeric settings that also take 4 or 5 must not be mislabelled.
        for key in ["ssro_sample_count", "gamma", "motion_blur_limit", "sync_interval", "vehicle_hd_count"] {
            let s = SETTINGS.iter().find(|s| s.key == key).unwrap();
            assert_eq!(s.title_only_choice(4.0), None, "{key}");
            assert_eq!(s.title_only_choice(5.0), None, "{key}");
        }
    }
}

#[cfg(test)]
mod locale_tests {
    use super::SETTINGS;

    #[test]
    fn every_option_has_label_and_about_messages_in_the_catalogues() {
        // The menu reads `setting.{key}.label` / `.about` from the
        // catalogues and falls back to the definition's English strings
        // when a key is absent, so a missing key shows English in every
        // locale instead of failing anywhere. The catalogue tests in
        // `cmac-core` only compare the catalogues with each other, so a
        // key missing from all of them slips through. No test in this
        // crate switches the display language, so `lookup` here reads
        // the default (English) catalogue, which every other catalogue
        // must match key for key.
        for s in SETTINGS {
            for suffix in ["label", "about"] {
                let key = format!("setting.{}.{suffix}", s.key);
                assert!(
                    cmac_core::i18n::lookup(&key).is_some(),
                    "{key} is missing from the English catalogue"
                );
            }
        }
    }
}
