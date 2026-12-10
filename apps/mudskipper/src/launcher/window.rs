//! The launcher's window, drawn by us (GDI+ for artwork, translucent dusk-plum
//! layers, and vector shapes; GDI for ClearType text). Styled after the game's
//! native Settings & Pause UI: Mudskipper's logo in the middle of Home with
//! the PC's hardware as detected on the left and the next run's settings on
//! the right, the logo again in the top-left corner, and a persistent bottom
//! launch dock with Play on the right.

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The launcher was closed while something ran: it closes once that has
/// stopped (`WM_CLOSE`; 2026-12-06).
static CLOSE_WHEN_DONE: AtomicBool = AtomicBool::new(false);

use anyhow::Result;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::EM_SETCUEBANNER;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use mudskipper_core::i18n::{format as tf, text as t};

use super::choices::{
    AMD_ENGINES, ANTILAG, CAPS, CONSOLE_GRAPHICS, Choices, GRAPHICS, Maker, NV_LADDER, OUTPUTS, PERF_OVERLAY, PROFILES, REFLEX, RT_LEVELS,
    SHARPEN, extra, fsr_label, profiles_for, screen, share_rate_ms, shown,
};
use super::{
    BUSY, CANCELLED_CODE, CacheHealth, Job, PLAY_NOW, PLAY_NOW_FITS, Progress, TITLE, cancel, compile, compile_question,
    copy_dlss_files, doctor, fmt_num, game_to_play, here, home, keep, kept, play_now, probe_cache, start, whole, wide,
};

/// The launcher's text in the display language.
mod lang;

/// A job is over: its exit code, and what it was.
pub(super) const DONE: u32 = WM_APP + 1;
/// An update check is done, its finding in `update::seen()` (`WPARAM` 1
/// where the player asked); then the new executable is in place
/// (2026-12-10, from vodka's updater).
pub(super) const UPDATE_CHECKED: u32 = WM_APP + 2;
pub(super) const UPDATE_READY: u32 = WM_APP + 3;
const MOUSE_LEAVE: u32 = 0x2a3;
const EXE: i32 = 100;
const EXTRA: i32 = 101;
/// The target frame rate's box (Graphics tab).
const TARGET: i32 = 102;

const WIDTH: i32 = 1152;
const HEIGHT: i32 = 648;
const TOP_H: i32 = 52;
const BOTTOM_Y: i32 = 560;
const BOTTOM_H: i32 = HEIGHT - BOTTOM_Y;

/// A settings row's height, and the step from one row to the next.
const ROW_H: i32 = 36;
const ROW_STEP: i32 = 37;
/// A section heading's height, and how far above its first row it stands.
const HEADING_H: i32 = 22;
const HEADING_ABOVE: i32 = 28;
/// Where the rows of the Graphics tab's two sections and the Performance
/// tab's start (their headings above them, the rows [`ROW_STEP`] apart).
const GFX_A: i32 = 98;
/// The Graphics tab's rows, a little closer than the others' so its twelve
/// fit above the launch dock.
const GFX_STEP: i32 = 32;
const GFX_H: i32 = 31;
const GFX_B: i32 = GFX_A + 6 * GFX_STEP + HEADING_ABOVE + 13;
const PERF_A: i32 = 98;
/// The Performance tab's presets and launch overrides, under its six rows.
const PRESETS_Y: i32 = PERF_A + 6 * ROW_STEP + 13;
const OVERRIDES_Y: i32 = PRESETS_Y + HEADING_ABOVE + 40 + 14;
/// The Game & Tools tab's NVIDIA DLSS files, under its diagnostics.
const DLSS_Y: i32 = 464;

/// The section headings of the settings tabs (catalog keys), each at its y (text of
/// [`HEADING_H`]); a test keeps every row clear of them.
const HEADINGS: &[(Tab, &str, i32)] = &[
    (Tab::Graphics, "launcher.heading.upscaling", GFX_A - HEADING_ABOVE),
    (Tab::Graphics, "launcher.heading.display", GFX_B - HEADING_ABOVE),
    (Tab::Performance, "launcher.heading.renderer", PERF_A - HEADING_ABOVE),
    (Tab::Performance, "launcher.heading.presets", PRESETS_Y),
    (Tab::Performance, "launcher.heading.overrides", OVERRIDES_Y),
    (Tab::Tools, "launcher.heading.executable", 74),
    (Tab::Tools, "launcher.heading.before", 174),
    // (284, was 272, since the compile-first row came in above it, 2026-12-06.)
    (Tab::Tools, "launcher.heading.cache", 284),
    (Tab::Tools, "launcher.heading.diagnostics", 376),
    (Tab::Tools, "launcher.heading.dlss", DLSS_Y),
];

// Where larp plays (an NVIDIA card's, or any but AMD's), 2026-12-08, the
// user: "for the launcher on the nvidia side any setting that is not used
// by the nvidia engine ... remove whats not used by nvidia", "lets tailor
// it to nvidia". The rows Mudskipper's own engine alone takes are not
// shown there ([`mudskipper_engine_only`]), larp's own are added
// ([`larp_engine_only`]), and the rest move up to close the gaps
// ([`NV_AT`], [`NV_HEADINGS`]).
/// The NVIDIA engine's presets and launch overrides, under its two rows.
const NV_PRESETS_Y: i32 = PERF_A + 2 * ROW_STEP + 13;
const NV_OVERRIDES_Y: i32 = NV_PRESETS_Y + HEADING_ABOVE + 40 + 14;
/// The NVIDIA engine's Game & Tools diagnostics and DLSS files, moved up
/// where the shader cache's section was (Mudskipper's engine's alone).
const NV_DIAGNOSTICS_Y: i32 = 262;
const NV_DLSS_Y: i32 = NV_DIAGNOSTICS_Y + 98;

/// [`HEADINGS`] where larp plays.
const NV_HEADINGS: &[(Tab, &str, i32)] = &[
    (Tab::Graphics, "launcher.heading.upscaling", GFX_A - HEADING_ABOVE),
    (Tab::Graphics, "launcher.heading.display", GFX_B - HEADING_ABOVE),
    (Tab::Performance, "launcher.heading.nvidia_engine", PERF_A - HEADING_ABOVE),
    (Tab::Performance, "launcher.heading.presets", NV_PRESETS_Y),
    (Tab::Performance, "launcher.heading.overrides", NV_OVERRIDES_Y),
    (Tab::Tools, "launcher.heading.executable", 74),
    (Tab::Tools, "launcher.heading.before", 174),
    (Tab::Tools, "launcher.heading.diagnostics", NV_DIAGNOSTICS_Y),
    (Tab::Tools, "launcher.heading.dlss", NV_DLSS_Y),
];

/// The section headings for the engine the next run plays.
fn headings(larp: bool) -> &'static [(Tab, &'static str, i32)] {
    if larp { NV_HEADINGS } else { HEADINGS }
}

/// Where the widgets that move stand where larp plays (the others stand
/// where [`WIDGETS`] has them). Graphics: the upscaler, what upscales, the
/// sharpening, frame generation (Off to 4x), the frame cap beside it (they
/// work together: the cap counts the frames shown) and Reflex; then the
/// output, console, window, ray tracing and graphics levels.
const NV_AT: &[(What, [i32; 4])] = &[
    (What::Sharpen, [42, GFX_A + 2 * GFX_STEP, 640, GFX_H]),
    (What::Cap, [42, GFX_A + 4 * GFX_STEP, 640, GFX_H]),
    (What::Console, [42, GFX_B + GFX_STEP, 640, GFX_H]),
    (What::Borderless, [42, GFX_B + 2 * GFX_STEP, 640, GFX_H]),
    (What::RayTracing, [42, GFX_B + 3 * GFX_STEP, 640, GFX_H]),
    (What::MediumGraphics, [42, GFX_B + 4 * GFX_STEP, 640, GFX_H]),
    (What::Log, [42, PERF_A + ROW_STEP, 640, ROW_H]),
    (What::Defaults, [42, NV_PRESETS_Y + HEADING_ABOVE, 640, 40]),
    (What::CompileFirst, [42, 204, 640, ROW_H]),
    (What::ToolsLogs, [42, NV_DIAGNOSTICS_Y + 32, 240, 40]),
    (What::BugReport, [296, NV_DIAGNOSTICS_Y + 32, 240, 40]),
    (What::DlssFiles, [42, NV_DLSS_Y + 26, 240, 40]),
];

/// The Home panels' rows' step, and the panels' height for eight rows
/// (2026-12-08 where larp plays; on every engine since 2026-12-10).
const NV_HOME_STEP: i32 = 32;
const NV_HOME_H: i32 = 48 + 8 * NV_HOME_STEP + 8;

/// The Info tab's three columns' left edges and their width, and the top of
/// the links' buttons in the third (2026-12-10, [`draw_info`]).
const INFO_X: [i32; 3] = [42, 406, 770];
const INFO_W: i32 = 340;
const INFO_LINKS_Y: i32 = 328;

/// Where the Info tab's buttons lead (2026-12-10): empty until there is one,
/// and the button then says it is coming. Discord: the server's invite
/// link; GitHub: the repository's page once it is public.
const DISCORD_URL: &str = "";
const GITHUB_URL: &str = "";

/// The keys in the game on the Info tab: the keys, what they do (a catalog
/// key), and whether larp's engine (Larp+) alone has them. From larp's
/// `gameinput` (F1, F10, F3, F9, F2, F4, F5), `gameinput/mouse.rs` (F6, F8)
/// and `settings/modmenu.rs` (F11), Mudskipper's own hotkeys, and the
/// README's "Keys in the game" (2026-12-10).
const INFO_KEYS: [(&str, &str, bool); 9] = [
    ("F1 / F10", "launcher.info.key.menu", false),
    ("F2", "launcher.info.key.record", false),
    ("F3 / F9", "launcher.info.key.perf", false),
    ("F4", "launcher.info.key.mark", false),
    ("F5", "launcher.info.key.specs", false),
    ("F6", "launcher.info.key.mouse", true),
    ("F7", "launcher.info.key.first_person", false),
    ("F8", "launcher.info.key.car_camera", true),
    ("F11", "launcher.info.key.mod_menu", true),
];

/// The link behind an Info tab button, once there is one.
fn link_of(what: What) -> Option<&'static str> {
    let url = match what {
        What::Discord => DISCORD_URL,
        What::Github => GITHUB_URL,
        _ => "",
    };
    (!url.is_empty()).then_some(url)
}

/// Rows and buttons only Mudskipper's own engine takes (its renderer,
/// shader translation and warming, its frame generation's switch, count and
/// target): not shown where larp plays (2026-12-08).
fn mudskipper_engine_only(what: What) -> bool {
    matches!(
        what,
        What::Framegen
            | What::FramegenTimes
            | What::FramegenTarget
            | What::Fast
            | What::Stream
            | What::Soft
            | What::GpuOpt
            | What::SlowCores
            | What::Safe
            | What::Prepare
            | What::Shaders
            | What::Warm
            | What::WarmAll
    )
}

/// Rows only larp takes: frame generation as one row (Off, 2x, 3x, 4x),
/// Reflex and the performance panel at the start (2026-12-08); AMD Anti-Lag
/// 2 on an AMD card (2026-12-10).
fn larp_engine_only(what: What) -> bool {
    matches!(what, What::FramegenLevel | What::Reflex | What::AntiLag | What::PerfOverlay)
}

/// Home's Engine choice (2026-12-10): under the logo's name and the engine
/// line, above the profile pill (at 452, with room between for the NEW tag
/// under Larp+), in the middle.
const ENGINE_AT: [i32; 4] = [WIDTH / 2 - 160, 398, 320, 30];

/// Where `w` stands for the choices `c` with the engine the next run plays
/// (`larp`: larp's); `None` where it is not shown. ADD DLSS FILES is shown
/// on an NVIDIA RTX card alone (2026-12-07, plan UI-11). Home's Engine
/// choice on an AMD card alone, and there larp's row for AMD Anti-Lag 2 in
/// Reflex's place (2026-12-10).
fn rect_of(w: &Widget, c: &Choices, larp: bool) -> Option<[i32; 4]> {
    let mine = if larp { mudskipper_engine_only(w.what) } else { larp_engine_only(w.what) };
    let amd = c.maker == Maker::Amd;
    let not_this_card = match w.what {
        What::DlssFiles => c.maker != Maker::NvidiaRtx,
        What::Engine => !amd,
        What::Reflex => amd,
        What::AntiLag => !amd,
        _ => false,
    };
    if mine || not_this_card {
        return None;
    }
    let moved = NV_AT.iter().find(|(what, _)| *what == w.what).filter(|_| larp);
    Some(moved.map_or(w.at, |&(_, at)| at))
}

/// Mudskipper's logo (`apps/mudskipper/assets/mudskipper.png`: the project's
/// own picture, 1024 x 1024 with rounded corners; docs/asset-policy.md),
/// decoded when first drawn. The executable's icon is the same picture
/// (build.rs).
const LOGO_PNG: &[u8] = include_bytes!("../../assets/mudskipper.png");
#[cfg(test)]
const LOGO_SIZE: (u32, u32) = (1024, 1024);
/// The logo's corner radius as a share of its side (as the picture was made).
const LOGO_CORNER: f64 = 0.18;
/// The icon in the program's own resources (the first; build.rs): the
/// window's and its taskbar button's.
const ICON_RESOURCE: usize = 1;
// The background is a placeholder made at start, at the size the layout was
// drawn for (1024x576): black. The repository holds no other picture
// (docs/asset-policy.md).
const BACKGROUND_SIZE: (u32, u32) = (1024, 576);
/// GDI+'s `PixelFormat32bppARGB`.
const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

// the game dusk violet-plum palette (matched to the in-game F1 overlay & the game menus).
// 0xRRGGBB for GDI text; 0xAARRGGBB for GDI+ alpha-blended fills & gradients.
const NIGHT_RGB: u32 = 0x161022;
const FIELD_RGB: u32 = 0x231736;
const INK: u32 = 0xf6f2fa;
const SUBTEXT: u32 = 0xd0c4de;
const DIM: u32 = 0xb0a2c2;
/// The in-game menu's FAINT (`mudskipper-gpu` `overlay/ui.rs`: 144, 130, 164).
const FAINT: u32 = 0x9082a4;
const INK_DARK: u32 = 0x181020;
/// Text on the white selection bar: a row that cannot be used, a choice's
/// place in its list, a switch that is on.
const INK_DARK_MUTED: u32 = 0x6c5e78;
const INK_DARK_DIM: u32 = 0x4b3b5a;
const ROSE_DEEP: u32 = 0x8a2c58;

const ROSE: u32 = 0xf68ab2;
const ROSE_TOGGLE: u32 = 0xf898b6;
const ROSE_BRIGHT: u32 = 0xff72a8;
const ROSE_HOT: u32 = 0xff8bbd;
const ORANGE: u32 = 0xff9e5c;
const ORANGE_HOT: u32 = 0xffb77d;
const TEAL: u32 = 0x44daca;
const AMBER: u32 = 0xffc660;
const CLOSE_HOT: u32 = 0xd9385e;

const TOP_BAR_ARGB: u32 = 0xd8171124;
const BOTTOM_BAR_ARGB: u32 = 0xe8140d20;
const SHELL_TOP_ARGB: u32 = 0xe02c1840;
const SHELL_BOT_ARGB: u32 = 0xde642c60;
const HAIRLINE_ARGB: u32 = 0x2cffffff;
const HAIRLINE_SOFT_ARGB: u32 = 0x1effffff;
const BORDER_CRISP_ARGB: u32 = 0x44ffffff;

// A choice's arrow buttons: plain, on the selection bar, and not usable.
const ARROW_FILL_ARGB: u32 = 0x24ffffff;
const ARROW_BORDER_ARGB: u32 = 0x66ffffff;
const ARROW_FILL_HL_ARGB: u32 = 0x30201030;
const ARROW_BORDER_HL_ARGB: u32 = 0x8a2e1c38;
const ARROW_FILL_OFF_ARGB: u32 = 0x10ffffff;
// A switch's track: off, off on the selection bar; its borders; the knob
// of a switch that cannot be used.
const TRACK_OFF_ARGB: u32 = 0x2effffff;
const TRACK_HL_ARGB: u32 = 0x583c2648;
const TRACK_BORDER_ON_ARGB: u32 = 0x902e1426;
const TRACK_BORDER_HL_ARGB: u32 = 0x902e1c38;
const TRACK_BORDER_OFF_ARGB: u32 = 0x70ffffff;
const KNOB_ON_ARGB: u32 = 0xffffffff;
const KNOB_OFF_ARGB: u32 = 0xff00_0000 | FAINT;

/// The face of headings, tabs, the name and PLAY (Windows 10 and later),
/// and of everything else; the body's face stands in where the heading's
/// is missing.
const HEADING_FACE: &str = "Bahnschrift";
const BODY_FACE: &str = "Segoe UI";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Home,
    Graphics,
    Performance,
    Tools,
    /// Keys, the mod menu, what the launcher is, credits and links
    /// (2026-12-10).
    Info,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::Home, Tab::Graphics, Tab::Performance, Tab::Tools, Tab::Info];

    fn prev(self) -> Tab {
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    fn next(self) -> Tab {
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scope {
    Global,
    Tab(Tab),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum What {
    // Top bar & window controls
    TabHome,
    TabGraphics,
    TabPerformance,
    TabTools,
    TabInfo,
    Minimize,
    Close,
    // Home screen
    HomeHardware,
    HomeSettings,
    HomeSummary,
    /// The engine an AMD card plays, Mudskipper or Larp (2026-12-10): under
    /// the logo, on an AMD card alone.
    Engine,
    // Graphics tab
    Fsr,
    FsrVersion,
    Framegen,
    FramegenTimes,
    FramegenTarget,
    /// Frame generation as one row, Off, 2x, 3x or 4x, where larp plays
    /// (2026-12-08): in place of the switch and the count.
    FramegenLevel,
    /// NVIDIA Reflex, Off, On or On + Boost, where larp plays (2026-12-08).
    Reflex,
    /// AMD Anti-Lag 2, Off or On, where larp plays on an AMD card
    /// (2026-12-10): in Reflex's place.
    AntiLag,
    Sharpen,
    // (HDR's row removed: Round 5 R5-5, 2026-12-07; both engines show SDR.)
    Output,
    Cap,
    Console,
    Borderless,
    RayTracing,
    // Performance tab
    Fast,
    Stream,
    Soft,
    Log,
    GpuOpt,
    SlowCores,
    /// Larp's performance panel at the start, where larp plays (2026-12-08).
    PerfOverlay,
    MediumGraphics,
    Safe,
    Defaults,
    // (`Tier`, "FIT MY CARD", the card-memory tier's preset, gone
    // 2026-12-08 with the tier system, at the user's word.)
    // Game & Tools tab
    Browse,
    Prepare,
    /// The compile-before-play question's "Always do this" (2026-12-06).
    CompileFirst,
    Shaders,
    Warm,
    WarmAll,
    ToolsLogs,
    /// "SEND A BUG REPORT" (the master plan's S3.7, 2026-12-06).
    BugReport,
    DlssFiles,
    // Info tab (2026-12-10)
    Discord,
    Github,
    /// "CHECK FOR UPDATES" (2026-12-10, from vodka's updater).
    UpdateCheck,
    // Bottom launch dock
    StatusArea,
    Play,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tab,
    WinBtn,
    HomePill,
    /// A the game flat row with `< Value >` stepping.
    Step,
    /// A the game flat row with a rose-pink pill switch.
    Switch,
    /// A the game flat row whose value is a text box of its own.
    Field,
    Button,
    BottomLink,
    /// A Home screen panel: a heading and rows of what was found or chosen.
    Panel,
}

struct Widget {
    what: What,
    scope: Scope,
    kind: Kind,
    // The English text, read only by `lang`'s test that the en catalog holds
    // it: the window draws `lang::label` / `lang::help` since the catalogs
    // came in (2026-12-06, kept for CI's clippy with `-D warnings`).
    #[cfg_attr(not(test), allow(dead_code))]
    label: &'static str,
    #[cfg_attr(not(test), allow(dead_code))]
    help: &'static str,
    at: [i32; 4],
}

const fn row(what: What, tab: Tab, kind: Kind, label: &'static str, y: i32, help: &'static str) -> Widget {
    Widget { what, scope: Scope::Tab(tab), kind, label, help, at: [42, y, 640, ROW_H] }
}

/// A Graphics tab row ([`GFX_STEP`] apart, [`GFX_H`] high).
const fn gfx_row(what: What, kind: Kind, label: &'static str, y: i32, help: &'static str) -> Widget {
    Widget { what, scope: Scope::Tab(Tab::Graphics), kind, label, help, at: [42, y, 640, GFX_H] }
}

const fn button(what: What, scope: Scope, label: &'static str, at: [i32; 4], help: &'static str) -> Widget {
    Widget { what, scope, kind: Kind::Button, label, help, at }
}

// 41 since SEND A BUG REPORT (S3.7, 2026-12-06); 42 with FIT MY CARD (UI-11, 2026-12-07);
// 41 again without the HDR row (Round 5 R5-5, 2026-12-07); 40 without FIT MY CARD (2026-12-08);
// 43 with larp's frame generation, Reflex and performance overlay rows (2026-12-08);
// 45 with Home's Engine choice and AMD Anti-Lag 2 for larp on an AMD card (2026-12-10).
// The tabs 49 to the left since 2026-12-10, so the five stand in the middle.
// 49 with the Info tab's CHECK FOR UPDATES (2026-12-10, from vodka's updater).
const WIDGETS: [Widget; 49] = [
    // --- Global top bar ---
    Widget { what: What::TabHome, scope: Scope::Global, kind: Kind::Tab, label: "HOME", help: "Launcher home screen.", at: [282, 12, 96, 28] },
    Widget { what: What::TabGraphics, scope: Scope::Global, kind: Kind::Tab, label: "GRAPHICS", help: "Upscaling, frame generation, frame cap, and display options.", at: [380, 12, 116, 28] },
    Widget { what: What::TabPerformance, scope: Scope::Global, kind: Kind::Tab, label: "PERFORMANCE", help: "Renderer optimizations, presets, and launch overrides.", at: [498, 12, 136, 28] },
    Widget { what: What::TabTools, scope: Scope::Global, kind: Kind::Tab, label: "GAME & TOOLS", help: "Game executable location, shader translation, pipeline warming, and NVIDIA's DLSS files.", at: [636, 12, 136, 28] },
    Widget { what: What::TabInfo, scope: Scope::Global, kind: Kind::Tab, label: "INFO", help: "The keys in the game, the mod menu, what this launcher is and how it differs from standard larp, credits and links.", at: [774, 12, 96, 28] },
    Widget { what: What::Minimize, scope: Scope::Global, kind: Kind::WinBtn, label: "\u{2014}", help: "Minimize launcher.", at: [1068, 12, 34, 28] },
    Widget { what: What::Close, scope: Scope::Global, kind: Kind::WinBtn, label: "\u{2715}", help: "Save settings and close launcher.", at: [1106, 12, 34, 28] },
    // --- Home tab ---
    Widget { what: What::HomeHardware, scope: Scope::Tab(Tab::Home), kind: Kind::Panel, label: "DETECTED HARDWARE", help: "What the launcher found: the graphics card a run draws on and the processor, as a run finds them. Click to open Performance.", at: [34, 80, 318, NV_HOME_H] },
    Widget { what: What::HomeSettings, scope: Scope::Tab(Tab::Home), kind: Kind::Panel, label: "CURRENT SETTINGS", help: "What the next run gets. Click to change it under Graphics.", at: [800, 80, 318, NV_HOME_H] },
    Widget { what: What::HomeSummary, scope: Scope::Tab(Tab::Home), kind: Kind::HomePill, label: "Profile", help: "Click to configure Graphics and Performance settings.", at: [266, 452, 620, 40] },
    // The engine an AMD card plays (2026-12-10): two halves under the logo,
    // [`ENGINE_AT`]; on an AMD card alone ([`rect_of`]).
    Widget { what: What::Engine, scope: Scope::Tab(Tab::Home), kind: Kind::Step, label: "Engine", help: "AMD cards: the engine the game plays with. Mudskipper is the AMD engine as before. Larp+ is this project's own build of larp, the engine NVIDIA cards play, with its fixes and additions: the same F1 and F11 menus, with FSR 4 or FSR 3.1, FSR frame generation and AMD Anti-Lag 2 for AMD cards. Each keeps its own settings, saves and pipelines.", at: ENGINE_AT },
    // --- Graphics tab ---
    gfx_row(What::Fsr, Kind::Step, "Upscaler", GFX_A, "The PC upscaler in place of the game's own (what upscales is picked for the card: see Upscaled by). Lower profiles free up the graphics card, not the processor."),
    gfx_row(What::FsrVersion, Kind::Step, "Upscaled by", GFX_A + GFX_STEP, "Picked for your graphics card: DLSS on NVIDIA RTX cards (NVIDIA's Streamline files go in the dlss folder beside mudskipper.exe: Game & Tools, Add DLSS files), FSR 4 on AMD cards that have it, FSR 3.1 on any card. The FSR version can also be changed in game (F1)."),
    gfx_row(What::Framegen, Kind::Switch, "Frame generation", GFX_A + 2 * GFX_STEP, "In-between frames made from the game's own motion vectors, with its depth, motion and edge light checks; FSR's frame-generation swap chain paces them, on NVIDIA cards as on AMD's. Needs the upscaler. Can be switched in game (F1)."),
    gfx_row(What::FramegenTimes, Kind::Step, "Frames per game frame", GFX_A + 3 * GFX_STEP, "2x: one in-between frame after each of the game's (10 fps shown as 20). 3x: two, shown evenly a third of the game's frame time apart (10 fps shown as 30). 4x: three (10 fps shown as 40). The game's own frame rate stays as it is. Can be switched in game (F1)."),
    gfx_row(What::FramegenTarget, Kind::Field, "Target frame rate", GFX_A + 4 * GFX_STEP, "With frame generation: the frame rate shown. The game is held at half of it with 2x (60 holds it at 30), a third with 3x (90 holds it at 30), a quarter with 4x (120 holds it at 30). Empty: the frame cap below."),
    gfx_row(What::Sharpen, Kind::Step, "Sharpening", GFX_A + 5 * GFX_STEP, "Sharpens the upscaled picture: FSR's own sharpening under FSR, NVIDIA Image Scaling's under DLSS. 0.2 to 0.5 brings back detail at Performance and Balanced. Off is the game's own picture. Needs the upscaler. Shared with the in-game menu (F1 \u{2192} Graphics: Sharpening), which can change it while playing."),
    gfx_row(What::Output, Kind::Step, "Output resolution", GFX_B, "The game's output size: what it renders for, upscales to and generates frames at. Lower is lighter for the graphics card; the screen scales it up. Game default: 4K on a Series X."),
    // The frames shown since 2026-12-08: generated ones count in the cap.
    gfx_row(What::Cap, Kind::Step, "Frame cap", GFX_B + GFX_STEP, "The frame rate shown. With frame generation the generated frames count in it: 60 with 2x renders 30, with 3x 20, with 4x 15, so choose a higher cap or Uncapped with it. Can be changed in game (F1), and is kept."),
    gfx_row(What::Console, Kind::Step, "Console", GFX_B + 2 * GFX_STEP, "The console the game believes it runs on: it picks its resolution and memory by it."),
    gfx_row(What::Borderless, Kind::Switch, "Borderless full screen", GFX_B + 3 * GFX_STEP, "The picture over the whole screen, without a window frame."),
    // A stepper of levels since 2026-12-06 (the user: "rt profiles so like
    // low medium high"); an AMD card's is Off / On as before.
    // (2026-12-06: Off's help says larp's light estimate stands in for the
    // traced light, `larp_gpu::light`, so players with ray tracing off know.)
    // Kept over Mudskipper(1)'s On/Off switch in the merge (2026-12-06), in
    // its `gfx_row` layout.
    gfx_row(What::RayTracing, Kind::Step, "Ray tracing", GFX_B + 4 * GFX_STEP, "The game's own ray-traced light and shadows. NVIDIA: Low (sun and local shadows at low, no distant-light or moving-object rays), Medium, or High (the console's own levels); Off is lightest and takes about 0.8 GB less of the card's memory, and a light estimate stands in for the traced light so rooms and shade stay lit. 8 GB cards: Off is recommended (Home shows what fits). AMD: Off or On."),
    gfx_row(What::MediumGraphics, Kind::Step, "Game graphics", GFX_B + 5 * GFX_STEP, "The game's own quality levels for shadows, hair, mirrors, tessellation, textures, decals, volumetrics and water. Low and Medium are lighter for the graphics card; Console is the Series X's own levels; High is above them (sharper shadows and textures, heavier). They start there; F1 → Game Settings can still change them while playing."),
    // (The HDR row, here until 2026-12-07, removed by Round 5's R5-5.)
    // Larp's own rows (2026-12-08; shown where larp plays alone): frame
    // generation in one row, where the switch and its count stand for
    // Mudskipper's engine, and Reflex under the frame cap ([`NV_AT`]).
    gfx_row(What::FramegenLevel, Kind::Step, "Frame generation", GFX_A + 3 * GFX_STEP, "Frames made between the game's own: NVIDIA's DLSS frame generation on RTX 40 and 50 cards (3x and 4x on RTX 50), FSR's on any other card, which makes one (2x). Needs the upscaler. The frame cap counts the frames shown: with 2x a cap of 60 renders 30. Can be switched in game (F1)."),
    gfx_row(What::Reflex, Kind::Step, "NVIDIA Reflex", GFX_A + 5 * GFX_STEP, "Starts each game frame as late as the card can take it, so what the pad or mouse does shows sooner. On + Boost also keeps the card at its highest clock. NVIDIA RTX cards; DLSS frame generation works best with it on. Can be changed in game (F1)."),
    // In Reflex's place where larp plays on an AMD card (2026-12-10).
    gfx_row(What::AntiLag, Kind::Step, "AMD Anti-Lag 2", GFX_A + 5 * GFX_STEP, "AMD's driver starts each game frame as late as it can, so what the pad or mouse does shows sooner. AMD Radeon cards with a driver that has Anti-Lag 2. It stands aside while frame generation runs, and comes back when it is off. Can be changed in game (F1)."),
    // --- Performance tab ---
    // Larp's performance panel at the start (2026-12-08; where larp plays).
    row(What::PerfOverlay, Tab::Performance, Kind::Step, "Performance overlay", PERF_A, "Shows the performance panel from the start: Small is one line (frame rate, frame time and 1% low), Full the whole panel with frame times, average and lows. F3 or F9 switches it in the game either way."),
    row(What::Fast, Tab::Performance, Kind::Switch, "Fast renderer", PERF_A, "The renderer settings measured to save time. Recommended."),
    row(What::Stream, Tab::Performance, Kind::Switch, "Larger streaming limits", PERF_A + ROW_STEP, "The game's streaming limits raised from the console's. Recommended."),
    row(What::Soft, Tab::Performance, Kind::Switch, "Software page table", PERF_A + 2 * ROW_STEP, "Streams through a page table of ours: no freezes while driving. Recommended."),
    row(What::Log, Tab::Performance, Kind::Switch, "Write a log", PERF_A + 3 * ROW_STEP, "A log of each run in the logs folder."),
    row(What::GpuOpt, Tab::Performance, Kind::Switch, "Extra GPU optimizations", PERF_A + 4 * ROW_STEP, "VRAM buffer placement from 256 KiB, or 64 KiB on 24 GB cards (needs Translate and Warm used, under Game & Tools). The faster shader math it used to add is on for everyone now, and the barrier joining is part of the fast renderer."),
    row(What::SlowCores, Tab::Performance, Kind::Switch, "Game threads on E-cores", PERF_A + 5 * ROW_STEP, "Intel CPUs with P- and E-cores: the game's worker threads run on the E-cores, leaving the P-cores to the renderer. On by default; no change on CPUs with one kind of core. Always off on AMD CPUs."),
    // Two presets since 2026-12-08: FIT MY CARD, the card's tier beside them
    // from 2026-12-07 (plan UI-11), went with the tier system at the user's word.
    button(What::Safe, Scope::Tab(Tab::Performance), "SAFE SETTINGS", [42, PRESETS_Y + HEADING_ABOVE, 313, 40], "Turns the newer, faster ways off: the first thing to try when something is wrong."),
    button(What::Defaults, Scope::Tab(Tab::Performance), "RESTORE DEFAULTS", [369, PRESETS_Y + HEADING_ABOVE, 313, 40], "Everything as it is recommended. The game's place stays."),

    // --- Game & Tools tab ---
    button(What::Browse, Scope::Tab(Tab::Tools), "BROWSE", [572, 106, 110, 40], "Where the game is. Found by itself if this program is in the game's folder."),
    row(What::Prepare, Tab::Tools, Kind::Switch, "Translate and warm before playing", 204, "Does both before every start. Quick when there is nothing new."),
    // The compile-before-play question's "Always do this", both engines
    // (2026-12-06, the plan's S2.2); the cache heading and its buttons
    // moved down 12 and 8 for it.
    row(What::CompileFirst, Tab::Tools, Kind::Switch, "Always compile pipelines before playing", 241, "On: Play compiles every pipeline still to be made before the game starts. Off: Play starts the game straight away and the pipelines are made as it runs; on NVIDIA, where more are left than this PC's memory can make in the game, they are made first and PLAY NOW starts the game as soon as the rest fits."),
    button(What::Shaders, Scope::Tab(Tab::Tools), "TRANSLATE", [42, 312, 204, 42], "Translates the game's shaders ahead of time. Once after each update; may take a while."),
    button(What::Warm, Scope::Tab(Tab::Tools), "WARM USED", [260, 312, 204, 42], "Compiles what you have met so far, so it does not stutter next time."),
    button(What::WarmAll, Scope::Tab(Tab::Tools), "WARM ALL", [478, 312, 204, 42], "Compiles everything ever recorded. Long the first time; goes on where it was stopped."),
    button(What::ToolsLogs, Scope::Tab(Tab::Tools), "OPEN LOGS FOLDER", [42, 408, 240, 40], "Opens the folder where run logs and launcher output are kept."),
    // The master plan's S3.7 (2026-12-06): the zip in the bug reports' form.
    button(What::BugReport, Scope::Tab(Tab::Tools), "SEND A BUG REPORT", [296, 408, 240, 40], "Puts the logs, what the launcher finds on this PC and the last run in numbers into one zip, with the Windows user and computer names taken out, and shows it in its folder. Send it with a line on what happened and after how long. Nothing is sent by itself."),
    button(What::DlssFiles, Scope::Tab(Tab::Tools), "ADD DLSS FILES", [42, DLSS_Y + 26, 240, 40], "NVIDIA RTX cards: copies NVIDIA's Streamline files (sl.interposer.dll, sl.common.dll, sl.dlss.dll, nvngx_dlss.dll, and the frame generation and pacing ones where they are beside them) from a folder you pick into the dlss folder beside mudskipper.exe. Nothing is downloaded."),
    // --- Info tab (2026-12-10): the links, in its third column ([`draw_info`]) ---
    button(What::Discord, Scope::Tab(Tab::Info), "DISCORD", [INFO_X[2], INFO_LINKS_Y, 165, 40], "Opens Mudskipper's Discord server in your browser."),
    button(What::Github, Scope::Tab(Tab::Info), "GITHUB", [INFO_X[2] + 175, INFO_LINKS_Y, 165, 40], "Opens Mudskipper's source code on GitHub in your browser."),
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) dd127ce, skuza: its
    // launcher's update check, here under the Info tab's third column
    // (2026-12-10; `super::update`).
    button(What::UpdateCheck, Scope::Tab(Tab::Info), "CHECK FOR UPDATES", [INFO_X[2], 514, INFO_W, 34], "Asks GitHub for a newer Mudskipper. Nothing is downloaded until you say Yes, and the old launcher is kept beside the new one as a .old file."),
    // --- Global bottom bar ---
    Widget { what: What::StatusArea, scope: Scope::Global, kind: Kind::BottomLink, label: "System status", help: "Click to open Game & Tools or locate the game executable.", at: [28, 572, 850, 64] },
    button(What::Play, Scope::Global, "PLAY", [896, 578, 228, 52], "Starts the game. This window comes back when it ends."),
];

/// Decoded GDI+ bitmaps kept for the process's life.
struct Assets {
    background: usize,
    logo: usize,
    logo_w: u32,
    logo_h: u32,
}

static ASSETS: OnceLock<Assets> = OnceLock::new();

/// A GDI+ bitmap of `w` x `h` pixels, every one `argb`; its pixels are kept
/// for the process's life, as GDI+ draws from them.
fn solid_bitmap((w, h): (u32, u32), argb: u32) -> (usize, u32, u32) {
    let pixels: &'static [u32] = Box::leak(vec![argb; (w * h) as usize].into_boxed_slice());
    let mut bmp: *mut GpBitmap = null_mut();
    // SAFETY: `pixels` holds `w * h` ARGB words, rows of `4 * w` bytes, and
    // lives as long as the process.
    let made = unsafe {
        GdipCreateBitmapFromScan0(w as i32, h as i32, (4 * w) as i32, PIXEL_FORMAT_32BPP_ARGB, pixels.as_ptr().cast(), &mut bmp)
    } == Ok;
    if made && !bmp.is_null() { (bmp as usize, w, h) } else { (0, 0, 0) }
}

/// A GDI+ bitmap decoded from `png`, kept for the process's life (as is the
/// stream GDI+ reads it from, which it may read again when drawing); its
/// width and height. `(0, 0, 0)` where it does not decode: nothing is drawn
/// then.
fn png_bitmap(png: &'static [u8]) -> (usize, u32, u32) {
    use windows_sys::Win32::UI::Shell::SHCreateMemStream;
    let mut bmp: *mut GpBitmap = null_mut();
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: a stream over bytes that live as long as the process; GDI+
    // keeps its own reference to the stream for the bitmap's life, so it is
    // never released here. The bitmap is ours.
    unsafe {
        let stream = SHCreateMemStream(png.as_ptr(), png.len() as u32);
        if stream.is_null() {
            return (0, 0, 0);
        }
        if GdipCreateBitmapFromStream(stream, &mut bmp) != Ok || bmp.is_null() {
            return (0, 0, 0);
        }
        GdipGetImageWidth(bmp as *mut GpImage, &mut w);
        GdipGetImageHeight(bmp as *mut GpImage, &mut h);
    }
    (bmp as usize, w, h)
}

fn assets() -> &'static Assets {
    ASSETS.get_or_init(|| {
        let (background, _, _) = solid_bitmap(BACKGROUND_SIZE, 0xFF00_0000);
        let (logo, logo_w, logo_h) = png_bitmap(LOGO_PNG);
        Assets { background, logo, logo_w, logo_h }
    })
}

struct State {
    choices: Choices,
    tab: Tab,
    hot: Option<usize>,
    /// Last focused/hovered setting on the active settings tab (drives both the
    /// the game white selection bar and the right-hand contextual inspector).
    selected: Option<usize>,
    status: String,
    cache: CacheHealth,
    progress: Option<Progress>,
    /// The compile-before-play question and PLAY NOW (2026-12-06).
    compile: CompileUi,
}

/// The compile-before-play question on the window, and PLAY NOW beside
/// CANCEL while the pipelines are compiled before play (2026-12-06, the
/// master plan's S2.2, `super::compile`). Drawn by the launcher itself, in
/// its look: the system's task dialog, the only one with buttons named as
/// the plan names them, needs a manifest this executable does not have.
#[derive(Default)]
struct CompileUi {
    /// The question being asked, with the start it is for.
    asking: Option<Asking>,
    /// The question's button under the mouse ([`ASK_BUTTONS`]).
    hot: Option<usize>,
    /// The pipelines are being compiled before play: PLAY NOW is shown.
    first: bool,
    /// The mouse is over PLAY NOW's half of the bottom-right button.
    on_play_now: bool,
    /// The question shows the four steps in place of its answers
    /// ([`ASK_LINK`], H; 2026-12-06, the plan's S2.1).
    explain: bool,
}

/// A start waiting for the answer to the compile-before-play question.
struct Asking {
    question: compile::Question,
    choices: Choices,
    jobs: Vec<Job>,
}

/// The question's panel, and its buttons: Compile now, Play now, Always do
/// this (layout units).
const ASK_PANEL: [i32; 4] = [196, 96, 760, 400];
const ASK_BUTTONS: [[i32; 4]; 3] = [[228, 424, 224, 52], [464, 424, 224, 52], [700, 424, 224, 52]];
const ASK_LABELS: [&str; 3] = ["COMPILE NOW", "PLAY NOW", "ALWAYS DO THIS"];
/// "What are pipelines? (H)" under the buttons, bottom left, and its number
/// as [`ask_button`] gives it (2026-12-06, the plan's S2.1: the four steps
/// in the launcher itself).
const ASK_LINK: [i32; 4] = [228, 476, 240, 16];
const ASK_EXPLAIN: usize = 3;
/// PLAY NOW's width in the bottom-right button while compiling first; CANCEL
/// has the rest, [`SPLIT_GAP`] apart.
const PLAY_NOW_W: i32 = 108;
const SPLIT_GAP: i32 = 6;

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DPI: AtomicU32 = AtomicU32::new(96);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn px(v: i32) -> i32 {
    v * DPI.load(Ordering::Relaxed) as i32 / 96
}

fn colour(rgb: u32) -> COLORREF {
    (rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16
}

fn first_inspectable(tab: Tab, c: &Choices) -> Option<usize> {
    // (Of the widgets shown for the engine the next run plays, 2026-12-08.)
    let larp = super::larp::chosen(c);
    WIDGETS.iter().position(|w| {
        w.scope == Scope::Tab(tab) && matches!(w.kind, Kind::Step | Kind::Switch | Kind::Button) && rect_of(w, c, larp).is_some()
    })
}

/// The texts a [`Kind::Step`] goes through, and which is shown.
fn values(what: What, c: &Choices) -> (Vec<String>, usize) {
    let fixed = |names: &[&'static str], at: usize| (names.iter().map(|n| shown(n).to_owned()).collect(), at);
    match what {
        // Where larp plays, from native down ([`NV_LADDER`], 2026-12-08, the
        // user: "make the upscaler say this, 1 is naitive, 2 is performace 3
        // is balanced etc etc").
        What::Fsr if !c.plays_mudskipper() => (
            NV_LADDER.iter().map(|&p| fsr_label(p, c.output_in_effect(), c.uses_dlss())).collect(),
            NV_LADDER.iter().position(|&p| p == c.fsr).unwrap_or(NV_LADDER.len() - 1),
        ),
        // Frame generation in one row, the frames shown to each of the
        // game's; Reflex; the performance panel (2026-12-08, larp's).
        // (Larp on an AMD card, 2026-12-10: FSR's frame generation makes one
        // frame to each of the game's, `larp_gpu::dlssfg::FSR_MOST`: Off or 2x.)
        What::FramegenLevel => {
            let levels: &[&'static str] = if c.larp_on_amd() { &["Off", "2x"] } else { &["Off", "2x", "3x", "4x"] };
            let at = if c.framegen && c.fsr != 0 { usize::from(c.framegen_times.clamp(2, 4) - 1) } else { 0 };
            fixed(levels, at.min(levels.len() - 1))
        }
        What::Reflex => fixed(&REFLEX.map(|(_, name)| name), c.reflex.min(REFLEX.len() - 1)),
        // AMD Anti-Lag 2 and the engine an AMD card plays (2026-12-10).
        What::AntiLag => fixed(&ANTILAG.map(|(_, name)| name), usize::from(c.antilag)),
        What::Engine => fixed(&AMD_ENGINES.map(|(_, name)| name), usize::from(c.amd_larp)),
        What::PerfOverlay => fixed(&PERF_OVERLAY.map(|(.., name)| name), c.perf_overlay.min(PERF_OVERLAY.len() - 1)),
        // Ultra Quality where larp plays; DLSS's names where it upscales (2026-12-07, the user's word).
        What::Fsr => {
            let n = profiles_for(c);
            ((0..n).map(|at| fsr_label(at, c.output_in_effect(), c.uses_dlss())).collect(), c.fsr.min(n - 1))
        }
        What::FsrVersion => match c.maker {
            Maker::Amd => fixed(&["FSR 4", "FSR 3.1"], usize::from(!c.fsr4)),
            Maker::NvidiaRtx => {
                let ready = mudskipper_hle::modules::dlss::folder()
                    .is_some_and(|d| mudskipper_hle::modules::dlss::missing(&d).is_empty());
                let dlss = if ready { "DLSS" } else { t("launcher.dlss.files_missing") };
                fixed(&[dlss, "FSR 3.1"], usize::from(!c.dlss))
            }
            Maker::Other => fixed(&["FSR 3.1"], 0),
        },
        What::FramegenTimes => fixed(&["2x", "3x", "4x"], usize::from(c.framegen_times.clamp(2, 4) - 2)),
        What::Output => {
            let mut names: Vec<String> = OUTPUTS.iter().map(|(_, name)| shown(name).to_owned()).collect();
            // (An NVIDIA card on a screen smaller than 4K: the game's own
            // output is left for the screen's size, `Choices::output_in_effect`.)
            let fit = c.output_in_effect();
            if c.output == 0 && fit != 0 {
                names[0] = tf("launcher.output.this_screen", &[&OUTPUTS[fit.min(OUTPUTS.len() - 1)].1]);
            }
            (names, c.output.min(OUTPUTS.len() - 1))
        }
        What::MediumGraphics => fixed(&GRAPHICS.map(|(_, name, _)| name), c.graphics.min(GRAPHICS.len() - 1)),
        // Levels where larp plays, Off / On on an AMD card (2026-12-06).
        What::RayTracing if c.plays_mudskipper() => fixed(&["Off", "On"], usize::from(c.ray_tracing)),
        What::RayTracing => fixed(&RT_LEVELS.map(|(_, name)| name), c.rt_level.min(RT_LEVELS.len() - 1)),
        What::Sharpen => fixed(&SHARPEN.map(|(_, name)| name), c.sharpen.min(SHARPEN.len() - 1)),
        What::Console => fixed(&["Xbox Series X", "Xbox Series S"], usize::from(c.series_s)),
        What::Cap => {
            let near = |v: &str| matches!((v.parse::<f64>(), c.cap.parse::<f64>()), (Result::Ok(a), Result::Ok(b)) if (a - b).abs() < 0.05);
            match CAPS.iter().position(|(v, _)| near(v)) {
                Some(at) => fixed(&CAPS.map(|(_, name)| name), at),
                // One the menu in the game was set to.
                None => {
                    let mut all: Vec<String> = CAPS.iter().map(|(_, n)| shown(n).to_owned()).collect();
                    let ms = c.cap.parse::<f64>().unwrap_or(0.0);
                    all.push(tf("launcher.value.fps", &[&format!("{:.0}", 1000.0 / ms.max(1.0))]));
                    let at = all.len() - 1;
                    (all, at)
                }
            }
        }
        _ => (Vec::new(), 0),
    }
}

fn choose(what: What, at: usize, c: &mut Choices) {
    match what {
        // (Larp's order, [`NV_LADDER`], 2026-12-08.)
        What::Fsr if !c.plays_mudskipper() => c.fsr = NV_LADDER[at.min(NV_LADDER.len() - 1)],
        What::Fsr => c.fsr = at.min(profiles_for(c) - 1),
        // Off, or the frames shown to each of the game's (2026-12-08).
        What::FramegenLevel => {
            c.framegen = at > 0;
            if at > 0 {
                // (2x at most for larp on an AMD card, 2026-12-10.)
                let most = if c.larp_on_amd() { 1 } else { 3 };
                c.framegen_times = (at.min(most) + 1) as u8;
            }
        }
        What::Reflex => c.reflex = at.min(REFLEX.len() - 1),
        What::AntiLag => c.antilag = at == 1,
        What::Engine => c.choose_amd_engine(at == 1),
        What::PerfOverlay => c.perf_overlay = at.min(PERF_OVERLAY.len() - 1),
        What::FsrVersion => match c.maker {
            Maker::Amd => c.fsr4 = at == 0,
            Maker::NvidiaRtx => c.dlss = at == 0,
            Maker::Other => {}
        },
        What::FramegenTimes => c.framegen_times = 2 + at.min(2) as u8,
        What::Output => c.output = at.min(OUTPUTS.len() - 1),
        What::MediumGraphics => c.graphics = at.min(GRAPHICS.len() - 1),
        What::RayTracing if c.plays_mudskipper() => {
            c.ray_tracing = at == 1;
            c.rt_level = if c.ray_tracing { RT_LEVELS.len() - 1 } else { 0 };
        }
        What::RayTracing => {
            c.rt_level = at.min(RT_LEVELS.len() - 1);
            c.ray_tracing = c.rt_level > 0;
        }
        What::Sharpen => c.sharpen = at.min(SHARPEN.len() - 1),
        What::Console => c.series_s = at == 1,
        What::Cap => {
            if let Some((v, _)) = CAPS.get(at) {
                c.cap = (*v).to_owned();
            }
        }
        _ => {}
    }
}

fn switch_of(what: What, c: &mut Choices) -> Option<&mut bool> {
    Some(match what {
        What::Framegen => &mut c.framegen,
        What::Borderless => &mut c.borderless,
        // (Ray tracing is a stepper of levels here, not Mudskipper(1)'s
        // switch: merged 2026-12-06.)
        What::Fast => &mut c.fast,
        What::Stream => &mut c.stream,
        What::Soft => &mut c.soft,
        What::Log => &mut c.log,
        What::GpuOpt => &mut c.gpu_opt,
        What::SlowCores => &mut c.slow_cores,
        What::Prepare => &mut c.prepare,
        What::CompileFirst => &mut c.compile_first,
        _ => return None,
    })
}

/// Whether it can be used: some need the upscaler, some nothing running
/// (except `Play`, which acts as `CANCEL` while a build/warm progress job runs).
fn usable(what: What, c: &Choices, has_progress: bool) -> bool {
    match what {
        What::Fsr => !c.series_s,
        What::FsrVersion | What::Framegen | What::FramegenLevel | What::Sharpen => !c.series_s && c.fsr != 0,
        // (Reflex is NVIDIA's: an RTX card's alone, 2026-12-08.)
        What::Reflex => c.maker == Maker::NvidiaRtx,
        // (AMD Anti-Lag 2: an AMD card's, 2026-12-10.)
        What::AntiLag => c.maker == Maker::Amd,
        // (The engine is not changed while something runs, 2026-12-10.)
        What::Engine => c.maker == Maker::Amd && !BUSY.load(Ordering::Acquire),
        What::FramegenTimes | What::FramegenTarget => !c.series_s && c.fsr != 0 && c.framegen,
        // (Not while an update is put in place, 2026-12-10.)
        What::Play => (!BUSY.load(Ordering::Acquire) || has_progress) && !super::update::installing(),
        What::UpdateCheck => !BUSY.load(Ordering::Acquire) && !super::update::installing(),
        What::Shaders | What::Warm | What::WarmAll => !BUSY.load(Ordering::Acquire),
        // (Never on an AMD processor: shown off and greyed.)
        What::SlowCores => c.cpu.may_use_e_cores(),
        // (NVIDIA RTX cards alone upscale with DLSS.)
        What::DlssFiles => c.maker == Maker::NvidiaRtx && !BUSY.load(Ordering::Acquire),
        // (A link once it is given, 2026-12-10.)
        What::Discord | What::Github => link_of(what).is_some(),
        _ => true,
    }
}

/// What the launcher found of the PC (`mudskipper_gpu::maker`, as a run
/// finds it): the card's maker and the processor's for the status chips
/// ("NVIDIA GPU", "AMD CPU") and a line with their names (in English: it
/// goes to the log; [`found_rows`] are the Home screen's rows).
pub(super) struct Found {
    pub card: String,
    pub cpu: String,
    pub line: String,
}

pub(super) fn found() -> &'static Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(|| {
        use mudskipper_hle::maker;
        let pc = maker::pc();
        let card = pc.card.as_ref().map_or("NO", |(vendor, ..)| maker::card_maker(*vendor)).to_uppercase();
        let mut line = format!("Detected: {}", maker::found());
        if !pc.cpu.may_use_e_cores() {
            line.push_str("  \u{b7}  E-cores off (AMD CPU)");
        }
        Found { card: format!("{card} GPU"), cpu: format!("{} CPU", pc.cpu.word().to_uppercase()), line }
    })
}

/// [`Found::line`] in the display language (the status line's).
fn found_line() -> String {
    let mut line = tf("launcher.found.detected", &[&mudskipper_hle::maker::found()]);
    if !mudskipper_hle::maker::pc().cpu.may_use_e_cores() {
        line.push_str("  \u{b7}  ");
        line.push_str(t("launcher.found.e_cores_line"));
    }
    line
}

/// The Home screen's "Detected hardware" rows: name, value, colour (in the
/// display language, made when drawn).
///
/// Where larp plays (2026-12-08, the user: "the home tab looks very
/// cluttered ... make it cleaner and nicer"): the card, its memory, the
/// processor, its cores, the memory, the screen and the DLSS files (an RTX
/// card's) or the upscaler; not the makers (the names say them) nor the
/// E-cores, which Mudskipper's engine's thread placement alone reads. On
/// every engine since 2026-12-10 (the user: "make the detected hardware for
/// amd the same as what it says for nvidia just the amd equivalent").
fn found_rows(c: &Choices) -> Vec<(String, String, u32)> {
    use mudskipper_hle::maker::{self, gigabytes};
    let pc = maker::pc();
    let mut rows: Vec<(String, String, u32)> = Vec::new();
    match &pc.card {
        Some((_, name, memory)) => {
            rows.push((t("launcher.row.graphics_card").into(), name.clone(), INK));
            // The card's memory alone since 2026-12-08: the "game aim"
            // beside it (85% of what Windows gives a game) was the card
            // safety feature's figure, taken out at the user's word.
            rows.push((t("launcher.row.video_memory").into(), format!("{} GB", gigabytes(*memory)), INK));
        }
        None => rows.push((t("launcher.row.graphics_card").into(), t("launcher.found.none").into(), AMBER)),
    }
    rows.push((t("launcher.row.processor").into(), short_cpu(&pc.cpu_name), INK));
    if let Some((cores, threads)) = pc.cores {
        rows.push((t("launcher.row.cores").into(), tf("launcher.found.cores", &[&cores, &threads]), INK));
    }
    if let Some(ram) = pc.ram {
        rows.push((t("launcher.row.memory").into(), format!("{} GB", gigabytes(ram)), INK));
    }
    if let Some((w, h, hz)) = screen() {
        let size = if hz > 0 { tf("launcher.found.screen_hz", &[&w, &h, &hz]) } else { format!("{w} \u{d7} {h}") };
        rows.push((t("launcher.row.screen").into(), size, INK));
    }
    // The card's own upscaling last: whether DLSS's files are in place on an
    // RTX card (2026-12-08), the FSR versions it has on any other.
    if c.maker == Maker::NvidiaRtx {
        let (ready, _, _) = dlss_files();
        let (state, colour) = if ready { (t("launcher.dlss.in_place"), TEAL) } else { (t("launcher.dlss.missing_tools"), AMBER) };
        rows.push((t("launcher.row.dlss_files").into(), state.into(), colour));
    } else {
        let upscalers = match Maker::of_this_pc() {
            Maker::Amd => "FSR 4, FSR 3.1",
            Maker::NvidiaRtx => "DLSS, FSR 3.1",
            Maker::Other => "FSR 3.1",
        };
        rows.push((t("launcher.row.upscalers").into(), upscalers.into(), INK));
    }
    rows
}

/// A processor's brand string without its filler ("AMD Ryzen 7 9800X3D
/// 8-Core Processor" as "AMD Ryzen 7 9800X3D").
fn short_cpu(name: &str) -> String {
    let words: Vec<&str> = name
        .split_whitespace()
        .take_while(|w| *w != "@")
        .filter(|w| !matches!(*w, "Processor" | "CPU") && !w.ends_with("-Core"))
        .collect();
    words.join(" ").replace("(R)", "").replace("(TM)", "").replace("(tm)", "")
}

/// Streamline's DLSS files beside the program: whether all are there, the
/// folder, and the ones missing.
fn dlss_files() -> (bool, std::path::PathBuf, Vec<&'static str>) {
    use mudskipper_hle::modules::dlss;
    match dlss::folder() {
        Some(dir) => {
            let lacking = dlss::missing(&dir);
            (lacking.is_empty(), dir, lacking)
        }
        None => (false, std::path::PathBuf::new(), dlss::FILES.to_vec()),
    }
}

/// The Home screen's "Current settings" rows for `c`: what the next run gets
/// (2026-12-08 where larp plays, the user: "the home tab looks very cluttered
/// ... make it cleaner"; on every engine since 2026-12-10, "same for current
/// settings"): the upscaler with what upscales in one, frame generation, the
/// cap, Reflex on an RTX card or Anti-Lag 2 on an AMD one, the output, ray
/// tracing and the graphics; the console only when it is the Series S.
fn settings_rows(c: &Choices) -> Vec<(String, String, u32)> {
    let fsr_on = c.fsr != 0 && !c.series_s;
    let mut rows: Vec<(String, String, u32)> = Vec::new();
    // What upscales with the profile in one ("DLSS Balanced", "FSR 4
    // Balanced"), teal where it is the card's own (DLSS, FSR 4 on AMD).
    let name = shown(PROFILES[c.fsr.min(PROFILES.len() - 1)].1);
    let fsr4 = c.maker == Maker::Amd && c.fsr4;
    let upscaler = if !fsr_on {
        t("launcher.value.game_own").to_owned()
    } else if c.uses_dlss() {
        name.replacen("FSR", "DLSS", 1)
    } else {
        name.replacen("FSR", if fsr4 { "FSR 4" } else { "FSR 3.1" }, 1)
    };
    rows.push((t("launcher.row.upscaler").into(), upscaler, if fsr_on && (c.uses_dlss() || fsr4) { TEAL } else { INK }));
    let framegen = c.framegen && fsr_on;
    // (2x at most for larp on an AMD card, 2026-12-10.)
    let times = c.framegen_times.clamp(2, if c.larp_on_amd() { 2 } else { 4 });
    rows.push((t("launcher.row.frame_generation").into(), if framegen { tf("launcher.value.framegen_on", &[&times]) } else { t("launcher.value.off").into() }, if framegen { ROSE } else { DIM }));
    let (caps, at) = values(What::Cap, c);
    rows.push((t("launcher.row.frame_cap").into(), caps.get(at).cloned().unwrap_or_default(), INK));
    if c.maker == Maker::NvidiaRtx {
        let (levels, at) = values(What::Reflex, c);
        let on = c.reflex > 0;
        rows.push((t("launcher.row.reflex").into(), levels.get(at).cloned().unwrap_or_default(), if on { ROSE } else { DIM }));
    }
    // AMD Anti-Lag 2 in Reflex's place on an AMD card, either engine (the
    // row drives both, 2026-12-10).
    if c.maker == Maker::Amd {
        let (levels, at) = values(What::AntiLag, c);
        rows.push((t("launcher.row.antilag").into(), levels.get(at).cloned().unwrap_or_default(), if c.antilag { ROSE } else { DIM }));
    }
    let (outputs, at) = values(What::Output, c);
    rows.push((t("launcher.row.output").into(), outputs.get(at).cloned().unwrap_or_default(), INK));
    let off = t("launcher.value.off").to_owned();
    let (levels, at) = values(What::RayTracing, c);
    let rt = if c.ray_tracing { levels.get(at).cloned().unwrap_or(off) } else { off };
    // Amber where Mudskipper's engine has no room for it at this output
    // (`memory::plan`).
    let rt_col = if !c.ray_tracing {
        DIM
    } else if c.plays_mudskipper() && super::memory::this_pc(c, &[]).is_some_and(|p| p.rt_fits == 0) {
        AMBER
    } else {
        ROSE
    };
    rows.push((t("launcher.row.ray_tracing").into(), rt, rt_col));
    let (levels, at) = values(What::MediumGraphics, c);
    rows.push((t("launcher.row.game_graphics").into(), levels.get(at).cloned().unwrap_or_default(), INK));
    if c.series_s {
        rows.push((t("launcher.row.console").into(), "Xbox Series S".into(), AMBER));
    }
    rows
}

/// A stepper's two arrow buttons (back, forward) in the row `at`.
fn arrows(at: [i32; 4]) -> ([i32; 4], [i32; 4]) {
    let [x, y, w, h] = at;
    let size = 26;
    let top = y + (h - size) / 2;
    ([x + w - 10 - 2 * size - 6, top, size, size], [x + w - 10 - size, top, size, size])
}

fn cache_summary(health: CacheHealth) -> (String, u32) {
    match health {
        CacheHealth::Checking => (t("launcher.cache.checking").into(), SUBTEXT),
        CacheHealth::Cold => (t("launcher.cache.cold").into(), AMBER),
        // The driver's cache lost since the last warm (S1.3b, 2026-12-06):
        // why everything is to make again, how many and about how long, at
        // the rate the compile question uses.
        CacheHealth::NeedsWork(c) if c.driver_cache_lost && c.shaders_fresh => {
            let rate = home().map_or_else(|_| 1.0, |h| compile::rate(&h, compile::Engine::Mudskipper).0);
            let minutes = compile::minutes(c.known_missing as u64, rate).ceil().max(1.0) as u64;
            (tf("launcher.cache.driver_lost", &[&fmt_num(c.known_missing), &minutes.to_string()]), AMBER)
        }
        CacheHealth::NeedsWork(c) => match (!c.shaders_fresh, c.used_missing > 0) {
            (true, true) => (tf("launcher.cache.stale_and_cold", &[&fmt_num(c.used_missing)]), AMBER),
            (true, false) => (t("launcher.cache.stale").into(), AMBER),
            (false, true) => (tf("launcher.cache.to_warm", &[&fmt_num(c.used_missing), &fmt_num(c.used_total)]), AMBER),
            (false, false) => (t("launcher.cache.up_to_date").into(), TEAL),
        },
        CacheHealth::Warm(c) => {
            if c.used_total > 0 {
                (tf("launcher.cache.warm", &[&fmt_num(c.used_total)]), TEAL)
            } else {
                (tf("launcher.cache.shaders", &[&fmt_num(c.shaders_count)]), TEAL)
            }
        }
    }
}

fn short_profile_summary(c: &Choices) -> String {
    let larp = super::larp::chosen(c);
    let mut parts: Vec<String> = Vec::new();
    // (Where larp plays the Series X, the default, goes unsaid, 2026-12-08.)
    if c.series_s || !larp {
        parts.push(if c.series_s { "SERIES S".into() } else { "SERIES X".into() });
    }
    let fsr_on = c.fsr != 0 && !c.series_s;
    if !fsr_on {
        parts.push(t("launcher.summary.native").into());
    } else {
        let ver = if c.uses_dlss() {
            "DLSS"
        } else if c.fsr4 && c.maker == Maker::Amd {
            "FSR 4"
        } else {
            "FSR 3.1"
        };
        // (Each profile by its own name since 2026-12-08: Ultra Quality,
        // the fourth, read as Performance; larp's Native AA and Ultra
        // Performance too.)
        let tier = match c.fsr {
            1 => t("launcher.summary.quality").to_owned(),
            2 => t("launcher.summary.balanced").to_owned(),
            3 => t("launcher.summary.performance").to_owned(),
            other => lang::upper(shown(PROFILES[other.min(PROFILES.len() - 1)].1).trim_start_matches("FSR ")),
        };
        parts.push(format!("{ver} {tier}"));
    }
    if c.framegen && fsr_on {
        // (2x at most for larp on an AMD card, 2026-12-10.)
        parts.push(format!("FG {}X", c.framegen_times.clamp(2, if c.larp_on_amd() { 2 } else { 4 })));
    }
    let (caps, cap_i) = values(What::Cap, c);
    if let Some(cap) = caps.get(cap_i) {
        parts.push(cap.to_ascii_uppercase());
    }
    if c.ray_tracing {
        parts.push(if c.plays_mudskipper() { "RT".into() } else { format!("RT {}", RT_LEVELS[c.rt_level.min(3)].1.to_ascii_uppercase()) });
    }
    // (The renderer's mode is Mudskipper's engine's; where larp plays,
    // Reflex on an RTX card, 2026-12-08.)
    if !larp {
        parts.push(if c.safe() { t("launcher.bar.safe").into() } else { t("launcher.summary.fast").into() });
    } else if c.maker == Maker::NvidiaRtx && c.reflex > 0 {
        parts.push(if c.reflex == 2 { "REFLEX + BOOST".into() } else { "REFLEX".into() });
    } else if c.larp_on_amd() && c.antilag {
        // (AMD Anti-Lag 2, larp on an AMD card, 2026-12-10.)
        parts.push("ANTI-LAG 2".into());
    }
    parts.join("  \u{00b7}  ")
}

/// The shapes and text of one painting pass.
struct Canvas {
    graphics: *mut GpGraphics,
    dc: HDC,
}

impl Canvas {
    fn path(&self, at: [i32; 4], radius: i32, f: impl FnOnce(*mut GpPath)) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let r = (px(radius) as f32).min(w / 2.0).min(h / 2.0);
        let mut path = null_mut();
        // SAFETY: a path of ours, closed, used and released.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            if r <= 0.5 {
                let rect = RectF { X: x, Y: y, Width: w, Height: h };
                GdipAddPathRectangle(path, rect.X, rect.Y, rect.Width, rect.Height);
            } else {
                let d = r * 2.0;
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(path);
            }
            f(path);
            GdipDeletePath(path);
        }
    }

    fn fill_rect_argb(&self, at: [i32; 4], argb: u32) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
    }

    fn round_argb(&self, at: [i32; 4], radius: i32, argb: u32) {
        self.path(at, radius, |path| {
            let mut brush = null_mut();
            // SAFETY: a brush of ours on a live canvas.
            unsafe {
                GdipCreateSolidFill(argb, &mut brush);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
        });
    }

    fn stroke_round_argb(&self, at: [i32; 4], radius: i32, width: f32, argb: u32) {
        self.path(at, radius, |path| {
            let mut pen = null_mut();
            // SAFETY: a pen of ours on a live canvas.
            unsafe {
                GdipCreatePen1(argb, width * DPI.load(Ordering::Relaxed) as f32 / 96.0, UnitPixel, &mut pen);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePen(pen);
            }
        });
    }

    fn line_argb(&self, x1: i32, y1: i32, x2: i32, y2: i32, width: f32, argb: u32) {
        let mut pen = null_mut();
        // SAFETY: a pen of ours on a live canvas.
        unsafe {
            GdipCreatePen1(argb, width * DPI.load(Ordering::Relaxed) as f32 / 96.0, UnitPixel, &mut pen);
            GdipDrawLine(self.graphics, pen, px(x1) as f32, px(y1) as f32, px(x2) as f32, px(y2) as f32);
            GdipDeletePen(pen);
        }
    }

    fn gradient_h_argb(&self, at: [i32; 4], radius: i32, left: u32, right: u32) {
        self.path(at, radius, |path| {
            let [x, y, w, _] = at.map(|v| px(v) as f32);
            let (from, to) = (PointF { X: x - 0.5, Y: y }, PointF { X: x + w + 0.5, Y: y });
            let mut brush = null_mut();
            // SAFETY: a brush of ours on a live canvas.
            unsafe {
                GdipCreateLineBrush(&from, &to, left, right, WrapModeTileFlipXY, &mut brush);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
        });
    }

    fn gradient_v_argb(&self, at: [i32; 4], top: u32, bottom: u32) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let (from, to) = (PointF { X: x, Y: y - 0.5 }, PointF { X: x, Y: y + h + 0.5 });
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateLineBrush(&from, &to, top, bottom, WrapModeTileFlipXY, &mut brush);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
    }

    fn gradient_diag_argb(&self, at: [i32; 4], tl: u32, br: u32) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let (from, to) = (PointF { X: x, Y: y }, PointF { X: x + w, Y: y + h });
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateLineBrush(&from, &to, tl, br, WrapModeTileFlipXY, &mut brush);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
    }

    /// Signature the game 4-stop white-to-lavender horizontal highlight bar.
    fn selection_bar(&self, at: [i32; 4]) {
        let [x, y, w, h] = at.map(|v| px(v) as f32);
        let (from, to) = (PointF { X: x - 0.5, Y: y }, PointF { X: x + w + 0.5, Y: y });
        let stops: [u32; 4] = [0xfcffffff, 0xf8ffffff, 0xa8eee0f2, 0x7cdec6e4];
        let pos: [f32; 4] = [0.0, 0.56, 0.78, 1.0];
        let mut brush = null_mut();
        // SAFETY: valid 4-stop preset blend on a live GDI+ linear gradient brush.
        unsafe {
            GdipCreateLineBrush(&from, &to, stops[0], stops[3], WrapModeTileFlipXY, &mut brush);
            GdipSetLinePresetBlend(brush, stops.as_ptr(), pos.as_ptr(), stops.len() as i32);
            GdipFillRectangle(self.graphics, brush.cast(), x, y, w, h);
            GdipDeleteBrush(brush.cast());
        }
        self.stroke_round_argb(at, 0, 1.0, 0x70ffffff);
    }

    /// Soft radial dusk-plum backdrop glow behind the centered logo on Home.
    fn radial_glow(&self, cx: i32, cy: i32, rx: i32, ry: i32, center_argb: u32) {
        let (cx, cy, rx, ry) = (px(cx) as f32, px(cy) as f32, px(rx) as f32, px(ry) as f32);
        let mut path = null_mut();
        let mut brush = null_mut();
        // SAFETY: path + path-gradient brush created, drawn, and deleted here.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathEllipse(path, cx - rx, cy - ry, rx * 2.0, ry * 2.0);
            if GdipCreatePathGradientFromPath(path, &mut brush) == Ok && !brush.is_null() {
                GdipSetPathGradientCenterColor(brush, center_argb);
                let surround = [0x00180e28u32];
                let mut count = 1i32;
                GdipSetPathGradientSurroundColorsWithCount(brush, surround.as_ptr(), &mut count);
                GdipFillPath(self.graphics, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
            GdipDeletePath(path);
        }
    }

    fn circle_argb(&self, cx: i32, cy: i32, r: i32, argb: u32) {
        let (cx, cy, r) = (px(cx) as f32, px(cy) as f32, px(r) as f32);
        let mut brush = null_mut();
        // SAFETY: a brush of ours on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillEllipse(self.graphics, brush.cast(), cx - r, cy - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(brush.cast());
        }
    }

    fn triangle_argb(&self, pts: [(f32, f32); 3], argb: u32) {
        let scale = DPI.load(Ordering::Relaxed) as f32 / 96.0;
        let poly = pts.map(|(x, y)| PointF { X: x * scale, Y: y * scale });
        let mut brush = null_mut();
        // SAFETY: 3-point polygon on a live canvas.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillPolygon(self.graphics, brush.cast(), poly.as_ptr(), 3, FillModeAlternate);
            GdipDeleteBrush(brush.cast());
        }
    }

    fn image(&self, bitmap: usize, at: [i32; 4]) {
        if bitmap == 0 {
            return;
        }
        let [x, y, w, h] = at.map(px);
        // SAFETY: valid process-lifetime GpBitmap drawn onto a live GpGraphics.
        unsafe {
            GdipDrawImageRectI(self.graphics, bitmap as *mut GpImage, x, y, w, h);
        }
    }

    /// Body text, in [`BODY_FACE`].
    fn text(&self, text: &str, at: [i32; 4], size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        self.text_in(BODY_FACE, text, at, size, weight, rgb, format);
    }

    /// A heading, a tab, the name or PLAY, in [`heading_face`].
    fn heading(&self, text: &str, at: [i32; 4], size: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        self.text_in(heading_face(), text, at, size, 600, rgb, format);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_in(&self, face: &str, text: &str, at: [i32; 4], size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        let [x, y, w, h] = at.map(px);
        let mut rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let mut line = wide(text);
        line.pop();
        // SAFETY: a font of ours, restored and deleted; `line` has `line.len()` UTF-16 units.
        unsafe {
            let font = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr());
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colour(rgb));
            DrawTextW(self.dc, line.as_mut_ptr(), line.len() as i32, &mut rect, format | DT_NOPREFIX);
            SelectObject(self.dc, old);
            DeleteObject(font);
        }
    }

    /// The height (layout units) of body `text` wrapped to `width`.
    fn text_height(&self, text: &str, width: i32, size: i32, weight: i32) -> i32 {
        let mut rect = RECT { left: 0, top: 0, right: px(width), bottom: 0 };
        let mut line = wide(text);
        line.pop();
        // SAFETY: as in `text_in`; DT_CALCRECT only measures.
        let device = unsafe {
            let font = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide(BODY_FACE).as_ptr());
            let old = SelectObject(self.dc, font);
            DrawTextW(self.dc, line.as_mut_ptr(), line.len() as i32, &mut rect, DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX);
            SelectObject(self.dc, old);
            DeleteObject(font);
            rect.bottom - rect.top
        };
        let dpi = DPI.load(Ordering::Relaxed).max(1) as i32;
        (device * 96 + dpi - 1) / dpi
    }
}

/// [`HEADING_FACE`] where Windows has it (its file in the fonts folder),
/// else [`BODY_FACE`].
fn heading_face() -> &'static str {
    static FACE: OnceLock<&'static str> = OnceLock::new();
    FACE.get_or_init(|| {
        let fonts = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
        if fonts.join("bahnschrift.ttf").is_file() { HEADING_FACE } else { BODY_FACE }
    })
}

const LINE: DRAW_TEXT_FORMAT = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

/// The engine the next run plays, as both in-game menus name it.
/// The engine the next run plays, as Home says it under the name: larp on
/// an AMD card has its own words (2026-12-10).
fn engine_tag(c: &Choices) -> &'static str {
    if c.larp_on_amd() {
        t("launcher.engine.amd_larp")
    } else if super::larp::chosen(c) {
        t("launcher.engine.nvidia")
    } else {
        t("launcher.engine.amd")
    }
}

fn tab_of(what: What) -> Option<Tab> {
    match what {
        What::TabHome => Some(Tab::Home),
        What::TabGraphics => Some(Tab::Graphics),
        What::TabPerformance => Some(Tab::Performance),
        What::TabTools => Some(Tab::Tools),
        What::TabInfo => Some(Tab::Info),
        _ => None,
    }
}

fn draw_top_bar(c: &Canvas, s: &State) {
    c.fill_rect_argb([0, 0, WIDTH, TOP_H], TOP_BAR_ARGB);
    c.line_argb(0, TOP_H, WIDTH, TOP_H, 1.0, HAIRLINE_ARGB);
    // The bottom dock's rose shimmer mirrored: orange, fading in towards
    // the right (2026-12-10, the refresh).
    c.gradient_h_argb([WIDTH - 460, TOP_H - 1, 460, 2], 0, ORANGE, 0x9000_0000 | ORANGE);

    // Top-left: the logo and the wordmark.
    c.image(assets().logo, [14, 9, 34, 34]);
    // The name, as in both in-game menus, and under it the engine the next
    // run plays (an NVIDIA RTX card plays larp's: `larp::chosen`).
    c.heading("MUDSKIPPER", [56, 8, 160, 22], 16, INK, LINE);
    // (Wider since 2026-12-10, for "Larp+ engine (AMD)": the tabs stand
    // further left, at 282.)
    c.text(engine_tag(&s.choices), [56, 29, 118, 16], 10, 700, ROSE, LINE);
    c.text(version(), [178, 29, 80, 16], 10, 400, FAINT, LINE);

    // Top-bar widgets (the game tab strip and window controls).
    for (n, w) in WIDGETS.iter().enumerate() {
        if w.scope != Scope::Global || w.at[1] >= TOP_H {
            continue;
        }
        let hot = s.hot == Some(n);
        match w.kind {
            Kind::Tab => {
                let selected = tab_of(w.what) == Some(s.tab);
                // Rounded, the chosen one marked underneath in the Play
                // button's rose to orange (2026-12-10, the refresh).
                if selected {
                    c.round_argb(w.at, 4, 0xffffffff);
                    c.gradient_h_argb([w.at[0] + 12, w.at[1] + w.at[3] + 4, w.at[2] - 24, 2], 1, 0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | ORANGE);
                    c.heading(lang::label(w), w.at, 13, INK_DARK, LINE | DT_CENTER);
                } else {
                    c.round_argb(w.at, 4, if hot { 0x34ffffff } else { 0x16ffffff });
                    c.heading(lang::label(w), w.at, 13, if hot { 0xffffff } else { SUBTEXT }, LINE | DT_CENTER);
                }
            }
            Kind::WinBtn => {
                let bg = if !hot {
                    0x00000000
                } else if w.what == What::Close {
                    0xe800_0000 | CLOSE_HOT
                } else {
                    0x28ffffff
                };
                if bg != 0 {
                    c.round_argb(w.at, 3, bg);
                }
                c.text(lang::label(w), w.at, 13, 600, if hot { 0xffffff } else { SUBTEXT }, LINE | DT_CENTER);
            }
            _ => {}
        }
    }
}

/// A Home screen panel: a heading and rows of name and value, `step` apart
/// (where larp plays a little more apart, with a faint line between them:
/// 2026-12-08, the user's "make it cleaner and nicer").
fn draw_panel(c: &Canvas, at: [i32; 4], title: &str, rows: &[(String, String, u32)], hot: bool, step: i32) {
    let [x, y, w, _] = at;
    c.round_argb(at, 6, if hot { 0xd81c1230 } else { 0xc8160d26 });
    c.stroke_round_argb(at, 6, 1.0, if hot { 0xa000_0000 | ROSE } else { BORDER_CRISP_ARGB });
    c.fill_rect_argb([x + 1, y + 14, 3, 18], 0xff00_0000 | ROSE_BRIGHT);
    c.heading(title, [x + 16, y + 12, w - 32, 22], 13, INK, LINE);
    c.gradient_h_argb([x + 16, y + 39, w - 32, 1], 0, 0xb000_0000 | ROSE_TOGGLE, ROSE_TOGGLE);
    let mut ry = y + 48;
    for (i, (name, value, colour)) in rows.iter().enumerate() {
        let top = ry + (step - 22) / 2;
        if step > 26 && i > 0 {
            c.line_argb(x + 16, ry, x + w - 16, ry, 1.0, 0x12ff_ffff);
        }
        c.text(name, [x + 16, top, 112, 22], 10, 700, DIM, LINE);
        c.text(value, [x + 128, top, w - 144, 22], 12, 600, *colour, LINE | DT_RIGHT);
        ry += step;
    }
}

fn draw_home(c: &Canvas, s: &State, a: &Assets) {
    // Subtle top and bottom atmospheric dusk-plum vignettes so chrome and dock blend smoothly.
    c.gradient_v_argb([0, TOP_H, WIDTH, 68], 0x62140c20, 0x00140c20);
    c.gradient_v_argb([0, BOTTOM_Y - 96, WIDTH, 96], 0x00140c20, 0x94140c20);

    // The logo in the middle, between the two panels: a halo and a shadow
    // behind it, the picture's own rounded corners, a thin edge, the name.
    // (248 a side since 2026-12-08, was 300: the screen less crowded, the
    // user's "make it cleaner and nicer".)
    let side = 248;
    let (lx, ly) = ((WIDTH - side) / 2, 84);
    let corner = (f64::from(side) * LOGO_CORNER).round() as i32;
    c.radial_glow(WIDTH / 2, ly + side / 2, side / 2 + 70, side / 2 + 70, 0x5a2a1444);
    c.round_argb([lx + 2, ly + 10, side, side], corner, 0x6600_0000);
    if a.logo_w > 0 && a.logo_h > 0 {
        c.image(a.logo, [lx, ly, side, side]);
    } else {
        // (The picture did not decode: its place, plain.)
        c.round_argb([lx, ly, side, side], corner, 0xff00_0000 | FIELD_RGB);
    }
    c.stroke_round_argb([lx, ly, side, side], corner, 1.0, 0x48ffffff);
    c.heading("MUDSKIPPER", [lx - 74, ly + side + 8, side + 148, 30], 24, INK, LINE | DT_CENTER);
    c.text(
        &tf("launcher.home.cards", &[&engine_tag(&s.choices), &version().trim_start_matches('v')]),
        [lx - 74, ly + side + 38, side + 148, 22],
        11,
        400,
        FAINT,
        LINE | DT_CENTER,
    );

    // Left: what was detected. Right: what the next run gets. (The DLSS
    // files' row is `found_rows`' own since 2026-12-08; where larp plays the
    // panels are sized to its fewer rows, a little apart, [`NV_AT`].)
    let hardware = found_rows(&s.choices);
    let settings = settings_rows(&s.choices);
    let larp = super::larp::chosen(&s.choices);
    for (n, w) in WIDGETS.iter().enumerate() {
        if w.scope != Scope::Tab(Tab::Home) || w.kind != Kind::Panel {
            continue;
        }
        let rows = if w.what == What::HomeHardware { &hardware } else { &settings };
        let at = rect_of(w, &s.choices, larp).unwrap_or(w.at);
        draw_panel(c, at, lang::label(w), rows, s.hot == Some(n), NV_HOME_STEP);
    }

    // The engine an AMD card plays (2026-12-10): two halves, the one chosen
    // filled; greyed while something runs ([`usable`]).
    if let Some((n, w)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::Engine)
        && let Some(at) = rect_of(w, &s.choices, larp)
    {
        let on = usable(w.what, &s.choices, s.progress.is_some());
        let hot = on && s.hot == Some(n);
        c.round_argb(at, 4, if hot { 0xdc241638 } else { 0xc6180f28 });
        c.stroke_round_argb(at, 4, 1.0, if hot { 0xa800_0000 | ROSE } else { BORDER_CRISP_ARGB });
        let half = at[2] / 2;
        let (names, chosen) = values(What::Engine, &s.choices);
        for (i, name) in names.iter().enumerate() {
            let x = at[0] + half * i as i32;
            let area = [x, at[1], if i == 0 { half } else { at[2] - half }, at[3]];
            if i == chosen {
                c.round_argb([area[0] + 3, area[1] + 3, area[2] - 6, area[3] - 6], 3, if on { 0x9000_0000 | ROSE } else { 0x5000_0000 | ROSE });
            }
            let ink = match (on, i == chosen) {
                (true, true) => INK,
                (true, false) => DIM,
                (false, _) => FAINT,
            };
            c.text(&lang::upper(name), area, 12, if i == chosen { 700 } else { 500 }, ink, LINE | DT_CENTER);
        }
        // "NEW" under Larp+ (2026-12-10, the user: "put the new engine tag
        // under larp").
        let middle = at[0] + half + (at[2] - half) / 2;
        let tag = [middle - 22, at[1] + at[3] + 4, 44, 14];
        c.round_argb(tag, 3, if on { 0xff00_0000 | ORANGE } else { 0x8000_0000 | ORANGE });
        c.text(t("launcher.engine.new"), tag, 9, 800, INK_DARK, LINE | DT_CENTER);
    }

    // Sleek floating launch-profile pill below the logo.
    if let Some((n, w)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::HomeSummary) {
        // (Where it stands for the engine, 2026-12-08.)
        let pill = &Widget { at: rect_of(w, &s.choices, larp).unwrap_or(w.at), ..*w };
        let hot = s.hot == Some(n);
        let missing_exe = !Path::new(&s.choices.exe).is_file();
        let bg = if hot { 0xdc241638 } else { 0xc6180f28 };
        let border = if missing_exe {
            0x9000_0000 | AMBER
        } else if hot {
            0xa800_0000 | ROSE
        } else {
            BORDER_CRISP_ARGB
        };
        c.round_argb(pill.at, 4, bg);
        c.stroke_round_argb(pill.at, 4, 1.0, border);
        // Thin signature rose or amber accent bar on the left edge of the pill.
        c.fill_rect_argb(
            [pill.at[0] + 1, pill.at[1] + 5, 3, pill.at[3] - 10],
            0xff00_0000 | if missing_exe { AMBER } else { ROSE_BRIGHT },
        );
        let text = if missing_exe {
            t("launcher.summary.missing").to_owned()
        } else {
            short_profile_summary(&s.choices)
        };
        c.text(&text, [pill.at[0] + 14, pill.at[1], pill.at[2] - 28, pill.at[3]], 12, 600, if missing_exe { AMBER } else { INK }, LINE | DT_CENTER);
        c.text(t(KEYS_HINT), [pill.at[0], pill.at[1] + pill.at[3] + 12, pill.at[2], 18], 11, 400, FAINT, LINE | DT_CENTER);
    }
}

fn draw_inspector(c: &Canvas, s: &State, active_idx: Option<usize>) {
    // Vertical the game divider rule between left list and right inspector.
    c.line_argb(708, TOP_H + 22, 708, BOTTOM_Y - 24, 1.0, HAIRLINE_ARGB);

    let x = 734;
    let w = WIDTH - x - 42;
    let y = TOP_H + 24;

    let Some(wgt) = active_idx.and_then(|i| WIDGETS.get(i)) else {
        return;
    };

    // Uppercase setting heading + signature fading rose-pink rule (exact match to the game Settings).
    c.heading(&lang::upper(lang::label(wgt)), [x, y, w, 26], 17, INK, LINE);
    c.gradient_h_argb([x, y + 30, w, 2], 0, 0xff00_0000 | ROSE_TOGGLE, ROSE_TOGGLE);

    let larp = super::larp::chosen(&s.choices);
    let mut meta: Vec<(&str, String, u32)> = Vec::new();
    match wgt.what {
        // (Larp's frame generation row too, 2026-12-08.)
        What::Fsr | What::FsrVersion | What::Framegen | What::FramegenLevel => {
            if s.choices.series_s {
                meta.push((t("launcher.meta.requires"), t("launcher.meta.series_x").into(), AMBER));
            } else {
                meta.push((t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").into(), ROSE));
            }
            if wgt.what == What::FsrVersion && s.choices.maker == Maker::NvidiaRtx {
                let (ready, _, lacking) = dlss_files();
                let state = if ready { t("launcher.dlss.in_place").to_owned() } else { tf("launcher.dlss.missing", &[&lacking.join(", ")]) };
                meta.push((t("launcher.meta.dlss_files"), state, if ready { TEAL } else { AMBER }));
            }
        }
        What::SlowCores if !s.choices.cpu.may_use_e_cores() => {
            meta.push((t("launcher.meta.processor"), t("launcher.meta.amd_off").into(), AMBER));
        }
        What::DlssFiles => {
            let (ready, dir, lacking) = dlss_files();
            let (state, colour) = match s.choices.maker {
                Maker::NvidiaRtx if ready => (t("launcher.dlss.in_place").to_owned(), TEAL),
                Maker::NvidiaRtx => (tf("launcher.dlss.n_missing", &[&lacking.len()]), AMBER),
                Maker::Amd | Maker::Other => (t("launcher.dlss.not_needed").to_owned(), DIM),
            };
            meta.push((t("launcher.meta.dlss_files"), state, colour));
            let folder = dir.file_name().map_or_else(|| "dlss".to_owned(), |n| n.to_string_lossy().into_owned());
            meta.push((t("launcher.meta.folder"), tf("launcher.dlss.beside", &[&folder]), SUBTEXT));
        }
        // (Reflex is in larp's F1 menu too, 2026-12-08; on an RTX card alone.)
        What::Cap => {
            meta.push((t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").into(), ROSE));
        }
        // (AMD Anti-Lag 2 is in larp's F1 menu too, 2026-12-10.)
        What::AntiLag => {
            meta.push((t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").into(), ROSE));
        }
        What::Reflex => {
            if s.choices.maker == Maker::NvidiaRtx {
                meta.push((t("launcher.meta.in_game_sync"), t("launcher.meta.shared_f1").into(), ROSE));
            } else {
                meta.push((t("launcher.meta.this_card"), t("launcher.meta.rtx_only").into(), AMBER));
            }
        }
        // (Restore defaults where larp plays: no renderer mode, which is
        // Mudskipper's engine's, 2026-12-08.)
        What::Defaults if larp => {}
        What::FramegenTimes => {
            if s.choices.series_s {
                meta.push((t("launcher.meta.requires"), t("launcher.meta.series_x").into(), AMBER));
            } else {
                meta.push((t("launcher.meta.requires"), t("launcher.meta.needs_fg").into(), SUBTEXT));
            }
        }
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::Safe | What::Defaults => {
            let mode = if s.choices.safe() { (t("launcher.value.safe"), AMBER) } else { (t("launcher.value.fast"), TEAL) };
            meta.push((t("launcher.meta.renderer_mode"), mode.0.into(), mode.1));
            // An NVIDIA RTX card runs the title's graphics memory on its twin,
            // which the Fast settings tear: they are left out there
            // (`Choices::fast_in_effect`).
            if wgt.what == What::Fast && s.choices.maker == Maker::NvidiaRtx && !larp {
                meta.push((t("launcher.meta.this_card"), t("launcher.meta.not_on_nvidia").into(), AMBER));
            }
            if wgt.what == What::GpuOpt && s.choices.gpu_opt && !matches!(s.cache, CacheHealth::Warm(_)) {
                meta.push((t("launcher.meta.cache"), t("launcher.meta.needs_warm").into(), AMBER));
            }
        }
        What::Browse | What::Prepare | What::CompileFirst | What::Shaders | What::Warm | What::WarmAll | What::ToolsLogs | What::BugReport => {
            let found = Path::new(&s.choices.exe).is_file();
            meta.push((t("launcher.meta.game_binary"), if found { t("launcher.meta.located").into() } else { t("launcher.meta.not_selected").into() }, if found { TEAL } else { AMBER }));
            // (The shader cache's lines are Mudskipper's engine's: where larp
            // plays its pipelines are its own, 2026-12-08.)
            match s.cache {
                _ if larp => {}
                CacheHealth::Checking => {
                    meta.push((t("launcher.meta.shaders"), t("launcher.meta.checking").into(), SUBTEXT));
                }
                CacheHealth::Cold => {
                    meta.push((t("launcher.meta.shaders"), t("launcher.meta.not_translated").into(), AMBER));
                    meta.push((t("launcher.meta.used_pipelines"), t("launcher.meta.none_recorded").into(), DIM));
                }
                CacheHealth::NeedsWork(c) | CacheHealth::Warm(c) => {
                    let (sh_lbl, sh_col) = if c.shaders_fresh {
                        (tf("launcher.meta.up_to_date_n", &[&fmt_num(c.shaders_count)]), TEAL)
                    } else if c.shaders_any {
                        (t("launcher.meta.rebuild").into(), AMBER)
                    } else {
                        (t("launcher.meta.not_translated").into(), AMBER)
                    };
                    meta.push((t("launcher.meta.shaders"), sh_lbl, sh_col));
                    let (pl_lbl, pl_col) = if c.used_total == 0 {
                        (t("launcher.meta.none_yet").into(), DIM)
                    } else if c.used_missing > 0 {
                        (tf("launcher.meta.to_warm", &[&fmt_num(c.used_missing), &fmt_num(c.used_total)]), AMBER)
                    } else {
                        (tf("launcher.meta.warm_n", &[&fmt_num(c.used_total), &fmt_num(c.used_total)]), TEAL)
                    };
                    meta.push((t("launcher.meta.used_pipelines"), pl_lbl, pl_col));
                }
            }
        }
        _ => {}
    }

    if wgt.kind == Kind::Step {
        let (all, at) = values(wgt.what, &s.choices);
        if let Some(cur) = all.get(at) {
            meta.push((t("launcher.meta.current"), cur.clone(), INK));
        }
    } else if wgt.kind == Kind::Switch {
        let mut copy = s.choices.clone();
        let on = switch_of(wgt.what, &mut copy).is_some_and(|b| *b);
        meta.push((t("launcher.meta.state"), if on { t("launcher.value.on").into() } else { t("launcher.value.off").into() }, if on { ROSE } else { DIM }));
    }
    if larp && mudskipper_only(wgt.what) {
        // (Larp on an AMD card by its own name, 2026-12-10.)
        let engine = if s.choices.larp_on_amd() { "launcher.meta.larp_engine" } else { "launcher.meta.nvidia_engine" };
        meta.push((t(engine), t("launcher.meta.not_used").into(), AMBER));
    }
    if let Some(name) = advanced(wgt.what, larp) {
        meta.push((t("launcher.meta.advanced"), name.into(), FAINT));
    }

    // The help, as long as it is, then the details under a hairline; the
    // help is cut only where the details would reach the key hints.
    let mut help = help_text(wgt, larp, s.choices.larp_on_amd());
    // What the next start passes, under Play's help (2026-12-07, plan UI-11).
    if wgt.what == What::Play {
        let passed: Vec<String> = if larp {
            super::larp::passed(&s.choices)
        } else {
            s.choices.settings(cfg!(feature = "diagnostics")).into_iter().map(|(k, v)| format!("{k}={v}")).collect()
        };
        if !passed.is_empty() {
            help = format!("{help}\n\n{}", tf("launcher.passes", &[&passed.join(", ")]));
        }
    }
    let footer_y = BOTTOM_Y - 56;
    let meta_h = 14 + 26 * meta.len() as i32;
    let room = (footer_y - 10 - meta_h - (y + 44)).max(40);
    let help_h = c.text_height(&help, w, 13, 400).min(room);
    c.text(&help, [x, y + 44, w, help_h], 13, 400, SUBTEXT, DT_WORDBREAK | DT_END_ELLIPSIS);
    let my = y + 44 + help_h + 16;
    c.line_argb(x, my, x + w, my, 1.0, HAIRLINE_ARGB);
    let mut ry = my + 14;
    for (k, v, col) in meta {
        c.text(k, [x, ry, 130, 22], 11, 600, DIM, LINE);
        c.text(&v, [x + 130, ry, w - 130, 22], 12, 600, col, LINE | DT_RIGHT);
        ry += 26;
    }

    // What the mouse does on this tab, then the keys (the same on every tab).
    let mouse = match s.tab {
        Tab::Graphics => t("launcher.hint.graphics"),
        Tab::Performance => t("launcher.hint.performance"),
        Tab::Tools => t("launcher.hint.tools"),
        Tab::Home | Tab::Info => "",
    };
    c.text(mouse, [x, footer_y, w, 16], 11, 400, FAINT, LINE);
    c.text(t(KEYS_HINT), [x, footer_y + 18, w, 16], 11, 400, FAINT, LINE);
}

/// The keys, the same on every tab (`keys` below): the catalog key.
const KEYS_HINT: &str = "launcher.hint.keys";

/// The launcher's version as shown: "v1.0" for 1.0.0 (2026-12-08, the user:
/// "change launcher to v1.0"), and the third number too once it is not 0:
/// "v1.1.1" for 1.1.1 (2026-12-08 evening, the user: "change launcher to
/// v1.1.1"; before, a patch release still read "v1.1").
fn version() -> &'static str {
    const SHORT: &str = concat!("v", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
    const FULL: &str = concat!(
        "v",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR"),
        ".",
        env!("CARGO_PKG_VERSION_PATCH")
    );
    if env!("CARGO_PKG_VERSION_PATCH") == "0" { SHORT } else { FULL }
}

/// Rows that set Mudskipper's own renderer, which the NVIDIA engine (larp,
/// its own renderer) does not take.
fn mudskipper_only(what: What) -> bool {
    matches!(
        what,
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::SlowCores | What::Safe | What::FramegenTarget
    )
}
// (Restore defaults left the list 2026-12-08: it sets larp's choices too.)

/// The variable a row sets, for the inspector's Advanced line: Mudskipper's
/// (`choices.rs`), or the NVIDIA engine's (`larp.rs`).
fn advanced(what: What, larp: bool) -> Option<&'static str> {
    if larp {
        return match what {
            What::Fsr => Some("LARP_UPSCALER_SCALE"),
            What::FsrVersion => Some("LARP_UPSCALER, LARP_FSR_VERSION"),
            What::Framegen | What::FramegenTimes | What::FramegenLevel => Some("LARP_FRAME_GENERATION"),
            // (Larp's own rows, 2026-12-08.)
            What::Reflex => Some("LARP_REFLEX"),
            // (Larp on an AMD card, 2026-12-10.)
            What::AntiLag => Some("LARP_ANTILAG2"),
            What::PerfOverlay => Some("LARP_PERF_OVERLAY"),
            What::Output => Some("LARP_RESOLUTION"),
            What::Cap => Some("LARP_FRAME_RATE"),
            What::Console => Some("--console series-s"),
            What::Borderless => Some("LARP_DISPLAY_MODE"),
            What::RayTracing => Some("LARP_RT"),
            What::MediumGraphics => Some("LARP_GRAPHICS_PRESET"),
            What::Sharpen => Some("LARP_SHARPENING"),
            _ => None,
        };
    }
    match what {
        What::Fsr => Some("MUD_FSR_4K"),
        What::FsrVersion => Some("MUD_FSR_VERSION, MUD_DLSS"),
        What::Framegen => Some("MUD_FSR_FRAMEGEN"),
        What::FramegenTimes => Some("MUD_FRAMEGEN_TIMES"),
        What::FramegenTarget | What::Cap => Some("MUD_FRAME_INTERVAL_MS"),
        What::Output => Some("MUD_OUTPUT"),
        What::Borderless => Some("MUD_BORDERLESS"),
        What::RayTracing => Some("MUD_BVH_BUILDER"),
        What::MediumGraphics => Some("MUD_TITLE_QUALITY"),
        What::Sharpen => Some("MUD_SHARPEN"),
        What::SlowCores => Some("MUD_TITLE_SLOW_CORES"),
        What::Stream => Some("MUD_TITLE_STREAM_RING"),
        What::Soft => Some("MUD_SOFT_PAGES"),
        _ => None,
    }
}

/// A row's help for the engine the next run plays: where the NVIDIA engine
/// (larp) does a thing otherwise, or its F1 menu has it otherwise, it says so.
fn help_text(w: &Widget, larp: bool, amd: bool) -> String {
    if !larp {
        return lang::help(w).to_owned();
    }
    // Larp on an AMD card (2026-12-10): FSR 4 or FSR 3.1, FSR's frame
    // generation, AMD Anti-Lag 2; "the Larp engine", not NVIDIA's.
    if amd {
        let own = match w.what {
            What::FsrVersion => Some("launcher.amd_larp.fsr_version"),
            What::Framegen | What::FramegenLevel => Some("launcher.amd_larp.framegen"),
            What::Sharpen => Some("launcher.amd_larp.sharpen"),
            What::Cap => Some("launcher.amd_larp.cap"),
            What::MediumGraphics => Some("launcher.amd_larp.graphics"),
            What::Log => Some("launcher.amd_larp.log"),
            _ => None,
        };
        return match own {
            Some(key) => t(key).to_owned(),
            None if mudskipper_only(w.what) => tf("launcher.amd_larp.only", &[&lang::help(w)]),
            None => lang::help(w).to_owned(),
        };
    }
    let own = match w.what {
        What::FsrVersion => Some("launcher.larp.fsr_version"),
        What::Framegen => Some("launcher.larp.framegen"),
        What::FramegenTimes => Some("launcher.larp.framegen_times"),
        What::FramegenTarget => Some("launcher.larp.framegen_target"),
        What::Sharpen => Some("launcher.larp.sharpen"),
        What::Cap => Some("launcher.larp.cap"),
        What::MediumGraphics => Some("launcher.larp.graphics"),
        What::Log => Some("launcher.larp.log"),
        _ => None,
    };
    match own {
        Some(key) => t(key).to_owned(),
        None if mudskipper_only(w.what) => tf("launcher.larp.only", &[&lang::help(w)]),
        None => lang::help(w).to_owned(),
    }
}

fn draw_settings_stage(c: &Canvas, s: &State) {
    // Translucent dusk violet-to-plum the game glass wash over the waterfront art.
    c.gradient_diag_argb([0, TOP_H, WIDTH, BOTTOM_Y - TOP_H], SHELL_TOP_ARGB, SHELL_BOT_ARGB);

    // Section headings ([`HEADINGS`]) & native EDIT frames per tab.
    if s.tab == Tab::Home {
        return;
    }
    // (The engine the next run plays has its own headings and places, 2026-12-08.)
    let larp = super::larp::chosen(&s.choices);
    for &(tab, title, y) in headings(larp) {
        if tab == s.tab {
            // (Larp on an AMD card by its own name, 2026-12-10.)
            let title = if title == "launcher.heading.nvidia_engine" && s.choices.larp_on_amd() { "launcher.heading.amd_larp_engine" } else { title };
            section_heading(c, t(title), 42, y, 640);
        }
    }
    match s.tab {
        Tab::Performance => {
            let field = [42, if larp { NV_OVERRIDES_Y } else { OVERRIDES_Y } + HEADING_ABOVE, 640, 38];
            c.round_argb(field, 3, 0xff00_0000 | FIELD_RGB);
            c.stroke_round_argb(field, 3, 1.0, BORDER_CRISP_ARGB);
            c.text(t("launcher.overrides_about"), [42, field[1] + 44, 640, 22], 11, 400, DIM, LINE);
        }
        Tab::Tools => {
            c.round_argb([42, 106, 518, 40], 3, 0xff00_0000 | FIELD_RGB);
            c.stroke_round_argb([42, 106, 518, 40], 3, 1.0, BORDER_CRISP_ARGB);
            // (On the cache heading's line, 284 since 2026-12-06; Mudskipper's
            // engine's alone, whose shader cache it is, 2026-12-08.)
            if !larp {
                let (summary, scol) = cache_summary(s.cache);
                c.text(&summary, [306, 284, 376, HEADING_H], 12, 600, scol, LINE | DT_RIGHT);
            }
            // NVIDIA's DLSS files: whether they are in place (the button beside copies them).
            let (note, col) = match s.choices.maker {
                Maker::NvidiaRtx => {
                    let (ready, dir, lacking) = dlss_files();
                    if ready { (tf("launcher.dlss.in_place_at", &[&dir.display()]), TEAL) } else { (tf("launcher.dlss.missing", &[&lacking.join(", ")]), AMBER) }
                }
                Maker::Amd => (t("launcher.dlss.amd").to_owned(), SUBTEXT),
                Maker::Other => (t("launcher.dlss.other").to_owned(), SUBTEXT),
            };
            c.text(&note, [296, if larp { NV_DLSS_Y } else { DLSS_Y } + 26, 386, 40], 11, 600, col, LINE);
        }
        Tab::Info => draw_info(c),
        Tab::Graphics | Tab::Home => {}
    }

    // Determine which widget is highlighted (hovered tab widget, else remembered selection).
    let active_idx = s
        .hot
        .filter(|&i| WIDGETS[i].scope == Scope::Tab(s.tab))
        .or_else(|| s.selected.filter(|&i| WIDGETS[i].scope == Scope::Tab(s.tab)))
        .or_else(|| first_inspectable(s.tab, &s.choices));

    let mut choices = s.choices.clone();
    let has_progress = s.progress.is_some();
    for (n, w) in WIDGETS.iter().enumerate() {
        // A hidden widget is not drawn (2026-12-07, plan UI-11), nor one of
        // the engine the next run does not play; larp's stand where it has
        // them ([`rect_of`], 2026-12-08).
        if w.scope != Scope::Tab(s.tab) {
            continue;
        }
        let Some(area) = rect_of(w, &s.choices, larp) else { continue };
        let on = usable(w.what, &s.choices, has_progress);
        let highlighted = active_idx == Some(n);
        let hot = on && s.hot == Some(n);
        let [x, y, wide, h] = area;

        match w.kind {
            Kind::Step => {
                if highlighted {
                    c.selection_bar(area);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let label_col = if !on {
                    if highlighted { INK_DARK_MUTED } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                c.text(lang::label(w), [x + 12, y, 210, h], 14, if highlighted { 600 } else { 400 }, label_col, LINE);

                let (all, at) = values(w.what, &s.choices);
                let value = all.get(at).map_or("", String::as_str);
                let count = format!("{} / {}", at + 1, all.len().max(1));

                let val_col = if !on {
                    if highlighted { INK_DARK_MUTED } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                let idx_col = if highlighted { INK_DARK_DIM } else { DIM };
                // The value, its place in the list, then the two arrow buttons.
                let (back, forward) = arrows(area);
                let value_right = back[0] - 56;
                c.text(value, [x + 216, y, value_right - (x + 216), h], 13, 600, val_col, LINE | DT_RIGHT);
                c.text(&count, [value_right + 4, y, 44, h], 11, 400, idx_col, LINE | DT_RIGHT);
                let (fill, border) = if !on {
                    (ARROW_FILL_OFF_ARGB, HAIRLINE_SOFT_ARGB)
                } else if highlighted {
                    (ARROW_FILL_HL_ARGB, ARROW_BORDER_HL_ARGB)
                } else {
                    (ARROW_FILL_ARGB, ARROW_BORDER_ARGB)
                };
                for (rect, glyph) in [(back, "\u{2039}"), (forward, "\u{203a}")] {
                    c.round_argb(rect, 4, fill);
                    c.stroke_round_argb(rect, 4, 1.0, border);
                    c.text(glyph, [rect[0], rect[1] - 2, rect[2], rect[3]], 19, 600, val_col, LINE | DT_CENTER);
                }
            }
            Kind::Switch => {
                if highlighted {
                    c.selection_bar(area);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let set = switch_of(w.what, &mut choices).is_some_and(|b| *b);
                let label_col = if !on {
                    if highlighted { INK_DARK_MUTED } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                c.text(lang::label(w), [x + 12, y, wide - 180, h], 14, if highlighted { 600 } else { 400 }, label_col, LINE);

                // The state in a word, then a pill switch (rose-pink track when ON,
                // translucent when OFF; a switch the run cannot use shows why).
                let track = [x + wide - 58, y + (h - 22) / 2, 46, 22];
                let state = if !on {
                    if w.what == What::SlowCores { t("launcher.state.amd_cpu") } else { t("launcher.state.not_available") }
                } else if set {
                    t("launcher.value.on")
                } else {
                    t("launcher.value.off")
                };
                let state_col = if !on {
                    FAINT
                } else if set {
                    if highlighted { ROSE_DEEP } else { ROSE }
                } else if highlighted {
                    INK_DARK_DIM
                } else {
                    DIM
                };
                c.text(state, [track[0] - 130, y, 120, h], 12, 700, state_col, LINE | DT_RIGHT);
                let track_fill = if set && on {
                    0xff00_0000 | ROSE_TOGGLE
                } else if highlighted {
                    TRACK_HL_ARGB
                } else {
                    TRACK_OFF_ARGB
                };
                let track_border = if set && on {
                    TRACK_BORDER_ON_ARGB
                } else if highlighted {
                    TRACK_BORDER_HL_ARGB
                } else {
                    TRACK_BORDER_OFF_ARGB
                };
                c.round_argb(track, 11, track_fill);
                c.stroke_round_argb(track, 11, 1.0, track_border);
                let knob_cx = if set && on { track[0] + track[2] - 11 } else { track[0] + 11 };
                c.circle_argb(knob_cx, track[1] + 11, 8, if on { KNOB_ON_ARGB } else { KNOB_OFF_ARGB });
            }
            Kind::Field => {
                if highlighted {
                    c.selection_bar(area);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let col = match (on, highlighted) {
                    (true, true) => INK_DARK,
                    (true, false) => INK,
                    (false, true) => INK_DARK_MUTED,
                    (false, false) => FAINT,
                };
                c.text(lang::label(w), [x + 12, y, 210, h], 14, if highlighted { 600 } else { 400 }, col, LINE);
                // What the typed rate does (beside its box).
                let times = u32::from(s.choices.framegen_times.clamp(2, 4));
                let note = match share_rate_ms(&s.choices.target_fps, times) {
                    Some(ms) if on => tf("launcher.target.note", &[&format!("{:.0}", 1000.0 / ms.parse::<f64>().unwrap_or(1000.0))]),
                    _ if on => "fps".to_owned(),
                    _ => t("launcher.target.needs").to_owned(),
                };
                c.text(&note, [x + wide - 130, y, 120, h], 12, 400, if highlighted { INK_DARK_DIM } else { DIM }, LINE | DT_RIGHT);
            }
            Kind::Button => {
                let needs_action = on
                    && ((w.what == What::Shaders && s.cache.needs_shaders())
                        || (w.what == What::Warm && s.cache.needs_warm())
                        || (w.what == What::DlssFiles && !dlss_files().0));
                let (fill, border, fg) = if !on {
                    (0x14ffffff, HAIRLINE_SOFT_ARGB, FAINT)
                } else if hot {
                    (0xffffffff, 0xffffffff, INK_DARK)
                } else if needs_action {
                    (0x2800_0000 | AMBER, 0xaa00_0000 | AMBER, AMBER)
                } else {
                    (0x1effffff, BORDER_CRISP_ARGB, INK)
                };
                c.round_argb(area, 3, fill);
                c.stroke_round_argb(area, 3, 1.0, border);
                c.text(lang::label(w), area, 12, 700, fg, LINE | DT_CENTER);
            }
            _ => {}
        }
    }

    // (The Info tab is read whole: no inspector, 2026-12-10.)
    if s.tab != Tab::Info {
        draw_inspector(c, s, active_idx);
    }
}

/// A section's heading at `x`, `y`, `w` wide: the rose mark of the Home
/// panels' titles, then the heading in line with the rows' labels
/// (2026-12-10, the user: "a launcher refresh would be nice, dont go too
/// crazy tho").
fn section_heading(c: &Canvas, text: &str, x: i32, y: i32, w: i32) {
    c.fill_rect_argb([x, y + 4, 3, HEADING_H - 8], 0xff00_0000 | ROSE_BRIGHT);
    c.heading(text, [x + 12, y, w - 12, HEADING_H], 14, INK, LINE);
}

/// `text` wrapped in an Info column at `x`, `y`; where it ends.
fn info_text(c: &Canvas, text: &str, x: i32, y: i32) -> i32 {
    let h = c.text_height(text, INFO_W, 12, 400);
    c.text(text, [x, y, INFO_W, h], 12, 400, SUBTEXT, DT_WORDBREAK);
    y + h
}

/// The Info tab (2026-12-10, the user: "put an info tab at the end of the
/// launcher that explains the keybinds like f1,f2,f3,f4,f5 and the mod menu
/// (controller keybind and f11) and a link to our discord and github (coming
/// soon) then credits to Mud and Cmac ... and a explanation as to what the
/// launcher is how it differs from standard larp"). Three columns: the keys
/// and the mod menu; what the launcher is and how it differs from standard
/// larp; the credits, the links (their buttons are [`WIDGETS`]') and the
/// project's own words.
fn draw_info(c: &Canvas) {
    let [keys, about, credits] = INFO_X;
    for x in [keys + INFO_W + 12, about + INFO_W + 12] {
        c.line_argb(x, TOP_H + 22, x, BOTTOM_Y - 24, 1.0, HAIRLINE_ARGB);
    }

    section_heading(c, t("launcher.info.heading.keys"), keys, 70, INFO_W);
    for (i, (key, what, larp_only)) in INFO_KEYS.iter().enumerate() {
        let y = 98 + 30 * i as i32;
        let chip = [keys, y, 74, 24];
        c.round_argb(chip, 3, 0xff00_0000 | FIELD_RGB);
        c.stroke_round_argb(chip, 3, 1.0, BORDER_CRISP_ARGB);
        c.text(key, chip, 11, 700, INK, LINE | DT_CENTER);
        c.text(t(what), [keys + 86, y, INFO_W - 86 - 54, 24], 12, 400, SUBTEXT, LINE);
        if *larp_only {
            c.text("LARP+", [keys + INFO_W - 50, y, 50, 24], 10, 700, ROSE, LINE | DT_RIGHT);
        }
    }
    section_heading(c, t("launcher.info.heading.mod_menu"), keys, 380, INFO_W);
    info_text(c, t("launcher.info.mod_menu"), keys, 408);

    section_heading(c, t("launcher.info.heading.about"), about, 70, INFO_W);
    let y = info_text(c, t("launcher.info.about"), about, 98);
    section_heading(c, t("launcher.info.heading.differs"), about, y + 18, INFO_W);
    info_text(c, t("launcher.info.differs"), about, y + 46);

    section_heading(c, t("launcher.info.heading.credits"), credits, 70, INFO_W);
    c.text(t("launcher.info.by"), [credits, 98, INFO_W, 22], 14, 700, INK, LINE);
    info_text(c, t("launcher.info.credits"), credits, 126);
    section_heading(c, t("launcher.info.heading.community"), credits, INFO_LINKS_Y - 28, INFO_W);
    for (what, x) in [(What::Discord, credits), (What::Github, credits + 175)] {
        if link_of(what).is_none() {
            c.text(t("launcher.info.soon"), [x, INFO_LINKS_Y + 44, 165, 18], 11, 600, FAINT, LINE | DT_CENTER);
        }
    }
    section_heading(c, t("launcher.info.heading.official"), credits, INFO_LINKS_Y + 72, INFO_W);
    info_text(c, &tf("launcher.info.official", &[&version()]), credits, INFO_LINKS_Y + 100);
}

fn draw_bottom_bar(c: &Canvas, s: &State) {
    c.fill_rect_argb([0, BOTTOM_Y, WIDTH, BOTTOM_H], BOTTOM_BAR_ARGB);
    c.line_argb(0, BOTTOM_Y, WIDTH, BOTTOM_Y, 1.0, HAIRLINE_ARGB);
    // Subtle the game rose-pink shimmer accent fading across the left half of the dock edge.
    c.gradient_h_argb([0, BOTTOM_Y + 1, 460, 2], 0, 0x9000_0000 | ROSE_TOGGLE, ROSE_TOGGLE);

    // Left: live system & launcher status strip (status headline + compact status chips + telemetry line).
    let exe_ok = Path::new(&s.choices.exe).is_file();
    let busy = BUSY.load(Ordering::Acquire);
    let is_error = lang::is_error(&s.status);
    let (dot_col, state_label, state_col) = if busy {
        (ROSE_BRIGHT, t("launcher.bar.working"), ROSE_BRIGHT)
    } else if !exe_ok {
        (AMBER, t("launcher.bar.game_missing"), AMBER)
    } else if is_error {
        (AMBER, t("launcher.bar.last_error"), AMBER)
    } else {
        (TEAL, t("launcher.bar.ready"), INK)
    };

    if let Some((n, area)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::StatusArea) {
        if let Some(p) = &s.progress {
            // Live embedded progress bar for shader translation & pipeline warming.
            let x = area.at[0] + 6;
            let w = area.at[2] - 16;
            let row1_y = area.at[1] + 2;
            c.circle_argb(x + 4, row1_y + 10, 4, 0xff00_0000 | ROSE_BRIGHT);
            let heading = if p.steps > 1 {
                tf("launcher.bar.step", &[&p.step, &p.steps, &lang::upper(&p.title)])
            } else {
                lang::upper(&p.title)
            };
            c.text(&heading, [x + 16, row1_y, w - 116, 20], 12, 700, INK, LINE);
            let pct_text = (p.done.min(p.total) * 100)
                .checked_div(p.total)
                .map_or_else(|| t("launcher.bar.working").to_owned(), |pct| format!("{pct}%"));
            let pct_col = if p.total > 0 && p.done >= p.total { TEAL } else { ROSE_BRIGHT };
            c.text(&pct_text, [x + w - 96, row1_y, 96, 20], 12, 700, pct_col, LINE | DT_RIGHT);

            let bar = [x, area.at[1] + 27, w, 10];
            c.round_argb(bar, 5, 0x24ffffff);
            c.stroke_round_argb(bar, 5, 1.0, 0x40ffffff);
            let fill_w = if p.total > 0 {
                let ratio = p.done.min(p.total) as f64 / p.total as f64;
                ((w as f64) * ratio).round() as i32
            } else {
                (w / 4).max(40)
            };
            if fill_w > 0 {
                let fill = [bar[0], bar[1], fill_w.clamp(10, w), bar[3]];
                if p.total > 0 && p.done >= p.total {
                    c.round_argb(fill, 5, 0xff00_0000 | TEAL);
                } else {
                    c.gradient_h_argb(fill, 5, 0xff00_0000 | ROSE_BRIGHT, 0xff00_0000 | ORANGE);
                }
            }
            c.text(&p.detail, [x, area.at[1] + 42, w, 20], 12, 400, SUBTEXT, LINE);
        } else {
            let hot = s.hot == Some(n);
            if hot {
                c.round_argb(area.at, 4, 0x14ffffff);
            }
            let row1_y = area.at[1] + 5;
            c.circle_argb(area.at[0] + 10, row1_y + 11, 4, 0xff00_0000 | dot_col);
            c.text(state_label, [area.at[0] + 22, row1_y, 122, 22], 12, 700, state_col, LINE);

            // Compact status badges along row 1.
            let mut cx = area.at[0] + 148;
            let cache_badge = match s.cache {
                CacheHealth::Checking => (t("launcher.bar.checking"), SUBTEXT, 86),
                CacheHealth::Cold => (t("launcher.bar.cold"), AMBER, 86),
                CacheHealth::NeedsWork(_) => (t("launcher.bar.rebuild"), AMBER, 104),
                CacheHealth::Warm(_) => (t("launcher.bar.warm"), TEAL, 88),
            };
            // What was detected: the card's maker and the processor's.
            let pc = found();
            let logs = if s.choices.log { (t("launcher.bar.logs_on"), SUBTEXT, 68) } else { (t("launcher.bar.logs_off"), FAINT, 72) };
            // Where larp plays (2026-12-08, the user: "the bottom like safe
            // mode and auto warm like is that needed what is that, lets
            // tailor it to nvidia"): the shader cache, Safe/Fast and
            // auto-warm are Mudskipper's engine's; there, whether DLSS's
            // files are in place (or FSR on a card without DLSS) and Reflex.
            let badges: [(&str, u32, i32); 5] = if super::larp::chosen(&s.choices) {
                let rtx = s.choices.maker == Maker::NvidiaRtx;
                // (Larp on an AMD card, 2026-12-10: FSR 4 or 3.1, Anti-Lag 2.)
                let amd = s.choices.larp_on_amd();
                [
                    match (rtx, rtx && dlss_files().0) {
                        (true, true) => (t("launcher.bar.dlss_ready"), TEAL, 96),
                        (true, false) => (t("launcher.bar.dlss_missing"), AMBER, 104),
                        _ if amd && s.choices.fsr4 => ("FSR 4", SUBTEXT, 60),
                        _ => ("FSR 3.1", SUBTEXT, 72),
                    },
                    if amd {
                        if s.choices.antilag { (t("launcher.bar.antilag_on"), ROSE, 112) } else { (t("launcher.bar.antilag_off"), FAINT, 116) }
                    } else if rtx && s.choices.reflex > 0 {
                        (t("launcher.bar.reflex_on"), ROSE, 88)
                    } else {
                        (t("launcher.bar.reflex_off"), FAINT, 92)
                    },
                    logs,
                    (pc.card.as_str(), TEAL, 90),
                    (pc.cpu.as_str(), TEAL, 76),
                ]
            } else {
                [
                    cache_badge,
                    if s.choices.safe() { (t("launcher.bar.safe"), AMBER, 80) } else { (t("launcher.bar.fast"), TEAL, 80) },
                    if s.choices.prepare { (t("launcher.bar.auto_warm"), ROSE, 84) } else { logs },
                    (pc.card.as_str(), TEAL, 90),
                    (pc.cpu.as_str(), TEAL, 76),
                ]
            };
            for (label, col, bw) in badges {
                let chip = [cx, row1_y + 1, bw, 20];
                c.round_argb(chip, 3, 0x2200_0000 | col);
                c.stroke_round_argb(chip, 3, 1.0, 0x5500_0000 | col);
                c.text(label, chip, 10, 700, col, LINE | DT_CENTER);
                cx += bw + 8;
            }

            // Row 2: hover help, active job / post-run message, cache alert, or live telemetry.
            let has_live_msg = !lang::is_idle(&s.status);
            let hovered_help = s
                .hot
                .map(|idx| &WIDGETS[idx])
                .filter(|w| w.what != What::StatusArea && (w.scope == Scope::Global || matches!(s.tab, Tab::Home | Tab::Info)))
                .map(lang::help);

            let (detail, detail_col): (String, u32) = if let Some(help) = hovered_help {
                (help.to_owned(), DIM)
            } else if busy {
                (s.status.clone(), ROSE)
            } else if is_error {
                (s.status.clone(), AMBER)
            } else if has_live_msg {
                (s.status.clone(), TEAL)
            } else if !exe_ok {
                (tf("launcher.bar.locate", &[&TITLE]), AMBER)
            // (The shader cache's warning is Mudskipper's engine's alone, 2026-12-08.)
            } else if !super::larp::chosen(&s.choices) && matches!(s.cache, CacheHealth::Cold | CacheHealth::NeedsWork(_)) {
                let (msg, col) = cache_summary(s.cache);
                (tf("launcher.bar.open_tools", &[&msg]), col)
            } else {
                let overrides = extra(&s.choices.extra).len();
                let mut parts = vec![found_line()];
                if overrides > 0 {
                    parts.push(tf(if overrides == 1 { "launcher.bar.override_one" } else { "launcher.bar.override_many" }, &[&overrides]));
                } else {
                    parts.push(t("launcher.bar.verified").to_owned());
                }
                (parts.join("  \u{00b7}  "), SUBTEXT)
            };
            c.text(&detail, [area.at[0] + 6, area.at[1] + 34, area.at[2] - 12, 22], 12, 400, detail_col, LINE);
        }
    }

    // Far-right hero PLAY button (or CANCEL while a build/warm job runs).
    if let Some((n, w)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::Play) {
        let has_progress = s.progress.is_some();
        let on = usable(w.what, &s.choices, has_progress);
        let hot = on && s.hot == Some(n);
        if has_progress && s.compile.first {
            // Compiling before play: PLAY NOW beside CANCEL (2026-12-06).
            draw_split(c, w.at, hot, s.compile.on_play_now);
        } else if has_progress {
            let (fill, border, fg) = if hot {
                (0xff00_0000 | CLOSE_HOT, 0xffffffff, INK)
            } else {
                (0x3000_0000 | CLOSE_HOT, 0xcc00_0000 | ROSE_BRIGHT, ROSE_BRIGHT)
            };
            c.round_argb(w.at, 4, fill);
            c.stroke_round_argb(w.at, 4, 1.0, border);
            c.heading(t("launcher.bar.cancel"), w.at, 19, fg, LINE | DT_CENTER);
        } else if on {
            let (l, r) = if hot { (ROSE_HOT, ORANGE_HOT) } else { (ROSE_BRIGHT, ORANGE) };
            c.gradient_h_argb(w.at, 4, 0xff00_0000 | l, 0xff00_0000 | r);
            c.stroke_round_argb(w.at, 4, 1.0, if hot { 0x90ffffff } else { 0x44ffffff });
            // Crisp vector play triangle.
            let tx = w.at[0] as f32 + 72.0;
            let ty = w.at[1] as f32 + (w.at[3] as f32) * 0.5;
            c.triangle_argb([(tx, ty - 7.5), (tx, ty + 7.5), (tx + 12.5, ty)], 0xff00_0000 | INK_DARK);
            c.heading(lang::label(w), [w.at[0] + 20, w.at[1], w.at[2] - 20, w.at[3]], 21, INK_DARK, LINE | DT_CENTER);
        } else {
            c.round_argb(w.at, 4, 0xff2b1f3f);
            c.stroke_round_argb(w.at, 4, 1.0, HAIRLINE_ARGB);
            c.heading(t("launcher.bar.busy"), w.at, 19, FAINT, LINE | DT_CENTER);
        }
    }
}

/// PLAY NOW's and CANCEL's parts of the bottom-right button `at`.
fn split(at: [i32; 4]) -> ([i32; 4], [i32; 4]) {
    let play = [at[0], at[1], PLAY_NOW_W, at[3]];
    let cancel = [at[0] + PLAY_NOW_W + SPLIT_GAP, at[1], at[2] - PLAY_NOW_W - SPLIT_GAP, at[3]];
    (play, cancel)
}

/// The bottom-right button while the pipelines are compiled before play
/// (2026-12-06, the plan's S2.2: "Compile now shows progress, with Cancel
/// and Play"): PLAY NOW, dimmed where the pipelines left would not fit in
/// memory in the game ([`PLAY_NOW_FITS`]), and CANCEL. `hot`: the mouse is
/// over the button, on PLAY NOW's half where `on_play_now`.
fn draw_split(c: &Canvas, at: [i32; 4], hot: bool, on_play_now: bool) {
    let (play, cancel_at) = split(at);
    if PLAY_NOW_FITS.load(Ordering::Acquire) {
        let (l, r) = if hot && on_play_now { (ROSE_HOT, ORANGE_HOT) } else { (ROSE_BRIGHT, ORANGE) };
        c.gradient_h_argb(play, 4, 0xff00_0000 | l, 0xff00_0000 | r);
        c.stroke_round_argb(play, 4, 1.0, if hot && on_play_now { 0x90ffffff } else { 0x44ffffff });
        c.heading("PLAY NOW", play, 16, INK_DARK, LINE | DT_CENTER);
    } else {
        c.round_argb(play, 4, 0xff2b1f3f);
        c.stroke_round_argb(play, 4, 1.0, HAIRLINE_ARGB);
        c.heading("PLAY NOW", play, 16, FAINT, LINE | DT_CENTER);
    }
    let over = hot && !on_play_now;
    let (fill, border, fg) = if over {
        (0xff00_0000 | CLOSE_HOT, 0xffffffff, INK)
    } else {
        (0x3000_0000 | CLOSE_HOT, 0xcc00_0000 | ROSE_BRIGHT, ROSE_BRIGHT)
    };
    c.round_argb(cancel_at, 4, fill);
    c.stroke_round_argb(cancel_at, 4, 1.0, border);
    c.heading(t("launcher.bar.cancel"), cancel_at, 16, fg, LINE | DT_CENTER);
}

/// The compile-before-play question over the window (2026-12-06, the plan's
/// S2.2): its heading and text (`compile::Question`), what each answer
/// does, why Play now is not offered where it is not, and the three
/// buttons. English until the locales have it.
fn draw_ask(c: &Canvas, ui: &CompileUi) {
    let Some(a) = &ui.asking else { return };
    let q = &a.question;
    c.fill_rect_argb([0, 0, WIDTH, HEIGHT], 0xb8100a1a);
    c.round_argb(ASK_PANEL, 8, 0xf6231736);
    c.stroke_round_argb(ASK_PANEL, 8, 1.0, BORDER_CRISP_ARGB);
    let [left, top, width, height] = ASK_PANEL;
    let (x, w) = (left + 32, width - 64);
    c.heading(&q.heading(), [x, top + 22, w, 30], 20, INK, LINE);
    c.gradient_h_argb([x, top + 56, w, 2], 0, 0xff00_0000 | ROSE_TOGGLE, ROSE_TOGGLE);
    let mut y = top + 70;
    if ui.explain {
        // The four steps in place of the text and answers (2026-12-06, S2.1).
        c.heading(compile::FOUR_STEPS_HEADING, [x, y, w, 20], 14, INK, LINE);
        y += 26;
        for step in compile::FOUR_STEPS {
            let h = c.text_height(step, w, 12, 400);
            c.text(step, [x, y, w, h], 12, 400, DIM, DT_WORDBREAK);
            y += h + 7;
        }
        let h = c.text_height(compile::FOUR_STEPS_END, w, 12, 600);
        c.text(compile::FOUR_STEPS_END, [x, y + 2, w, h], 12, 600, SUBTEXT, DT_WORDBREAK);
    } else {
        let body = q.text();
        let h = c.text_height(&body, w, 13, 400);
        c.text(&body, [x, y, w, h], 13, 400, SUBTEXT, DT_WORDBREAK);
        y += h + 14;
        for (n, line) in q.answers().iter().enumerate() {
            let off = n == 1 && q.no_play_now.is_some();
            let h = c.text_height(line, w, 12, 400);
            c.text(line, [x, y, w, h], 12, 400, if off { FAINT } else { DIM }, DT_WORDBREAK);
            y += h + 6;
        }
        if let Some(why) = &q.no_play_now {
            let h = c.text_height(why, w, 12, 600);
            c.text(why, [x, y + 4, w, h], 12, 600, AMBER, DT_WORDBREAK);
        }
    }
    // "What are pipelines? (H)", or the way back (S2.1, 2026-12-06).
    let link = if ui.explain { "Back to the question (H)" } else { "What are pipelines? (H)" };
    let link_hot = ui.hot == Some(ASK_EXPLAIN);
    c.text(link, ASK_LINK, 11, 600, if link_hot { INK } else { ROSE_TOGGLE }, LINE);
    let notes = q.button_notes();
    for (n, at) in ASK_BUTTONS.into_iter().enumerate() {
        let off = n == 1 && q.no_play_now.is_some();
        let hot = !off && ui.hot == Some(n);
        let (fg, sub) = if off {
            c.round_argb(at, 4, 0x14ffffff);
            c.stroke_round_argb(at, 4, 1.0, HAIRLINE_SOFT_ARGB);
            (FAINT, FAINT)
        } else if n == 0 {
            // Compile now, the plan's first and the safe one, in PLAY's colours.
            let (l, r) = if hot { (ROSE_HOT, ORANGE_HOT) } else { (ROSE_BRIGHT, ORANGE) };
            c.gradient_h_argb(at, 4, 0xff00_0000 | l, 0xff00_0000 | r);
            c.stroke_round_argb(at, 4, 1.0, if hot { 0x90ffffff } else { 0x44ffffff });
            (INK_DARK, INK_DARK_DIM)
        } else if hot {
            c.round_argb(at, 4, 0xffffffff);
            c.stroke_round_argb(at, 4, 1.0, 0xffffffff);
            (INK_DARK, INK_DARK_DIM)
        } else {
            c.round_argb(at, 4, 0x1effffff);
            c.stroke_round_argb(at, 4, 1.0, BORDER_CRISP_ARGB);
            (INK, DIM)
        };
        c.heading(ASK_LABELS[n], [at[0], at[1] + 6, at[2], 24], 16, fg, LINE | DT_CENTER);
        c.text(&notes[n], [at[0], at[1] + 30, at[2], 16], 11, 400, sub, LINE | DT_CENTER);
    }
    c.text("Enter: compile now  \u{00b7}  Esc: back", [x, top + height - 20, w, 14], 10, 400, FAINT, LINE | DT_RIGHT);
}

/// The question's button at `(x, y)`, where it can be pressed (Play now
/// not where it is not offered), or [`ASK_EXPLAIN`] on [`ASK_LINK`]
/// (2026-12-06).
fn ask_button(ui: &CompileUi, x: i32, y: i32) -> Option<usize> {
    let a = ui.asking.as_ref()?;
    let on = |at: &[i32; 4]| (at[0]..at[0] + at[2]).contains(&x) && (at[1]..at[1] + at[3]).contains(&y);
    ASK_BUTTONS
        .iter()
        .position(on)
        .filter(|&n| n != 1 || a.question.no_play_now.is_none())
        .or_else(|| on(&ASK_LINK).then_some(ASK_EXPLAIN))
}

/// The four steps shown in the question, or its answers again (the link or
/// H; 2026-12-06, the plan's S2.1).
fn explain(window: HWND, show: bool) {
    with(|s| s.compile.explain = show);
    again(window);
}

fn draw(c: &Canvas, s: &State) {
    let a = assets();
    // Full-bleed sunset waterfront illustration.
    if a.background != 0 {
        c.image(a.background, [0, 0, WIDTH, HEIGHT]);
    } else {
        c.fill_rect_argb([0, 0, WIDTH, HEIGHT], 0xff00_0000 | NIGHT_RGB);
    }

    match s.tab {
        Tab::Home => draw_home(c, s, a),
        Tab::Graphics | Tab::Performance | Tab::Tools | Tab::Info => draw_settings_stage(c, s),
    }

    draw_top_bar(c, s);
    draw_bottom_bar(c, s);
    // Over everything while it is asked (2026-12-06).
    draw_ask(c, &s.compile);

    // Subtle crisp outer border around the frameless window.
    c.stroke_round_argb([0, 0, WIDTH - 1, HEIGHT - 1], 0, 1.0, 0x38ffffff);
}

fn paint(window: HWND) {
    let mut p = PAINTSTRUCT::default();
    // SAFETY: one off-screen painting of our window, blitted once to prevent flicker.
    unsafe {
        let dc = BeginPaint(window, &mut p);
        let (w, h) = (px(WIDTH), px(HEIGHT));
        let memory = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(memory, bitmap);
        let night = CreateSolidBrush(colour(NIGHT_RGB));
        FillRect(memory, &RECT { left: 0, top: 0, right: w, bottom: h }, night);
        DeleteObject(night);
        SetBkMode(memory, TRANSPARENT as i32);
        let mut graphics = null_mut();
        if GdipCreateFromHDC(memory, &mut graphics) == Ok {
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            let canvas = Canvas { graphics, dc: memory };
            with(|s| draw(&canvas, s));
            GdipDeleteGraphics(graphics);
        }
        BitBlt(dc, 0, 0, w, h, memory, 0, 0, SRCCOPY);
        SelectObject(memory, old);
        DeleteObject(bitmap);
        DeleteDC(memory);
        EndPaint(window, &p);
    }
}

fn again(window: HWND) {
    // SAFETY: our window.
    unsafe { InvalidateRect(window, null(), 0) };
}

fn sync_edits(window: HWND, tab: Tab) {
    // Where larp plays the target box is not shown (Mudskipper's engine's
    // frame generation alone takes it) and the overrides box stands under
    // its two rows (2026-12-08, [`NV_OVERRIDES_Y`]).
    let larp = with(|s| super::larp::chosen(&s.choices)).unwrap_or(false);
    let overrides_y = if larp { NV_OVERRIDES_Y } else { OVERRIDES_Y } + HEADING_ABOVE + 10;
    // SAFETY: child EDIT controls of our window; only shown on the tab that hosts them.
    unsafe {
        let exe = GetDlgItem(window, EXE);
        let extra = GetDlgItem(window, EXTRA);
        let target = GetDlgItem(window, TARGET);
        if !exe.is_null() {
            ShowWindow(exe, if tab == Tab::Tools { SW_SHOW } else { SW_HIDE });
        }
        if !target.is_null() {
            ShowWindow(target, if tab == Tab::Graphics && !larp { SW_SHOW } else { SW_HIDE });
        }
        if !extra.is_null() {
            SetWindowPos(extra, null_mut(), px(54), px(overrides_y), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            ShowWindow(extra, if tab == Tab::Performance { SW_SHOW } else { SW_HIDE });
        }
    }
}

fn switch_tab(window: HWND, tab: Tab) {
    let leaving_perf = with(|s| s.tab == Tab::Performance && tab != Tab::Performance).unwrap_or(false);
    let changed = with(|s| {
        if s.tab == tab {
            return false;
        }
        s.tab = tab;
        s.hot = None;
        s.selected = first_inspectable(tab, &s.choices);
        true
    })
    .unwrap_or(false);
    if changed {
        if leaving_perf {
            let typed = text(window, EXTRA).trim().to_owned();
            let extra_changed = with(|s| {
                if s.choices.extra != typed {
                    s.choices.extra = typed;
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
            if extra_changed {
                refresh_cache(window);
            }
        }
        sync_edits(window, tab);
        // SAFETY: return focus to main window so Q/E/Enter/Esc keep working cleanly.
        unsafe { SetFocus(window) };
        again(window);
    }
}

fn text(window: HWND, id: i32) -> String {
    let mut buffer = vec![0u16; 4096];
    // SAFETY: a control of our window, and the buffer's length.
    let n = unsafe { GetWindowTextW(GetDlgItem(window, id), buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..n.max(0) as usize])
}

fn set_text(window: HWND, id: i32, text: &str) {
    // SAFETY: a control of our window, a NUL-terminated text.
    unsafe { SetWindowTextW(GetDlgItem(window, id), wide(text).as_ptr()) };
}

pub(super) fn status(window: HWND, text: &str) {
    with(|s| s.status = text.to_owned());
    again(window);
}

pub(super) fn progress(window: HWND, p: Option<Progress>) {
    with(|s| s.progress = p);
    again(window);
}

pub(super) fn cache_updated(window: HWND, health: CacheHealth) {
    with(|s| s.cache = health);
    again(window);
}

/// Whether the game plays on larp's engine with the choices shown (every
/// card but an AMD one, `larp::chosen`; 2026-12-08).
fn larp_plays(window: HWND) -> bool {
    super::larp::chosen(&chosen(window))
}

/// What Translate says on larp's engine (2026-12-08): it has nothing to do.
fn larp_translates() -> &'static str {
    "Nothing to translate on the NVIDIA engine: it translates the game's shaders itself as the game asks for them, \
     and keeps them. Warm Used makes its pipelines ahead."
}

/// Larp's listed pipelines when the cache line has them all made (the
/// probe's `larp::cache_health`), else `None` (2026-12-08).
fn larp_all_made() -> Option<String> {
    match with(|s| s.cache)? {
        CacheHealth::Warm(c) if c.used_total > 0 => Some(fmt_num(c.used_total)),
        _ => None,
    }
}

fn refresh_cache(window: HWND) {
    with(|s| s.cache = CacheHealth::Checking);
    again(window);
    probe_cache(window, chosen(window));
}

pub(super) fn say(window: HWND, text: &str) {
    // SAFETY: NUL-terminated texts.
    unsafe { MessageBoxW(window, wide(text).as_ptr(), wide("Mudskipper").as_ptr(), MB_OK | MB_ICONWARNING) };
}

/// What was answered to a question of the player's ([`doctor`]'s findings
/// before play) that they chose to keep as set, so that it is not asked
/// again for the same findings.
const DECLINED: &str = "checks-declined.txt";

/// The choices `c` checked before play ([`doctor::before_play`]): where
/// some will not run on this card, the player is told what and why, and
/// picks the fixes (Yes), the choices as set (No: not asked again for the
/// same ones) or going back (Cancel: `None`).
fn checked(window: HWND, c: Choices) -> Option<Choices> {
    let card = mudskipper_hle::maker::pc().card.as_ref().map(|(vendor, name, memory)| (*vendor, name.as_str(), *memory));
    // (`fixed` no longer changed here since the RAM tier's check went, 2026-12-08.)
    let (mut found, fixed) = doctor::before_play(&c, card);
    // Other programs holding the card's memory (2026-12-06: Discord and its
    // Clips recorder on an RX 9070 XT, a black, broken picture in play).
    // (Readings larger than the card left out, 2026-12-08: memory::card_users.)
    let users = super::memory::card_users().unwrap_or_default();
    found.extend(doctor::sharing(&c, card, &users));
    // (4K on 16 GB of memory with the RAM tier asked for was told here until
    // 2026-12-08: the tier system, taken out at the user's word.)
    // The page file and the disk (S3.6, 2026-12-06), where asked for.
    if doctor::system_checks(&c) {
        found.extend(doctor::system_now());
    }
    if found.is_empty() {
        return Some(c);
    }
    // A drive with under 20 GB free: Play waits until it is fixed, whatever
    // was answered before (Round 5 R5-1.3, 2026-12-07).
    if doctor::blocking(&found) {
        status(window, "Play waits: free space on the drive first.");
        say(window, &format!("The game cannot start yet:\n\n{}\n\nPlay again once this is fixed.", doctor::message(&found)));
        return None;
    }
    let keys = doctor::keys(&found);
    let declined = home().ok().and_then(|h| std::fs::read_to_string(h.join(DECLINED)).ok()).unwrap_or_default();
    if declined.trim() == keys {
        status(window, "Playing as set (the launcher's fixes were declined).");
        return Some(c);
    }
    // Findings the launcher can fix (a choice), or only tell (a card the game
    // cannot run on, missing game files): Yes/No/Cancel, or OK/Cancel.
    let fixable = fixed != c;
    let text = if fixable {
        format!(
            "Before the game starts, these will not work well on this PC:\n\n{}\n\n\
             Yes: fix them and play.\nNo: play as set (not asked again for these).\nCancel: go back.",
            doctor::message(&found)
        )
    } else {
        format!(
            "Before the game starts:\n\n{}\n\nOK: start it anyway (not asked again for these).\nCancel: go back.",
            doctor::message(&found)
        )
    };
    let buttons = if fixable { MB_YESNOCANCEL } else { MB_OKCANCEL };
    // SAFETY: NUL-terminated texts.
    let answer =
        unsafe { MessageBoxW(window, wide(&text).as_ptr(), wide("Mudskipper").as_ptr(), buttons | MB_ICONWARNING) };
    let answer = if !fixable && answer == IDOK { IDNO } else { answer };
    match answer {
        IDYES => {
            show(window, fixed.clone());
            status(window, "Fixed; starting the game.");
            Some(fixed)
        }
        IDNO => {
            if let Result::Ok(h) = home() {
                let _ = std::fs::create_dir_all(&h);
                let _ = std::fs::write(h.join(DECLINED), &keys);
            }
            Some(c)
        }
        _ => None,
    }
}

/// After a run that ended badly: what its output says went wrong and how to
/// fix it ([`doctor::explain`]), told to the player; whether there was any.
fn explain_failure(window: HWND, code: u32) -> bool {
    let Result::Ok(h) = home() else { return false };
    let output = doctor::tail(&h.join("logs").join("launcher-output.txt"), 256 << 10);
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 3de473b and 570d8d6,
    // skuza: the engine's own crash log of the last two minutes is read
    // too, and the likely cause told in plain words in the display language
    // by the exit code ([`super::crash`]); the doctor's findings that name a
    // place or a file stay first (2026-12-10).
    let crash_log = super::crash::recent_crash_tail(&h, std::time::SystemTime::now()).unwrap_or_default();
    let text = format!("{output}\n{crash_log}");
    let found = doctor::explain(&text, Some(code));
    if found.as_ref().is_none_or(|f| super::crash::general(f.key))
        && let Some(cause) = super::crash::cause_of(code, &text, Maker::of_this_pc())
    {
        status(window, &tf("launcher.crash.status", &[&t(cause.issue)]));
        say(window, &tf("launcher.crash.box", &[&t(cause.issue), &t(cause.fix)]));
        return true;
    }
    match found {
        Some(f) => {
            status(window, &format!("Stopped: {}", f.issue));
            say(window, &format!("{}\n\nFix: {}", f.issue, f.fix));
            true
        }
        None => false,
    }
}

fn hide(window: HWND) {
    // SAFETY: our window.
    unsafe { ShowWindow(window, SW_HIDE) };
}

/// Whether the game is being played (its process started, not yet ended).
static PLAYING: AtomicBool = AtomicBool::new(false);

/// The game has started: the launcher stays open and says so (2026-12-07,
/// the user's word: "keep launcher open when game opens"). It was hidden
/// until the game ended and then shown again; now it closes with the game
/// instead (`DONE`), and closing it meanwhile only hides it (`WM_CLOSE`).
/// The same on both engines. (Since 2026-12-08 it no longer closes with
/// the game: it stays open and comes back to the front when the game ends.)
pub(super) fn playing(window: HWND) {
    PLAYING.store(true, Ordering::Release);
    // (2026-12-08: the launcher no longer closes with the game; see
    // `closes_with_the_game`.)
    status(window, "The game is running. The launcher stays open after you close the game.");
}

/// Whether the launcher closes when a run of `job` ends with `code`, the
/// game having been played. Never since 2026-12-08, the user's word: "not
/// close the launcher after you close game but keep the launcher open when
/// the game is open". From 2026-12-07 it closed when the game ended as a
/// player closing it ends it (Alt+F4 or its window: exit code 0); now the
/// launcher stays open and comes to the front, saying the game ended, ready
/// to play again. Closing the launcher itself while the game runs still
/// closes it once the game has ended (`CLOSE_WHEN_DONE`). Both engines.
fn closes_with_the_game(_was_playing: bool, _play: bool, _code: u32) -> bool {
    false
}

/// Yes or No to `text` (2026-12-10, the updater's questions).
fn yes(window: HWND, text: &str) -> bool {
    // SAFETY: NUL-terminated texts.
    unsafe { MessageBoxW(window, wide(text).as_ptr(), wide("Mudskipper").as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// An update check is done (`UPDATE_CHECKED`; 2026-12-10, from vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) dd127ce, skuza). A newer release is offered with a
/// Yes/No question, never installed without it; while the game or a job
/// runs it is only said. Up to date or not reachable (the repository is
/// private for now: GitHub answers 404) is only said, calmly, with no box:
/// at the start only in place of "Ready.".
fn update_checked(window: HWND, asked: bool) {
    use super::update::Seen;
    match super::update::seen() {
        Seen::Newer(release) if BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire) => {
            status(window, &tf("launcher.update.later", &[&release.version]));
        }
        Seen::Newer(release) if !release.checkable() => {
            if yes(window, &tf("launcher.update.unverified", &[&release.version])) && !release.page.is_empty() {
                open_link(window, &release.page);
            }
        }
        Seen::Newer(release) => {
            if yes(window, &tf("launcher.update.ask", &[&release.version, &version()])) {
                super::update::install_soon(window, release);
            } else {
                status(window, &tf("launcher.update.later", &[&release.version]));
            }
        }
        Seen::UpToDate if asked => status(window, &tf("launcher.update.up_to_date", &[&version()])),
        Seen::Failed if asked || with(|s| s.status == t("launcher.status.ready")).unwrap_or(false) => {
            status(window, t("launcher.update.failed"));
        }
        _ => {}
    }
}

/// The update was not put in place (2026-12-10): said, and nothing changed.
pub(super) fn update_failed(window: HWND, why: &str) {
    let said = tf("launcher.update.install_failed", &[&why]);
    status(window, &said);
    say(window, &said);
}

pub(super) fn done(window: HWND, code: u32, job: Job) {
    // SAFETY: a message to our window (gone: not delivered).
    unsafe { PostMessageW(window, DONE, code as WPARAM, job as LPARAM) };
}

/// What the window shows, with what is typed in.
fn chosen(window: HWND) -> Choices {
    let (exe, extra, target) = (text(window, EXE), text(window, EXTRA), text(window, TARGET));
    with(|s| {
        s.choices.exe = exe.trim().trim_matches('"').to_owned();
        s.choices.extra = extra.trim().to_owned();
        s.choices.target_fps = target.trim().to_owned();
        s.choices.clone()
    })
    .unwrap_or_default()
}

fn show(window: HWND, c: Choices) {
    set_text(window, EXE, &c.exe);
    set_text(window, EXTRA, &c.extra);
    set_text(window, TARGET, &c.target_fps);
    with(|s| s.choices = c);
    again(window);
}

/// A file picked in the system's dialog (`filter`: pairs of a name and a
/// pattern, each NUL-ended; `title`: the dialog's), or `None`.
fn pick_file(window: HWND, filter: &str, title: &str) -> Option<String> {
    let mut file = vec![0u16; 1024];
    let (filter, title) = (wide(filter), wide(title));
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: a filled description whose buffers outlive the call.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let n = file.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&file[..n]))
}

fn browse(window: HWND) {
    // Any program: the game's file name is not written in the repository
    // (2026-12-06); the launcher checks the one picked against the
    // package's manifest beside it. In the display language since the
    // Mudskipper(1) merge (2026-12-06).
    let filter = format!("{}\0*.exe\0", tf("launcher.pick.game", &[&TITLE]));
    let Some(picked) = pick_file(window, &filter, t("launcher.pick.game_title")) else { return };
    set_text(window, EXE, &picked);
    with(|s| {
        s.choices.exe = picked;
        if s.status == t("launcher.status.choose") {
            s.status = t("launcher.status.ready").to_owned();
        }
    });
    again(window);
}

// (`hidden`, ADD DLSS FILES off an NVIDIA RTX card, 2026-12-07, plan UI-11:
// [`rect_of`] since 2026-12-08, which also leaves out the rows of the engine
// the next run does not play and moves larp's up.)

/// The widget shown at `(x, y)` (96-DPI logical coordinates) for `tab` and
/// the choices `c` (where it stands for the engine the next run plays,
/// [`rect_of`], 2026-12-08).
fn under(tab: Tab, x: i32, y: i32, c: &Choices) -> Option<usize> {
    let larp = super::larp::chosen(c);
    WIDGETS.iter().position(|w| {
        (w.scope == Scope::Global || w.scope == Scope::Tab(tab))
            && rect_of(w, c, larp).is_some_and(|at| (at[0]..at[0] + at[2]).contains(&x) && (at[1]..at[1] + at[3]).contains(&y))
    })
}

fn pressed(window: HWND, n: usize, x: i32, back: bool) {
    let w = &WIDGETS[n];
    if !with(|s| usable(w.what, &s.choices, s.progress.is_some())).unwrap_or(false) {
        return;
    }
    // PLAY NOW's half while the pipelines are compiled before play
    // (2026-12-06, the plan's S2.2): the compile is ended, the game starts.
    if w.what == What::Play
        && with(|s| s.compile.first && s.progress.is_some()).unwrap_or(false)
        && x < w.at[0] + PLAY_NOW_W + SPLIT_GAP / 2
    {
        if play_now() {
            status(window, "Starting the game now: the pipelines left are made as it goes.");
        } else {
            status(window, "PLAY NOW waits: the pipelines left would not fit in this PC's memory in the game yet.");
        }
        again(window);
        return;
    }
    match w.kind {
        Kind::Tab => {
            if let Some(tab) = tab_of(w.what) {
                switch_tab(window, tab);
            }
            return;
        }
        Kind::WinBtn => {
            // SAFETY: our own window.
            unsafe {
                match w.what {
                    What::Minimize => {
                        ShowWindow(window, SW_MINIMIZE);
                    }
                    What::Close => {
                        PostMessageW(window, WM_CLOSE, 0, 0);
                    }
                    _ => {}
                }
            }
            return;
        }
        Kind::HomePill => {
            let missing = with(|s| !Path::new(&s.choices.exe).is_file()).unwrap_or(false);
            if missing {
                browse(window);
            } else {
                switch_tab(window, Tab::Graphics);
            }
            return;
        }
        Kind::Panel => {
            switch_tab(window, if w.what == What::HomeHardware { Tab::Performance } else { Tab::Graphics });
            return;
        }
        Kind::BottomLink => {
            if with(|s| s.progress.is_some()).unwrap_or(false) {
                return;
            }
            let missing = with(|s| !Path::new(&s.choices.exe).is_file()).unwrap_or(false);
            if missing {
                browse(window);
            } else {
                switch_tab(window, Tab::Tools);
            }
            return;
        }
        // Home's Engine choice (2026-12-10): the half clicked is the engine
        // (a right click goes to the other one). The pipelines' health is
        // the other engine's then, so it is looked at again.
        Kind::Step if w.what == What::Engine => {
            let larp = if back {
                with(|s| !s.choices.amd_larp).unwrap_or(false)
            } else {
                x >= ENGINE_AT[0] + ENGINE_AT[2] / 2
            };
            let changed = with(|s| {
                s.selected = Some(n);
                let was = s.choices.amd_larp;
                choose(What::Engine, usize::from(larp), &mut s.choices);
                was != s.choices.amd_larp
            })
            .unwrap_or(false);
            if changed {
                status(window, t(if larp { "launcher.engine.chose_larp" } else { "launcher.engine.chose_mudskipper" }));
                refresh_cache(window);
            }
        }
        Kind::Step => {
            // Clicking the back arrow (`‹`) steps back; the forward arrow (`›`) or the value steps forward.
            // (Where it stands for the engine the next run plays, 2026-12-08.)
            let at = with(|s| rect_of(w, &s.choices, super::larp::chosen(&s.choices))).flatten().unwrap_or(w.at);
            let (back_arrow, _) = arrows(at);
            let back = back || (back_arrow[0]..back_arrow[0] + back_arrow[2] + 2).contains(&x);
            with(|s| {
                s.selected = Some(n);
                let (all, at) = values(w.what, &s.choices);
                let len = all.len().max(1);
                choose(w.what, if back { (at + len - 1) % len } else { (at + 1) % len }, &mut s.choices);
            });
        }
        Kind::Switch => {
            with(|s| {
                s.selected = Some(n);
                if let Some(b) = switch_of(w.what, &mut s.choices) {
                    *b = !*b;
                }
            });
            if matches!(w.what, What::Fast | What::GpuOpt) {
                refresh_cache(window);
            }
        }
        Kind::Field => {
            // The box itself takes the typing.
            with(|s| s.selected = Some(n));
            // SAFETY: a control of our window.
            unsafe { SetFocus(GetDlgItem(window, TARGET)) };
        }
        Kind::Button => act(window, w.what),
    }
    again(window);
}

/// Opens the logs folder (`%LOCALAPPDATA%\mudskipper\logs`) and puts its
/// path in the status line; says the path where it cannot be opened.
/// Before 2026-12-06 it started `explorer.exe` by name and said nothing when
/// that failed, so on some friends' PCs the button did nothing ("should open
/// the logs folder on any pc"). Now the Windows shell opens the folder as a
/// double-click would (`ShellExecuteW`), then Explorer from the Windows
/// folder by its full path, and the path is always shown.
/// Opens `url` in the browser, as the logs folder is opened ([`open_logs`]),
/// and says it where the shell cannot (2026-12-10, the Info tab's links).
fn open_link(window: HWND, url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    // SAFETY: NUL-terminated texts that live across the call; the result
    // is a number (above 32 when the link was opened).
    let shell = unsafe {
        ShellExecuteW(window, wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL) as isize
    };
    if shell <= 32 {
        status(window, &format!("Open {url} in your browser."));
    }
}

fn open_logs(window: HWND) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let Result::Ok(home) = home() else {
        return say(window, "The logs folder could not be found: Windows does not say where this user's app data is (LOCALAPPDATA).");
    };
    let logs = home.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    let text = logs.to_string_lossy().replace('/', "\\");
    // SAFETY: NUL-terminated texts that live across the call; the result
    // is a number (above 32 when the folder was opened).
    let shell = unsafe {
        ShellExecuteW(window, wide("open").as_ptr(), wide(&text).as_ptr(), null(), null(), SW_SHOWNORMAL) as isize
    };
    let explorer = || {
        let windows = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).unwrap_or_else(|| "C:\\Windows".into());
        std::process::Command::new(Path::new(&windows).join("explorer.exe")).arg(&text).spawn().is_ok()
    };
    if shell > 32 || explorer() {
        status(window, &format!("Logs: {text}"));
    } else {
        say(
            window,
            &format!("The logs folder could not be opened. It is:\n\n{text}\n\nPaste that into the address bar of a File Explorer window."),
        );
    }
}

/// "SEND A BUG REPORT" (the master plan's S3.7, added 2026-12-06): what
/// `mudskipper doctor` prints, from this program run again without a
/// window, and the logs, in one zip in the bug reports' form
/// (`crate::ziplogs::bug_report`), then shown selected in File Explorer.
/// Off the window's thread: the card's memory counters can take a moment.
/// Nothing is sent anywhere; the player sends the zip.
/// When the last bug report was begun, while one is made and for a minute
/// after (Round 5 R5-1.7, 2026-12-07: the 7 Dec reports came as two to four
/// identical zips made within a minute, one a click).
static BUG_REPORT_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// How long after a bug report is begun another click makes no new one.
const BUG_REPORT_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a click at `now` makes a new bug report, the last begun at `last`.
fn bug_report_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= BUG_REPORT_AGAIN_AFTER)
}

fn bug_report(window: HWND) {
    {
        let mut last = BUG_REPORT_AT.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if !bug_report_due(*last, now) {
            // The one made already is the report (R5-1.7, 2026-12-07).
            status(window, "A bug report was made less than a minute ago; send that one.");
            return;
        }
        *last = Some(now);
    }
    status(window, "Making the bug report...");
    let target = window as usize;
    std::thread::spawn(move || {
        let window = target as HWND;
        let doctor = std::env::current_exe()
            .ok()
            .and_then(|me| {
                use std::os::windows::process::CommandExt;
                // CREATE_NO_WINDOW: no console flashes up.
                std::process::Command::new(me).arg("doctor").creation_flags(0x0800_0000).output().ok()
            })
            .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
            .unwrap_or_default();
        let card = mudskipper_hle::maker::pc().card.as_ref().map(|(_, name, _)| name.clone()).unwrap_or_default();
        match crate::ziplogs::bug_report(&card, &doctor) {
            Result::Ok(zip) => {
                let path = zip.to_string_lossy().replace('/', "\\");
                let windows = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).unwrap_or_else(|| "C:\\Windows".into());
                // `/select,"<zip>"` as one argument, quoted as Explorer reads it.
                let shown = {
                    use std::os::windows::process::CommandExt;
                    std::process::Command::new(Path::new(&windows).join("explorer.exe")).raw_arg(format!("/select,\"{path}\"")).spawn().is_ok()
                };
                let place = if shown { "shown in File Explorer" } else { "it is" };
                status(window, &format!("Bug report ready ({place}): {path}. Send it with a line on what happened and after how long."));
            }
            Err(e) => status(window, &format!("The bug report could not be made: {e:#}")),
        }
    });
}

fn act(window: HWND, what: What) {
    let jobs = match what {
        What::Browse => return browse(window),
        What::Defaults => {
            let exe = chosen(window).exe;
            show(window, Choices { exe, ..Choices::for_this_pc() });
            refresh_cache(window);
            return;
        }
        What::Safe => {
            with(|s| {
                let c = &mut s.choices;
                (c.fast, c.stream, c.soft, c.gpu_opt, c.slow_cores) = (false, false, false, false, false);
                c.graphics = CONSOLE_GRAPHICS;
            });
            refresh_cache(window);
            return;
        }
        // (What::Tier, FIT MY CARD's tier preset, gone 2026-12-08 with the tier system.)
        What::ToolsLogs => return open_logs(window),
        What::Discord | What::Github => {
            if let Some(url) = link_of(what) {
                open_link(window, url);
            }
            return;
        }
        What::BugReport => return bug_report(window),
        // The player asked (2026-12-10, from vodka's updater): found or not,
        // it is said ([`update_checked`]).
        What::UpdateCheck => {
            status(window, t("launcher.update.checking"));
            super::update::check_soon(window, super::update::test_builds(&chosen(window)), true);
            return;
        }
        What::DlssFiles => {
            let filter = format!("NVIDIA Streamline (sl.interposer.dll)\0sl.interposer.dll\0{}\0*.*\0", t("launcher.pick.all_files"));
            let Some(picked) = pick_file(window, &filter, t("launcher.pick.dlss_title")) else { return };
            let Some(folder) = mudskipper_hle::modules::dlss::folder() else {
                return say(window, t("launcher.say.no_dlss_folder"));
            };
            match copy_dlss_files(Path::new(&picked), &folder) {
                Result::Ok((0, to)) => status(window, &tf("launcher.status.dlss_already", &[&to.display()])),
                Result::Ok((n, to)) => status(window, &tf("launcher.status.dlss_copied", &[&n, &to.display()])),
                Err(e) => say(window, &tf("launcher.say.dlss_failed", &[&format!("{e:#}")])),
            }
            return;
        }
        // NVIDIA's engine (larp), 2026-12-08, the user: "when i click
        // translate or any of those buttons it just does nothing". Translate
        // has nothing to do there (larp translates as the game asks), which
        // is now said; Warm makes larp's pipelines ahead (`larp::warm`), or
        // says they are all made.
        What::Shaders if larp_plays(window) => return status(window, larp_translates()),
        What::Warm | What::WarmAll if larp_plays(window) && larp_all_made().is_some() => {
            let all = larp_all_made().unwrap_or_default();
            return status(window, &format!("All {all} of the game's pipelines are made on this PC: nothing to warm."));
        }
        What::Shaders => vec![Job::Shaders],
        What::Warm => vec![Job::Warm],
        What::WarmAll => vec![Job::WarmAll],
        What::Play if with(|s| s.progress.is_some()).unwrap_or(false) => {
            cancel();
            status(window, t("launcher.status.cancelling"));
            return;
        }
        // (On larp, Play alone: its start makes the pipelines first, and the
        // translate and warm steps before it were passed over anyway,
        // 2026-12-08.)
        What::Play if with(|s| s.choices.prepare).unwrap_or(false) && !larp_plays(window) => vec![Job::Shaders, Job::Warm, Job::Play],
        What::Play => vec![Job::Play],
        _ => return,
    };
    // Nothing starts while an update is put in place (2026-12-10; Enter
    // reaches here without `usable`).
    if super::update::installing() {
        return status(window, t("launcher.update.waits"));
    }
    let mut c = chosen(window);
    // The game: a whole one found near this program where the one shown is
    // not whole (a lone copy of the executable), without asking.
    if !whole(Path::new(&c.exe))
        && let Some(game) = game_to_play(&c.exe, &here()).filter(|g| whole(g))
    {
        c.exe = game.to_string_lossy().into_owned();
        set_text(window, EXE, &c.exe);
        status(window, "Found the whole game and chose it.");
    }
    if !Path::new(&c.exe).is_file() {
        // (Ours' fuller message kept in the Mudskipper(1) merge, 2026-12-06:
        // English until the locales have it.)
        return say(
            window,
            &format!(
                "The game was not found. Put mudskipper.exe in the folder with the whole game ({TITLE}, \
                 MicrosoftGame.config and the game's DLLs) and start it from there, or choose the game's executable \
                 under Game & Tools."
            ),
        );
    }
    if jobs.contains(&Job::Play) {
        match checked(window, c) {
            Some(fit) => c = fit,
            None => return,
        }
    }
    if let Err(e) = keep(&c) {
        say(window, &tf("launcher.say.not_saved", &[&format!("{e:#}")]));
    }
    // The compile-before-play choice (2026-12-06, the master plan's S2.2,
    // `super::compile`): where many pipelines are still to be made, they are
    // compiled first with "Always compile pipelines before playing" on.
    // Off, Play plays: no question since 2026-12-07 (the user's word: with
    // the switch off the question stopped Play, its Play now held back by the
    // memory check). Larp's preload passes are left out where what is left
    // fits in this PC's memory; where it does not (larp failed at the
    // commit limit compiling ~9,000 in the game, 2026-12-05) they still run,
    // and PLAY NOW starts the game as soon as the rest fits.
    if jobs.contains(&Job::Play)
        && let Some(question) = compile_question(&c, with(|s| s.cache).unwrap_or(CacheHealth::Checking))
    {
        if c.compile_first {
            return compile_first(window, question.engine, jobs, c);
        }
        if question.engine == compile::Engine::Larp && question.no_play_now.is_none() && !BUSY.load(Ordering::Acquire) {
            PLAY_NOW.store(true, Ordering::Release);
        }
    }
    start(window, jobs, c);
}

/// The start with the pipelines compiled first (Compile now, Always do
/// this; 2026-12-06): Mudskipper's shaders translated and every known
/// pipeline warmed before the run; larp's start as it is (its preload
/// passes are part of it). PLAY NOW is shown beside CANCEL meanwhile.
fn compile_first(window: HWND, engine: compile::Engine, jobs: Vec<Job>, c: Choices) {
    let jobs = match engine {
        compile::Engine::Mudskipper => vec![Job::Shaders, Job::WarmAll, Job::Play],
        compile::Engine::Larp => jobs,
    };
    with(|s| s.compile.first = true);
    start(window, jobs, c);
}

/// The answer to the compile-before-play question: its button `n`
/// ([`ASK_BUTTONS`]). Play now is not taken where it is not offered.
fn answer(window: HWND, n: usize) {
    let taken = with(|s| {
        let allowed = s.compile.asking.as_ref().is_some_and(|a| n != 1 || a.question.no_play_now.is_none());
        s.compile.hot = None;
        // (The next question opens on its answers, 2026-12-06.)
        s.compile.explain = false;
        if allowed { s.compile.asking.take() } else { None }
    })
    .flatten();
    let Some(Asking { question, choices, jobs }) = taken else { return };
    match n {
        1 => {
            // Larp's passes are left out for this start (`larp::preload`);
            // Mudskipper's run starts as it always did.
            if question.engine == compile::Engine::Larp && !BUSY.load(Ordering::Acquire) {
                PLAY_NOW.store(true, Ordering::Release);
            }
            start(window, jobs, choices);
        }
        _ => {
            let mut c = choices;
            if n == 2 {
                c.compile_first = true;
                if let Err(e) = keep(&c) {
                    say(window, &tf("launcher.say.not_saved", &[&format!("{e:#}")]));
                }
                show(window, c.clone());
            }
            compile_first(window, question.engine, jobs, c);
        }
    }
    again(window);
}

/// The question put away (Esc): nothing is started.
fn back(window: HWND) {
    with(|s| {
        s.compile.asking = None;
        s.compile.hot = None;
        s.compile.explain = false;
    });
    status(window, t("launcher.status.ready"));
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let place = || {
        let dpi = DPI.load(Ordering::Relaxed) as i32;
        let [x, y] = [l & 0xffff, l >> 16 & 0xffff].map(|v| i32::from(v as u16 as i16) * 96 / dpi);
        (x, y)
    };
    match message {
        WM_PAINT => {
            paint(window);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let (x, y) = place();
            // While the compile-before-play question is asked, only its
            // buttons answer the mouse (2026-12-06).
            let asked = with(|s| {
                s.compile.asking.is_some().then(|| {
                    let now = ask_button(&s.compile, x, y);
                    std::mem::replace(&mut s.compile.hot, now) != now
                })
            })
            .flatten();
            let now = if asked.is_some() { None } else { with(|s| under(s.tab, x, y, &s.choices)).flatten() };
            let changed = asked.unwrap_or(false)
                || with(|s| {
                    let prev = std::mem::replace(&mut s.hot, now);
                    if let Some(i) = now
                        && WIDGETS[i].scope == Scope::Tab(s.tab)
                        && matches!(WIDGETS[i].kind, Kind::Step | Kind::Switch | Kind::Button)
                    {
                        s.selected = Some(i);
                    }
                    // PLAY NOW's half or CANCEL's (2026-12-06).
                    let side = now.is_some_and(|i| WIDGETS[i].what == What::Play && x < WIDGETS[i].at[0] + PLAY_NOW_W + SPLIT_GAP / 2);
                    let side_changed = s.compile.first && std::mem::replace(&mut s.compile.on_play_now, side) != side;
                    prev != now || side_changed
                })
                .unwrap_or(false);
            if changed {
                again(window);
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: a filled description of our window.
            unsafe { TrackMouseEvent(&mut track) };
            0
        }
        MOUSE_LEAVE => {
            with(|s| {
                s.hot = None;
                s.compile.hot = None;
            });
            again(window);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => {
            let (x, y) = place();
            // SAFETY: our window.
            unsafe { SetFocus(window) };
            // The compile-before-play question takes every click while it is
            // asked; one on its buttons answers it (2026-12-06).
            if let Some(button) = with(|s| s.compile.asking.is_some().then(|| ask_button(&s.compile, x, y))).flatten() {
                match (button, message) {
                    // (The four steps or the answers, S2.1, 2026-12-06.)
                    (Some(ASK_EXPLAIN), WM_LBUTTONDOWN) => {
                        let showing = with(|s| s.compile.explain).unwrap_or(false);
                        explain(window, !showing);
                    }
                    (Some(n), WM_LBUTTONDOWN) => answer(window, n),
                    _ => {}
                }
                return 0;
            }
            let hit = with(|s| under(s.tab, x, y, &s.choices)).flatten();
            if let Some(n) = hit {
                let back = message == WM_RBUTTONDOWN;
                if !back || WIDGETS[n].kind == Kind::Step {
                    pressed(window, n, x, back);
                }
            } else if message == WM_LBUTTONDOWN && y < TOP_H {
                // Drag the frameless launcher by any empty region of the top bar.
                // SAFETY: standard Win32 title-bar drag initiation for our window.
                unsafe {
                    ReleaseCapture();
                    SendMessageW(window, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                }
            }
            0
        }
        WM_SETCURSOR if (l & 0xffff) as u32 == HTCLIENT => {
            if w as HWND != window {
                // SAFETY: let child EDIT controls keep their I-beam cursor.
                return unsafe { DefWindowProcW(window, message, w, l) };
            }
            let mut at = POINT::default();
            // SAFETY: pointer position in our window's client space.
            let hand = unsafe {
                GetCursorPos(&mut at);
                ScreenToClient(window, &mut at);
                let dpi = DPI.load(Ordering::Relaxed) as i32;
                let (cx, cy) = (at.x * 96 / dpi, at.y * 96 / dpi);
                with(|s| {
                    // (The question's buttons alone while it is asked, 2026-12-06.)
                    if s.compile.asking.is_some() {
                        return ask_button(&s.compile, cx, cy).is_some();
                    }
                    under(s.tab, cx, cy, &s.choices).is_some_and(|n| {
                        let w = &WIDGETS[n];
                        if w.what == What::StatusArea && s.progress.is_some() {
                            return false;
                        }
                        usable(w.what, &s.choices, s.progress.is_some())
                    })
                })
                .unwrap_or(false)
            };
            // SAFETY: a standard system cursor.
            unsafe { SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW })) };
            1
        }
        WM_CTLCOLOREDIT => {
            static BRUSH: OnceLock<usize> = OnceLock::new();
            // SAFETY: the edit's own device context; a brush for the process's life.
            unsafe {
                SetTextColor(w as HDC, colour(INK));
                SetBkColor(w as HDC, colour(FIELD_RGB));
                *BRUSH.get_or_init(|| CreateSolidBrush(colour(FIELD_RGB)) as usize) as LRESULT
            }
        }
        WM_COMMAND if (w >> 16) as u32 == EN_CHANGE => {
            // Keep bottom bar status live as the user edits the game path.
            let id = (w & 0xffff) as i32;
            if id == EXE {
                let exe = text(window, EXE);
                with(|s| s.choices.exe = exe.trim().trim_matches('"').to_owned());
                again(window);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(VK_RETURN) => {
            // (Enter answers the compile-before-play question with its first
            // button, Compile now, 2026-12-06.)
            if with(|s| s.compile.asking.is_some()).unwrap_or(false) {
                answer(window, 0);
            } else if !BUSY.load(Ordering::Acquire) {
                act(window, What::Play);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(VK_ESCAPE) => {
            // (Esc puts the compile-before-play question away, 2026-12-06;
            // from the four steps, back to its answers first.)
            match with(|s| s.compile.asking.is_some().then_some(s.compile.explain)).flatten() {
                Some(true) => {
                    explain(window, false);
                    return 0;
                }
                Some(false) => {
                    back(window);
                    return 0;
                }
                None => {}
            }
            let on_home = with(|s| s.tab == Tab::Home).unwrap_or(true);
            if on_home {
                // SAFETY: a message to our window.
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            } else {
                switch_tab(window, Tab::Home);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(b'H') => {
            // (H: the four steps in the compile-before-play question, or its
            // answers again; the plan's S2.1, 2026-12-06.)
            if let Some(showing) = with(|s| s.compile.asking.is_some().then_some(s.compile.explain)).flatten() {
                explain(window, !showing);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(b'Q') || w == usize::from(b'E') => {
            // (No tab change under the compile-before-play question, 2026-12-06.)
            if let Some(cur) = with(|s| s.compile.asking.is_none().then_some(s.tab)).flatten() {
                switch_tab(window, if w == usize::from(b'Q') { cur.prev() } else { cur.next() });
            }
            0
        }
        DONE if CLOSE_WHEN_DONE.load(Ordering::Acquire) => {
            // Closed while it ran (WM_CLOSE): now that it has stopped.
            PLAYING.store(false, Ordering::Release);
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        DONE if closes_with_the_game(PLAYING.swap(false, Ordering::AcqRel), l == Job::Play as LPARAM, w as u32) => {
            // The game was closed (Alt+F4 or its window): the launcher
            // closes too, choices kept, and does not come back (2026-12-07,
            // the user's word: "when you alt f4 the game do not bring up the
            // launcher again keep it closed"). Both engines.
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        DONE => {
            let (code, play) = (w as u32, l == Job::Play as LPARAM);
            // The compile before play is over (2026-12-06): PLAY again.
            with(|s| s.compile.first = false);
            super::choose_language();
            show(window, kept());
            refresh_cache(window);
            // SAFETY: our window.
            unsafe {
                ShowWindow(window, SW_SHOW);
                SetForegroundWindow(window);
            }
            match code {
                0 => status(window, if play { t("launcher.status.game_ended") } else { t("launcher.status.done") }),
                // Cancelled, or the game's window closed while its pipelines
                // were made (2026-12-06): what was made is kept. (Ours'
                // English lines kept in the Mudskipper(1) merge where they
                // say more than its translated ones.)
                CANCELLED_CODE => status(window, "Stopped. The pipelines made so far are kept: Play goes on from there."),
                u32::MAX => status(window, t("launcher.status.not_started")),
                // What went wrong, in plain words with its fix, where the run's output says.
                _ if play && explain_failure(window, code) => {}
                _ => status(
                    window,
                    &format!("Ended with {code:#010X}. If it happens again, send launcher-output.txt (Tools: Open logs folder)."),
                ),
            }
            0
        }
        // The launcher's own updates (2026-12-10, from vodka's updater).
        UPDATE_CHECKED => {
            update_checked(window, w == 1);
            0
        }
        UPDATE_READY => {
            // The new executable is in place: it is started, this one closes.
            let _ = keep(&chosen(window));
            status(window, t("launcher.update.restarting"));
            if let Err(e) = super::update::restart() {
                say(window, &tf("launcher.update.restart_failed", &[&format!("{e:#}")]));
            }
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        // (Not closed while the executables are being renamed, 2026-12-10.)
        WM_CLOSE if super::update::swapping() => 0,
        WM_CLOSE => {
            // Closing the launcher while something runs stops it and then
            // closes (2026-12-06). It used to refuse ("wait until what is
            // running has ended") while larp's pipeline passes went on,
            // the game's window opening again with each: "when you close
            // the launcher it will reopen it, dont do this". A game being
            // played is not ended: the launcher is hidden now and closes
            // once the game has (it stays open while the game runs since
            // 2026-12-07, so it can be closed then).
            if PLAYING.load(Ordering::Acquire) {
                CLOSE_WHEN_DONE.store(true, Ordering::Release);
                hide(window);
                return 0;
            }
            if BUSY.load(Ordering::Acquire) {
                // (Kept over Mudskipper(1)'s "wait" message in the merge,
                // 2026-12-06: closing stops everything, the user's rule.)
                CLOSE_WHEN_DONE.store(true, Ordering::Release);
                cancel();
                status(window, "Stopping, then closing ...");
                return 0;
            }
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: as the system called us.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// The two editable fields (shown only on the tab that owns them).
fn edits(window: HWND) {
    for (id, [x, y, w, h], size, hint) in [
        (EXE, [54, 117, 494, 18], 14, "the game's .exe (beside MicrosoftGame.config)"),
        (EXTRA, [54, OVERRIDES_Y + HEADING_ABOVE + 10, 616, 18], 13, "MUD_NAME=value; MUD_OTHER=value"),
        (TARGET, [440, GFX_A + 4 * GFX_STEP + (GFX_H - 18) / 2, 100, 18], 14, t("launcher.target.hint")),
    ] {
        // SAFETY: a control in our window, with a font for the process's life.
        unsafe {
            let edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                px(x),
                px(y),
                px(w),
                px(h),
                window,
                id as usize as _,
                GetModuleHandleW(null()),
                null(),
            );
            let font = CreateFontW(-px(size), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            SendMessageW(edit, WM_SETFONT, font as usize, 1);
            SendMessageW(edit, EM_SETCUEBANNER, 1, wide(hint).as_ptr() as isize);
            EnableWindow(edit, 1);
        }
    }
}

/// Shows the launcher until it is closed.
pub(super) fn run() -> Result<()> {
    let mut processes = [0u32; 4];
    let mut token = 0;
    let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
    // SAFETY: a buffer of that length. Started from Explorer the console is
    // ours alone, and not needed. GDI+ for the life of the process.
    unsafe {
        if GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32) == 1 {
            FreeConsole();
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        DPI.store(GetDpiForSystem().max(96), Ordering::Relaxed);
        anyhow::ensure!(GdiplusStartup(&mut token, &startup, null_mut()) == Ok, "GDI+ could not be started");
    }
    let first = kept();
    let ready = if first.exe.is_empty() { t("launcher.status.choose") } else { t("launcher.status.ready") };
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        choices: first.clone(),
        tab: Tab::Home,
        hot: None,
        selected: None,
        status: ready.to_owned(),
        cache: CacheHealth::Checking,
        progress: None,
        compile: CompileUi::default(),
    });
    let class = wide("MudskipperLauncher");
    // SAFETY: a window class and frameless launcher window; messages are handled on this thread.
    unsafe {
        let instance = GetModuleHandleW(null());
        let description = WNDCLASSW {
            style: CS_DBLCLKS | CS_DROPSHADOW,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            // (The logo from the executable's resources; null without them.)
            hIcon: LoadIconW(instance, ICON_RESOURCE as *const u16),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        anyhow::ensure!(RegisterClassW(&description) != 0, "the launcher's window class was refused");
        let style = WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN;
        let (w, h) = (px(WIDTH), px(HEIGHT));
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let name = wide("Mudskipper");
        let window =
            CreateWindowExW(0, class.as_ptr(), name.as_ptr(), style, x, y, w, h, null_mut(), null_mut(), instance, null());
        anyhow::ensure!(!window.is_null(), "the launcher's window could not be made");
        // Windows 11 rounded corners + dark dusk-plum border.
        let corner_round = 2i32; // DWMWCP_ROUND
        let border = colour(0x4a2968);
        DwmSetWindowAttribute(window, 33, (&raw const corner_round).cast(), 4);
        DwmSetWindowAttribute(window, 34, (&raw const border).cast(), 4);
        edits(window);
        sync_edits(window, Tab::Home);
        // The update check at the start (2026-12-10, from vodka's updater:
        // 1.2 s after the window shows; it asks before anything).
        let test_builds = super::update::test_builds(&first);
        show(window, first);
        refresh_cache(window);
        ShowWindow(window, SW_SHOW);
        super::update::check_soon(window, test_builds, false);
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            // Return and Escape in a text field go to the window; Q/E stay free for typing.
            if message.message == WM_KEYDOWN
                && message.hwnd != window
                && (message.wParam == usize::from(VK_RETURN) || message.wParam == usize::from(VK_ESCAPE))
            {
                SendMessageW(window, WM_KEYDOWN, message.wParam, message.lParam);
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Result::Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shown version is the package's with a trailing ".0" left off:
    /// "v1.1.1" for 1.1.1, "v1.1" for 1.1.0 (2026-12-08 evening, the user:
    /// "change launcher to v1.1.1").
    #[test]
    fn the_version_shows_the_third_number_unless_it_is_zero() {
        let full = format!("v{}", env!("CARGO_PKG_VERSION"));
        let shown = full.strip_suffix(".0").unwrap_or(&full);
        assert_eq!(version(), shown);
    }

    /// One bug report a minute, however often the button is clicked (Round 5
    /// R5-1.7, 2026-12-07: two to four identical zips within a minute).
    #[test]
    fn a_bug_report_is_made_once_a_minute_at_most() {
        let t = std::time::Instant::now();
        assert!(bug_report_due(None, t));
        assert!(!bug_report_due(Some(t), t));
        assert!(!bug_report_due(Some(t), t + std::time::Duration::from_secs(59)));
        assert!(bug_report_due(Some(t), t + BUG_REPORT_AGAIN_AFTER));
    }

    /// The launcher stays open when the game ends, however it ends
    /// (2026-12-08, the user's word; it closed on Alt+F4 from 2026-12-07).
    #[test]
    fn the_launcher_stays_open_when_the_played_game_is_closed() {
        assert!(!closes_with_the_game(true, true, 0), "Alt+F4: the launcher stays open");
        assert!(!closes_with_the_game(true, true, 0xC000_0005), "a crash: the launcher shows what went wrong");
        assert!(!closes_with_the_game(false, true, 0), "the game never started");
        assert!(!closes_with_the_game(true, false, 0), "a compile job, not the game");
    }

    /// Each engine's own layout (2026-12-08: larp's rows move up where
    /// Mudskipper's engine's alone are not shown, [`rect_of`]).
    fn both_engines() -> [Choices; 2] {
        [Choices { maker: Maker::Amd, ..Choices::default() }, Choices { maker: Maker::NvidiaRtx, ..Choices::default() }]
    }

    #[test]
    fn nothing_lies_over_anything_else_or_outside() {
        for c in both_engines() {
            let larp = super::super::larp::chosen(&c);
            for tab in Tab::ALL {
                let visible: Vec<(usize, &Widget, [i32; 4])> = WIDGETS
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| w.scope == Scope::Global || w.scope == Scope::Tab(tab))
                    .filter_map(|(n, w)| rect_of(w, &c, larp).map(|at| (n, w, at)))
                    .collect();
                for (pos, &(n, a, [x, y, w, h])) in visible.iter().enumerate() {
                    assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT, "{larp} {tab:?} {:?}", a.what);
                    for &(_, b, bt) in &visible[pos + 1..] {
                        let apart = x + w <= bt[0] || bt[0] + bt[2] <= x || y + h <= bt[1] || bt[1] + bt[3] <= y;
                        assert!(apart, "{larp} {tab:?}: {:?} and {:?}", a.what, b.what);
                    }
                    assert_eq!(under(tab, x + w / 2, y + h / 2, &c), Some(n), "{larp} {tab:?} {:?}", a.what);
                }
            }
        }
    }

    /// The question's link to the four steps (2026-12-06, the plan's S2.1)
    /// lies in its panel, clear of its buttons, and is found as
    /// [`ASK_EXPLAIN`]; Play now is still refused where it is not offered.
    #[test]
    fn the_question_links_to_the_four_steps() {
        let [px, py, pw, ph] = ASK_PANEL;
        let [x, y, w, h] = ASK_LINK;
        assert!(x >= px && y >= py && x + w <= px + pw && y + h <= py + ph);
        for at in ASK_BUTTONS {
            assert!(y >= at[1] + at[3] || x + w <= at[0], "the link and the button at {at:?}");
        }
        let ui = |no_play_now: Option<String>| CompileUi {
            asking: Some(Asking {
                question: compile::Question {
                    engine: compile::Engine::Larp,
                    missing: 5_000,
                    minutes: 8.0,
                    measured: true,
                    no_play_now,
                },
                choices: Choices::default(),
                jobs: vec![Job::Play],
            }),
            ..CompileUi::default()
        };
        assert_eq!(ask_button(&ui(None), x + 4, y + h / 2), Some(ASK_EXPLAIN));
        let middle = |n: usize| (ASK_BUTTONS[n][0] + 10, ASK_BUTTONS[n][1] + 10);
        assert_eq!(ask_button(&ui(None), middle(1).0, middle(1).1), Some(1));
        assert_eq!(ask_button(&ui(Some("no room".into())), middle(1).0, middle(1).1), None);
        assert_eq!(ask_button(&CompileUi::default(), x + 4, y + h / 2), None, "no question, no link");
    }

    #[test]
    fn values_are_gone_through() {
        // (Larp's own rows and its upscaler ladder too, 2026-12-08.)
        for maker in [Maker::Amd, Maker::NvidiaRtx] {
            let mut c = Choices { maker, ..Choices::default() };
            // (The upscaler last: its last is the game's own, which frame generation needs not to be.)
            for what in [What::FramegenLevel, What::Reflex, What::PerfOverlay, What::Fsr] {
                let all = values(what, &c).0.len();
                for at in 0..all {
                    choose(what, at, &mut c);
                    assert_eq!(values(what, &c).1, at, "{maker:?} {what:?}");
                }
            }
        }
        // Where larp plays the upscaler reads from native down, the game's own last.
        let nv = Choices { maker: Maker::NvidiaRtx, fsr: 5, ..Choices::default() };
        assert_eq!(values(What::Fsr, &nv).1, 0);
        assert!(values(What::Fsr, &nv).0[0].contains("Native AA"), "{:?}", values(What::Fsr, &nv).0);
        let mut c = Choices::default();
        for what in [What::Fsr, What::FsrVersion, What::FramegenTimes, What::Cap, What::Console] {
            let all = values(what, &c).0.len();
            for at in 0..all {
                choose(what, at, &mut c);
                assert_eq!(values(what, &c).1, at, "{what:?}");
            }
        }
        // One of the menu's own is shown, and left by the next press.
        c.cap = "20.000".into();
        assert_eq!(values(What::Cap, &c).0.last().unwrap(), "50 fps");
    }

    /// The rows stand clear of the section headings over them (the Graphics
    /// and Performance tabs once drew a heading across a row), and a
    /// stepper's arrow buttons sit inside their row, apart from each other.
    #[test]
    fn rows_stand_clear_of_their_headings() {
        // (Each engine's headings and rows, 2026-12-08.)
        for c in both_engines() {
            let larp = super::super::larp::chosen(&c);
            for &(tab, title, hy) in headings(larp) {
                assert!(hy >= TOP_H && hy + HEADING_H <= BOTTOM_Y, "{title}");
                for at in WIDGETS.iter().filter(|w| w.scope == Scope::Tab(tab)).filter_map(|w| rect_of(w, &c, larp)).filter(|at| at[0] < 682) {
                    let clear = at[1] >= hy + HEADING_H || at[1] + at[3] <= hy;
                    assert!(clear, "{larp} {tab:?}: {title} over {at:?}");
                }
            }
        }
        let at = [42, 100, 640, ROW_H];
        let (back, forward) = arrows(at);
        assert!(back[0] + back[2] <= forward[0] && forward[0] + forward[2] <= at[0] + at[2]);
        assert!(back[1] >= at[1] && back[1] + back[3] <= at[1] + at[3]);
    }

    #[test]
    fn the_home_screen_says_what_was_found_and_chosen() {
        assert_eq!(short_cpu("AMD Ryzen 7 9800X3D 8-Core Processor"), "AMD Ryzen 7 9800X3D");
        assert_eq!(short_cpu("Intel(R) Core(TM) i9-14900KF"), "Intel Core i9-14900KF");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "Intel Core i7-8700K");
        // An AMD card's, either engine (the same rows as NVIDIA's since
        // 2026-12-10): the FSR version with the profile, Anti-Lag 2 in
        // Reflex's place, no renderer, threads or Series X console.
        for amd_larp in [false, true] {
            let c = Choices { maker: Maker::Amd, amd_larp, fsr: 2, fsr4: true, framegen: true, antilag: true, ..Choices::default() };
            let rows = settings_rows(&c);
            let value = |name: &str| rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
            assert_eq!((value("UPSCALER").as_str(), value("FRAME GENERATION").as_str()), ("FSR 4 Balanced", "On, 2x"));
            assert_eq!(value("ANTI-LAG 2"), "On");
            assert!(rows.iter().all(|r| !matches!(r.0.as_str(), "RENDERER" | "GAME THREADS" | "CONSOLE" | "UPSCALED BY" | "REFLEX")));
            assert!(rows.len() <= 8, "{} rows fit the panel", rows.len());
            let fsr3 = settings_rows(&Choices { fsr4: false, ..c.clone() });
            assert_eq!(fsr3.iter().find(|r| r.0 == "UPSCALER").unwrap().1, "FSR 3.1 Balanced");
            assert!(settings_rows(&Choices { series_s: true, ..c.clone() }).len() <= 8);
            let rows = found_rows(&c);
            assert!(rows.len() <= 8 && rows.iter().all(|r| !matches!(r.0.as_str(), "CARD MAKER" | "CPU MAKER" | "E-CORES" | "DLSS FILES")));
        }
        let own = settings_rows(&Choices { fsr: 0, ..Choices::default() });
        assert_eq!(own.iter().find(|r| r.0 == "UPSCALER").unwrap().1, "Game's own");
        // This PC's rows: a card or none, a processor, and nothing empty.
        let rows = found_rows(&Choices::default());
        assert!(rows.iter().any(|r| r.0 == "PROCESSOR") && rows.iter().all(|r| !r.1.is_empty()));
        // Where larp plays (2026-12-08): DLSS's name with the profile, Reflex,
        // no renderer or threads, the console only on the Series S; eight
        // rows at most, as its panels hold.
        let nv = Choices { maker: Maker::NvidiaRtx, fsr: 2, framegen: true, dlss: true, ..Choices::default() };
        let rows = settings_rows(&nv);
        let value = |name: &str| rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
        assert_eq!((value("UPSCALER").as_str(), value("REFLEX").as_str()), ("DLSS Balanced", "On"));
        assert!(rows.iter().all(|r| r.0 != "RENDERER" && r.0 != "GAME THREADS" && r.0 != "CONSOLE"));
        assert!(settings_rows(&Choices { series_s: true, ..nv.clone() }).len() <= 8);
        assert!(found_rows(&nv).len() <= 8);
        // (Ultra Quality, the fourth, read as Performance before 2026-12-08.)
        assert!(!short_profile_summary(&Choices { fsr: 4, maker: Maker::NvidiaRtx, ..Choices::default() }).contains(" PERFORMANCE"));
    }

    #[test]
    fn embedded_assets_decode_and_tabs_render() {
        let mut token = 0;
        let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        // SAFETY: initialize GDI+ for headless bitmap verification.
        unsafe {
            assert_eq!(GdiplusStartup(&mut token, &startup, null_mut()), Ok);
        }
        let a = assets();
        assert_ne!(a.background, 0, "the background placeholder was not made");
        assert_ne!(a.logo, 0, "the logo did not decode");
        assert_eq!((a.logo_w, a.logo_h), LOGO_SIZE);
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: a bitmap of ours.
        unsafe {
            GdipGetImageWidth(a.background as *mut GpImage, &mut w);
            GdipGetImageHeight(a.background as *mut GpImage, &mut h);
        }
        assert_eq!((w, h), BACKGROUND_SIZE);

        let dump_dir = std::env::var_os("MUD_LAUNCHER_SHOTS").map(std::path::PathBuf::from);
        let sample = Choices {
            exe: r"C:\Games\Title\game.exe".into(),
            fsr: 1,
            fsr4: true,
            framegen: true,
            cap: "16.667".into(),
            ..Choices::default()
        };
        // An NVIDIA RTX card's too, where larp plays (2026-12-08), its
        // pictures named "nv-..."; then the AMD sample's.
        let nv_sample = Choices { maker: Maker::NvidiaRtx, fsr: 2, dlss: true, cap: "8.333".into(), ..sample.clone() };
        for (prefix, sample) in [("nv-", &nv_sample), ("", &sample)] {
        for tab in Tab::ALL {
            let state = State {
                choices: sample.clone(),
                tab,
                hot: None,
                selected: first_inspectable(tab, sample),
                status: "Ready.".into(),
                cache: CacheHealth::Warm(crate::launcher::CacheCounts {
                    shaders_fresh: true,
                    shaders_any: true,
                    shaders_count: 15_000,
                    used_total: 2_100,
                    used_missing: 0,
                    known_total: 84_000,
                    known_missing: 81_900,
                    // (S1.3b's flag, 2026-12-06: not lost.)
                    ..Default::default()
                }),
                progress: None,
                compile: CompileUi::default(),
            };
            // SAFETY: render into a 32-bit DIB section via our exact `draw()` path.
            unsafe {
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: WIDTH,
                        biHeight: -HEIGHT,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut std::ffi::c_void = null_mut();
                let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                assert!(!dib.is_null() && !bits.is_null());
                let old = SelectObject(dc, dib);
                SetBkMode(dc, TRANSPARENT as i32);
                let mut graphics = null_mut();
                assert_eq!(GdipCreateFromHDC(dc, &mut graphics), Ok);
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
                let canvas = Canvas { graphics, dc };
                draw(&canvas, &state);
                GdipDeleteGraphics(graphics);
                GdiFlush();

                if let Some(dir) = &dump_dir {
                    let _ = std::fs::create_dir_all(dir);
                    let len = (WIDTH * HEIGHT * 4) as usize;
                    let raw = std::slice::from_raw_parts(bits as *const u8, len);
                    let name = format!("{prefix}{tab:?}.bgra").to_ascii_lowercase();
                    let _ = std::fs::write(dir.join(name), raw);
                }

                SelectObject(dc, old);
                DeleteObject(dib);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
        }
        }

        // Also exercise the stale-cache alert and live progress bar + CANCEL button paths.
        let warming = Progress {
            step: 2,
            steps: 2,
            title: "Warming the pipelines you have used".into(),
            done: 1_280,
            total: 2_000,
            detail: "1,280 / 2,000  \u{00b7}  420 cached, 860 compiled  \u{00b7}  14s".into(),
        };
        for extra_state in [
            State {
                choices: sample.clone(),
                tab: Tab::Tools,
                hot: None,
                selected: first_inspectable(Tab::Tools, &sample),
                status: "Ready.".into(),
                cache: CacheHealth::NeedsWork(crate::launcher::CacheCounts {
                    shaders_fresh: false,
                    shaders_any: true,
                    shaders_count: 0,
                    used_total: 2_100,
                    used_missing: 1_842,
                    known_total: 84_000,
                    known_missing: 84_000,
                    // (S1.3b's flag, 2026-12-06: not lost.)
                    ..Default::default()
                }),
                progress: None,
                compile: CompileUi::default(),
            },
            State {
                choices: sample.clone(),
                tab: Tab::Home,
                hot: None,
                selected: None,
                status: "Warming the pipelines you have used ...".into(),
                cache: CacheHealth::Checking,
                progress: Some(warming.clone()),
                compile: CompileUi::default(),
            },
            // The compile-before-play question, larp's with Play now not
            // offered and Mudskipper's (2026-12-06).
            State {
                choices: sample.clone(),
                tab: Tab::Home,
                hot: None,
                selected: None,
                status: "Compile the pipelines first, or play now?".into(),
                cache: CacheHealth::Checking,
                progress: None,
                compile: CompileUi {
                    asking: Some(Asking {
                        question: compile::Question {
                            engine: compile::Engine::Larp,
                            missing: 60_619,
                            minutes: 94.9,
                            measured: false,
                            no_play_now: crate::launcher::larp::fits_in_play(60_619).err(),
                        },
                        choices: sample.clone(),
                        jobs: vec![Job::Play],
                    }),
                    hot: Some(0),
                    ..CompileUi::default()
                },
            },
            State {
                choices: sample.clone(),
                tab: Tab::Home,
                hot: None,
                selected: None,
                status: "Compile the pipelines first, or play now?".into(),
                cache: CacheHealth::Checking,
                progress: None,
                compile: CompileUi {
                    asking: Some(Asking {
                        question: compile::Question {
                            engine: compile::Engine::Mudskipper,
                            missing: 81_900,
                            minutes: 11.6,
                            measured: true,
                            no_play_now: None,
                        },
                        choices: sample.clone(),
                        jobs: vec![Job::Play],
                    }),
                    hot: Some(1),
                    ..CompileUi::default()
                },
            },
            // The question showing the four steps, its link under the mouse
            // (2026-12-06, the plan's S2.1).
            State {
                choices: sample.clone(),
                tab: Tab::Home,
                hot: None,
                selected: None,
                status: "Compile the pipelines first, or play now?".into(),
                cache: CacheHealth::Checking,
                progress: None,
                compile: CompileUi {
                    asking: Some(Asking {
                        question: compile::Question {
                            engine: compile::Engine::Mudskipper,
                            missing: 81_900,
                            minutes: 11.6,
                            measured: true,
                            no_play_now: None,
                        },
                        choices: sample.clone(),
                        jobs: vec![Job::Play],
                    }),
                    hot: Some(ASK_EXPLAIN),
                    explain: true,
                    ..CompileUi::default()
                },
            },
            // Compiling before play: PLAY NOW beside CANCEL (2026-12-06).
            State {
                choices: sample,
                tab: Tab::Home,
                hot: WIDGETS.iter().position(|w| w.what == What::Play),
                selected: None,
                status: "Warming every known pipeline ...".into(),
                cache: CacheHealth::Checking,
                progress: Some(warming),
                compile: CompileUi { first: true, on_play_now: true, ..CompileUi::default() },
            },
        ]
        .into_iter()
        .enumerate()
        {
            let (n, extra_state) = extra_state;
            // SAFETY: headless 32-bit DIB render of the extra UI states.
            unsafe {
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: WIDTH,
                        biHeight: -HEIGHT,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut std::ffi::c_void = null_mut();
                let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                assert!(!dib.is_null() && !bits.is_null());
                let old = SelectObject(dc, dib);
                SetBkMode(dc, TRANSPARENT as i32);
                let mut graphics = null_mut();
                assert_eq!(GdipCreateFromHDC(dc, &mut graphics), Ok);
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
                let canvas = Canvas { graphics, dc };
                draw(&canvas, &extra_state);
                GdipDeleteGraphics(graphics);
                GdiFlush();
                // (Kept as the tabs are, `extra-<n>.bgra`, since 2026-12-06.)
                if let Some(dir) = &dump_dir {
                    let _ = std::fs::create_dir_all(dir);
                    let raw = std::slice::from_raw_parts(bits as *const u8, (WIDTH * HEIGHT * 4) as usize);
                    let _ = std::fs::write(dir.join(format!("extra-{n}.bgra")), raw);
                }
                SelectObject(dc, old);
                DeleteObject(dib);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
        }
    }
}
