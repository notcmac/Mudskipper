//! The layer's settings for the title (`cmac_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`cmac_game::settings::When::Reset`).

// Beer RR's boot gate and the graphics presets.
pub mod beer_rr;
mod extra;
mod file;
// The four rows of "New engine features", each a group of new switches (2026-12-22).
pub mod groups;
mod lmb_presets;
mod look;
mod menu;
pub mod output_fit;
mod perftab;
pub mod recommend;
mod share;
// The F1 menu's animated painter, this engine's own (2026-12-22).
mod sheet;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use cmac_game::hooks::SettingsManager;
use cmac_game::settings::{BLOCK_SIZE, Kind, SETTINGS, ScreenEffect, Setting, Target, When, size, size_of};

pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, TOGGLE, UP, from_pad,
    input_with_state, is_open,
};
pub(crate) use menu::reshow;
// An achievement unlocked just now: its pop-up (2026-12-22).
pub(crate) use sheet::awards::announce as achievement_news;
// What the menu has not written yet, written as the game ends (2026-12-22).
pub(crate) use menu::save_at_exit;
// Clicks and the wheel on the open F1 menu, from the window's hook (2026-12-09).
pub(crate) use menu::{menu_click, menu_wheel};
pub(crate) use sheet::pointed;
#[cfg(test)]
pub(crate) use menu::{SWALLOW_MAX, Swallow};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
    /// A value typed in the menu over the option's choices: the frame-rate
    /// cap's "Custom frame-rate cap" row (2026-12-12;
    /// `menu::set_typed_cap`), kept in the menu's own file. `None`
    /// for every other option and while it is off.
    typed: Option<f64>,
}

impl Opt {
    /// The number this run writes, if any: the variable's, else a typed one
    /// ([`Opt::typed`], 2026-12-12), else the choice's.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or(self.typed)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        match self.def.when {
            _ if matches!(self.def.target, Target::HudPlacement | Target::HudScale)
                && cmac_gpu::hud_layout::virtual_hud() =>
            {
                if cmac_gpu::hud_layout::live() {
                    When::Reset
                } else {
                    When::Start("the experimental HUD frame reset is unavailable")
                }
            }
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if matches!(self.def.target, Target::Upscaler | Target::UpscalerScale) && !cmac_gpu::dlss::live() => {
                When::Start("neither DLSS nor FSR is there, or no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None if taa_skipped(self.def.key) => "default (0)".to_owned(),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// Display text for the F10 overlay menu (localised, unlike [`Self::text`]).
    fn display_text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => display_choice(self.def.target, self.def.choices[i].text),
            None if let Some(ours) = self.def.target.layer_default() => {
                let default_word = cmac_core::i18n::text("menu.value.default");
                let ours_label = match self.def.target {
                    // (An AMD card's own frame generation is GDFG: no DLSS there, FSR's on no card.)
                    Target::FrameGenerator if menu::Card::now().amd => display_choice(self.def.target, "gdfg"),
                    Target::Upscaler | Target::FrameGenerator => {
                        cmac_core::i18n::text("menu.default.dlss_or_fsr").to_owned()
                    }
                    // (Its default is no level with a name of its own: "Default" alone.)
                    Target::TextureDetail => return default_word.to_owned(),
                    _ => display_choice(self.def.target, ours),
                };
                format!("{default_word} ({ours_label})")
            }
            None if taa_skipped(self.def.key) => format!("{} (0)", cmac_core::i18n::text("menu.value.default")),
            None => {
                let title_word = cmac_core::i18n::text("menu.value.title");
                match self.title {
                    Some(v) => {
                        let shown = display_choice(self.def.target, &self.number(v));
                        format!("{title_word} ({shown})")
                    }
                    None => title_word.to_owned(),
                }
            }
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Some(text) = self.def.title_only_choice(v) {
            return text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// The title's settings manager update's condition was hooked: a change
/// made while the title runs takes effect at once, and [`asking`] runs
/// every frame (the LOD scale's hold rides on it).
static LIVE: AtomicBool = AtomicBool::new(false);
/// The title's settings apply was hooked ([`applied`]).
static APPLIED: AtomicBool = AtomicBool::new(false);
/// The key of the option whose value the world LOD scale is held at
/// ([`lod_scale_once`]): `object_detail_distance`, `lod_scale` before #2309
/// renamed it (the file's old key is read as this one,
/// `cmac_game::settings`).
const LOD_KEY: &str = "object_detail_distance";
/// The world LOD scale the [`LOD_KEY`] option asked for, as f32 bits (`0` =
/// nothing asked): the title's LOD start-up stores 1.0 over it and a
/// subsystem init 0.0, and its per-frame consumer divides by it, so
/// [`lod_scale_once`] puts the asked value back. Set at each of the title's
/// applies ([`applying`]) and when a live change is handed over
/// ([`asking`]), which the title's set may take as no change (no apply
/// follows then).
static LOD_WANT: AtomicU32 = AtomicU32::new(0);
/// Where the title keeps that scale in the image (the table's global; `0`
/// until `apps/cmac` `hooks.rs` `lod_scale` installed it).
static LOD_SCALE_AT: AtomicUsize = AtomicUsize::new(0);
/// Corrections said so far, to the log's sixteen lines a run.
static LOD_SAID: AtomicU8 = AtomicU8::new(0);
/// Whether the F10 settings menu overlay is currently open (lock-free read).
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
/// [`load`] found no settings file and wrote one: the first start of a new
/// install ([`recommend::offer`] asks then).
static FRESH: AtomicBool = AtomicBool::new(false);

pub(super) fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

pub(super) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn set_menu_open_for_test(open: bool) {
    set_menu_open(open);
}

/// The settings of this run, locked.
///
/// For test authors: a test that installs or changes [`STATE`] (through this,
/// or through [`applying`], [`asking`] or the menu's input), or reads or writes
/// [`LOD_WANT`], [`LOD_SCALE_AT`] or [`QUEUED`], must hold `test_globals()`
/// for its whole run. The harness runs tests on parallel threads, and this
/// lock alone does not keep another test's state from replacing its own.
fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held by every test that installs [`STATE`] or reads or writes the LOD
/// hold's globals ([`LOD_WANT`], [`LOD_SCALE_AT`], [`QUEUED`]): the test
/// harness runs tests on parallel threads, and these are the process's. Beer
/// RR's tests are held off too (`crate::rrtitle::title_guard::serial`, always
/// taken second): what they arm holds the reflections' level here
/// ([`raw_reflections_held`]).
#[cfg(test)]
pub(crate) fn test_globals() -> (std::sync::MutexGuard<'static, ()>, std::sync::MutexGuard<'static, ()>) {
    static HELD: Mutex<()> = Mutex::new(());
    (HELD.lock().unwrap_or_else(|e| e.into_inner()), crate::rrtitle::title_guard::serial())
}

fn output_size_alias(text: &str) -> &str {
    let t = text.trim();
    if t.eq_ignore_ascii_case("4k") || t.eq_ignore_ascii_case("2160p") {
        "3840x2160"
    } else if t.eq_ignore_ascii_case("1440p") {
        "2560x1440"
    } else if t.eq_ignore_ascii_case("1080p") {
        "1920x1080"
    } else if t.eq_ignore_ascii_case("936p") {
        "1664x936"
    } else if t.eq_ignore_ascii_case("720p") {
        "1280x720"
    } else {
        t
    }
}

/// One of the title's sizes as a number, from its text (`2560x1440`) or
/// shorthand (`1440p`); `None` if it is neither. (Upstream #3401, turnip,
/// ac7a3986; 2026-12-11, round 3 upstream sync.)
fn output_size_value(s: &Setting, text: &str) -> Option<f64> {
    let key = output_size_alias(text);
    s.choices
        .iter()
        .find(|c| c.text.eq_ignore_ascii_case(key))
        .map(|c| c.value)
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    let lookup = if matches!(s.target, Target::OutputSize { .. }) {
        output_size_alias(value)
    } else {
        value
    };
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(lookup))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    // (A number is levels down: "-1" would read as one down and be one up.)
    if s.target == Target::TextureDetail && n < 0.0 {
        return None;
    }
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// The picks the graphics preset of value `preset` (an index of
/// `cmac_game::settings::GRAPHICS_PRESETS`) gives the levels it covers:
/// each option's index in `opts` and its pick (`None`: the title's own).
fn preset_picks(opts: &[Opt], preset: f64) -> Vec<(usize, Pick)> {
    use cmac_game::settings::{GRAPHICS_PRESETS, HIGH_PRESET, HIGH_RAISES, PRESET_KEYS, RAISED_TO};
    // Presets have a table of their own.
    if let Some(theirs) = lmb_presets::levels(opts, preset) {
        return theirs;
    }
    let Some(levels) = GRAPHICS_PRESETS.get(preset as usize) else {
        return Vec::new();
    };
    let covered = PRESET_KEYS.iter().zip(levels).filter_map(|(key, level)| {
        let o = opts.iter().position(|o| o.def.key == *key)?;
        let pick = match level {
            None => None,
            Some(l) => Some(opts[o].def.choices.iter().position(|c| c.value == f64::from(*l))?),
        };
        Some((o, pick))
    });
    // High raises the rest of the levels to high where the title has them
    // lower; every other preset gives them the title's own (2026-12-12: with
    // the preset on high they stayed at the console's; `HIGH_RAISES`).
    let high = preset as usize == HIGH_PRESET;
    let raised = HIGH_RAISES.iter().filter_map(move |key| {
        let o = opts.iter().position(|o| o.def.key == *key)?;
        let below = opts[o].title.is_none_or(|own| own < f64::from(RAISED_TO));
        let pick = if high && below { Some(opts[o].def.choices.iter().position(|c| c.value == f64::from(RAISED_TO))?) } else { None };
        Some((o, pick))
    });
    covered.chain(raised).collect()
}

/// `CMAC_RESOLUTION=<w>x<h>` of a size outside the title's five, where
/// `CMAC_RESOLUTION_ANY=1` asks for one (off by default: untried in game).
/// The UI pool is sized for it as for the listed ones
/// (`apps/cmac` `ui_pool_for_resolution`), but the title matches its
/// display mode against its own list of five, and Mudskipper's one try of
/// another size (3200x1800, 2026-12-01) left the picture black: hence the
/// switch. Both sides even, 1280x720 to 7680x4320.
fn any_size(text: &str) -> Option<f64> {
    if std::env::var_os("CMAC_RESOLUTION_ANY").is_none_or(|v| v != "1") {
        return None;
    }
    parse_any_size(text)
}

fn parse_any_size(text: &str) -> Option<f64> {
    let (w, h) = text.trim().split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
    let fits = (1280..=7680).contains(&w) && (720..=4320).contains(&h) && w % 2 == 0 && h % 2 == 0;
    if !fits {
        tracing::warn!("settings: CMAC_RESOLUTION={w}x{h}: CMAC_RESOLUTION_ANY takes even sizes from 1280x720 to 7680x4320");
        return None;
    }
    tracing::warn!("settings: CMAC_RESOLUTION={w}x{h}, a size outside the game's own five (CMAC_RESOLUTION_ANY, untried)");
    Some(size(w, h))
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = s.env?;
    env_with(s, var, &|name| std::env::var(name).ok())
}

/// [`env`] with the variable's text taken by `lookup` (a closure, so a test
/// can inject it and no process-global variable is set).
///
/// 2026-12-11 (round 3 upstream sync): upstream #3401 (turnip, ac7a3986): of
/// the output size's three variables the first that is set and names a size
/// counts; a blank one is unset, and an invalid one is warned about under its
/// own name and passed over, so a valid `CMAC_RESOLUTION` still counts. A
/// size is one of the title's or, with `CMAC_RESOLUTION_ANY=1`, this tree's
/// [`any_size`].
fn env_with(
    s: &Setting,
    var: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, f64)> {
    let text = if matches!(s.target, Target::OutputSize { .. }) {
        for name in ["CMAC_NATIVE_OUTPUT", "CMAC_NATIVE_SIZE", var] {
            let Some(raw) = lookup(name) else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(value) = output_size_value(s, trimmed).or_else(|| any_size(trimmed)) {
                return Some((trimmed.to_owned(), value));
            }
            // (Upstream's line lists the values too, by the release line's
            // `env_values`, which this tree has not taken; its own wording.)
            tracing::warn!("settings: {name}={trimmed} is not a value this option takes, not used");
        }
        return None;
    } else {
        lookup(var)?
    };
    let value = match s.target {
        // One of the option's own values, by its text (as `settings.ini`
        // takes it), or a part of the output's size.
        Target::UpscalerScale => {
            let t = text.trim();
            s.choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value)
                .or_else(|| t.parse::<f64>().ok().filter(|v| (0.33..=1.0).contains(v)))
        }
        // DLSS 5's rows: one of their own values, by its text.
        Target::NeuralRendering
        | Target::NeuralRenderingScale
        | Target::NeuralRenderingPasses
        | Target::NeuralRenderingStyle
        | Target::NeuralRenderingStrength
        | Target::NeuralRenderingDetail
        | Target::NeuralRenderingLocalTone
        | Target::NeuralRenderingSkinDetail
        | Target::NeuralRenderingAutoMask
        | Target::NeuralRenderingPreset => {
            let t = text.trim();
            s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value)
        }
        // The frame-rate cap's "uncapped" (or 0): the title's "no limit".
        Target::Field { .. } if s.key == "frame_rate" && (text.trim() == "0" || text.trim().eq_ignore_ascii_case("uncapped")) => {
            Some(0.0)
        }
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|r| (1..=1000).contains(r))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // (`off` or `0`) also leaves the title's upscaler unhooked
        // (`cmac_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            "3" => Some(3.0),
            "4" if s.target == Target::FrameGenerator => Some(4.0),
            // Mud-Vision (2026-12-29, AMD only): GDFG's generator in its mode; the mode itself is
            // asked for at the start ([`ask_mud_vision`]). On another card the word is no value,
            // as before it (it must not put GDFG in DLSS-G's place on an NVIDIA card).
            t if s.target == Target::FrameGenerator && t.eq_ignore_ascii_case(MUD_VISION) => {
                mud_vision_value(s, cmac_gpu::amd_speed::amd)
            }
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        Target::Exposure => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (-2.0..=2.0).contains(v)),
        },
        // One of the option's own values, by its text.
        // 2026-12-18: keep the canonical controller choices when reloading settings.
        Target::StickSensitivity(_) | Target::StickCurve(_)
        | Target::HudPlacement | Target::HudScale | Target::Reflex | Target::Fov(_)
        // (The reflection test's variable is the measure rig's, 2026-12-22.)
        | Target::ReflectionTest => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        // `frame_warp` is settings-only (`env: None`)
        Target::FrameWarp => None,
        // Degrees, by the same parse and clamp as `cmac_gpu::framewarp`.
        Target::FrameWarpReach => cmac_gpu::framewarp::parse_reach_env(&text).map(f64::from),
        // Also the switch's numbers, which upstream's documented variable
        // takes: 0 off, 1 on (AMD Anti-Lag 2, 2026-12-10).
        Target::AntiLag2 => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three, 5 four, 6 five (5x and 6x from More
        // Better v0.8.1, 2026-12-22: `5x` and `6x` are choices of the row).
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            "5" => Some(4.0),
            "6" => Some(5.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A preset, by its text (`high`) or its number.
        Target::GraphicsPreset => match text.trim() {
            t @ ("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8") => t.parse::<f64>().ok(),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // One of the title's sizes, by its text (`2560x1440`) or shorthand
        // (`1440p`); with `CMAC_RESOLUTION_ANY=1`, any size from 1280x720 to
        // 7680x4320 ([`any_size`]).
        Target::OutputSize { .. } => output_size_value(s, text.trim()).or_else(|| any_size(&text)),
        // The levels down, 0 to 2 (0 or 1 for a switch), the levels up as `up1` and `up2`,
        // or one of the option's own values.
        Target::TextureDetail | Target::FirstPerson | Target::RayReconstruction => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t if s.target == Target::TextureDetail && t.eq_ignore_ascii_case("up1") => Some(-1.0),
            t if s.target == Target::TextureDetail && t.eq_ignore_ascii_case("up2") => Some(-2.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // 2026-12-18: F1 owns both live choices. No launcher variable
        // locks either row or changes the existing defaults.
        Target::RainFix | Target::PerfAlerts => None,
        Target::VariedWeather => crate::weather::varied::parse(&text),
        Target::NvapiCvv
        | Target::Hdr
        | Target::HdrOutput
        | Target::Vignette
        | Target::FilmGrain
        | Target::LensFlares
        | Target::WeatherFix
        // Screen effects' variables.
        | Target::ScreenEffect(_) => switch_value(&text),
        Target::DrawScale => parse_scale_env(&text, 0.20, 1.50),
        Target::CrowdDensity | Target::TrafficDensity => parse_scale_env(&text, 0.0, 1.50),
        // Nits, any number of the variable's range (`cmac_gpu::hdr`).
        Target::HdrPaperWhite => nits_value(&text, 80.0, 500.0),
        Target::HdrPeakNits => nits_value(&text, 200.0, 10_000.0),
        Target::Language => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("system") {
                Some(-1.0)
            } else {
                cmac_core::i18n::language_tag(trimmed)
                    .and_then(|tag| s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(tag)))
                    .map(|c| c.value)
            }
        }
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// A scale a variable gives: `75%` or `0.75`, within `min` to `max`.
fn parse_scale_env(text: &str, min: f64, max: f64) -> Option<f64> {
    let t = text.trim();
    let v = if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? / 100.0
    } else {
        t.parse::<f64>().ok()?
    };
    (v.is_finite() && (min..=max).contains(&v)).then_some(v)
}

/// A switch's value as a variable gives it: `0`, `off`, `false`, `no` or
/// `1`, `on`, `true`, `yes`, any case, the spaces around it left out.
fn switch_value(text: &str) -> Option<f64> {
    match text.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Some(0.0),
        "1" | "on" | "true" | "yes" => Some(1.0),
        _ => None,
    }
}

/// A variable's number of nits, brought within `least` to `most` (as
/// `cmac_gpu::hdr` always took these variables); none if it is no number.
fn nits_value(text: &str, least: f64, most: f64) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(least, most))
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use cmac_gpu::reflex::{self, Mode};
    match target {
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::AntiLag2 => cmac_gpu::antilag::set(value == Some(1.0)),
        // Reflex 2 Frame Warp.
        Target::FrameWarp => cmac_gpu::framewarp::set_mode(cmac_gpu::framewarp::Mode::from_u8(value.unwrap_or(0.0) as u8)),
        Target::FrameWarpReach => cmac_gpu::framewarp::set_reach(value.map(|v| v as f32)),
        Target::FrameGeneration => {
            cmac_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => cmac_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalerScale => cmac_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::Sharpening => cmac_gpu::sharpen::ask(value.unwrap_or(0.0)),
        Target::NeuralRendering => cmac_gpu::dlss::nr::ask(value.map(|v| v != 0.0)),
        Target::NeuralRenderingScale => cmac_gpu::dlss::nr::ask_scale(value),
        // DLSS 5's eight live controls.
        Target::NeuralRenderingPasses => cmac_gpu::dlss::nr::ask_passes(value.map(|v| v as u32)),
        Target::NeuralRenderingStyle => cmac_gpu::dlss::nr::ask_style(value.map(|v| v as u32)),
        Target::NeuralRenderingStrength => cmac_gpu::dlss::nr::ask_strength(value),
        Target::NeuralRenderingDetail => cmac_gpu::dlss::nr::ask_detail(value),
        Target::NeuralRenderingLocalTone => cmac_gpu::dlss::nr::ask_local_tone(value),
        Target::NeuralRenderingSkinDetail => cmac_gpu::dlss::nr::ask_skin_detail(value),
        Target::NeuralRenderingAutoMask => cmac_gpu::dlss::nr::ask_auto_mask(value.map(|v| v != 0.0)),
        Target::NeuralRenderingPreset => cmac_gpu::dlss::nr::ask_preset(value.map(|v| v as u32)),
        Target::RayReconstruction => cmac_gpu::rr::ask(value.map(|v| v != 0.0)),
        Target::ReflectionTest => cmac_gpu::rr::test_reflections(cmac_gpu::rr::ReflectionTest::of(value.unwrap_or(0.0) as u8)),
        Target::Exposure => cmac_gpu::planes::ask_exposure(value.unwrap_or(0.0)),
        Target::HdrOutput => cmac_gpu::hdr::ask_hdr(value.map(|v| v >= 0.5)),
        Target::HdrPaperWhite => cmac_gpu::hdr::ask_paper_white(value.map(|v| v as f32)),
        Target::HdrPeakNits => cmac_gpu::hdr::ask_max_nits(value.map(|v| v as f32)),
        Target::HudPlacement => cmac_gpu::hud_layout::ask_placement(value.unwrap_or(0.0)),
        Target::HudScale => cmac_gpu::hud_layout::ask_scale(value.unwrap_or(1.0)),
        // (Mud-Vision's value is GDFG's on an AMD card, the default on another: 2026-12-30.)
        Target::FrameGenerator => cmac_gpu::dlssfg::ask_generator(generator_asked(value, cmac_gpu::amd_speed::amd)),
        Target::TextureDetail => {
            let down = value.unwrap_or(0.0) as i32;
            cmac_gpu::cardmem::ask_texture_drop(down.max(0) as u32);
            cmac_gpu::cardmem::ask_texture_raise((-down).max(0) as u32);
        }
        Target::NvapiCvv => cmac_gpu::nvapi::ask(value.is_some_and(|v| v >= 0.5)),
        Target::Hdr => cmac_gpu::hdr::ask(value.is_none_or(|v| v >= 0.5)),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        // The levels it names are options of their own ([`preset_picks`]).
        Target::GraphicsPreset => {}
        Target::Vignette => crate::screenfx::set(crate::screenfx::Effect::Vignette, value == Some(0.0)),
        Target::FilmGrain => crate::screenfx::set(crate::screenfx::Effect::FilmGrain, value == Some(0.0)),
        Target::LensFlares => crate::screenfx::set(crate::screenfx::Effect::LensFlares, value == Some(0.0)),
        // 2026-12-18: live pad response F1 reset and file defaults both restore raw
        // input.
        Target::StickSensitivity(stick) => crate::modules::gameinput::sticks::set_sensitivity(stick, value.unwrap_or(1.0)),
        Target::StickCurve(stick) => crate::modules::gameinput::sticks::set_quadratic(stick, value == Some(1.0)),
        Target::Fov(view) => crate::fov::set(view, value.map(|v| v as f32)),
        Target::WeatherFix => crate::weather::set(value.map(|v| v >= 0.5)),
        Target::VariedWeather => crate::weather::varied::set(value),
        Target::RainFix => crate::weather::rain::set(crate::weather::rain::asks(value)),
        Target::PerfAlerts => cmac_gpu::overlay::alerts::set(value),
        Target::Language => {
            const LANG_TAGS: [&str; 11] =
                ["en", "de", "fr", "pl", "tr", "zh-CN", "zh-TW", "es", "pt-BR", "ru", "it"];
            let tag = match value {
                Some(v) if v >= 0.0 => LANG_TAGS.get(v as usize).copied(),
                _ => None,
            };
            cmac_core::i18n::set_language(tag);
        }
        Target::ScreenEffect(effect) => {
            let kept = value.is_none_or(|v| v >= 0.5);
            match effect {
                ScreenEffect::DepthOfField => cmac_gpu::shader_cache::ask_depth_of_field(kept),
                ScreenEffect::DarkEdges => cmac_gpu::shader_cache::ask_dark_edges(kept),
                ScreenEffect::HeatHaze => cmac_gpu::shader_cache::ask_heat_haze(kept),
                ScreenEffect::AimVignette => {}
            }
        }
        Target::CrowdDensity => crate::population::set_crowd(value.map(|v| v as f32)),
        Target::TrafficDensity => crate::population::set_traffic(value.map(|v| v as f32)),
        // (The draw distance scale goes into the block: [`apply_draw_scale`].)
        Target::Field { .. } | Target::OutputSize { .. } | Target::DrawScale => {}
    }
}

fn display_choice(target: Target, text: &str) -> String {
    if target == Target::Language {
        return cmac_core::i18n::language_name(text).unwrap_or(text).to_owned();
    }
    let key = match text {
        // (Named as every other default of the title's in the menu: 2026-12-26.)
        "the title's own" => Some("look.value.game_choice"),
        "off" => Some("menu.choice.off"),
        "on" => Some("menu.choice.on"),
        "uncapped" => Some("menu.choice.uncapped"),
        // 2026-12-18: localise F1 curve names without translating file values.
        "linear" => Some("menu.choice.linear"),
        "quadratic" => Some("menu.choice.quadratic"),
        "low" => Some("menu.choice.low"),
        "medium" => Some("menu.choice.medium"),
        "high" => Some("menu.choice.high"),
        "console" => Some("menu.choice.console"),
        "ultra" => Some("menu.choice.ultra"),
        // The ray-tracing structures' level above ultra (2026-12-22).
        "ultra+" => return format!("{}+", cmac_core::i18n::lookup("menu.choice.ultra").unwrap_or("Ultra")),
        // Presets by their names, the same in every language.
        t if target == Target::GraphicsPreset && mudskipper_menu::lmb_presets::by_key(t).is_some() => {
            return mudskipper_menu::lmb_presets::by_key(t).map_or(t, |p| p.name).to_owned();
        }
        "custom" => Some("menu.choice.custom"),
        "special" => Some("menu.choice.special"),
        "native" => Some("menu.choice.native"),
        "ultra quality" => Some("menu.choice.ultra_quality"),
        "quality" => Some("menu.choice.quality"),
        "balanced" => Some("menu.choice.balanced"),
        "performance" => Some("menu.choice.performance"),
        "ultra performance" => Some("menu.choice.ultra_performance"),
        "boost" => Some("menu.choice.boost"),
        "full" if target == Target::TextureDetail => Some("menu.value.default"),
        "full" => Some("menu.choice.full"),
        "1 level down" => Some("menu.choice.1_level_down"),
        "2 levels down" => Some("menu.choice.2_levels_down"),
        "1 level up" => Some("menu.choice.1_level_up"),
        "2 levels up" => Some("menu.choice.2_levels_up"),
        "auto" => Some("menu.choice.auto"),
        "always" => Some("menu.choice.always"),
        // 2026-12-22: DLSS 5's styles, by name in the display language; the file keeps
        // the English words.
        "natural" => Some("menu.choice.natural"),
        "standard" => Some("menu.choice.standard"),
        "cinematic" => Some("menu.choice.cinematic"),
        // 2026-12-22: the reflection test's picks.
        "all new" => Some("menu.choice.all_new"),
        "old water" => Some("menu.choice.old_water"),
        "old distance" => Some("menu.choice.old_distance"),
        "old highlights" => Some("menu.choice.old_highlights"),
        "all old" => Some("menu.choice.all_old"),
        "wet roads" => Some("menu.choice.wet_roads"),
        // The upscaler's and frame generator's choices showed as typed
        // ("dlss", "mvfg"): names now, the same in every language, and the
        // layer's own generator as what it is (master plan UI-0, 2026-12-07).
        "dlss" => return "DLSS".to_owned(),
        "fsr" => return "FSR".to_owned(),
        "dittosr" | "ditto" => return "DittoSR".to_owned(),
        "gdfg" => return "GDFG".to_owned(),
        // GDFG's AMD-only mode (2026-12-29), by its name in every language.
        "mud-vision" => return "Mud-Vision".to_owned(),
        "xess" => return "XeSS".to_owned(),
        "mvfg" => Some("menu.choice.own_motion"),
        // 2026-12-11 (round 3 upstream sync): upstream #5844 (RedactedMule,
        // 49351f92) names the HUD placement's choices. Their catalogue keys
        // are in the repository's `locales`, which this sync does not change;
        // until they are there a key not found shows the choice's own text,
        // not the key.
        "centered" => Some("menu.choice.centered"),
        "screen edges" => Some("menu.choice.screen_edges"),
        _ => None,
    };
    key.map_or_else(|| text.to_owned(), |k| cmac_core::i18n::lookup(k).unwrap_or(text).to_owned())
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::Reflex => cmac_gpu::reflex::status(),
        Target::AntiLag2 => cmac_gpu::antilag::status(),
        Target::FrameWarp | Target::FrameWarpReach => cmac_gpu::framewarp::status(),
        Target::FrameGeneration => cmac_gpu::dlssfg::status(),
        Target::Upscaler | Target::UpscalerScale => cmac_gpu::dlss::status(),
        Target::Sharpening => cmac_gpu::sharpen::status(),
        Target::NeuralRendering
        | Target::NeuralRenderingScale
        | Target::NeuralRenderingPasses
        | Target::NeuralRenderingStyle
        | Target::NeuralRenderingStrength
        | Target::NeuralRenderingDetail
        | Target::NeuralRenderingLocalTone
        | Target::NeuralRenderingSkinDetail
        | Target::NeuralRenderingAutoMask
        | Target::NeuralRenderingPreset => cmac_gpu::dlss::nr::status(),
        Target::RayReconstruction | Target::ReflectionTest => cmac_gpu::rr::status(),
        Target::Exposure => cmac_gpu::planes::exposure_status(),
        Target::HudPlacement | Target::HudScale => String::new(),
        // 2026-12-18: unknown builds retain full travel and keep the player's preferences.
        Target::StickSensitivity(_) | Target::StickCurve(_) => {
            if crate::mousehook::pad_screens_supported() {
                String::new()
            } else {
                cmac_core::i18n::lookup("status.stick_unsupported").unwrap_or("Stick settings saved. Unsupported game version.").to_owned()
            }
        }
        Target::FrameGenerator => cmac_gpu::dlssfg::status(),
        Target::TextureDetail => cmac_gpu::cardmem::texture_drop_status(),
        Target::NvapiCvv => cmac_gpu::nvapi::status(),
        Target::Hdr => cmac_gpu::hdr::status(),
        Target::WeatherFix => crate::weather::status(),
        Target::VariedWeather => crate::weather::varied::status(),
        Target::RainFix => crate::weather::rain::status(),
        Target::PerfAlerts => String::new(),
        Target::CrowdDensity => crate::population::crowd_status(),
        Target::TrafficDensity => crate::population::traffic_status(),
        Target::ScreenEffect(_) | Target::DrawScale => String::new(),
        Target::Language
        | Target::FirstPerson
        | Target::GraphicsPreset
        | Target::Vignette
        | Target::FilmGrain
        | Target::LensFlares
        | Target::HdrOutput
        | Target::HdrPaperWhite
        | Target::HdrPeakNits
        | Target::Fov(_)
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

pub use extra::{env_chooses, free_translators_row, set_by_menu, shader_heap_is};

/// The settings' rows as the shared menu sees them (plan UI-3, 2026-12-07;
/// `look::CmacRows`): for the menus' parity test and Mudskipper's menu
/// (UI-5). Empty before the settings are loaded.
pub fn shared_rows() -> Vec<mudskipper_menu::rows::Row> {
    let mut guard = state();
    guard.as_mut().map(|s| mudskipper_menu::rows::Backend::rows(&look::CmacRows(s))).unwrap_or_default()
}

/// The menu's own file beside the settings file (`menu::menu_file`).
fn menu_path(settings: &Path) -> PathBuf {
    settings.with_file_name("menu_style.ini")
}

/// The one settings store of the launcher and both engines, with
/// `CMAC_SETTINGS_STORE=1` (Mudskipper's `MUD_SETTINGS_STORE` twin; plan
/// UI-2, 2026-12-07; off by default until both engines have run with it).
/// `settings.ini` is then the store's `[cmac]` part and `menu_style.ini` its
/// `[cmac-menu]` part, each taken in once and renamed `.old`.
fn store() -> Option<mudskipper_menu::store::Store> {
    use mudskipper_menu::store;
    static SAID: std::sync::Once = std::sync::Once::new();
    let s = store::asked("CMAC_SETTINGS_STORE").then(store::Store::in_user_dir).flatten()?;
    SAID.call_once(|| tracing::info!(path = %s.path().display(), "settings: kept in the one settings store (CMAC_SETTINGS_STORE)"));
    Some(s)
}

/// The store's part a file of ours is kept as.
fn ns_of(path: &Path) -> &'static str {
    use mudskipper_menu::store::{CMAC, CMAC_MENU};
    if path.file_name().is_some_and(|n| n == "menu_style.ini") { CMAC_MENU } else { CMAC }
}

/// A file of ours as text: the file ([`read_file_text`]), or its part of
/// the store ([`store`]), not found when the store has neither it nor the
/// old file.
fn read_text(path: &Path) -> std::io::Result<String> {
    let Some(s) = store() else { return read_file_text(path) };
    let ns = ns_of(path);
    // 2026-12-17. Ready Check and recipe replay are read-only. Only a
    // foreground Play may migrate legacy files into the shared store.
    // (2026-12-22: `inputs`, the launcher's question before a pass, reads only too.)
    if std::env::var("CMAC_PRELOAD_STAGE").is_ok_and(|stage| matches!(stage.as_str(), "shaders" | "full" | "balanced" | "inputs")) {
        return s.read(ns).map_or_else(|| read_file_text(path), Ok);
    }
    let text = s.read_or_take(ns, &[path.to_owned()]);
    if text.is_empty() && s.read(ns).is_none() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    Ok(text)
}

/// A settings file's text, decoded as `controls.ini` is
/// (`mouse::decode_controls`): UTF-16 by its byte order mark, else UTF-8
/// with any byte that is not (a code page's accented letter in a comment)
/// replaced, and without a leading byte order mark. Read as strict UTF-8,
/// such a file was refused whole: none of its values was used, and the
/// menu's next change wrote it anew from what it had, nothing.
fn read_file_text(path: &Path) -> std::io::Result<String> {
    let text = crate::modules::gameinput::mouse::decode_controls(&std::fs::read(path)?);
    Ok(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// The menu's own file as key and value.
fn menu_values(settings: &Path) -> std::collections::BTreeMap<String, String> {
    let text = read_text(&menu_path(settings)).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// A value of the menu's own file beside `settings`.
/// Alt+Enter's choice kept as the menu's display mode for the next start
/// (2026-12-07, plan UI-9: as Mudskipper's Alt+Enter keeps MUD_BORDERLESS).
/// Passed over while the settings are held elsewhere on this thread.
fn keep_display_mode(borderless: bool) {
    match STATE.try_lock() {
        Ok(mut guard) => {
            if let Some(s) = guard.as_mut() {
                menu::set_value(s, "display_mode", borderless.then_some("borderless"));
                println!("settings       menu: display_mode -> {} (Alt+Enter)", if borderless { "borderless" } else { "windowed" });
            }
        }
        Err(_) => println!("settings       menu: Alt+Enter's display mode not kept (the settings are busy)"),
    }
}

pub fn menu_value(settings: &Path, key: &str) -> Option<String> {
    menu_values(settings).remove(key)
}

/// The settings file's keys that are the layer's own and no option of the
/// menu: `cmac run` reads them before the title starts ([`layer_value`]).
// (2026-12-11, round 3 upstream sync: upstream #4925, Saurabh Bhoir, f331b99e,
// adds `preload_threads`, the pipeline workers' count.)
pub const LAYER_KEYS: &[&str] = &["pipeline_cache_dir", "keep_graphics_pipelines", "preload_threads"];

/// The value of one of the layer's own keys ([`LAYER_KEYS`]) in the
/// settings file at `settings`, as written (its last line); none without
/// the file or the key.
pub fn layer_value(settings: &Path, key: &str) -> Option<String> {
    let text = read_text(settings).ok()?;
    // A value with a replaced byte (a folder named in a code page) names
    // no folder that is there: as if the key were not written.
    let value = layer_value_in(&text, key)?;
    if value.contains('\u{FFFD}') {
        tracing::warn!(
            "settings: {} `{key}` has a byte that is not text in UTF-8 or UTF-16, so it is not used",
            settings.display()
        );
        return None;
    }
    Some(value)
}

fn layer_value_in(text: &str, key: &str) -> Option<String> {
    let file = file::File::parse(text);
    let mut value = None;
    for e in file.entries() {
        if e.key == key {
            value = Some(e.value.to_owned());
        }
    }
    value
}

#[cfg(test)]
mod layer_tests {
    use super::{LAYER_KEYS, SETTINGS, file, layer_value, layer_value_in, menu_value};

    /// The launcher's choices without a variable reach a new file at the
    /// first start (2026-12-19): options and values of the menu only.
    #[test]
    fn a_new_file_takes_the_seeded_options_it_knows() {
        let text = super::seeded(
            &file::default_text(),
            "rt_local_shadows=low; object_detail_distance=1.5;tree_quality=nonsense;no_such_key=1;broken",
        );
        let kept = file::File::parse(&text);
        let value = |key: &str| kept.entries().find(|e| e.key == key).map(|e| e.value.to_owned());
        assert_eq!(value("rt_local_shadows").as_deref(), Some("low"));
        assert_eq!(value("object_detail_distance").as_deref(), Some("1.5"));
        assert_ne!(value("tree_quality").as_deref(), Some("nonsense"));
        assert!(value("no_such_key").is_none());
    }

    #[test]
    fn a_layer_key_is_read_as_written_whatever_its_section() {
        let text = "[picture]\nresolution = default\n\n[layer]\npipeline_cache_dir = D:\\cmac cache\\pipelines ; mine\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some(r"D:\cmac cache\pipelines"));
    }

    #[test]
    fn the_last_line_of_a_layer_key_counts_and_a_missing_key_is_none() {
        let text = "pipeline_cache_dir = D:\\a\npipeline_cache_dir = default\n";
        assert_eq!(layer_value_in(text, "pipeline_cache_dir").as_deref(), Some("default"));
        assert_eq!(layer_value_in("[picture]\n", "pipeline_cache_dir"), None);
    }

    /// A settings file saved as UTF-16 (PowerShell 5's `>` and `Out-File`,
    /// Notepad's "Unicode") or with one code-page byte (an accented comment
    /// saved as ANSI) is read, as `controls.ini` is; a value with a byte
    /// that is not UTF-8 is taken as not written.
    #[test]
    fn a_settings_file_that_is_not_utf8_is_read() {
        let dir = std::env::temp_dir().join(format!("cmac-settings-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let settings = dir.join("settings.ini");
        let utf16 = |text: &str| {
            let mut bytes = vec![0xFF, 0xFE];
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes
        };

        let text = "keep_graphics_pipelines = 0\r\npipeline_cache_dir = D:\\cache\r\n";
        std::fs::write(&settings, utf16(text)).unwrap();
        let from_utf16 = (
            layer_value(&settings, "keep_graphics_pipelines"),
            layer_value(&settings, "pipeline_cache_dir"),
        );

        std::fs::write(&settings, b"; r\xE9glages\npipeline_cache_dir = D:\\cache\n").unwrap();
        let beside_a_code_page_comment = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(&settings, b"pipeline_cache_dir = D:\\cach\xE9\n").unwrap();
        let a_code_page_path = layer_value(&settings, "pipeline_cache_dir");

        std::fs::write(dir.join("menu_style.ini"), utf16("console = series-s\n")).unwrap();
        let menu = menu_value(&settings, "console");

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_utf16, (Some("0".to_owned()), Some(r"D:\cache".to_owned())));
        assert_eq!(beside_a_code_page_comment.as_deref(), Some(r"D:\cache"));
        assert_eq!(a_code_page_path, None);
        assert_eq!(menu.as_deref(), Some("series-s"));
    }

    #[test]
    fn layer_keys_are_no_menu_options_and_the_default_file_has_each() {
        let text = file::default_text();
        for key in LAYER_KEYS {
            assert!(SETTINGS.iter().all(|s| s.key != *key), "{key} is also an option");
            assert_eq!(layer_value_in(&text, key).as_deref(), Some("default"), "{key}");
        }
    }
}

/// The console chosen in the settings menu for the next start: true for
/// Series S, false for Series X, none if not chosen.
pub fn chosen_console(settings: &Path) -> Option<bool> {
    match menu_value(settings, "console")?.as_str() {
        "series-s" => Some(true),
        "series-x" => Some(false),
        _ => None,
    }
}

static CONSOLE_FROM_COMMAND_LINE: AtomicBool = AtomicBool::new(false);

/// Whether the command line chose the console (the menu's choice is then
/// not used).
pub fn console_from_command_line(given: bool) {
    CONSOLE_FROM_COMMAND_LINE.store(given, Ordering::Relaxed);
}

/// Writes the file's text, through a new file put in its place.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    // Into the store's part with CMAC_SETTINGS_STORE=1 (2026-12-07, UI-2).
    if let Some(s) = store() {
        return s.write(ns_of(path), text);
    }
    let new = path.with_extension("ini.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
/// Returns the explicitly requested output resolution `(width, height)` from
/// `CMAC_RESOLUTION` or `settings.ini`, or `None` when left at default.
pub fn requested_resolution() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    for o in &s.opts {
        if matches!(o.def.target, Target::OutputSize { .. }) {
            let val = o
                .env
                .as_ref()
                .map(|(_, v)| *v)
                .or_else(|| o.running.map(|i| o.def.choices[i].value));
            if let Some(v) = val {
                return Some(size_of(v));
            }
        }
    }
    None
}

/// Whether this run keeps one of the title's screen effects (the variable's value, else
/// the file's at the start; kept at default and before the settings are loaded): for
/// `apps/cmac`'s patch before the title runs.
pub fn screen_effect_kept(effect: ScreenEffect) -> bool {
    let guard = state();
    let Some(s) = guard.as_ref() else { return true };
    s.opts
        .iter()
        .find(|o| o.def.target == Target::ScreenEffect(effect))
        .and_then(Opt::written)
        .is_none_or(|v| v >= 0.5)
}

// 2026-12-17. Share the entire menu, environment and preset precedence with Play. Offline
// work only applies translation choices. In particular an absent settings file stays
// absent until the player starts the title. Returns those choices as they were taken (2026-12-30).
pub fn prepare_shaders(path: &Path) -> String {
    let text = read_text(path).unwrap_or_else(|_| file::default_text());
    let file = file::File::parse(&text);
    let mut taken = String::new();
    for mut o in startup_options(path, &file) {
        if matches!(o.def.target, Target::ScreenEffect(_)) {
            o.running = o.wanted;
            ours(o.def.target, o.written());
            taken += &format!("{}={:?};", o.def.key, o.written());
        }
    }
    taken
}

fn startup_options(path: &Path, file: &file::File) -> Vec<Opt> {
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
            typed: None,
        })
        .collect();
    // The typed frame-rate cap, kept in the menu's own file (2026-12-12,
    // `menu::set_typed_cap`): over the cap's choice from the first apply.
    if let Some(cap) = menu_values(path).get(menu::TYPED_CAP_KEY).and_then(|v| menu::typed_cap_of(v))
        && let Some(o) = opts.iter_mut().find(|o| o.def.key == "frame_rate")
    {
        o.typed = Some(f64::from(cap));
    }
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        // Read by `cmac run` before the title starts.
        if LAYER_KEYS.contains(&e.key) {
            continue;
        }
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    // A graphics preset: from the environment, its levels over the file's;
    // from the file, only where a level is left at default (the levels a
    // preset chose in the menu are in the file beside it).
    if let Some(p) = opts.iter().find(|o| o.def.target == Target::GraphicsPreset) {
        let from_env = p.env.is_some();
        let value = p.env.as_ref().map(|e| e.1).or_else(|| p.wanted.map(|i| p.def.choices[i].value));
        if let Some(v) = value {
            for (o, pick) in preset_picks(&opts, v) {
                if opts[o].env.is_none() && (from_env || opts[o].wanted.is_none()) {
                    opts[o].wanted = pick;
                }
            }
        }
    }
    opts
}

/// A new settings file's `text` with the options in `seeds` (`key=value`
/// pairs parted by `;`) set: only keys of [`SETTINGS`] with one of their own
/// values (by text), the rest passed over (2026-12-19, `CMAC_SEED_SETTINGS`).
fn seeded(text: &str, seeds: &str) -> String {
    let mut first = file::File::parse(text);
    for (key, value) in seeds.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim(), v.trim())) {
        let Some(s) = SETTINGS.iter().find(|s| s.key == key) else { continue };
        if s.choices.iter().any(|c| c.text.eq_ignore_ascii_case(value)) {
            first.set(s.key, value, s.page);
        }
    }
    first.text()
}

/// The frame generator's value for Mud-Vision, GDFG's mode on an AMD card (`CMAC_FRAME_GENERATOR`).
const MUD_VISION: &str = "mud-vision";
/// Mud-Vision's master switch (`cmac_gpu` `gdfg::mudvision::switches`), read once.
const MUD_VISION_SWITCH: &str = "CMAC_AMD_MUDVISION";

/// The frame generator's value for `CMAC_FRAME_GENERATOR=mud-vision`: Mud-Vision's own choice on an
/// AMD card (`amd`; the layer asks GDFG for it, [`generator_asked`]), none on any other (the word
/// unknown there, as before Mud-Vision). Pure but for `amd`.
fn mud_vision_value(s: &Setting, amd: impl FnOnce() -> bool) -> Option<f64> {
    if !amd() {
        return None;
    }
    s.choices.iter().find(|c| c.text == MUD_VISION).map(|c| c.value)
}

/// The frame generator choice that is an AMD card's only (2026-12-30): Mud-Vision's. The F1 menu
/// offers it on an AMD card alone (`menu::hidden_choice`) and the settings file's comment leaves it
/// out (`file::values`), so another card's menu and file are as they were.
fn amd_only_choice(target: Target, text: &str) -> bool {
    target == Target::FrameGenerator && text == MUD_VISION
}

/// Mud-Vision's value of the frame generator row.
const MUD_VISION_VALUE: f64 = 6.0;
/// GDFG's number for `cmac_gpu::dlssfg::ask_generator`.
const GDFG_NUMBER: u32 = 5;

/// The generator number handed to `cmac_gpu::dlssfg::ask_generator` for the row's value: Mud-Vision's
/// is GDFG's on an AMD card (`amd`, asked only then) and the default (none) on any other; every
/// other value as it is. Pure but for `amd`.
fn generator_asked(value: Option<f64>, amd: impl FnOnce() -> bool) -> Option<u32> {
    match value {
        Some(v) if v == MUD_VISION_VALUE => amd().then_some(GDFG_NUMBER),
        v => v.map(|v| v as u32),
    }
}

/// Mud-Vision's slides when chosen in the menu and `CMAC_AMD_MUDVISION_SLIDES` is not set
/// (2026-12-30: the most a frame gets; the screen's refresh rate decides how many are shown).
const MUD_VISION_SLIDES: &str = "3";
const MUD_VISION_SLIDES_SWITCH: &str = "CMAC_AMD_MUDVISION_SLIDES";
/// Mud-Vision presents its slides on the present queue (`cmac_gpu::present_queue`), which the newest
/// group's off switch and an AMD card's held list put at 0.
const PRESENT_QUEUE_SWITCH: &str = "CMAC_PRESENT_QUEUE";

/// The master switch was set by the menu's choice at this start (not typed): leaving Mud-Vision in
/// the menu may turn it off again ([`mud_vision_changed`]).
static MUD_VISION_BY_MENU: AtomicBool = AtomicBool::new(false);
/// Mud-Vision's master switch was on once this start had read its settings: the run has its hooks
/// and its swap chain. Without them Mud-Vision chosen in the menu begins with the next run.
static MUD_VISION_AT_START: AtomicBool = AtomicBool::new(false);

/// Whether [`MUD_VISION_SWITCH`] is typed off, which keeps Mud-Vision off whatever is chosen.
fn mud_vision_typed_off() -> bool {
    std::env::var(MUD_VISION_SWITCH).is_ok_and(|v| groups::off_word(&v))
}

/// Whether Mud-Vision is chosen in this row and begins only with the next run ([`mud_vision_waits_of`]).
fn mud_vision_waits(opt: &Opt) -> bool {
    opt.def.target == Target::FrameGenerator
        && mud_vision_waits_of(
            opt.wanted.map(|i| opt.def.choices[i].text),
            cmac_gpu::amd_speed::amd(),
            MUD_VISION_AT_START.load(Ordering::Relaxed),
            mud_vision_typed_off(),
        )
}

/// [`mud_vision_waits`] for the choice `chosen`, on an AMD card or not, in a run that began with
/// Mud-Vision or not, its switch typed off or not. Pure.
fn mud_vision_waits_of(chosen: Option<&str>, amd: bool, at_start: bool, typed_off: bool) -> bool {
    chosen == Some(MUD_VISION) && amd && !at_start && !typed_off
}

/// What the start does about Mud-Vision (2026-12-30).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MudVisionStart {
    /// Not chosen, or not an AMD card.
    Not,
    /// Chosen, but GDFG will not generate: nothing is set.
    Idle(&'static str),
    /// Chosen and GDFG generates: its switches are set where nothing else set them.
    Run,
}

/// [`MudVisionStart`] for the start's rows: the frame generator's value, frame generation's (none:
/// its default, off), the upscaler's (`Some(0.0)`: off), Intel XeSS's frame generation asked for,
/// and an AMD card (`amd`, asked only where Mud-Vision is chosen). Pure but for `amd`.
fn mud_vision_start_of(generator: Option<f64>, frame_generation: Option<f64>, upscaler: Option<f64>, xess_fg: bool, amd: impl FnOnce() -> bool) -> MudVisionStart {
    if generator != Some(MUD_VISION_VALUE) || !amd() {
        return MudVisionStart::Not;
    }
    if frame_generation.is_none_or(|v| v <= 0.0) {
        MudVisionStart::Idle("frame generation off")
    } else if upscaler == Some(0.0) {
        MudVisionStart::Idle("no upscaler of the layer's")
    } else if xess_fg {
        MudVisionStart::Idle("Intel XeSS frame generation asked for")
    } else {
        MudVisionStart::Run
    }
}

/// The variables a start with Mud-Vision chosen sets (`get`: the environment now; `by_menu`: set
/// from the menu's file or a group, not typed): the master unless it is set (a typed off word turns
/// all of it off: the switch wins), the present queue unless it was typed, and 3 slides unless
/// their switch is set. Pure.
fn mud_vision_sets(get: impl Fn(&str) -> Option<String>, by_menu: impl Fn(&str) -> bool) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    match get(MUD_VISION_SWITCH) {
        Some(v) if groups::off_word(&v) => return out,
        Some(_) => {}
        None => out.push((MUD_VISION_SWITCH, "1")),
    }
    if get(PRESENT_QUEUE_SWITCH).is_none() || by_menu(PRESENT_QUEUE_SWITCH) {
        out.push((PRESENT_QUEUE_SWITCH, "1"));
    }
    if get(MUD_VISION_SLIDES_SWITCH).is_none() {
        out.push((MUD_VISION_SLIDES_SWITCH, MUD_VISION_SLIDES));
    }
    out
}

/// Mud-Vision chosen as the frame generator (F1's row, the launcher's, or `CMAC_FRAME_GENERATOR=
/// mud-vision`), at the start before the engine reads its switches (the render-phase hooks and the
/// swap chain come after [`load`]): GDFG generates ([`generator_asked`]) and Mud-Vision's master,
/// the present queue and 3 slides are set ([`mud_vision_sets`]). AMD cards only; never over a
/// typed switch. Said in the log and as the black box's `framegen.mud_vision`.
fn mud_vision_start(opts: &[Opt]) {
    let value = |target: Target| opts.iter().find(|o| o.def.target == target);
    let Some(generator) = value(Target::FrameGenerator) else { return };
    let how = if generator.env.is_some() { "CMAC_FRAME_GENERATOR" } else { "the menu" };
    let xess = std::env::var("CMAC_XESS_FG").is_ok_and(|v| !v.trim().is_empty() && !groups::off_word(&v));
    let start = mud_vision_start_of(
        generator.written(),
        value(Target::FrameGeneration).and_then(Opt::written),
        value(Target::Upscaler).and_then(Opt::written),
        xess,
        cmac_gpu::amd_speed::amd,
    );
    let said = match start {
        MudVisionStart::Not => return,
        MudVisionStart::Idle(why) => format!("chosen by {how}, but GDFG does not generate ({why}): off"),
        MudVisionStart::Run => {
            let sets = mud_vision_sets(|k| std::env::var(k).ok(), extra::is_set_by_menu);
            if sets.is_empty() {
                format!("chosen by {how}, but {MUD_VISION_SWITCH} is typed off: off")
            } else {
                for &(var, to) in &sets {
                    // SAFETY: at the start, before the title's threads and before the switches are
                    // read; the groups (`groups::apply`) ran before.
                    unsafe { std::env::set_var(var, to) };
                    extra::set_by_menu(var);
                }
                MUD_VISION_BY_MENU.store(sets.iter().any(|(v, _)| *v == MUD_VISION_SWITCH), Ordering::Relaxed);
                let names: Vec<String> = sets.iter().map(|(v, to)| format!("{v}={to}")).collect();
                format!("chosen by {how}: GDFG generates, {}", names.join(" "))
            }
        }
    };
    println!("settings       Mud-Vision: {said}");
    mudskipper_blackbox::set_meta("framegen.mud_vision", &said);
}

/// The frame generator row changed in the menu (2026-12-30), AMD only: Mud-Vision chosen turns
/// frame generation to 2x where it is off and no variable fixes it (it needs GDFG to generate), and
/// asks the engine for it (back on now where the start had it, else from the next start); leaving
/// it turns it off now where the menu set it at the start (a typed switch wins).
fn mud_vision_changed(s: &mut State, from: Pick, to: Pick, def: &Setting) {
    let is = |p: Pick| p.is_some_and(|i| def.choices[i].text == MUD_VISION);
    let (was, now) = (is(from), is(to));
    if was == now || !cmac_gpu::amd_speed::amd() {
        return;
    }
    if now {
        if let Some(fg) = s.opts.iter().position(|o| o.def.target == Target::FrameGeneration)
            && s.opts[fg].env.is_none()
            && s.opts[fg].wanted.is_none_or(|i| s.opts[fg].def.choices[i].value <= 0.0)
        {
            let two = s.opts[fg].def.choices.iter().position(|c| c.text == "2x");
            menu::change(s, fg, two);
        }
        if !mud_vision_typed_off() {
            cmac_gpu::ask_mud_vision(true);
        }
    } else if MUD_VISION_BY_MENU.load(Ordering::Relaxed) {
        cmac_gpu::ask_mud_vision(false);
    }
    let said = if !now {
        "left in the menu"
    } else if mud_vision_typed_off() {
        "chosen in the menu, but its switch is typed off: off"
    } else if MUD_VISION_AT_START.load(Ordering::Relaxed) {
        "chosen in the menu"
    } else {
        "chosen in the menu: it starts with the next run, GDFG generates in this one"
    };
    println!("settings       Mud-Vision: {said}");
    mudskipper_blackbox::set_meta("framegen.mud_vision", said);
}

pub fn load(path: PathBuf) {
    // Alt+Enter's window mode kept for the next start (2026-12-07, plan UI-9).
    cmac_gpu::on_alt_enter(keep_display_mode);
    // From the store's `[cmac]` part with CMAC_SETTINGS_STORE=1 (2026-12-07,
    // plan UI-2), else the file as before.
    let text = match read_text(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // 2026-12-17. Before the launcher has a title settings path,
            // seed this F1 preference once. Existing ini files always win.
            let mut text = file::default_text();
            if let Ok(value) = std::env::var("CMAC_MOTION_BLUR")
                && matches!(value.as_str(), "on" | "off")
                && let Some(s) = SETTINGS.iter().find(|s| s.key == "motion_blur")
            {
                let mut first = file::File::parse(&text);
                first.set(s.key, &value, s.page);
                text = first.text();
            }
            // 2026-12-19. The launcher's choices that have no variable of
            // their own (the ray tracing levels, the NVIDIA shadow fix, the
            // detail distances) as `key=value;...`: before, they reached the
            // file only at the second start.
            if let Ok(seeds) = std::env::var("CMAC_SEED_SETTINGS") {
                text = seeded(&text, &seeds);
            }
            FRESH.store(true, Ordering::Relaxed);
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    // Read lossily: a menu change saves the file as UTF-8, and such a byte
    // stays U+FFFD from then on, so say where it is while it can be fixed.
    for (i, line) in text.lines().enumerate() {
        if line.contains('\u{FFFD}') {
            tracing::warn!(
                "settings: {} line {}: a byte that is not text in UTF-8 or UTF-16, read as U+FFFD (a change in the menu saves it that way)",
                path.display(),
                i + 1
            );
        }
    }
    let file = file::File::parse(&text);
    let mut opts = startup_options(&path, &file);
    for o in &mut opts {
        o.running = o.wanted;
        if o.def.target != Target::Language || o.written().is_some() {
            ours(o.def.target, o.written());
        }
    }
    // (Mud-Vision's switches before anything reads them, 2026-12-30: AMD only.)
    mud_vision_start(&opts);
    let master = std::env::var(MUD_VISION_SWITCH).is_ok_and(|v| !v.trim().is_empty() && !groups::off_word(&v));
    MUD_VISION_AT_START.store(master, Ordering::Relaxed);
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        // What a message may tell a player to pick (`cmac_gpu`'s frame generation size warning).
        let offered: Vec<(u32, u32)> = o.def.choices.iter().map(|c| size_of(c.value)).collect();
        cmac_gpu::set_output_sizes(&offered);
        if let Some(value) = o.written() {
            let (width, height) = size_of(value);
            cmac_gpu::set_present_size(width, height);
        }
        let given = match (&o.env, o.running) {
            (Some((_, v)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    *state() = Some(State {
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
    });
    cmac_gpu::on_alt_enter(alt_enter_switched);
    #[cfg(windows)]
    {
        cmac_gpu::on_presenter_message(Some(
            crate::modules::gameinput::mouse::handle_window_message,
        ));
    }
}

/// Alt+Enter switched the window, on the window's thread (`cmac_gpu::on_alt_enter`).
fn alt_enter_switched(borderless: bool) {
    if let Some(s) = state().as_mut() {
        extra::alt_enter_switched(s, borderless);
    }
}

/// The options [`lend`] lent last, by their place in [`State::opts`], each with what this run had.
static LENT: Mutex<Vec<(usize, Pick)>> = Mutex::new(Vec::new());

/// Lends the title, or the layer, `options` (`key=a choice's text`) for a turn (`CMAC_TURNS`,
/// `cmac_gpu::options_lent_by`), and gives those of the turn before back. Neither the file nor
/// what the menu shows as chosen changes.
fn lend(options: &[String]) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let next: Vec<(usize, Pick)> = options
        .iter()
        .filter_map(|word| {
            let found = lent_choice(&s.opts, s.live, word);
            if found.is_none() {
                tracing::warn!(word, "turns: not an option that takes effect at once with one of its choices; left out");
            }
            found
        })
        .collect();
    let mut lent = LENT.lock().unwrap_or_else(|e| e.into_inner());
    let mut own = Vec::new();
    for (i, pick) in lent_changes(&mut lent, &next, |i| s.opts[i].running) {
        let o = &mut s.opts[i];
        if o.def.target.in_block() {
            o.queued = Some(pick);
            QUEUED.store(true, Ordering::Release);
        } else {
            o.running = pick;
            own.push((o.def.target, o.written()));
        }
    }
    drop((lent, guard));
    for (target, value) in own {
        ours(target, value);
    }
}

/// The option and choice of a word `key=text`, for one that takes effect at once and that no
/// variable fixes.
fn lent_choice(opts: &[Opt], live: bool, word: &str) -> Option<(usize, Pick)> {
    let (key, text) = word.split_once('=')?;
    let i = opts.iter().position(|o| o.def.key == key.trim())?;
    let o = &opts[i];
    if o.env.is_some() || !matches!(o.when(live), When::Now) {
        return None;
    }
    let choice = o.def.choices.iter().position(|c| c.text.eq_ignore_ascii_case(text.trim()))?;
    Some((i, Some(choice)))
}

/// What to give for the turn's options `next`: those `lent` before that are not in it go back to
/// what the run had, then its own. `lent` is `next`'s afterwards.
fn lent_changes(lent: &mut Vec<(usize, Pick)>, next: &[(usize, Pick)], running: impl Fn(usize) -> Pick) -> Vec<(usize, Pick)> {
    let before = std::mem::take(lent);
    lent.extend(next.iter().map(|&(i, _)| {
        (i, before.iter().find(|(j, _)| *j == i).map_or_else(|| running(i), |&(_, had)| had))
    }));
    let back = before.into_iter().filter(|(i, _)| !next.iter().any(|(j, _)| i == j));
    back.chain(next.iter().copied()).collect()
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    APPLIED.store(true, Ordering::Relaxed);
    LIVE.store(live, Ordering::Relaxed);
    cmac_gpu::options_lent_by(lend);
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        cmac_gpu::on_report(count::report);
    }
}

/// Whether the title's update's condition is hooked: a change made while
/// the title runs takes effect at once, and [`asking`] (with the LOD
/// scale's hold in it) runs every frame.
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Whether the title's settings apply is hooked, so that a value held here
/// ([`raw_reflections_held`]) reaches the title.
pub fn applied() -> bool {
    APPLIED.load(Ordering::Relaxed)
}

/// Beer RR stood down (`crate::rrtitle::stand_down`): the reflections' level it
/// held ([`raw_reflections_held`]) goes back to the one chosen, or the title's
/// own, at the title's next look at its settings; without that hook at its
/// next apply.
pub(crate) fn raw_hold_ended() {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let live = s.live;
    let Some(o) = s.opts.iter_mut().find(|o| raw_reflections_held(o.def.key, true)) else { return };
    if live && o.queued.is_none() {
        // The choice of the value in force: an environment's value has no pick of its own.
        let written = o.written();
        o.queued = Some(o.def.choices.iter().position(|c| written == Some(c.value)));
        QUEUED.store(true, Ordering::Release);
    }
}

/// The upscaler this run starts with, for Beer RR's gate
/// (`crate::rrtitle::startup_backend`): `None` without settings.
pub(crate) fn boot_upscaler() -> Option<u32> {
    let written = {
        let state = state();
        let opt = state.as_ref()?.opts.iter().find(|o| o.def.target == Target::Upscaler)?;
        opt.written().map(|v| v as u32)
    };
    boot_upscaler_of(written, cmac_gpu::rr::asked())
}

/// [`boot_upscaler`] of the upscaler row's value and whether Ray Reconstruction is asked
/// for. Another port has Ray Reconstruction as an upscaler of its own; here it is a
/// switch beside DLSS, so DLSS (or the row's default, which is DLSS where it is there)
/// with the switch on is that upscaler.
fn boot_upscaler_of(written: Option<u32>, ray_reconstruction: bool) -> Option<u32> {
    match written {
        None | Some(cmac_gpu::dlss::DLSS) if ray_reconstruction => Some(cmac_gpu::dlss::DLSS_RR),
        other => other,
    }
}

/// Where the title keeps its world LOD scale, in the image
/// (`cmac_game::hooks::LodScale`).
pub fn lod_scale_at(at: usize) {
    LOD_SCALE_AT.store(at, Ordering::Relaxed);
}

/// The value the [`LOD_KEY`] option asks this run for, `None` for the
/// title's own: as much of it as the hold needs (`0` = nothing asked).
fn lod_want(want: Option<f64>) {
    LOD_WANT.store(want.map_or(0, |v| (v as f32).to_bits()), Ordering::Relaxed);
}

/// One look at the title's world LOD scale and its correction: the value
/// found before the write, when it wrote. Nothing is touched while nothing
/// is asked for, and an equal value is not written again.
fn lod_hold(want: u32, at: usize) -> Option<u32> {
    if want == 0 || at == 0 {
        return None;
    }
    // SAFETY: the global the table names, in the image at `at` (the caller
    // stored the table's RVA plus the base, before the title ran): a f32,
    // read and written here as the u32 the title's own store makes it.
    let was = unsafe { (at as *const u32).read_volatile() };
    if was == want {
        return None;
    }
    // SAFETY: as above; the same width and alignment the title stores it
    // with.
    unsafe { (at as *mut u32).write_volatile(want) };
    Some(was)
}

/// Whether a correction may be said: sixteen lines a run, then silence.
fn lod_say(said: &AtomicU8) -> bool {
    let n = said.load(Ordering::Relaxed);
    if n >= 16 {
        return false;
    }
    said.store(n + 1, Ordering::Relaxed);
    true
}

/// One hold of the title's world LOD scale: what the [`LOD_KEY`] option
/// asked for is put back whenever the title has replaced it (its LOD
/// start-up stores 1.0 at +0x1df504d, a subsystem init 0.0 at +0x5c7c855,
/// and the per-frame consumer divides by it, so 0.0 is worse than 1.0).
///
/// Called at the entry of the settings manager update's condition, which
/// the title asks every frame in the world, so the correction lands before
/// the next frame; from a thread's loop when that condition is not watched
/// (no hook of it in this build).
pub fn lod_scale_once() {
    let want = LOD_WANT.load(Ordering::Relaxed);
    let Some(was) = lod_hold(want, LOD_SCALE_AT.load(Ordering::Relaxed)) else {
        return;
    };
    if lod_say(&LOD_SAID) {
        tracing::info!(
            "settings: object detail distance put back to {} (the title's LOD start-up stored {})",
            f32::from_bits(want),
            f32::from_bits(was)
        );
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use cmac_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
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
            // 2026-12-18: pad settings are independent of the title's graphics block.
            | Target::StickSensitivity(_)
            | Target::StickCurve(_)
            | Target::HdrOutput
            | Target::HdrPaperWhite
            | Target::HdrPeakNits
            | Target::Fov(_)
            | Target::Language
            | Target::ScreenEffect(_)
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = output_fit::in_place_of(size_of(v));
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
                // When rendering below 4K (e.g. 2560x1440 or 1920x1080 on Series X), enable
                // the title's legacy 4K UI layout flag (+0x638) and size (+0x63C/+0x640) so
                // HUD/menus scale properly and match the patched UI memory pool (Issues #7, #14).
                if (w, h) != (3840, 2160) {
                    write(block, 0x638, Kind::Bool, 1.0);
                    let active = if cmac_gpu::hud_layout::virtual_hud() {
                        cmac_gpu::hud_layout::active_virtual_size()
                    } else {
                        None
                    };
                    let legacy = legacy_ui_size(active.or(cmac_core::ULTRAWIDE_UI.get().copied()));
                    write(block, 0x63C, Kind::U32, f64::from(legacy.0));
                    write(block, 0x640, Kind::U32, f64::from(legacy.1));
                }
            }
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
            // 2026-12-18: never write stick prefs into the graphics settings block.
            | Target::StickSensitivity(_)
            | Target::StickCurve(_)
            | Target::HdrOutput
            | Target::HdrPaperWhite
            | Target::HdrPeakNits
            | Target::Fov(_)
            | Target::Language
            | Target::ScreenEffect(_)
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity => {}
        }
    }
}


/// Whether the draw distance scale sets `key` when it is left at the title's own.
fn is_draw_scale_controlled(key: &str) -> bool {
    matches!(key, "object_detail_distance" | "grass_lod" | "small_cull_threshold")
}

/// The draw distance scale this run writes, if any.
fn draw_scale_value(opts: &[Opt]) -> Option<f64> {
    opts.iter().find(|o| o.def.target == Target::DrawScale).and_then(Opt::written)
}

/// The value the draw distance scale gives field `key` of the title's own
/// `base`: object and grass distances scaled (within 0.15 or 0.10 to 4),
/// below 100% the small-object cull size raised inversely (a cull of 0 then
/// grows from 0 to 2 at the lowest scale); `base` with no scale.
fn draw_scaled(key: &str, base: f64, scale: Option<f64>) -> f64 {
    let Some(s) = scale else { return base };
    match key {
        "object_detail_distance" if base > 0.0 => (base * s).clamp(0.15, 4.0),
        "grass_lod" if base > 0.0 => (base * s).clamp(0.10, 4.0),
        "small_cull_threshold" if s < 1.0 => {
            if base > 0.0 {
                (base / s).min(4.0)
            } else {
                ((1.0 - s) * 2.5).clamp(0.0, 4.0)
            }
        }
        _ => base,
    }
}

/// Scales the draw distance fields left at the title's own from the title's
/// value read at its first apply (`o.title`), or puts that value back when
/// `scale` is `None`.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn apply_draw_scale(block: *mut u8, opts: &[Opt], scale: Option<f64>) {
    for o in opts {
        if !is_draw_scale_controlled(o.def.key) || o.written().is_some() {
            continue;
        }
        let Some(base) = o.title else { continue };
        // SAFETY: `o.def.target` is a field within `BLOCK_SIZE` bytes of `block` (the caller's).
        unsafe { put(block, o.def.target, draw_scaled(o.def.key, base, scale)) };
    }
}

/// `CMAC_SKIP_GAME_TAA=1`: while DLSS, FSR or DittoSR upscales, the title's own temporal
/// anti-aliasing is set to 0 unless a value is chosen for it, so the picture is not
/// filtered over time twice. Mudskipper writes no such field of the title yet (UI-6).
/// Kept off on 2026-12-09: cmac itself reverted it as unnecessary (its e6f4f6c, "revert
/// unnecessary automatic taa=0 override"), so its default is the title's own TAA, as
/// here.
fn skip_game_taa() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_SKIP_GAME_TAA").is_some_and(|v| v == "1");
        if on {
            tracing::info!("the title's TAA is left out while the layer's upscaler runs (CMAC_SKIP_GAME_TAA)");
        }
        on
    })
}

/// `CMAC_ALLOW_TAA_OFF=1` ([`effective_block_value`]).
fn allow_taa_off() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_ALLOW_TAA_OFF").is_ok_and(|v| v.trim() == "1"))
}

/// Whether `key` is the TAA field and is skipped now ([`skip_game_taa`]).
fn taa_skipped(key: &str) -> bool {
    key == "taa" && skip_game_taa() && cmac_gpu::dlss::external_active()
}

/// Whether Beer RR holds `key` at Ultra this run: its patches of the title are made for
/// that level alone. The choice itself is kept for a run without Beer RR.
fn raw_reflections_held(key: &str, armed: bool) -> bool {
    armed && key == "reflection_quality"
}

/// The value the block takes for `key`: the one chosen, else 0 for a
/// skipped TAA ([`skip_game_taa`]), else none (the title's own).
///
/// With `CMAC_RT_GI_ULTRA_HOLD=1` an ultra global illumination becomes high
/// while the Ultra GI layer is not in ([`gi_ultra_held`]).
///
/// 2026-12-21: a TAA chosen off gives way to the title's own (`title`, or its default)
/// while an external upscaler runs: the title moves its camera by less than a pixel each
/// frame only with TAA on, and without that DLSS, FSR and XeSS have nothing new to build
/// a sharp picture from. The choice itself is kept.
fn effective_block_value(key: &str, explicit: Option<f64>, external_upscaler: bool, skip_taa: bool, title: Option<f64>) -> Option<f64> {
    if raw_reflections_held(key, crate::rrtitle::armed()) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| println!("settings       reflection_quality held at Ultra: raw reflections run only at that level"));
        return Some(3.0);
    }
    if key == "taa" && explicit == Some(0.0) && external_upscaler && !skip_taa && !allow_taa_off() {
        return Some(title.filter(|&v| v > 0.0).unwrap_or(1.0));
    }
    if key == "global_illumination_quality"
        && gi_ultra_hold()
        && let Some(high) = gi_ultra_held(explicit, title, crate::rtguards::gi_ultra_requested(), crate::rtguards::q3_ready())
    {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            println!(
                "settings       global illumination held at high in place of ultra (CMAC_RT_GI_ULTRA_HOLD=1): the ultra global \
                 illumination layer is not in (CMAC_RT_GI_ULTRA=1 and a restart)"
            );
        });
        return Some(high);
    }
    if explicit.is_some() {
        return explicit;
    }
    (key == "taa" && external_upscaler && skip_taa).then_some(0.0)
}

/// Ultra and high, as `global_illumination_quality` has them.
const GI_ULTRA: f64 = 3.0;
const GI_HIGH: f64 = 2.0;

/// `CMAC_RT_GI_ULTRA_HOLD=1` ([`gi_ultra_held`]); off unless asked, as a level
/// the player chose is not lowered by itself here.
fn gi_ultra_hold() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_RT_GI_ULTRA_HOLD").is_ok_and(|v| v.trim() == "1"))
}

/// High in place of an ultra global illumination, chosen or the title's own, unless the
/// Ultra GI layer (`crate::rtguards`) is asked for by its own switch (`requested`; the
/// experimental one does not count) and is in (`ready`); none where nothing is held.
fn gi_ultra_held(written: Option<f64>, title: Option<f64>, requested: bool, ready: bool) -> Option<f64> {
    (!(requested && ready) && written.or(title).is_some_and(|v| v >= GI_ULTRA)).then_some(GI_HIGH)
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    // (For the TAA skip, 2026-12-07.)
    let external_upscaler = cmac_gpu::dlss::external_active();
    let skip_taa = skip_game_taa();
    // The draw distance scale.
    let draw_scale = draw_scale_value(&s.opts);
    let mut ours = Vec::new();
    let mut own = Vec::new();
    // The two levels the title gets, for Beer RR's log line (`crate::rrtitle`).
    let (mut reflection, mut gi) = (None, None);
    for o in &mut s.opts {
        // The hold follows `object_detail_distance` (upstream #4079's
        // `LOD_KEY`; taken 2026-12-10 in place of our own fix of the same
        // slip, which matched the old `lod_scale` name too).
        if o.def.key == LOD_KEY {
            lod_want(o.written());
        }
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        if first {
            own.push((o.def.key, o.number(was)));
        }
        // The frame clock follows a cap of ours above 60 or uncapped
        // (`cmac_gpu::frame::cap`); the title's own cap, as before.
        if o.def.key == "frame_rate" {
            cmac_gpu::frame::cap(o.written().map(|v| v as u32));
        }
        let effective = effective_block_value(o.def.key, o.written(), external_upscaler, skip_taa, o.title.or(Some(was)));
        match o.def.key {
            "reflection_quality" => reflection = Some(effective.unwrap_or(was)),
            "global_illumination_quality" => gi = Some(effective.unwrap_or(was)),
            _ => {}
        }
        match effective {
            // A field the draw distance scale sets keeps the title's value read before
            // the scale was first written in.
            None if !first
                && o.title.is_some()
                && draw_scale.is_some()
                && is_draw_scale_controlled(o.def.key) => {}
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("CMAC_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (CMAC_FRAME_RATE)"
                    );
                }
            }
        }
    }
    // The title's own saved output size where nothing asks for one (2026-12-22).
    // SAFETY: the caller's block, as above.
    unsafe { output_fit::own(block, first) };
    if let Some(scale) = draw_scale {
        // SAFETY: the caller's block, writable, BLOCK_SIZE bytes.
        unsafe { apply_draw_scale(block, &s.opts, Some(scale)) };
        if first {
            ours.push(format!("draw_scale {}%", (scale * 100.0).round() as u32));
        }
    }
    // The cap now in the block, ours or the title's: the frame clock's
    // (upstream #3563, rc.4 line; kept beside the draw scale above in the
    // 2026-12-10 merge).
    for o in s.opts.iter().filter(|o| o.def.key == "frame_rate") {
        // SAFETY: the caller's block.
        if let Some(cap) = unsafe { get(block, o.def.target) } {
            cmac_gpu::frame::set_cap(cap as u32);
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
        println!("{}", title_values_line(&own));
    }
    drop(guard);
    // One atomic load unless Beer RR or its probe was asked for.
    crate::rrtitle::settings_applied(reflection, gi);
}

/// The line of the title's own value of every option at its first apply,
/// `key=value` in the options' order, for a launcher to show as "the
/// game's value". The separator is `", "`; a choice word may hold spaces
/// ("ultra performance") but none holds the separator, so a reader splits
/// on it.
fn title_values_line(pairs: &[(&str, String)]) -> String {
    let list: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("settings       the title's own values: {}", list.join(", "))
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`cmac_game::settings::When::Reset`).
///
/// The frame's ask is also where the world LOD scale is held
/// ([`lod_scale_once`]): every frame, whichever way the hand-over ends, so
/// a frame that hands nothing over still corrects the scale the title's
/// LOD start-up or its subsystem init has replaced; and after it, so the
/// frame that hands over a change of [`LOD_KEY`] holds the new value, not
/// the one it replaces.
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    // The F1 menu's cheats, made here on the game's update thread
    // (`crate::title_cheats`): two atomic loads when none waits.
    crate::title_cheats::update_point();
    // The hand-over first, then the hold, so the frame that hands over a
    // change holds the new value (upstream #4079, rc.4, taken 2026-12-10).
    // SAFETY: the caller's.
    unsafe { hand_over(manager) };
    lod_scale_once();
    // The ray tracing guards' look and Crisp's values: one atomic load where neither is
    // on.
    crate::rtguards::frame();
    // Beer RR's probe line (`CMAC_RR_RAW_PROBE`): one atomic load without it.
    crate::rrtitle::probe();
}

/// [`asking`]'s hand-over of a waiting change to the manager's set.
///
/// # Safety
/// As [`asking`].
unsafe fn hand_over(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    // (For the TAA skip, 2026-12-07.)
    let external_upscaler = cmac_gpu::dlss::external_active();
    let skip_taa = skip_game_taa();
    // A change of the draw distance scale, or of a field it sets put back to the title's
    // own, works the scale out again.
    let mut recalc_draw_scale = false;
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        // The hold follows the change now: the set may take it as no change
        // (the title's block already held that value), and then no apply
        // ([`applying`]) follows to update it, e.g. `1` to `default` with the
        // title's own `1` (upstream #4079; kept beside the draw scale below in
        // the 2026-12-10 merge).
        if o.def.key == LOD_KEY {
            lod_want(o.written());
        }
        if o.def.target == Target::DrawScale {
            recalc_draw_scale = true;
            given.push(format!("draw_scale={}", pick.map_or("default", |i| o.def.choices[i].text)));
        } else if o.def.target.in_block()
            // A typed value over the choice (the frame-rate cap's custom row,
            // 2026-12-12, [`Opt::typed`]).
            && let Some(v) =
                effective_block_value(o.def.key, o.typed.or_else(|| pick.map(|i| o.def.choices[i].value)), external_upscaler, skip_taa, o.title)
                    .or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
            if is_draw_scale_controlled(o.def.key) && pick.is_none() {
                recalc_draw_scale = true;
            }
        }
    }
    if recalc_draw_scale {
        let scale = draw_scale_value(&s.opts);
        // SAFETY: our copy, BLOCK_SIZE bytes.
        unsafe { apply_draw_scale(block, &s.opts, scale) };
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    #[cfg(feature = "diagnostics")]
    count::given(changed & 1 != 0);
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// Resolves the legacy UI surface size (`+0x63C/+0x640`) for sub-4K outputs. Only uses a
/// virtual HUD layout when `ultrawide_output` actually installed one, or the interface
/// size of the edits when they are in (`cmac_core::ULTRAWIDE_UI`, whose pause map is
/// drawn to that size); standard sub-4K Series X/S outputs (`2560x1440`, `1920x1080`,
/// `1664x936`, `1280x720`) use `(3840, 2160)` to match the patched UI memory pool.
fn legacy_ui_size(active_virtual: Option<(u32, u32)>) -> (u32, u32) {
    active_virtual.unwrap_or((3840, 2160))
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

#[cfg(test)]
// (Named apart from upstream's `tests` in the R5-3 merge, 2026-12-07.)
mod our_tests {
    use super::*;

    /// The source's `gi_ultra_stays_clamped_at_high_even_when_q3_ready_unless_opted_in`,
    /// for the hold as it is here; and with the switch not set nothing is held: an ultra
    /// choice stays ultra.
    #[test]
    fn ultra_global_illumination_is_held_at_high_only_when_asked() {
        // The source's six cases: the level the title is given.
        for (written, title, requested, ready, given) in [
            (Some(3.0), Some(2.0), false, true, Some(2.0)),
            (None, Some(3.0), false, true, Some(2.0)),
            (Some(2.0), Some(2.0), false, true, Some(2.0)),
            (Some(3.0), Some(2.0), true, true, Some(3.0)),
            (Some(3.0), Some(2.0), true, false, Some(2.0)),
            (None, Some(3.0), true, false, Some(2.0)),
        ] {
            assert_eq!(gi_ultra_held(written, title, requested, ready).or(written), given, "{written:?} {title:?} {requested} {ready}");
        }
        for (written, title) in [(Some(2.0), Some(3.0)), (Some(0.0), None), (None, Some(2.0)), (None, None)] {
            assert_eq!(gi_ultra_held(written, title, false, false), None, "{written:?} {title:?}");
        }
        assert_eq!(gi_ultra_held(None, Some(3.0), true, true), None, "the layer asked for and in: ultra is ultra");
        if std::env::var_os("CMAC_RT_GI_ULTRA_HOLD").is_none() {
            let value = |chosen, title| effective_block_value("global_illumination_quality", chosen, true, false, title);
            assert_eq!(value(Some(3.0), Some(2.0)), Some(3.0));
            assert_eq!(value(None, Some(3.0)), None);
        }
        // The two levels are the option's own.
        let def = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "global_illumination_quality").expect("the option");
        let level = |text: &str| def.choices.iter().find(|c| c.text == text).map(|c| c.value);
        assert_eq!((level("high"), level("ultra")), (Some(GI_HIGH), Some(GI_ULTRA)));
    }

    /// (Upstream b76c36ced's test, for the opt-in form; 2026-12-07.)
    #[test]
    fn taa_skip_follows_the_upscaler_and_a_chosen_value() {
        assert_eq!(effective_block_value("taa", None, true, true, Some(2.0)), Some(0.0));
        assert_eq!(effective_block_value("taa", None, false, true, Some(2.0)), None);
        assert_eq!(effective_block_value("taa", None, true, false, Some(2.0)), None);
        assert_eq!(effective_block_value("taa", Some(1.0), true, true, Some(2.0)), Some(1.0));
        assert_eq!(effective_block_value("taa", Some(2.0), true, true, Some(1.0)), Some(2.0));
        // Off, under an upscaler: the title's own, or its default; off as chosen without one.
        assert_eq!(effective_block_value("taa", Some(0.0), true, false, Some(2.0)), Some(2.0));
        assert_eq!(effective_block_value("taa", Some(0.0), true, false, Some(0.0)), Some(1.0));
        assert_eq!(effective_block_value("taa", Some(0.0), true, false, None), Some(1.0));
        assert_eq!(effective_block_value("taa", Some(0.0), false, false, Some(2.0)), Some(0.0));
        assert_eq!(effective_block_value("motion_blur", Some(0.0), true, false, Some(1.0)), Some(0.0));
        assert_eq!(effective_block_value("sharpen", None, true, true, None), None);
    }

    #[test]
    fn an_armed_boot_holds_the_reflections_at_ultra_and_no_other_option() {
        assert!(raw_reflections_held("reflection_quality", true));
        assert!(!raw_reflections_held("reflection_quality", false));
        assert!(!raw_reflections_held("mirror_quality", true));
        assert!(!raw_reflections_held("global_illumination_quality", true));
    }

    /// What reaches the title: Ultra while Beer RR is armed, whatever the row
    /// says; without it the row's value or the title's own, as before.
    #[test]
    fn the_reflections_level_is_the_rows_own_unless_beer_rr_is_armed() {
        let _serial = crate::rrtitle::title_guard::serial();
        let level = |chosen| effective_block_value("reflection_quality", chosen, true, false, Some(1.0));
        assert_eq!((level(None), level(Some(0.0)), level(Some(2.0))), (None, Some(0.0), Some(2.0)));
        {
            let _armed = crate::rrtitle::title_guard::ArmedAs::new(crate::rrtitle::TitleMode::Beer);
            assert_eq!((level(None), level(Some(0.0)), level(Some(2.0))), (Some(3.0), Some(3.0), Some(3.0)));
            assert_eq!(effective_block_value("global_illumination_quality", Some(1.0), true, false, Some(2.0)), Some(1.0));
        }
        assert_eq!((level(None), level(Some(0.0))), (None, Some(0.0)));
    }

    /// After a stand-down the reflections' level is handed over again, as the
    /// row, the variable or the title has it; nothing else is.
    #[test]
    fn a_stand_down_hands_the_reflections_own_level_over_again() {
        let _serial = test_globals();
        let def = SETTINGS.iter().find(|s| s.key == "reflection_quality").expect("the row exists");
        let last = def.choices.len() - 1;
        let was = QUEUED.load(Ordering::Relaxed);
        for (live, env, want) in [
            (true, None, Some(Some(0))),
            (true, Some(("x".to_owned(), def.choices[last].value)), Some(Some(last))),
            (false, None, None),
        ] {
            for wanted in [Some(0), None] {
                QUEUED.store(false, Ordering::Relaxed);
                let opt = Opt { def, wanted, running: wanted, queued: None, title: Some(1.0), env: env.clone(), typed: None };
                *state() = Some(State {
                    path: PathBuf::new(),
                    file: file::File::parse(""),
                    opts: vec![opt],
                    menu: menu::Menu::default(),
                    manager: None,
                    live,
                    applied: false,
                });
                raw_hold_ended();
                let queued = state().as_ref().unwrap().opts[0].queued;
                let want = if wanted.is_none() && env.is_none() && live { Some(None) } else { want };
                assert_eq!((queued, QUEUED.load(Ordering::Relaxed)), (want, live), "{live} {env:?} {wanted:?}");
            }
        }
        state().take();
        QUEUED.store(was, Ordering::Relaxed);
        raw_hold_ended();
    }

    /// Ray Reconstruction counts as the boot's upscaler only over DLSS, chosen
    /// or by the row's default.
    #[test]
    fn the_boot_upscaler_is_ray_reconstruction_only_over_dlss() {
        use cmac_gpu::dlss::{DITTO, DLSS, DLSS_RR, FSR, OWN, XESS};
        assert_eq!(boot_upscaler_of(None, true), Some(DLSS_RR));
        assert_eq!(boot_upscaler_of(Some(DLSS), true), Some(DLSS_RR));
        assert_eq!((boot_upscaler_of(None, false), boot_upscaler_of(Some(DLSS), false)), (None, Some(DLSS)));
        for other in [OWN, FSR, DITTO, XESS] {
            assert_eq!(boot_upscaler_of(Some(other), true), Some(other));
            assert_eq!(boot_upscaler_of(Some(other), false), Some(other));
        }
    }

    /// Scale variables: a percent or a number, in range only.
    #[test]
    fn a_scale_variable_takes_a_percent_or_a_number_in_range() {
        assert_eq!(parse_scale_env("75%", 0.2, 1.5), Some(0.75));
        assert_eq!(parse_scale_env(" 125 % ", 0.2, 1.5), Some(1.25));
        assert_eq!(parse_scale_env("0.5", 0.2, 1.5), Some(0.5));
        assert_eq!(parse_scale_env("10%", 0.2, 1.5), None);
        assert_eq!(parse_scale_env("0", 0.0, 1.5), Some(0.0));
        assert_eq!(parse_scale_env("200%", 0.0, 1.5), None);
        assert_eq!(parse_scale_env("lots", 0.0, 1.5), None);
        assert_eq!(parse_scale_env("NaN", 0.0, 1.5), None);
    }

    /// The draw distance scale's fields: distances scaled and clamped, the cull size
    /// raised below 100% only, nothing without a scale.
    #[test]
    fn the_draw_scale_scales_distances_and_raises_the_cull_below_full() {
        assert_eq!(draw_scaled("object_detail_distance", 2.0, Some(0.5)), 1.0);
        assert_eq!(draw_scaled("object_detail_distance", 2.0, Some(1.5)), 3.0);
        assert_eq!(draw_scaled("object_detail_distance", 0.5, Some(0.2)), 0.15);
        assert_eq!(draw_scaled("grass_lod", 1.0, Some(0.2)), 0.2);
        assert_eq!(draw_scaled("grass_lod", 0.0, Some(0.5)), 0.0);
        assert_eq!(draw_scaled("small_cull_threshold", 1.0, Some(0.5)), 2.0);
        assert_eq!(draw_scaled("small_cull_threshold", 0.0, Some(0.2)), 2.0);
        assert_eq!(draw_scaled("small_cull_threshold", 1.0, Some(1.5)), 1.0);
        assert_eq!(draw_scaled("object_detail_distance", 2.0, None), 2.0);
        assert_eq!(draw_scaled("taa", 1.0, Some(0.5)), 1.0);
        assert!(is_draw_scale_controlled("object_detail_distance"));
        assert!(!is_draw_scale_controlled("lod_scale"));
    }

    #[test]
    fn any_size_takes_even_sizes_in_range_only() {
        assert_eq!(parse_any_size("3440x1440").map(size_of), Some((3440, 1440)));
        assert_eq!(parse_any_size(" 5120 X 2160 ").map(size_of), Some((5120, 2160)));
        assert_eq!(parse_any_size("3441x1440"), None);
        assert_eq!(parse_any_size("800x600"), None);
        assert_eq!(parse_any_size("8000x4000"), None);
        assert_eq!(parse_any_size("wide"), None);
    }

    #[test]
    fn a_preset_covers_its_levels_and_console_gives_them_back() {
        let opts: Vec<Opt> = SETTINGS
            .iter()
            .map(|def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None, typed: None })
            .collect();
        let high = preset_picks(&opts, 3.0);
        // (The ten levels and, since 2026-12-12, the twenty High raises.)
        assert_eq!(high.len(), cmac_game::settings::PRESET_KEYS.len() + cmac_game::settings::HIGH_RAISES.len());
        let sun = opts.iter().position(|o| o.def.key == "directional_shadow_quality").unwrap();
        let level = |picks: &[(usize, Pick)]| picks.iter().find(|p| p.0 == sun).unwrap().1.map(|i| opts[sun].def.choices[i].value);
        assert_eq!(level(&high), Some(3.0));
        assert_eq!(level(&preset_picks(&opts, 0.0)), Some(1.0));
        assert!(preset_picks(&opts, 2.0).iter().all(|p| p.1.is_none()));
    }

    #[test]
    fn high_raises_the_rest_to_high_and_never_lowers() {
        // (2026-12-12: with the preset on high they stayed at the console's.)
        let mut opts: Vec<Opt> = SETTINGS
            .iter()
            .map(|def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None, typed: None })
            .collect();
        let at = |key: &str| SETTINGS.iter().position(|s| s.key == key).unwrap();
        let (gi, refl, rt) = (at("global_illumination_quality"), at("reflection_quality"), at("rt_local_shadows"));
        // The title's own: reflections low, global illumination already ultra.
        opts[refl].title = Some(0.0);
        opts[gi].title = Some(3.0);
        let value = |picks: &[(usize, Pick)], o: usize| picks.iter().find(|p| p.0 == o).map(|p| p.1.map(|i| opts[o].def.choices[i].value));
        let high = preset_picks(&opts, 3.0);
        assert_eq!(value(&high, refl), Some(Some(2.0)), "low reflections raised to high");
        assert_eq!(value(&high, gi), Some(None), "ultra left as the title has it");
        assert_eq!(value(&high, rt), None, "ray-traced shadows not touched");
        // Console after High gives them back; so do Low and Medium.
        for preset in [0.0, 1.0, 2.0] {
            assert_eq!(value(&preset_picks(&opts, preset), refl), Some(None), "{preset}");
        }
        // Every raise is a quality level with a high to pick.
        for key in cmac_game::settings::HIGH_RAISES {
            assert!(opts[at(key)].def.choices.iter().any(|c| c.value == 2.0), "{key}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use cmac_game::settings::{BLOCK_SIZE, SETTINGS, Setting, Target, size_of};

    use super::{
        // (LOD_KEY to test_globals: upstream #4079's tests, 2026-12-10.)
        LOD_KEY, LOD_SCALE_AT, LOD_WANT, Opt, Pick, QUEUED, State, applying, asking, env, file, get,
        legacy_ui_size, lod_hold, lod_say, menu, parse, put, state, test_globals,
        // (Upstream #3401's tests, 2026-12-11.)
        env_with,
        // (What a turn lends, 2026-12-26.)
        lent_changes, lent_choice,
        // (Mud-Vision, 2026-12-29.)
        MUD_VISION, MUD_VISION_VALUE, amd_only_choice, display_choice, generator_asked, mud_vision_value,
    };

    // 2026-12-18: these choices are live and owned by the layer. In particular "auto"
    // must stay distinct from the off-by-default mode.
    #[test]
    fn rain_and_performance_alerts_round_trip_as_live_choices() {
        for (key, value, number, default) in [
            ("rain_fix", "on", 1.0, "on"),
            ("rain_fix", "off", 0.0, "on"),
            ("perf_alerts", "auto", 1.0, "off"),
            ("perf_alerts", "always", 2.0, "off"),
        ] {
            let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
            assert_eq!(def.when, cmac_game::settings::When::Now);
            assert!(!def.target.in_block());
            assert_eq!(def.target.layer_default(), Some(default));
            assert_eq!(def.env, None);
            assert_eq!(parse(def, "default"), Some(None));
            let mut file = file::File::parse("");
            file.set(key, value, def.page);
            let saved = file::File::parse(&file.text());
            let path = std::env::temp_dir().join("cmac-rain-alert-test").join("settings.ini");
            let opts = super::startup_options(&path, &saved);
            let option = opts.iter().find(|o| o.def.key == key).unwrap();
            assert_eq!(option.def.choices[option.wanted.unwrap()].value, number);
        }
    }

    // 2026-12-18: verify F1's saved choices survive startup as independent
    // axis values, with the original settings file spelling even in translation.
    #[test]
    fn stick_preferences_round_trip_through_the_settings_file() {
        let rows = [
            ("left_stick_sensitivity", "25%", 0.25),
            ("left_stick_curve", "linear", 0.0),
            ("right_stick_sensitivity", "175%", 1.75),
            ("right_stick_curve", "quadratic", 1.0),
        ];
        let mut file = file::File::parse("[picture]\nleft_stick_sensitivity = 100%\n");
        for (key, text, _) in rows {
            let setting = SETTINGS.iter().find(|s| s.key == key).unwrap();
            file.set(key, text, setting.page);
        }
        let reloaded = file::File::parse(&file.text());
        let path = std::env::temp_dir().join(format!("cmac-stick-test-{}", std::process::id())).join("settings.ini");
        let opts = super::startup_options(&path, &reloaded);
        for (key, text, expected) in rows {
            let o = opts.iter().find(|o| o.def.key == key).unwrap();
            let pick = o.def.choices[o.wanted.unwrap()];
            assert_eq!(pick.text, text);
            assert_eq!(pick.value, expected);
            assert_eq!(parse(o.def, "default"), Some(None));
        }
    }

    /// DLSS 5's ten rows from the settings file to the presenter's asks and back. What
    /// the launcher handed over is applied as at the start, a change in F1 applies at
    /// once and is saved beside the player's own lines, and default brings every row
    /// back. In a process of its own (`with_controls`): the asks are the whole process's.
    #[test]
    fn neural_rendering_round_trips_launcher_and_f1_choices() {
        use cmac_gpu::dlss::nr;
        super::look::tests::with_controls(b"", |s, _| {
            let launcher = "[picture]\nneural_rendering = off\nneural_rendering_scale = 75%\nneural_rendering_passes = 2x\nneural_rendering_style = standard\nneural_rendering_strength = 60%\nneural_rendering_detail = 50%\nneural_rendering_local_tone = 75%\nneural_rendering_skin_detail = 25%\nneural_rendering_auto_mask = off\nneural_rendering_preset = B\n; keep\n";
            std::fs::write(&s.path, launcher).unwrap();
            s.file = file::File::parse(launcher);
            s.opts = super::startup_options(&s.path, &s.file);
            let all = [
                Target::NeuralRendering,
                Target::NeuralRenderingScale,
                Target::NeuralRenderingPasses,
                Target::NeuralRenderingStyle,
                Target::NeuralRenderingStrength,
                Target::NeuralRenderingDetail,
                Target::NeuralRenderingLocalTone,
                Target::NeuralRenderingSkinDetail,
                Target::NeuralRenderingAutoMask,
                Target::NeuralRenderingPreset,
            ]
            .map(|target| s.opts.iter().position(|o| o.def.target == target).unwrap());
            // As `load` applies the file at the start.
            for i in all {
                let o = &mut s.opts[i];
                assert!(o.def.env.is_none() && o.env.is_none(), "{}", o.def.key);
                assert_eq!(o.when(false), cmac_game::settings::When::Now, "{}", o.def.key);
                o.running = o.wanted;
                super::ours(o.def.target, o.written());
            }
            let asks = || {
                (nr::asked(), nr::scale(), nr::passes(), nr::style(), nr::strength(), nr::detail(), nr::local_tone(), nr::skin_detail(), nr::auto_mask(), nr::preset())
            };
            assert_eq!(asks(), (false, 0.75, 2, nr::STYLE_STANDARD, 0.6, 0.5, 0.75, 0.25, false, nr::PRESET_B));
            // F1's changes, each at once.
            for (i, pick) in all.into_iter().zip([1, 2, 2, 2, 3, 3, 2, 4, 1, 1]) {
                menu::change(s, i, Some(pick));
            }
            assert_eq!(asks(), (true, 0.5, 3, nr::STYLE_CINEMATIC, 0.4, 0.25, 0.5, 0.75, true, nr::PRESET_A));
            let saved = std::fs::read_to_string(&s.path).unwrap();
            assert!(saved.contains("; keep"), "{saved}");
            let reread = super::startup_options(&s.path, &file::File::parse(&saved));
            let values = all.map(|i| reread[i].wanted.map(|pick| reread[i].def.choices[pick].value));
            assert_eq!(values, [1.0, 0.5, 3.0, 2.0, 0.4, 0.25, 0.5, 0.75, 1.0, 1.0].map(Some));
            // Default brings every row back, the style to natural.
            for i in all {
                menu::change(s, i, None);
            }
            assert_eq!(asks(), (false, 1.0, 1, nr::STYLE_NATURAL, 1.0, 1.0, 0.0, -1.0, true, nr::PRESET_AUTO));
        });
    }

    #[test]
    fn output_size_parses_exact_and_shorthand_presets() {
        let res = SETTINGS
            .iter()
            .find(|s| matches!(s.target, Target::OutputSize { .. }))
            .expect("resolution setting exists");
        let parsed_dims = |raw: &str| {
            parse(res, raw)
                .flatten()
                .map(|idx| size_of(res.choices[idx].value))
        };
        assert_eq!(parsed_dims("2560x1440"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1440p"), Some((2560, 1440)));
        assert_eq!(parsed_dims("1080P"), Some((1920, 1080)));
        assert_eq!(parsed_dims("936p"), Some((1664, 936)));
        assert_eq!(parsed_dims("720p"), Some((1280, 720)));
        assert_eq!(parsed_dims("4k"), Some((3840, 2160)));
        assert_eq!(parsed_dims("2160p"), Some((3840, 2160)));
        assert_eq!(parse(res, "default"), Some(None));
        assert_eq!(parse(res, "800x600"), None);
    }

    #[test]
    fn legacy_ui_size_only_uses_active_virtual_hud() {
        assert_eq!(legacy_ui_size(None), (3840, 2160));
        assert_eq!(legacy_ui_size(Some((5160, 2160))), (5160, 2160));
    }

    /// The hold writes only when the title's value differs from what was
    /// asked for: a correction says its line once, an equal value and a run
    /// with nothing asked for are silent, and the log stops at sixteen.
    #[test]
    fn the_lod_hold_corrects_only_a_differing_value_and_says_it_sixteen_times() {
        let mut cell = 1.0f32.to_bits();
        let at = std::ptr::addr_of_mut!(cell) as usize;
        let read = || unsafe { (at as *const u32).read_volatile() };
        // The title's LOD start-up stored 1.0: the asked 2.0 goes back, once.
        assert_eq!(lod_hold(2.0f32.to_bits(), at), Some(1.0f32.to_bits()));
        assert_eq!(f32::from_bits(read()), 2.0);
        // Already the asked value: nothing written, nothing said.
        assert_eq!(lod_hold(2.0f32.to_bits(), at), None);
        // Nothing asked for: the title's own value stays as it is.
        assert_eq!(lod_hold(0, at), None);
        assert_eq!(f32::from_bits(read()), 2.0);
        // No global installed yet: nothing.
        assert_eq!(lod_hold(2.0f32.to_bits(), 0), None);
        let said = std::sync::atomic::AtomicU8::new(0);
        for i in 0..16 {
            assert!(lod_say(&said), "line {i}");
        }
        assert_eq!(said.load(Ordering::Relaxed), 16);
        assert!(!lod_say(&said), "sixteen lines a run");
        assert_eq!(said.load(Ordering::Relaxed), 16);
    }

    // Upstream #4079's tests (release/v1.3.1 rc.4, taken 2026-12-10): the hold
    // follows `object_detail_distance`, at each apply and each live change.
    /// The option the LOD hold follows, and the index of its choice `text`.
    fn lod_setting() -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == LOD_KEY).expect("the LOD hold's option exists")
    }

    fn lod_choice(text: &str) -> usize {
        lod_setting().choices.iter().position(|c| c.text == text).expect("a choice of it")
    }

    fn lod_opt(pick: Pick) -> Opt {
        Opt {
            def: lod_setting(),
            wanted: pick,
            running: pick,
            queued: None,
            title: None,
            env: None,
            typed: None,
        }
    }

    fn install(opts: Vec<Opt>, manager: Option<&'static cmac_game::hooks::SettingsManager>) {
        *state() = Some(State {
            path: PathBuf::new(),
            file: file::File::parse(""),
            opts,
            menu: menu::Menu::default(),
            manager,
            live: manager.is_some(),
            applied: false,
        });
    }

    /// The LOD hold's globals as a test found them, put back however it
    /// ends (a panic included), so no other test sees its values.
    struct LodGlobals(u32, usize, bool);

    impl LodGlobals {
        fn save() -> Self {
            Self(
                LOD_WANT.load(Ordering::Relaxed),
                LOD_SCALE_AT.load(Ordering::Relaxed),
                QUEUED.load(Ordering::Relaxed),
            )
        }
    }

    impl Drop for LodGlobals {
        fn drop(&mut self) {
            LOD_WANT.store(self.0, Ordering::Relaxed);
            LOD_SCALE_AT.store(self.1, Ordering::Relaxed);
            QUEUED.store(self.2, Ordering::Relaxed);
            state().take();
        }
    }

    /// A word of a turn is an option that takes effect at once with one of its choices' texts.
    #[test]
    fn a_turn_lends_only_what_takes_effect_at_once() {
        let opts = [lod_opt(None)];
        let half = lod_choice("0.5");
        assert_eq!(lent_choice(&opts, true, "object_detail_distance=0.5"), Some((0, Some(half))));
        assert_eq!(lent_choice(&opts, true, " object_detail_distance = 0.5 "), Some((0, Some(half))));
        for word in ["object_detail_distance", "object_detail_distance=much", "no_such_option=1"] {
            assert_eq!(lent_choice(&opts, true, word), None, "{word}");
        }
        assert_eq!(lent_choice(&opts, false, "object_detail_distance=0.5"), None, "at the next start only");
        let fixed = [Opt { env: Some(("1".into(), 1.0)), ..lod_opt(None) }];
        assert_eq!(lent_choice(&fixed, true, "object_detail_distance=0.5"), None, "a variable fixes it");
    }

    /// What a turn lent goes back to what the run had, also over turns in a row that lend the same.
    #[test]
    fn what_a_turn_lent_goes_back() {
        let had = |i: usize| Some(i + 100);
        let mut lent = Vec::new();
        assert_eq!(lent_changes(&mut lent, &[(1, Some(5)), (2, None)], had), [(1, Some(5)), (2, None)]);
        // Option 1 is lent again, now running at the 5 lent; its own stays known.
        assert_eq!(lent_changes(&mut lent, &[(1, Some(6))], |_| Some(5)), [(2, Some(102)), (1, Some(6))]);
        assert_eq!(lent, [(1, Some(101))]);
        assert_eq!(lent_changes(&mut lent, &[], |_| Some(6)), [(1, Some(101))]);
        assert!(lent.is_empty() && lent_changes(&mut lent, &[], |_| None).is_empty());
    }

    /// #2309 renamed `lod_scale` to `object_detail_distance`: the hold
    /// follows the option by that key, so the key must name an option of
    /// the title's block that carries a scale.
    #[test]
    fn the_lod_hold_follows_an_option_that_exists() {
        let s = lod_setting();
        assert_eq!(s.key, "object_detail_distance");
        assert!(s.target.in_block());
        for text in ["0.5", "0.75", "1"] {
            let _ = lod_choice(text);
        }
        assert!(SETTINGS.iter().all(|s| s.key != "lod_scale"), "the old key is back as an option");
    }

    /// The title's apply sets what the hold wants: the option's value when
    /// one is configured, nothing (`0`) at default.
    #[test]
    fn applying_sets_the_lod_want_from_object_detail_distance() {
        let _globals = test_globals();
        let _saved = LodGlobals::save();
        let want_after_apply = |pick: Pick| {
            install(vec![lod_opt(pick)], None);
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            unsafe { applying(copy.as_mut_ptr().cast::<u8>()) };
            state().take();
            LOD_WANT.load(Ordering::Relaxed)
        };
        LOD_WANT.store(0, Ordering::Relaxed);
        assert_eq!(want_after_apply(Some(lod_choice("0.75"))), 0.75f32.to_bits());
        assert_eq!(want_after_apply(None), 0, "default asks for nothing");
        assert_eq!(want_after_apply(Some(lod_choice("1"))), 1.0f32.to_bits());
    }

    /// Sets made by the fake manager's set ([`fake_set`]).
    static SETS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// The title's set as it answers when the block equals its current one:
    /// no change, so no apply follows.
    extern "system" fn fake_set(_manager: usize, _block: usize) -> u8 {
        SETS.fetch_add(1, Ordering::Relaxed);
        0
    }

    /// A live change of the option in the F10 menu, handed over at the
    /// manager's condition ([`asking`]), moves the hold at once and in the
    /// same frame, even when the title's set takes it as no change (no
    /// apply follows): 0.75 to 0.5, then 1 to default with the title's own
    /// value 1, which left the hold stuck at 1 before. A frame whose
    /// hand-over waits (the manager busy) still holds the value it had.
    #[test]
    fn a_live_change_moves_the_lod_hold_in_its_own_frame() {
        use cmac_game::hooks::{Function, SettingsManager};
        let _globals = test_globals();
        let _saved = LodGlobals::save();
        const NONE: Function = Function { rva: 0, entry: &[], rip_relative: &[] };
        let m: &'static SettingsManager = Box::leak(Box::new(SettingsManager {
            apply: NONE,
            update: NONE,
            needs_update: NONE,
            current_at: 16,
            pending_flag_at: 8,
            restart_flag_at: 9,
            set_slot: 0,
        }));
        // The manager: its vtable at +0, its flags at +8 and +9, its current
        // block from +16. Leaked, as the title's is never freed.
        type Set = extern "system" fn(usize, usize) -> u8;
        let vtable: &'static [usize; 1] = Box::leak(Box::new([fake_set as Set as usize]));
        let at = Box::leak(vec![0u128; 1 + BLOCK_SIZE.div_ceil(16)].into_boxed_slice()).as_mut_ptr()
            as usize;
        // SAFETY: the first word of our manager, aligned (u128s).
        unsafe { (at as *mut usize).write(vtable.as_ptr() as usize) };
        // SAFETY: the pending flag's byte of our manager.
        let busy = |on: bool| unsafe { ((at + 8) as *mut u8).write(u8::from(on)) };
        // The title's global, leaked: the hold may write it from any frame.
        let scale: &'static std::sync::atomic::AtomicU32 =
            Box::leak(Box::new(std::sync::atomic::AtomicU32::new(1.0f32.to_bits())));
        LOD_SCALE_AT.store(scale.as_ptr() as usize, Ordering::Relaxed);
        let held = || f32::from_bits(scale.load(Ordering::Relaxed));
        let want = || LOD_WANT.load(Ordering::Relaxed);
        let queue = |pick: Pick| {
            state().as_mut().unwrap().opts[0].queued = Some(pick);
            QUEUED.store(true, Ordering::Release);
        };
        let running = || state().as_ref().unwrap().opts[0].running;
        // SAFETY: our manager, laid out as `m` says.
        let frame = || unsafe { asking(at) };

        let mut opt = lod_opt(Some(lod_choice("0.75")));
        opt.title = Some(1.0);
        install(vec![opt], Some(m));
        QUEUED.store(false, Ordering::Release);
        super::lod_want(Some(0.75));
        // A frame with nothing to hand over still holds the scale.
        frame();
        assert_eq!(held(), 0.75);

        // 0.75 to 0.5 while the manager is busy: nothing handed over, the
        // old value held.
        queue(Some(lod_choice("0.5")));
        busy(true);
        scale.store(1.0f32.to_bits(), Ordering::Relaxed);
        frame();
        assert_eq!(held(), 0.75, "the hold runs on the frame that waits");
        assert_eq!(want(), 0.75f32.to_bits());
        assert!(QUEUED.load(Ordering::Acquire));
        // Then handed over: the new value held in that frame.
        busy(false);
        let sets = SETS.load(Ordering::Relaxed);
        frame();
        assert_eq!(SETS.load(Ordering::Relaxed), sets + 1, "handed to the set");
        assert!(!QUEUED.load(Ordering::Acquire));
        assert_eq!(running(), Some(lod_choice("0.5")));
        assert_eq!(want(), 0.5f32.to_bits());
        assert_eq!(held(), 0.5, "the transition frame holds the new value");

        // 0.5 to 1, then 1 to default, the title's own value 1: the set sees
        // no change, no apply follows, and the hold lets go.
        queue(Some(lod_choice("1")));
        frame();
        assert_eq!(want(), 1.0f32.to_bits());
        assert_eq!(held(), 1.0);
        queue(None);
        frame();
        assert_eq!(running(), None);
        assert_eq!(want(), 0, "default asks for nothing");
        // The title's own LOD start-up or init now has its way.
        scale.store(0.25f32.to_bits(), Ordering::Relaxed);
        frame();
        assert_eq!(held(), 0.25);
    }

    // Upstream #4406's test (f69f15d4, taken 2026-12-10).
    /// The line of the title's own values: `key=value`, in order, split on
    /// `", "`.
    #[test]
    fn title_values_line_lists_every_pair_in_order() {
        let pairs = [
            ("taa", "high".to_owned()),
            ("resolution", "2560x1440".to_owned()),
            ("upscaler", "ultra performance".to_owned()),
        ];
        assert_eq!(
            super::title_values_line(&pairs),
            "settings       the title's own values: taa=high, resolution=2560x1440, upscaler=ultra performance"
        );
        assert!(super::title_values_line(&[]).ends_with("values: "));
    }

    /// The title's first [`applying`] of a block holding its own `taa`:
    /// with `taa` at default the block keeps the title's value (nothing of
    /// ours goes in); an explicit 0, 1 or 2 is written over it. Either way
    /// the title's value is read first.
    #[test]
    fn taa_at_default_leaves_the_titles_value_untouched() {
        let _held = test_globals();
        let taa = SETTINGS
            .iter()
            .find(|s| s.key == "taa")
            .expect("setting exists");
        let values: Vec<f64> = taa.choices.iter().map(|c| c.value).collect();
        assert_eq!(values, [0.0, 1.0, 2.0]);
        // Non-zero title value (`1` or `2` depending on profile).
        const TITLE: f64 = 2.0;
        // With `taa` at `pick`: the block's `taa` after the apply, and the
        // title's value as read.
        let apply = |pick: Pick| {
            *state() = Some(State {
                path: PathBuf::new(),
                file: file::File::parse(""),
                opts: vec![Opt {
                    def: taa,
                    wanted: pick,
                    running: pick,
                    queued: None,
                    title: None,
                    env: None,
                    typed: None,
                }],
                menu: menu::Menu::default(),
                manager: None,
                live: false,
                applied: false,
            });
            let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
            let block = copy.as_mut_ptr().cast::<u8>();
            // SAFETY: our copy, BLOCK_SIZE bytes, on this thread only.
            let after = unsafe {
                put(block, taa.target, TITLE);
                applying(block);
                get(block, taa.target)
            };
            let title = state().take().and_then(|s| s.opts[0].title);
            (after, title)
        };
        assert_eq!(apply(None), (Some(TITLE), Some(TITLE)));
        for (i, c) in taa.choices.iter().enumerate() {
            assert_eq!(apply(Some(i)), (Some(c.value), Some(TITLE)), "taa {}", c.text);
        }
    }

    /// AMD Anti-Lag 2's row: its two values by their text and by the documented
    /// variable's numbers.
    #[test]
    fn antilag2_takes_its_two_values_by_text_or_number() {
        let s = SETTINGS.iter().find(|s| s.key == "antilag2").expect("the anti-lag option");
        assert_eq!(s.target, Target::AntiLag2);
        assert_eq!(s.env, Some("CMAC_ANTILAG2"));
        assert_eq!(parse(s, "off"), Some(Some(0)));
        assert_eq!(parse(s, "on"), Some(Some(1)));
        assert_eq!(parse(s, "0"), Some(Some(0)));
        assert_eq!(parse(s, "1"), Some(Some(1)));
        assert_eq!(parse(s, "boost"), None);
    }

    /// `upscaler_mode` read from a variable of its own, so no other test
    /// or the user's environment can race it.
    fn scale_from_env(value: &str) -> Option<(String, f64)> {
        const VAR: &str = "CMAC_TEST_663_UPSCALER_SCALE";
        let def = SETTINGS
            .iter()
            .find(|s| s.target == Target::UpscalerScale)
            .unwrap();
        let s = Setting {
            env: Some(VAR),
            ..*def
        };
        // SAFETY: only this test reads or writes this variable.
        unsafe { std::env::set_var(VAR, value) };
        let got = env(&s);
        // SAFETY: as above.
        unsafe { std::env::remove_var(VAR) };
        got
    }

    /// The option `key` read from a variable of this test's own.
    fn from_env(key: &str, var: &'static str, value: &str) -> Option<f64> {
        let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
        assert!(def.env.is_some(), "{key} has no variable");
        let s = Setting { env: Some(var), ..*def };
        // SAFETY: only the one test that names this variable reads or writes it.
        unsafe { std::env::set_var(var, value) };
        let got = env(&s).map(|(_, v)| v);
        // SAFETY: as above.
        unsafe { std::env::remove_var(var) };
        got
    }

    #[test]
    fn the_effect_rows_and_motion_blur_have_no_variable() {
        for key in ["vignette", "film_grain", "lens_flares", "motion_blur"] {
            let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
            assert_eq!(def.env, None, "{key}");
            assert!(env(def).is_none(), "{key}");
        }
    }

    /// Rows' variables: the effects as switches, the world sliders as a percent or a
    /// number in their range, the cap's 20.
    #[test]
    fn vodkas_rows_read_their_variables() {
        assert_eq!(from_env("depth_of_field", "CMAC_TEST_VODKA_DOF", "0"), Some(0.0));
        assert_eq!(from_env("aim_vignette", "CMAC_TEST_VODKA_AIM", "off"), Some(0.0));
        assert_eq!(from_env("dark_edges", "CMAC_TEST_VODKA_EDGES", "on"), Some(1.0));
        assert_eq!(from_env("heat_haze", "CMAC_TEST_VODKA_HAZE", "maybe"), None);
        assert_eq!(from_env("draw_scale", "CMAC_TEST_VODKA_DRAW", "60%"), Some(0.6));
        assert_eq!(from_env("draw_scale", "CMAC_TEST_VODKA_DRAW_LOW", "0.1"), None);
        assert_eq!(from_env("crowd_density", "CMAC_TEST_VODKA_CROWD", "0"), Some(0.0));
        assert_eq!(from_env("traffic_density", "CMAC_TEST_VODKA_TRAFFIC", "1.25"), Some(1.25));
        assert_eq!(from_env("frame_rate", "CMAC_TEST_VODKA_RATE", "20"), Some(20.0));
    }

    /// 5x and 6x: the row's two new choices, by their text and by the variable's numbers;
    /// every value there was reads as it did, and nothing above 6x is a value.
    #[test]
    fn frame_generation_reads_five_and_six_times() {
        const VAR: &str = "CMAC_TEST_FG_TIMES";
        for (text, value) in [
            ("off", 0.0), ("0", 0.0), ("1", 1.0), ("2", 1.0), ("2x", 1.0), ("3", 2.0), ("3x", 2.0), ("4", 3.0), ("4x", 3.0),
            ("5", 4.0), ("5x", 4.0), ("6", 5.0), ("6x", 5.0), ("6X", 5.0), (" 5x ", 4.0),
        ] {
            assert_eq!(from_env("frame_generation", VAR, text), Some(value), "{text:?}");
        }
        for text in ["7", "7x", "8x", "1x", "on"] {
            assert_eq!(from_env("frame_generation", VAR, text), None, "{text:?}");
        }
        // The row's choices, in order: the menu (F1) steps through exactly these.
        let def = SETTINGS.iter().find(|s| s.key == "frame_generation").unwrap();
        let texts: Vec<&str> = def.choices.iter().map(|c| c.text).collect();
        assert_eq!(texts, ["off", "2x", "3x", "4x", "5x", "6x"]);
        let values: Vec<f64> = def.choices.iter().map(|c| c.value).collect();
        assert_eq!(values, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0], "a choice's value is the frames generated");
        // The row is still unset in a new file: off until a player says so.
        let file = file::File::parse(&file::default_text());
        let entry = file.entries().find(|e| e.key == "frame_generation").expect("the row is in the file");
        assert_eq!(parse(def, entry.value), Some(None), "frame_generation = {}", entry.value);
    }

    // (cmac's two HDR row tests are left out with the rows, 2026-12-09.)
    #[test]
    fn a_number_field_keeps_its_variables_range() {
        // `CMAC_FRAME_RATE` is a field too, and no switch.
        const VAR: &str = "CMAC_TEST_CAMERA_FRAME_RATE";
        assert_eq!(from_env("frame_rate", VAR, "144"), Some(144.0));
        assert_eq!(from_env("frame_rate", VAR, "off"), None);
        // 0 is a choice here: uncapped (Mudskipper's, 2026-12-08; cmac has
        // 30, 40 and 60 only). Merged 2026-12-09.
        assert_eq!(from_env("frame_rate", VAR, "0"), Some(0.0));
    }

    #[test]
    fn the_effect_and_hdr_rows_are_at_default_in_a_new_settings_file() {
        // Nothing is asked of the title or the layer until a player says so.
        let file = file::File::parse(&file::default_text());
        // (No HDR rows here: HDR stays removed, R5-5; merged 2026-12-09.)
        for key in ["vignette", "film_grain", "lens_flares", "motion_blur"] {
            let def = SETTINGS.iter().find(|s| s.key == key).unwrap();
            let entry = file.entries().find(|e| e.key == key).unwrap_or_else(|| panic!("{key} is not in the file"));
            assert_eq!(parse(def, entry.value), Some(None), "{key} = {}", entry.value);
        }
    }

    #[test]
    fn upscaler_scale_env_takes_the_choice_names() {
        assert_eq!(
            scale_from_env("quality"),
            Some(("quality".to_owned(), 2.0 / 3.0))
        );
        assert_eq!(
            scale_from_env(" Ultra Performance "),
            Some(("Ultra Performance".to_owned(), 1.0 / 3.0))
        );
        assert_eq!(scale_from_env("NATIVE"), Some(("NATIVE".to_owned(), 1.0)));
        // A number still works, in range only.
        assert_eq!(scale_from_env("0.75"), Some(("0.75".to_owned(), 0.75)));
        assert_eq!(scale_from_env("0.2"), None);
        assert_eq!(scale_from_env("junk"), None);
    }

    fn opt_with_title(key: &str, title: f64) -> Opt {
        let def = SETTINGS.iter().find(|s| s.key == key).expect("setting exists");
        Opt { def, wanted: None, running: None, queued: None, title: Some(title), env: None, typed: None }
    }

    /// (2026-12-12, the typed frame-rate cap) A typed cap goes
    /// in over the cap's choice and under a variable's; only 20 to 500 is one.
    #[test]
    fn a_typed_cap_is_written_over_the_choice() {
        let def = SETTINGS.iter().find(|s| s.key == "frame_rate").expect("frame_rate");
        let mut o = Opt { def, wanted: Some(3), running: Some(3), queued: None, title: None, env: None, typed: None };
        assert_eq!(o.written(), Some(def.choices[3].value));
        o.typed = Some(75.0);
        assert_eq!(o.written(), Some(75.0));
        o.env = Some(("30".to_owned(), 30.0));
        assert_eq!(o.written(), Some(30.0));
        assert_eq!(menu::typed_cap_of(" 75 "), Some(75));
        assert_eq!(menu::typed_cap_of("20"), Some(20));
        assert_eq!(menu::typed_cap_of("500"), Some(500));
        assert_eq!(menu::typed_cap_of("19"), None);
        assert_eq!(menu::typed_cap_of("501"), None);
        assert_eq!(menu::typed_cap_of("fast"), None);
    }

    #[test]
    fn quality_title_values_name_custom_and_special_without_offering_them() {
        let vol_custom = opt_with_title("volumetrics_quality", 4.0);
        let vol_special = opt_with_title("volumetrics_quality", 5.0);
        let ssro = opt_with_title("ssro_sample_count", 4.0);

        assert_eq!(vol_custom.number(4.0), "custom");
        assert_eq!(vol_custom.text(None), "title (custom)");
        assert_eq!(vol_special.number(5.0), "special");
        assert_eq!(vol_special.text(None), "title (special)");
        assert_eq!(ssro.number(4.0), "4");
        assert_eq!(ssro.text(None), "title (4)");

        // Custom (4) and Special (5) stay title-only, never accepted as user choices.
        assert_eq!(parse(vol_custom.def, "custom"), None);
        assert_eq!(parse(vol_custom.def, "4"), None);
        assert_eq!(parse(vol_custom.def, "special"), None);
        assert_eq!(parse(vol_custom.def, "5"), None);
    }

    /// The only test of this module that switches `cmac_core::i18n`.
    #[test]
    fn display_text_localizes_title_defaults() {
        struct RestoreEnglish;
        impl Drop for RestoreEnglish {
            fn drop(&mut self) {
                cmac_core::i18n::set_language(Some("en"));
            }
        }
        let _guard = RestoreEnglish;

        let vol_custom = opt_with_title("volumetrics_quality", 4.0);
        let vol_special = opt_with_title("volumetrics_quality", 5.0);
        let shadow_med = opt_with_title("directional_shadow_quality", 1.0);
        let blur_on = opt_with_title("motion_blur", 1.0);
        let ssro_four = opt_with_title("ssro_sample_count", 4.0);

        cmac_core::i18n::set_language(Some("en"));
        assert_eq!(vol_custom.display_text(None), "Game (Custom)");
        assert_eq!(vol_special.display_text(None), "Game (Special)");
        assert_eq!(shadow_med.display_text(None), "Game (Medium)");
        assert_eq!(blur_on.display_text(None), "Game (On)");
        assert_eq!(ssro_four.display_text(None), "Game (4)");

        cmac_core::i18n::set_language(Some("zh-CN"));
        assert_eq!(vol_custom.display_text(None), "游戏原值 (自定义)");
        assert_eq!(vol_special.display_text(None), "游戏原值 (特殊)");
        assert_eq!(shadow_med.display_text(None), "游戏原值 (中)");
        assert_eq!(blur_on.display_text(None), "游戏原值 (开)");
        assert_eq!(ssro_four.display_text(None), "游戏原值 (4)");
    }

    // 2026-12-11 (round 3 upstream sync): upstream #3401's tests (turnip, ac7a3986).
    /// The output size read from the three variables in their precedence
    /// order, with the environment injected (no process-global variable is
    /// set, so no other test can race it).
    fn resolution_from_env(lookup: &[(&str, Option<&str>)]) -> Option<(String, f64)> {
        let def = SETTINGS
            .iter()
            .find(|s| matches!(s.target, Target::OutputSize { .. }))
            .expect("resolution setting exists");
        let s = Setting {
            env: Some("CMAC_RESOLUTION"),
            ..*def
        };
        env_with(&s, "CMAC_RESOLUTION", &|name| {
            lookup
                .iter()
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| v.map(str::to_owned))
        })
    }

    /// A variable that is set and valid still wins in the documented order:
    /// `CMAC_NATIVE_OUTPUT`, then `CMAC_NATIVE_SIZE`, then `CMAC_RESOLUTION`.
    #[test]
    fn output_size_env_keeps_its_precedence_for_valid_values() {
        let at = |text: &str| {
            resolution_from_env(&[("CMAC_NATIVE_OUTPUT", Some(text))])
                .expect("CMAC_NATIVE_OUTPUT is used")
                .1
        };
        assert_eq!(
            resolution_from_env(&[
                ("CMAC_NATIVE_OUTPUT", Some("1280x720")),
                ("CMAC_NATIVE_SIZE", Some("2560x1440")),
                ("CMAC_RESOLUTION", Some("1080p")),
            ]),
            Some(("1280x720".to_owned(), at("1280x720")))
        );
        assert_eq!(
            resolution_from_env(&[
                ("CMAC_NATIVE_SIZE", Some("2560x1440")),
                ("CMAC_RESOLUTION", Some("1080p")),
            ]),
            Some(("2560x1440".to_owned(), at("2560x1440")))
        );
        assert_eq!(
            resolution_from_env(&[("CMAC_RESOLUTION", Some("1080p"))]),
            Some(("1080p".to_owned(), at("1080p")))
        );
    }

    /// Empty, whitespace-only, or invalid values in a higher-priority variable
    /// no longer hide a valid lower-priority variable, and surrounding
    /// whitespace around a valid value is trimmed before lookup.
    #[test]
    fn output_size_env_falls_past_an_invalid_value() {
        // Empty or blank higher-priority variable is treated as unset.
        for blank in ["", "   "] {
            let got = resolution_from_env(&[
                ("CMAC_NATIVE_OUTPUT", Some(blank)),
                ("CMAC_RESOLUTION", Some("1080p")),
            ]);
            assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("1080p"));
            assert_eq!(got.map(|(_, v)| size_of(v)), Some((1920, 1080)));
        }

        // Non-empty invalid higher-priority variable falls through to a valid one.
        let got = resolution_from_env(&[
            ("CMAC_NATIVE_OUTPUT", Some("216p")),
            ("CMAC_RESOLUTION", Some("1080p")),
        ]);
        assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("1080p"));
        assert_eq!(got.map(|(_, v)| size_of(v)), Some((1920, 1080)));

        // Valid value with leading/trailing whitespace is trimmed and wins.
        let got = resolution_from_env(&[
            ("CMAC_NATIVE_OUTPUT", Some(" 2560x1440 ")),
            ("CMAC_RESOLUTION", Some("1080p")),
        ]);
        assert_eq!(got.as_ref().map(|(t, _)| t.as_str()), Some("2560x1440"));
        assert_eq!(got.map(|(_, v)| size_of(v)), Some((2560, 1440)));

        // An invalid value in every set variable still gives nothing.
        assert_eq!(
            resolution_from_env(&[("CMAC_NATIVE_OUTPUT", Some("junk"))]),
            None
        );
    }

    /// 2026-12-30: the launcher's words for the texture detail, and what an older file or variable
    /// says, which means what it did.
    #[test]
    fn the_texture_detail_reads_levels_up_and_the_old_words() {
        let def = SETTINGS.iter().find(|s| s.key == "texture_detail").expect("texture_detail");
        let var = |text: &str| {
            let text = text.to_owned();
            env_with(def, "CMAC_TEXTURE_DETAIL", &move |_| Some(text.clone())).map(|(_, v)| v)
        };
        for (text, value) in [("up1", -1.0), (" UP2 ", -2.0), ("1 level up", -1.0), ("2 levels up", -2.0), ("0", 0.0), ("full", 0.0), ("1", 1.0), ("2", 2.0), ("1 level down", 1.0), ("2 levels down", 2.0)] {
            assert_eq!(var(text), Some(value), "{text}");
        }
        assert_eq!((var("-1"), var("3")), (None, None));
        let file = |text: &str| super::parse(def, text).map(|pick| pick.map(|i| def.choices[i].value));
        for (text, value) in [("default", None), ("full", Some(0.0)), ("0", Some(0.0)), ("1", Some(1.0)), ("2 levels down", Some(2.0)), ("1 level up", Some(-1.0)), ("2 levels up", Some(-2.0))] {
            assert_eq!(file(text), Some(value), "{text}");
        }
        // "-1" is one down as the launcher shows it: it must not be one up.
        assert_eq!((file("-1"), file("-2")), (None, None));
    }

    /// Mud-Vision (2026-12-29): `CMAC_FRAME_GENERATOR=mud-vision` reads as GDFG, its name shows
    /// as "Mud-Vision", and its switch is asked for on an AMD card only, never over a typed one.
    #[test]
    fn mud_vision_is_gdfg_in_its_mode_on_amd_only() {
        let def = SETTINGS.iter().find(|s| s.key == "frame_generator").expect("frame_generator");
        let read = |text: &str| {
            let text = text.to_owned();
            env_with(def, "CMAC_FRAME_GENERATOR", &move |_| Some(text.clone())).map(|(_, v)| v)
        };
        let gdfg = def.choices.iter().find(|c| c.text == "gdfg").map(|c| c.value);
        assert_eq!(gdfg, Some(5.0));
        let mv = def.choices.iter().find(|c| c.text == MUD_VISION).map(|c| c.value);
        assert_eq!(mv, Some(MUD_VISION_VALUE), "one of the row's choices since 2026-12-30 (F1 offers it on AMD only)");
        // (This machine's card decides what the word reads as.)
        let here = if cmac_gpu::amd_speed::amd() { mv } else { None };
        for text in ["mud-vision", "Mud-Vision", " MUD-VISION "] {
            assert_eq!(read(text), here, "{text:?}");
        }
        // On an AMD card only; on NVIDIA or Intel the word is no value.
        assert_eq!(mud_vision_value(def, || true), mv);
        assert_eq!(mud_vision_value(def, || false), None);
        assert_eq!(read("gdfg"), gdfg);
        assert_eq!(read("mudvision"), None);
        assert_eq!(display_choice(Target::FrameGenerator, "mud-vision"), "Mud-Vision");
        assert_eq!(display_choice(Target::FrameGenerator, "gdfg"), "GDFG");
        // The engine is asked for GDFG for Mud-Vision on an AMD card, for the default on another;
        // every other value as before, and the card asked about for Mud-Vision's alone.
        assert_eq!(generator_asked(mv, || true), Some(5));
        assert_eq!(generator_asked(mv, || false), None, "never GDFG in DLSS-G's place on NVIDIA");
        for v in [None, Some(1.0), Some(2.0), Some(3.0), Some(4.0), Some(5.0)] {
            assert_eq!(generator_asked(v, || unreachable!("{v:?}")), v.map(|v| v as u32));
        }
        // The settings file's comment lists what it did before (another card's file unchanged).
        assert_eq!(file::values(def), "default, dlss, fsr, mvfg, ditto, gdfg");
        assert!(amd_only_choice(Target::FrameGenerator, MUD_VISION) && !amd_only_choice(Target::FrameGenerator, "gdfg"));
    }

    /// Mud-Vision picked in the menu waits for the next run only in a run that began without it;
    /// no other choice, no other card, and not where its switch is typed off.
    #[test]
    fn mud_vision_picked_in_a_run_without_it_waits_for_the_next() {
        use super::mud_vision_waits_of as waits;
        assert!(waits(Some(MUD_VISION), true, false, false));
        assert!(!waits(Some(MUD_VISION), true, true, false), "the run has it");
        assert!(!waits(Some(MUD_VISION), true, false, true), "typed off");
        assert!(!waits(Some(MUD_VISION), false, false, false), "another card");
        for other in [None, Some("gdfg"), Some("mvfg"), Some("ditto")] {
            assert!(!waits(other, true, false, false), "{other:?}");
        }
    }

    /// Mud-Vision at the start (2026-12-30): chosen and GDFG generating on an AMD card, its master,
    /// the present queue and 3 slides; nothing on another card or without frame generation; a typed
    /// switch wins over the menu, a group's or the held list's present queue does not.
    #[test]
    fn mud_vision_at_the_start_sets_its_switches_on_amd_only() {
        use super::{MudVisionStart as S, mud_vision_sets, mud_vision_start_of};
        let mv = Some(MUD_VISION_VALUE);
        let mut asked = false;
        assert_eq!(mud_vision_start_of(Some(5.0), Some(1.0), None, false, || { asked = true; true }), S::Not);
        assert!(!asked, "the card is not asked about without Mud-Vision");
        assert_eq!(mud_vision_start_of(mv, Some(1.0), None, false, || false), S::Not, "never on NVIDIA or Intel");
        assert_eq!(mud_vision_start_of(mv, Some(1.0), None, false, || true), S::Run);
        assert_eq!(mud_vision_start_of(mv, Some(3.0), Some(2.0), false, || true), S::Run);
        assert!(matches!(mud_vision_start_of(mv, None, None, false, || true), S::Idle(_)), "frame generation at its default: off");
        assert!(matches!(mud_vision_start_of(mv, Some(0.0), None, false, || true), S::Idle(_)));
        assert!(matches!(mud_vision_start_of(mv, Some(1.0), Some(0.0), false, || true), S::Idle(_)), "no upscaler");
        assert!(matches!(mud_vision_start_of(mv, Some(1.0), None, true, || true), S::Idle(_)), "Intel XeSS's");
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned());
        // Nothing set: all three.
        assert_eq!(
            mud_vision_sets(env(&[]), |_| false),
            [("CMAC_AMD_MUDVISION", "1"), ("CMAC_PRESENT_QUEUE", "1"), ("CMAC_AMD_MUDVISION_SLIDES", "3")]
        );
        // The newest group (or AMD's held list) put the present queue at 0: on again.
        assert_eq!(
            mud_vision_sets(env(&[("CMAC_PRESENT_QUEUE", "0")]), |k| k == "CMAC_PRESENT_QUEUE"),
            [("CMAC_AMD_MUDVISION", "1"), ("CMAC_PRESENT_QUEUE", "1"), ("CMAC_AMD_MUDVISION_SLIDES", "3")]
        );
        // Typed switches win: the queue typed off, slides typed, the master typed on.
        assert_eq!(
            mud_vision_sets(env(&[("CMAC_PRESENT_QUEUE", "0"), ("CMAC_AMD_MUDVISION_SLIDES", "2"), ("CMAC_AMD_MUDVISION", "1")]), |_| false),
            []
        );
        // The master typed off: nothing at all.
        assert_eq!(mud_vision_sets(env(&[("CMAC_AMD_MUDVISION", "0")]), |_| true), []);
    }
}
