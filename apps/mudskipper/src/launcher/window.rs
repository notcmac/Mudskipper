//! The launcher's window, drawn by us (GDI+ for artwork, translucent dusk-plum
//! layers, and vector shapes; GDI for ClearType text). Styled after the game's
//! native Settings & Pause UI: Mudskipper's logo in the middle of Home with
//! the PC's hardware as detected on the left and the next run's settings on
//! the right, the logo again in the top-left corner, and a persistent bottom
//! launch dock with Play on the right.

use std::path::Path;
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

use super::choices::{CAPS, CONSOLE_GRAPHICS, Choices, GRAPHICS, Maker, OUTPUTS, PROFILES, RT_LEVELS, extra, fsr_label, screen, share_rate_ms};
use super::{
    BUSY, CANCELLED_CODE, CacheHealth, Job, Progress, TITLE, cancel, copy_dlss_files, doctor, fmt_num, game_to_play, here, home,
    keep, kept, probe_cache, start, whole, wide,
};

/// A job is over: its exit code, and what it was.
pub(super) const DONE: u32 = WM_APP + 1;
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
const GFX_B: i32 = GFX_A + 5 * ROW_STEP + HEADING_ABOVE + 13;
const PERF_A: i32 = 98;
/// The Performance tab's presets and launch overrides, under its six rows.
const PRESETS_Y: i32 = PERF_A + 6 * ROW_STEP + 13;
const OVERRIDES_Y: i32 = PRESETS_Y + HEADING_ABOVE + 40 + 14;
/// The Game & Tools tab's NVIDIA DLSS files, under its diagnostics.
const DLSS_Y: i32 = 464;

/// The section headings of the settings tabs, each at its y (text of
/// [`HEADING_H`]); a test keeps every row clear of them.
const HEADINGS: &[(Tab, &str, i32)] = &[
    (Tab::Graphics, "UPSCALING & FRAME GENERATION", GFX_A - HEADING_ABOVE),
    (Tab::Graphics, "DISPLAY & CONSOLE", GFX_B - HEADING_ABOVE),
    (Tab::Performance, "RENDERER & STREAMING", PERF_A - HEADING_ABOVE),
    (Tab::Performance, "PRESETS", PRESETS_Y),
    (Tab::Performance, "LAUNCH OVERRIDES", OVERRIDES_Y),
    (Tab::Tools, "GAME EXECUTABLE", 74),
    (Tab::Tools, "BEFORE PLAYING", 174),
    (Tab::Tools, "SHADERS & PIPELINE CACHE", 272),
    (Tab::Tools, "DIAGNOSTICS", 376),
    (Tab::Tools, "NVIDIA DLSS FILES", DLSS_Y),
];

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
const FAINT: u32 = 0x8b7ca1;
const INK_DARK: u32 = 0x181020;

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Home,
    Graphics,
    Performance,
    Tools,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Home, Tab::Graphics, Tab::Performance, Tab::Tools];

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
    Minimize,
    Close,
    // Home screen
    HomeHardware,
    HomeSettings,
    HomeSummary,
    // Graphics tab
    Fsr,
    FsrVersion,
    Framegen,
    FramegenTimes,
    FramegenTarget,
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
    MediumGraphics,
    Safe,
    Defaults,
    // Game & Tools tab
    Browse,
    Prepare,
    Shaders,
    Warm,
    WarmAll,
    ToolsLogs,
    DlssFiles,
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
    label: &'static str,
    help: &'static str,
    at: [i32; 4],
}

const fn row(what: What, tab: Tab, kind: Kind, label: &'static str, y: i32, help: &'static str) -> Widget {
    Widget { what, scope: Scope::Tab(tab), kind, label, help, at: [42, y, 640, ROW_H] }
}

const fn button(what: What, scope: Scope, label: &'static str, at: [i32; 4], help: &'static str) -> Widget {
    Widget { what, scope, kind: Kind::Button, label, help, at }
}

const WIDGETS: [Widget; 37] = [
    // --- Global top bar ---
    Widget { what: What::TabHome, scope: Scope::Global, kind: Kind::Tab, label: "HOME", help: "Launcher home screen.", at: [331, 12, 96, 28] },
    Widget { what: What::TabGraphics, scope: Scope::Global, kind: Kind::Tab, label: "GRAPHICS", help: "Upscaling, frame generation, frame cap, and display options.", at: [429, 12, 116, 28] },
    Widget { what: What::TabPerformance, scope: Scope::Global, kind: Kind::Tab, label: "PERFORMANCE", help: "Renderer optimizations, presets, and launch overrides.", at: [547, 12, 136, 28] },
    Widget { what: What::TabTools, scope: Scope::Global, kind: Kind::Tab, label: "GAME & TOOLS", help: "Game executable location, shader translation, pipeline warming, and NVIDIA's DLSS files.", at: [685, 12, 136, 28] },
    Widget { what: What::Minimize, scope: Scope::Global, kind: Kind::WinBtn, label: "\u{2014}", help: "Minimize launcher.", at: [1068, 12, 34, 28] },
    Widget { what: What::Close, scope: Scope::Global, kind: Kind::WinBtn, label: "\u{2715}", help: "Save settings and close launcher.", at: [1106, 12, 34, 28] },
    // --- Home tab ---
    Widget { what: What::HomeHardware, scope: Scope::Tab(Tab::Home), kind: Kind::Panel, label: "DETECTED HARDWARE", help: "What the launcher found: the graphics card a run draws on and the processor, as a run finds them. Click to open Performance.", at: [34, 80, 318, 344] },
    Widget { what: What::HomeSettings, scope: Scope::Tab(Tab::Home), kind: Kind::Panel, label: "CURRENT SETTINGS", help: "What the next run gets. Click to change it under Graphics.", at: [800, 80, 318, 344] },
    Widget { what: What::HomeSummary, scope: Scope::Tab(Tab::Home), kind: Kind::HomePill, label: "Profile", help: "Click to configure Graphics and Performance settings.", at: [266, 456, 620, 40] },
    // --- Graphics tab ---
    row(What::Fsr, Tab::Graphics, Kind::Step, "Upscaler", GFX_A, "The PC upscaler in place of the game's own (what upscales is picked for the card: see Upscaled by). Lower profiles free up the graphics card, not the processor."),
    row(What::FsrVersion, Tab::Graphics, Kind::Step, "Upscaled by", GFX_A + ROW_STEP, "Picked for your graphics card: DLSS on NVIDIA RTX cards (NVIDIA's Streamline files go in the dlss folder beside mudskipper.exe: Game & Tools, Add DLSS files), FSR 4 on AMD cards that have it, FSR 3.1 on any card. The FSR version can also be changed in game (F1)."),
    row(What::Framegen, Tab::Graphics, Kind::Switch, "Frame generation", GFX_A + 2 * ROW_STEP, "In-between frames made from the game's own motion vectors, with its depth, motion and edge light checks; FSR's frame-generation swap chain paces them, on NVIDIA cards as on AMD's. Needs the upscaler. Can be switched in game (F1)."),
    row(What::FramegenTimes, Tab::Graphics, Kind::Step, "Frames per game frame", GFX_A + 3 * ROW_STEP, "2x: one in-between frame after each of the game's (10 fps shown as 20). 3x: two, shown evenly a third of the game's frame time apart (10 fps shown as 30). The game's own frame rate stays as it is. Can be switched in game (F1)."),
    row(What::FramegenTarget, Tab::Graphics, Kind::Field, "Target frame rate", GFX_A + 4 * ROW_STEP, "With frame generation: the frame rate shown. The game is held at half of it with 2x (60 holds it at 30), a third with 3x (90 holds it at 30). Empty: the frame cap below."),
    row(What::Output, Tab::Graphics, Kind::Step, "Output resolution", GFX_B, "The game's output size: what it renders for, upscales to and generates frames at. Lower is lighter for the graphics card; the screen scales it up. Game default: 4K on a Series X."),
    row(What::Cap, Tab::Graphics, Kind::Step, "Frame cap", GFX_B + ROW_STEP, "The game's frame rate. Can be changed in game (F1), and is kept."),
    row(What::Console, Tab::Graphics, Kind::Step, "Console", GFX_B + 2 * ROW_STEP, "The console the game believes it runs on: it picks its resolution and memory by it."),
    row(What::Borderless, Tab::Graphics, Kind::Switch, "Borderless full screen", GFX_B + 3 * ROW_STEP, "The picture over the whole screen, without a window frame."),
    // A stepper of levels since 2026-12-06 (the user: "rt profiles so like
    // low medium high"); an AMD card's is Off / On as before.
    // (2026-12-06: Off's help says larp's light estimate stands in for the
    // traced light, `larp_gpu::light`, so players with ray tracing off know.)
    row(What::RayTracing, Tab::Graphics, Kind::Step, "Ray tracing", GFX_B + 4 * ROW_STEP, "The game's own ray-traced light and shadows. NVIDIA: Low (sun and local shadows at low, no distant-light or moving-object rays), Medium, or High (the console's own levels); Off is lightest and takes about 0.8 GB less of the card's memory, and a light estimate stands in for the traced light so rooms and shade stay lit. 8 GB cards: Off is recommended (Home shows what fits). AMD: Off or On."),
    row(What::MediumGraphics, Tab::Graphics, Kind::Step, "Game graphics", GFX_B + 5 * ROW_STEP, "The game's own quality levels for shadows, hair, mirrors, tessellation, textures, decals, volumetrics and water. Low and Medium are lighter for the graphics card; Console is the Series X's own levels; High is above them (sharper shadows and textures, heavier). They start there; F1 → Game Settings can still change them while playing."),
    // --- Performance tab ---
    row(What::Fast, Tab::Performance, Kind::Switch, "Fast renderer", PERF_A, "The renderer settings measured to save time. Recommended."),
    row(What::Stream, Tab::Performance, Kind::Switch, "Larger streaming limits", PERF_A + ROW_STEP, "The game's streaming limits raised from the console's. Recommended."),
    row(What::Soft, Tab::Performance, Kind::Switch, "Software page table", PERF_A + 2 * ROW_STEP, "Streams through a page table of ours: no freezes while driving. Recommended."),
    row(What::Log, Tab::Performance, Kind::Switch, "Write a log", PERF_A + 3 * ROW_STEP, "A log of each run in the logs folder."),
    row(What::GpuOpt, Tab::Performance, Kind::Switch, "Extra GPU optimizations", PERF_A + 4 * ROW_STEP, "Faster shader math (fast legacy-mul shaders) and VRAM buffer placement from 256 KiB, or 64 KiB on 24 GB cards (requires Translate + Warm Used). The barrier joining it used to add is part of the fast renderer now."),
    row(What::SlowCores, Tab::Performance, Kind::Switch, "Game threads on E-cores", PERF_A + 5 * ROW_STEP, "Intel CPUs with P- and E-cores: the game's worker threads run on the E-cores, leaving the P-cores to the renderer. On by default; no change on CPUs with one kind of core. Always off on AMD CPUs."),
    button(What::Safe, Scope::Tab(Tab::Performance), "SAFE SETTINGS", [42, PRESETS_Y + HEADING_ABOVE, 312, 40], "Turns the newer, faster ways off: the first thing to try when something is wrong."),
    button(What::Defaults, Scope::Tab(Tab::Performance), "RESTORE DEFAULTS", [370, PRESETS_Y + HEADING_ABOVE, 312, 40], "Everything as it is recommended. The game's place stays."),
    // --- Game & Tools tab ---
    button(What::Browse, Scope::Tab(Tab::Tools), "BROWSE", [572, 106, 110, 40], "Where the game is. Found by itself if this program is in the game's folder."),
    row(What::Prepare, Tab::Tools, Kind::Switch, "Translate and warm before playing", 204, "Does both before every start. Quick when there is nothing new."),
    button(What::Shaders, Scope::Tab(Tab::Tools), "TRANSLATE", [42, 304, 204, 42], "Translates the game's shaders ahead of time. Once after each update; may take a while."),
    button(What::Warm, Scope::Tab(Tab::Tools), "WARM USED", [260, 304, 204, 42], "Compiles what you have met so far, so it does not stutter next time."),
    button(What::WarmAll, Scope::Tab(Tab::Tools), "WARM ALL", [478, 304, 204, 42], "Compiles everything ever recorded. Long the first time; goes on where it was stopped."),
    button(What::ToolsLogs, Scope::Tab(Tab::Tools), "OPEN LOGS FOLDER", [42, 408, 240, 40], "Opens the folder where run logs and launcher output are kept."),
    button(What::DlssFiles, Scope::Tab(Tab::Tools), "ADD DLSS FILES", [42, DLSS_Y + 26, 240, 40], "NVIDIA RTX cards: copies NVIDIA's Streamline files (sl.interposer.dll, sl.common.dll, sl.dlss.dll, nvngx_dlss.dll, and the frame generation and pacing ones where they are beside them) from a folder you pick into the dlss folder beside mudskipper.exe. Nothing is downloaded."),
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
}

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

fn first_inspectable(tab: Tab) -> Option<usize> {
    WIDGETS.iter().position(|w| {
        w.scope == Scope::Tab(tab) && matches!(w.kind, Kind::Step | Kind::Switch | Kind::Button)
    })
}

/// The texts a [`Kind::Step`] goes through, and which is shown.
fn values(what: What, c: &Choices) -> (Vec<String>, usize) {
    let fixed = |names: &[&str], at: usize| (names.iter().map(|n| (*n).to_owned()).collect(), at);
    match what {
        What::Fsr => ((0..PROFILES.len()).map(|at| fsr_label(at, c.output_in_effect())).collect(), c.fsr.min(PROFILES.len() - 1)),
        What::FsrVersion => match c.maker {
            Maker::Amd => fixed(&["FSR 4", "FSR 3.1"], usize::from(!c.fsr4)),
            Maker::NvidiaRtx => {
                let ready = mudskipper_hle::modules::dlss::folder()
                    .is_some_and(|d| mudskipper_hle::modules::dlss::missing(&d).is_empty());
                let dlss = if ready { "DLSS" } else { "DLSS (files missing)" };
                fixed(&[dlss, "FSR 3.1"], usize::from(!c.dlss))
            }
            Maker::Other => fixed(&["FSR 3.1"], 0),
        },
        What::FramegenTimes => fixed(&["2x", "3x"], usize::from(c.framegen_times >= 3)),
        What::Output => {
            let mut names: Vec<String> = OUTPUTS.iter().map(|(_, name)| (*name).to_owned()).collect();
            // (An NVIDIA card on a screen smaller than 4K: the game's own
            // output is left for the screen's size, `Choices::output_in_effect`.)
            let fit = c.output_in_effect();
            if c.output == 0 && fit != 0 {
                names[0] = format!("This screen ({})", OUTPUTS[fit.min(OUTPUTS.len() - 1)].1);
            }
            (names, c.output.min(OUTPUTS.len() - 1))
        }
        What::MediumGraphics => fixed(&GRAPHICS.map(|(_, name, _)| name), c.graphics.min(GRAPHICS.len() - 1)),
        // Levels where larp plays, Off / On on an AMD card (2026-12-06).
        What::RayTracing if c.maker.plays_mudskipper() => fixed(&["Off", "On"], usize::from(c.ray_tracing)),
        What::RayTracing => fixed(&RT_LEVELS.map(|(_, name)| name), c.rt_level.min(RT_LEVELS.len() - 1)),
        What::Console => fixed(&["Xbox Series X", "Xbox Series S"], usize::from(c.series_s)),
        What::Cap => {
            let near = |v: &str| matches!((v.parse::<f64>(), c.cap.parse::<f64>()), (Result::Ok(a), Result::Ok(b)) if (a - b).abs() < 0.05);
            match CAPS.iter().position(|(v, _)| near(v)) {
                Some(at) => fixed(&CAPS.map(|(_, name)| name), at),
                // One the menu in the game was set to.
                None => {
                    let mut all: Vec<String> = CAPS.iter().map(|(_, n)| (*n).to_owned()).collect();
                    let ms = c.cap.parse::<f64>().unwrap_or(0.0);
                    all.push(format!("{:.0} fps", 1000.0 / ms.max(1.0)));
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
        What::Fsr => c.fsr = at.min(PROFILES.len() - 1),
        What::FsrVersion => match c.maker {
            Maker::Amd => c.fsr4 = at == 0,
            Maker::NvidiaRtx => c.dlss = at == 0,
            Maker::Other => {}
        },
        What::FramegenTimes => c.framegen_times = if at == 1 { 3 } else { 2 },
        What::Output => c.output = at.min(OUTPUTS.len() - 1),
        What::MediumGraphics => c.graphics = at.min(GRAPHICS.len() - 1),
        What::RayTracing if c.maker.plays_mudskipper() => {
            c.ray_tracing = at == 1;
            c.rt_level = if c.ray_tracing { RT_LEVELS.len() - 1 } else { 0 };
        }
        What::RayTracing => {
            c.rt_level = at.min(RT_LEVELS.len() - 1);
            c.ray_tracing = c.rt_level > 0;
        }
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
        What::Fast => &mut c.fast,
        What::Stream => &mut c.stream,
        What::Soft => &mut c.soft,
        What::Log => &mut c.log,
        What::GpuOpt => &mut c.gpu_opt,
        What::SlowCores => &mut c.slow_cores,
        What::Prepare => &mut c.prepare,
        _ => return None,
    })
}

/// Whether it can be used: some need the upscaler, some nothing running
/// (except `Play`, which acts as `CANCEL` while a build/warm progress job runs).
fn usable(what: What, c: &Choices, has_progress: bool) -> bool {
    match what {
        What::Fsr => !c.series_s,
        What::FsrVersion | What::Framegen => !c.series_s && c.fsr != 0,
        What::FramegenTimes | What::FramegenTarget => !c.series_s && c.fsr != 0 && c.framegen,
        What::Play => !BUSY.load(Ordering::Acquire) || has_progress,
        What::Shaders | What::Warm | What::WarmAll => !BUSY.load(Ordering::Acquire),
        // (Never on an AMD processor: shown off and greyed.)
        What::SlowCores => c.cpu.may_use_e_cores(),
        // (NVIDIA RTX cards alone upscale with DLSS.)
        What::DlssFiles => c.maker == Maker::NvidiaRtx && !BUSY.load(Ordering::Acquire),
        _ => true,
    }
}

/// What the launcher found of the PC (`mudskipper_gpu::maker`, as a run
/// finds it): the card's maker and the processor's for the status chips
/// ("NVIDIA GPU", "AMD CPU"), a line with their names, and the Home screen's
/// rows.
pub(super) struct Found {
    pub card: String,
    pub cpu: String,
    pub line: String,
    /// The Home screen's "Detected hardware" rows: name, value, colour.
    pub rows: Vec<(String, String, u32)>,
}

pub(super) fn found() -> &'static Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(|| {
        use mudskipper_hle::maker::{self, gigabytes};
        let pc = maker::pc();
        let card = pc.card.as_ref().map_or("NO", |(vendor, ..)| maker::card_maker(*vendor)).to_uppercase();
        let mut line = format!("Detected: {}", maker::found());
        if !pc.cpu.may_use_e_cores() {
            line.push_str("  \u{b7}  E-cores off (AMD CPU)");
        }
        let mut rows: Vec<(String, String, u32)> = Vec::new();
        match &pc.card {
            Some((vendor, name, memory)) => {
                let known = *vendor == maker::NVIDIA_VENDOR || *vendor == 0x1002;
                rows.push(("GRAPHICS CARD".into(), name.clone(), INK));
                rows.push(("CARD MAKER".into(), maker::card_maker(*vendor).to_owned(), if known { TEAL } else { AMBER }));
                // With what the game should stay under on it (2026-12-06:
                // the user asked that players be told what to allocate):
                // 85% of what Windows gives a game (`memory::plan`).
                let aim = super::memory::plan(&Choices::default(), *memory >> 20, 0).aim_mb;
                rows.push(("VIDEO MEMORY".into(), format!("{} GB, game aim {}", gigabytes(*memory), super::memory::gb(aim)), INK));
            }
            None => rows.push(("GRAPHICS CARD".into(), "None found".into(), AMBER)),
        }
        rows.push(("PROCESSOR".into(), short_cpu(&pc.cpu_name), INK));
        rows.push(("CPU MAKER".into(), pc.cpu.word().to_owned(), TEAL));
        if let Some((cores, threads)) = pc.cores {
            rows.push(("CORES".into(), format!("{cores} cores, {threads} threads"), INK));
        }
        if let Some(ram) = pc.ram {
            rows.push(("MEMORY".into(), format!("{} GB", gigabytes(ram)), INK));
        }
        if let Some((w, h, hz)) = screen() {
            let size = if hz > 0 { format!("{w} \u{d7} {h} at {hz} Hz") } else { format!("{w} \u{d7} {h}") };
            rows.push(("SCREEN".into(), size, INK));
        }
        let upscalers = match Maker::of_this_pc() {
            Maker::Amd => "FSR 4, FSR 3.1",
            Maker::NvidiaRtx => "DLSS, FSR 3.1",
            Maker::Other => "FSR 3.1",
        };
        rows.push(("UPSCALERS".into(), upscalers.into(), INK));
        if !pc.cpu.may_use_e_cores() {
            rows.push(("E-CORES".into(), "Off (AMD CPU)".into(), DIM));
        }
        Found { card: format!("{card} GPU"), cpu: format!("{} CPU", pc.cpu.word().to_uppercase()), line, rows }
    })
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

/// The Home screen's "Current settings" rows for `c`: what the next run gets.
fn settings_rows(c: &Choices) -> Vec<(String, String, u32)> {
    let fsr_on = c.fsr != 0 && !c.series_s;
    let on_off = |on: bool| if on { ("On".to_owned(), ROSE) } else { ("Off".to_owned(), DIM) };
    let mut rows: Vec<(String, String, u32)> = Vec::new();
    let profile = PROFILES[c.fsr.min(PROFILES.len() - 1)].1.trim_start_matches("FSR ").to_owned();
    rows.push(("UPSCALER".into(), if fsr_on { profile } else { "Game's own".into() }, INK));
    if fsr_on {
        let (by, at) = values(What::FsrVersion, c);
        rows.push(("UPSCALED BY".into(), by.get(at).cloned().unwrap_or_default(), if c.uses_dlss() { TEAL } else { INK }));
    }
    let framegen = c.framegen && fsr_on;
    let times = if c.framegen_times >= 3 { 3 } else { 2 };
    rows.push(("FRAME GENERATION".into(), if framegen { format!("On, {times}x") } else { "Off".into() }, if framegen { ROSE } else { DIM }));
    if framegen && !c.target_fps.trim().is_empty() {
        rows.push(("TARGET".into(), format!("{} fps", c.target_fps.trim()), INK));
    }
    let (outputs, at) = values(What::Output, c);
    rows.push(("OUTPUT".into(), outputs.get(at).cloned().unwrap_or_default(), INK));
    let (caps, at) = values(What::Cap, c);
    rows.push(("FRAME CAP".into(), caps.get(at).cloned().unwrap_or_default(), INK));
    rows.push(("CONSOLE".into(), if c.series_s { "Xbox Series S".into() } else { "Xbox Series X".into() }, INK));
    let (levels, at) = values(What::MediumGraphics, c);
    rows.push(("GAME GRAPHICS".into(), levels.get(at).cloned().unwrap_or_default(), INK));
    let (rt, mut rt_col) = on_off(c.ray_tracing);
    // Amber where the card has no room for it at this output (`memory::plan`).
    if c.ray_tracing && super::memory::this_pc(c, &[]).is_some_and(|p| p.rt_fits == 0) {
        rt_col = AMBER;
    }
    let (levels, at) = values(What::RayTracing, c);
    rows.push(("RAY TRACING".into(), if c.ray_tracing { levels.get(at).cloned().unwrap_or(rt) } else { rt }, rt_col));
    rows.push(("RENDERER".into(), if c.safe() { "Safe".into() } else { "Fast".into() }, if c.safe() { AMBER } else { TEAL }));
    let threads = if !c.cpu.may_use_e_cores() {
        "All cores (AMD CPU)"
    } else if c.slow_cores {
        "Workers on E-cores"
    } else {
        "As the game puts them"
    };
    rows.push(("GAME THREADS".into(), threads.into(), INK));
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
        CacheHealth::Checking => ("Checking cache...".into(), SUBTEXT),
        CacheHealth::Cold => ("Cache empty — run Translate, then Warm Used".into(), AMBER),
        CacheHealth::NeedsWork(c) => match (!c.shaders_fresh, c.used_missing > 0) {
            (true, true) => (
                format!(
                    "Rebuild needed: shaders stale  \u{00b7}  {} used pipelines to warm",
                    fmt_num(c.used_missing)
                ),
                AMBER,
            ),
            (true, false) => ("Shaders out of date for current settings".into(), AMBER),
            (false, true) => (
                format!(
                    "{} of {} used pipelines need warming",
                    fmt_num(c.used_missing),
                    fmt_num(c.used_total)
                ),
                AMBER,
            ),
            (false, false) => ("Up to date".into(), TEAL),
        },
        CacheHealth::Warm(c) => {
            if c.used_total > 0 {
                (format!("Up to date  \u{00b7}  {} used pipelines warm", fmt_num(c.used_total)), TEAL)
            } else {
                (format!("Shaders up to date ({})", fmt_num(c.shaders_count)), TEAL)
            }
        }
    }
}

fn short_profile_summary(c: &Choices) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(if c.series_s { "SERIES S".into() } else { "SERIES X".into() });
    let fsr_on = c.fsr != 0 && !c.series_s;
    if !fsr_on {
        parts.push("NATIVE UPSCALER".into());
    } else {
        let ver = if c.uses_dlss() {
            "DLSS"
        } else if c.fsr4 && c.maker == Maker::Amd {
            "FSR 4"
        } else {
            "FSR 3.1"
        };
        let tier = match c.fsr {
            1 => "QUALITY",
            2 => "BALANCED",
            _ => "PERFORMANCE",
        };
        parts.push(format!("{ver} {tier}"));
    }
    if c.framegen && fsr_on {
        parts.push(if c.framegen_times >= 3 { "FG 3X".into() } else { "FG 2X".into() });
    }
    let (caps, cap_i) = values(What::Cap, c);
    if let Some(cap) = caps.get(cap_i) {
        parts.push(cap.to_ascii_uppercase());
    }
    if c.ray_tracing {
        parts.push(if c.maker.plays_mudskipper() { "RT".into() } else { format!("RT {}", RT_LEVELS[c.rt_level.min(3)].1.to_ascii_uppercase()) });
    }
    parts.push(if c.safe() { "SAFE MODE".into() } else { "FAST".into() });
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

    fn text(&self, text: &str, at: [i32; 4], size: i32, weight: i32, rgb: u32, format: DRAW_TEXT_FORMAT) {
        let [x, y, w, h] = at.map(px);
        let mut rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let mut line = wide(text);
        line.pop();
        // SAFETY: a font of ours, restored and deleted; `line` has `line.len()` UTF-16 units.
        unsafe {
            let font = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colour(rgb));
            DrawTextW(self.dc, line.as_mut_ptr(), line.len() as i32, &mut rect, format | DT_NOPREFIX);
            SelectObject(self.dc, old);
            DeleteObject(font);
        }
    }
}

const LINE: DRAW_TEXT_FORMAT = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

fn tab_of(what: What) -> Option<Tab> {
    match what {
        What::TabHome => Some(Tab::Home),
        What::TabGraphics => Some(Tab::Graphics),
        What::TabPerformance => Some(Tab::Performance),
        What::TabTools => Some(Tab::Tools),
        _ => None,
    }
}

fn draw_top_bar(c: &Canvas, s: &State) {
    c.fill_rect_argb([0, 0, WIDTH, TOP_H], TOP_BAR_ARGB);
    c.line_argb(0, TOP_H, WIDTH, TOP_H, 1.0, HAIRLINE_ARGB);

    // Top-left: the logo and the wordmark.
    c.image(assets().logo, [14, 9, 34, 34]);
    // An NVIDIA RTX card plays larp's engine (`larp::chosen`), and the
    // wordmark says so; AMD and Intel keep "Mudskipper" where it was.
    if super::larp::chosen(&s.choices) {
        c.text("Mudskipper \u{00d7} Larp", [56, 12, 172, 28], 15, 700, INK, LINE);
        c.text(concat!("v", env!("CARGO_PKG_VERSION")), [232, 14, 60, 26], 11, 400, FAINT, LINE);
    } else {
        c.text("Mudskipper", [56, 12, 112, 28], 15, 700, INK, LINE);
        c.text(concat!("v", env!("CARGO_PKG_VERSION")), [170, 14, 60, 26], 11, 400, FAINT, LINE);
    }

    // Top-bar widgets (the game tab strip and window controls).
    for (n, w) in WIDGETS.iter().enumerate() {
        if w.scope != Scope::Global || w.at[1] >= TOP_H {
            continue;
        }
        let hot = s.hot == Some(n);
        match w.kind {
            Kind::Tab => {
                let selected = tab_of(w.what) == Some(s.tab);
                if selected {
                    c.round_argb(w.at, 2, 0xffffffff);
                    c.text(w.label, w.at, 12, 700, INK_DARK, LINE | DT_CENTER);
                } else {
                    c.fill_rect_argb(w.at, if hot { 0x34ffffff } else { 0x16ffffff });
                    c.text(w.label, w.at, 12, 600, if hot { 0xffffff } else { SUBTEXT }, LINE | DT_CENTER);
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
                c.text(w.label, w.at, 13, 600, if hot { 0xffffff } else { SUBTEXT }, LINE | DT_CENTER);
            }
            _ => {}
        }
    }
}

/// A Home screen panel: a heading and rows of name and value.
fn draw_panel(c: &Canvas, at: [i32; 4], title: &str, rows: &[(String, String, u32)], hot: bool) {
    let [x, y, w, _] = at;
    c.round_argb(at, 6, if hot { 0xd81c1230 } else { 0xc8160d26 });
    c.stroke_round_argb(at, 6, 1.0, if hot { 0xa000_0000 | ROSE } else { BORDER_CRISP_ARGB });
    c.fill_rect_argb([x + 1, y + 14, 3, 18], 0xff00_0000 | ROSE_BRIGHT);
    c.text(title, [x + 16, y + 12, w - 32, 22], 12, 700, INK, LINE);
    c.gradient_h_argb([x + 16, y + 39, w - 32, 1], 0, 0xb000_0000 | ROSE_TOGGLE, ROSE_TOGGLE);
    let mut ry = y + 48;
    for (name, value, colour) in rows {
        c.text(name, [x + 16, ry, 112, 22], 10, 700, DIM, LINE);
        c.text(value, [x + 128, ry, w - 144, 22], 12, 600, *colour, LINE | DT_RIGHT);
        ry += 26;
    }
}

fn draw_home(c: &Canvas, s: &State, a: &Assets) {
    // Subtle top and bottom atmospheric dusk-plum vignettes so chrome and dock blend smoothly.
    c.gradient_v_argb([0, TOP_H, WIDTH, 68], 0x62140c20, 0x00140c20);
    c.gradient_v_argb([0, BOTTOM_Y - 96, WIDTH, 96], 0x00140c20, 0x94140c20);

    // The logo in the middle, between the two panels: a halo and a shadow
    // behind it, the picture's own rounded corners, a thin edge, the name.
    let side = 300;
    let (lx, ly) = ((WIDTH - side) / 2, 76);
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
    c.text("MUDSKIPPER", [lx - 74, ly + side + 8, side + 148, 30], 22, 700, INK, LINE | DT_CENTER);
    c.text(
        concat!("v", env!("CARGO_PKG_VERSION"), "  \u{b7}  NVIDIA and AMD graphics cards"),
        [lx - 74, ly + side + 38, side + 148, 22],
        11,
        400,
        FAINT,
        LINE | DT_CENTER,
    );

    // Left: what was detected. Right: what the next run gets.
    let mut hardware = found().rows.clone();
    if s.choices.maker == Maker::NvidiaRtx {
        let (ready, _, _) = dlss_files();
        let (state, colour) = if ready { ("In place", TEAL) } else { ("Missing: Game & Tools", AMBER) };
        hardware.push(("DLSS FILES".into(), state.into(), colour));
    }
    let settings = settings_rows(&s.choices);
    for (n, w) in WIDGETS.iter().enumerate() {
        if w.scope != Scope::Tab(Tab::Home) || w.kind != Kind::Panel {
            continue;
        }
        let rows = if w.what == What::HomeHardware { &hardware } else { &settings };
        draw_panel(c, w.at, w.label, rows, s.hot == Some(n));
    }

    // Sleek floating launch-profile pill below the logo.
    if let Some((n, pill)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::HomeSummary) {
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
            "SELECT THE GAME'S EXECUTABLE TO PLAY  \u{00b7}  CLICK TO BROWSE".to_owned()
        } else {
            short_profile_summary(&s.choices)
        };
        c.text(&text, [pill.at[0] + 14, pill.at[1], pill.at[2] - 28, pill.at[3]], 12, 600, if missing_exe { AMBER } else { INK }, LINE | DT_CENTER);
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
    c.text(&wgt.label.to_ascii_uppercase(), [x, y, w, 26], 16, 700, INK, LINE);
    c.gradient_h_argb([x, y + 30, w, 2], 0, 0xff00_0000 | ROSE_TOGGLE, ROSE_TOGGLE);

    // Description body.
    c.text(wgt.help, [x, y + 44, w, 120], 13, 400, SUBTEXT, DT_WORDBREAK);

    // Contextual metadata block underneath a subtle hairline.
    let my = y + 178;
    c.line_argb(x, my, x + w, my, 1.0, HAIRLINE_ARGB);

    let mut meta: Vec<(&str, String, u32)> = Vec::new();
    match wgt.what {
        What::Fsr | What::FsrVersion | What::Framegen => {
            if s.choices.series_s {
                meta.push(("REQUIRES", "Xbox Series X mode".into(), AMBER));
            } else {
                meta.push(("IN-GAME SYNC", "Shared with F1 menu".into(), ROSE));
            }
            if wgt.what == What::FsrVersion && s.choices.maker == Maker::NvidiaRtx {
                let (ready, _, lacking) = dlss_files();
                let state = if ready { "In place".to_owned() } else { format!("Missing: {}", lacking.join(", ")) };
                meta.push(("DLSS FILES", state, if ready { TEAL } else { AMBER }));
            }
        }
        What::SlowCores if !s.choices.cpu.may_use_e_cores() => {
            meta.push(("PROCESSOR", "AMD: always off".into(), AMBER));
        }
        What::DlssFiles => {
            let (ready, dir, lacking) = dlss_files();
            let (state, colour) = match s.choices.maker {
                Maker::NvidiaRtx if ready => ("In place".to_owned(), TEAL),
                Maker::NvidiaRtx => (format!("{} missing", lacking.len()), AMBER),
                Maker::Amd | Maker::Other => ("Not needed on this card".to_owned(), DIM),
            };
            meta.push(("DLSS FILES", state, colour));
            let folder = dir.file_name().map_or_else(|| "dlss".to_owned(), |n| n.to_string_lossy().into_owned());
            meta.push(("FOLDER", format!("{folder} beside mudskipper.exe"), SUBTEXT));
        }
        What::Cap => {
            meta.push(("IN-GAME SYNC", "Shared with F1 menu".into(), ROSE));
        }
        What::FramegenTimes => {
            if s.choices.series_s {
                meta.push(("REQUIRES", "Xbox Series X mode".into(), AMBER));
            } else {
                meta.push(("REQUIRES", "FSR + Frame generation".into(), SUBTEXT));
            }
        }
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::Safe | What::Defaults => {
            let mode = if s.choices.safe() { ("SAFE MODE", AMBER) } else { ("FAST MODE", TEAL) };
            meta.push(("RENDERER MODE", mode.0.into(), mode.1));
            // An NVIDIA RTX card runs the title's graphics memory on its twin,
            // which the Fast settings tear: they are left out there
            // (`Choices::fast_in_effect`).
            if wgt.what == What::Fast && s.choices.maker == Maker::NvidiaRtx {
                meta.push(("THIS CARD", "Not used on NVIDIA".into(), AMBER));
            }
            if wgt.what == What::GpuOpt && s.choices.gpu_opt && !matches!(s.cache, CacheHealth::Warm(_)) {
                meta.push(("CACHE", "Needs Translate + Warm".into(), AMBER));
            }
        }
        What::Browse | What::Prepare | What::Shaders | What::Warm | What::WarmAll | What::ToolsLogs => {
            let found = Path::new(&s.choices.exe).is_file();
            meta.push(("GAME BINARY", if found { "Located".into() } else { "Not selected".into() }, if found { TEAL } else { AMBER }));
            match s.cache {
                CacheHealth::Checking => {
                    meta.push(("SHADERS", "Checking...".into(), SUBTEXT));
                }
                CacheHealth::Cold => {
                    meta.push(("SHADERS", "Not translated".into(), AMBER));
                    meta.push(("USED PIPELINES", "None recorded".into(), DIM));
                }
                CacheHealth::NeedsWork(c) | CacheHealth::Warm(c) => {
                    let (sh_lbl, sh_col) = if c.shaders_fresh {
                        (format!("Up to date ({})", fmt_num(c.shaders_count)), TEAL)
                    } else if c.shaders_any {
                        ("Rebuild needed".into(), AMBER)
                    } else {
                        ("Not translated".into(), AMBER)
                    };
                    meta.push(("SHADERS", sh_lbl, sh_col));
                    let (pl_lbl, pl_col) = if c.used_total == 0 {
                        ("None recorded yet".into(), DIM)
                    } else if c.used_missing > 0 {
                        (format!("{} to warm / {}", fmt_num(c.used_missing), fmt_num(c.used_total)), AMBER)
                    } else {
                        (format!("{} / {} warm", fmt_num(c.used_total), fmt_num(c.used_total)), TEAL)
                    };
                    meta.push(("USED PIPELINES", pl_lbl, pl_col));
                }
            }
        }
        _ => {}
    }

    if wgt.kind == Kind::Step {
        let (all, at) = values(wgt.what, &s.choices);
        if let Some(cur) = all.get(at) {
            meta.push(("CURRENT", cur.clone(), INK));
        }
    } else if wgt.kind == Kind::Switch {
        let mut copy = s.choices.clone();
        let on = switch_of(wgt.what, &mut copy).is_some_and(|b| *b);
        meta.push(("STATE", if on { "Enabled".into() } else { "Disabled".into() }, if on { ROSE } else { DIM }));
    }

    let mut ry = my + 14;
    for (k, v, col) in meta {
        c.text(k, [x, ry, 130, 22], 11, 600, DIM, LINE);
        c.text(&v, [x + 130, ry, w - 130, 22], 12, 600, col, LINE | DT_RIGHT);
        ry += 26;
    }

    // Compact hint footer in the inspector, tailored per tab.
    let footer_hint = match s.tab {
        Tab::Graphics => "Click a row to toggle or step. Right-click a stepper to step back.",
        Tab::Performance => "Click any switch to toggle, or enter MUD_* overrides on the left.",
        Tab::Tools => "Enter launches the game  \u{00b7}  Esc returns Home.",
        Tab::Home => "",
    };
    c.text(footer_hint, [x, BOTTOM_Y - 56, w, 34], 11, 400, FAINT, DT_WORDBREAK);
}

fn draw_settings_stage(c: &Canvas, s: &State) {
    // Translucent dusk violet-to-plum the game glass wash over the waterfront art.
    c.gradient_diag_argb([0, TOP_H, WIDTH, BOTTOM_Y - TOP_H], SHELL_TOP_ARGB, SHELL_BOT_ARGB);

    // Section headings ([`HEADINGS`]) & native EDIT frames per tab.
    if s.tab == Tab::Home {
        return;
    }
    for &(tab, title, y) in HEADINGS {
        if tab == s.tab {
            c.text(title, [42, y, 640, HEADING_H], 13, 700, INK, LINE);
        }
    }
    match s.tab {
        Tab::Performance => {
            let field = [42, OVERRIDES_Y + HEADING_ABOVE, 640, 38];
            c.round_argb(field, 3, 0xff00_0000 | FIELD_RGB);
            c.stroke_round_argb(field, 3, 1.0, BORDER_CRISP_ARGB);
            c.text("Semicolon-separated MUD_* variables applied over all other settings.", [42, field[1] + 44, 640, 22], 11, 400, DIM, LINE);
        }
        Tab::Tools => {
            c.round_argb([42, 106, 518, 40], 3, 0xff00_0000 | FIELD_RGB);
            c.stroke_round_argb([42, 106, 518, 40], 3, 1.0, BORDER_CRISP_ARGB);
            let (summary, scol) = cache_summary(s.cache);
            c.text(&summary, [306, 272, 376, HEADING_H], 12, 600, scol, LINE | DT_RIGHT);
            // NVIDIA's DLSS files: whether they are in place (the button beside copies them).
            let (note, col) = match s.choices.maker {
                Maker::NvidiaRtx => {
                    let (ready, dir, lacking) = dlss_files();
                    if ready { (format!("In place: {}", dir.display()), TEAL) } else { (format!("Missing: {}", lacking.join(", ")), AMBER) }
                }
                Maker::Amd => ("Not needed on an AMD card: FSR 4 and FSR 3.1 are built in.".to_owned(), SUBTEXT),
                Maker::Other => ("NVIDIA RTX cards only; this card upscales with FSR 3.1.".to_owned(), SUBTEXT),
            };
            c.text(&note, [296, DLSS_Y + 26, 386, 40], 11, 600, col, LINE);
        }
        Tab::Graphics | Tab::Home => {}
    }

    // Determine which widget is highlighted (hovered tab widget, else remembered selection).
    let active_idx = s
        .hot
        .filter(|&i| WIDGETS[i].scope == Scope::Tab(s.tab))
        .or_else(|| s.selected.filter(|&i| WIDGETS[i].scope == Scope::Tab(s.tab)))
        .or_else(|| first_inspectable(s.tab));

    let mut choices = s.choices.clone();
    let has_progress = s.progress.is_some();
    for (n, w) in WIDGETS.iter().enumerate() {
        if w.scope != Scope::Tab(s.tab) {
            continue;
        }
        let on = usable(w.what, &s.choices, has_progress);
        let highlighted = active_idx == Some(n);
        let hot = on && s.hot == Some(n);
        let [x, y, wide, h] = w.at;

        match w.kind {
            Kind::Step => {
                if highlighted {
                    c.selection_bar(w.at);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let label_col = if !on {
                    if highlighted { 0x6c5e78 } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                c.text(w.label, [x + 12, y, 210, h], 14, if highlighted { 600 } else { 400 }, label_col, LINE);

                let (all, at) = values(w.what, &s.choices);
                let value = all.get(at).map_or("", String::as_str);
                let count = format!("{} / {}", at + 1, all.len().max(1));

                let val_col = if !on {
                    if highlighted { 0x6c5e78 } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                let idx_col = if highlighted { 0x4b3b5a } else { DIM };
                // The value, its place in the list, then the two arrow buttons.
                let (back, forward) = arrows(w.at);
                let value_right = back[0] - 56;
                c.text(value, [x + 216, y, value_right - (x + 216), h], 13, 600, val_col, LINE | DT_RIGHT);
                c.text(&count, [value_right + 4, y, 44, h], 11, 400, idx_col, LINE | DT_RIGHT);
                let (fill, border) = if !on {
                    (0x10ffffff, HAIRLINE_SOFT_ARGB)
                } else if highlighted {
                    (0x30201030, 0x8a2e1c38)
                } else {
                    (0x24ffffff, 0x66ffffff)
                };
                for (rect, glyph) in [(back, "\u{2039}"), (forward, "\u{203a}")] {
                    c.round_argb(rect, 4, fill);
                    c.stroke_round_argb(rect, 4, 1.0, border);
                    c.text(glyph, [rect[0], rect[1] - 2, rect[2], rect[3]], 19, 600, val_col, LINE | DT_CENTER);
                }
            }
            Kind::Switch => {
                if highlighted {
                    c.selection_bar(w.at);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let set = switch_of(w.what, &mut choices).is_some_and(|b| *b);
                let label_col = if !on {
                    if highlighted { 0x6c5e78 } else { FAINT }
                } else if highlighted {
                    INK_DARK
                } else {
                    INK
                };
                c.text(w.label, [x + 12, y, wide - 180, h], 14, if highlighted { 600 } else { 400 }, label_col, LINE);

                // The state in a word, then a pill switch (rose-pink track when ON,
                // translucent when OFF; a switch the run cannot use shows why).
                let track = [x + wide - 58, y + (h - 22) / 2, 46, 22];
                let state = if !on {
                    if w.what == What::SlowCores { "AMD CPU \u{b7} OFF" } else { "N/A" }
                } else if set {
                    "ON"
                } else {
                    "OFF"
                };
                let state_col = if !on {
                    FAINT
                } else if set {
                    if highlighted { 0x8a2c58 } else { ROSE }
                } else if highlighted {
                    0x4b3b5a
                } else {
                    DIM
                };
                c.text(state, [track[0] - 100, y, 90, h], 11, 700, state_col, LINE | DT_RIGHT);
                let track_fill = if set && on {
                    0xff00_0000 | ROSE_TOGGLE
                } else if highlighted {
                    0x583c2648
                } else {
                    0x2effffff
                };
                let track_border = if set && on {
                    0x902e1426
                } else if highlighted {
                    0x902e1c38
                } else {
                    0x70ffffff
                };
                c.round_argb(track, 11, track_fill);
                c.stroke_round_argb(track, 11, 1.0, track_border);
                let knob_cx = if set && on { track[0] + track[2] - 11 } else { track[0] + 11 };
                c.circle_argb(knob_cx, track[1] + 11, 8, if on { 0xffffffff } else { 0xff8b7ca1 });
            }
            Kind::Field => {
                if highlighted {
                    c.selection_bar(w.at);
                } else {
                    c.line_argb(x, y + h, x + wide, y + h, 1.0, HAIRLINE_ARGB);
                }
                let col = if on { INK } else { FAINT };
                c.text(w.label, [x + 12, y, 210, h], 14, 400, col, LINE);
                // What the typed rate does (beside its box).
                let times = if s.choices.framegen_times >= 3 { 3 } else { 2 };
                let note = match share_rate_ms(&s.choices.target_fps, times) {
                    Some(ms) if on => format!("fps \u{b7} game at {:.0}", 1000.0 / ms.parse::<f64>().unwrap_or(1000.0)),
                    _ if on => "fps".to_owned(),
                    _ => "needs frame generation".to_owned(),
                };
                c.text(&note, [x + wide - 130, y, 120, h], 12, 400, DIM, LINE | DT_RIGHT);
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
                c.round_argb(w.at, 3, fill);
                c.stroke_round_argb(w.at, 3, 1.0, border);
                c.text(w.label, w.at, 12, 700, fg, LINE | DT_CENTER);
            }
            _ => {}
        }
    }

    draw_inspector(c, s, active_idx);
}

fn draw_bottom_bar(c: &Canvas, s: &State) {
    c.fill_rect_argb([0, BOTTOM_Y, WIDTH, BOTTOM_H], BOTTOM_BAR_ARGB);
    c.line_argb(0, BOTTOM_Y, WIDTH, BOTTOM_Y, 1.0, HAIRLINE_ARGB);
    // Subtle the game rose-pink shimmer accent fading across the left half of the dock edge.
    c.gradient_h_argb([0, BOTTOM_Y + 1, 460, 2], 0, 0x9000_0000 | ROSE_TOGGLE, ROSE_TOGGLE);

    // Left: live system & launcher status strip (status headline + compact status chips + telemetry line).
    let exe_ok = Path::new(&s.choices.exe).is_file();
    let busy = BUSY.load(Ordering::Acquire);
    let is_error = s.status.starts_with("Ended with") || s.status.starts_with("Not started");
    let (dot_col, state_label, state_col) = if busy {
        (ROSE_BRIGHT, "WORKING", ROSE_BRIGHT)
    } else if !exe_ok {
        (AMBER, "GAME MISSING", AMBER)
    } else if is_error {
        (AMBER, "LAST RUN ERROR", AMBER)
    } else {
        (TEAL, "READY TO PLAY", INK)
    };

    if let Some((n, area)) = WIDGETS.iter().enumerate().find(|(_, w)| w.what == What::StatusArea) {
        if let Some(p) = &s.progress {
            // Live embedded progress bar for shader translation & pipeline warming.
            let x = area.at[0] + 6;
            let w = area.at[2] - 16;
            let row1_y = area.at[1] + 2;
            c.circle_argb(x + 4, row1_y + 10, 4, 0xff00_0000 | ROSE_BRIGHT);
            let heading = if p.steps > 1 {
                format!("STEP {}/{}  \u{00b7}  {}", p.step, p.steps, p.title.to_ascii_uppercase())
            } else {
                p.title.to_ascii_uppercase()
            };
            c.text(&heading, [x + 16, row1_y, w - 116, 20], 12, 700, INK, LINE);
            let pct_text = (p.done.min(p.total) * 100)
                .checked_div(p.total)
                .map_or_else(|| "WORKING".to_owned(), |pct| format!("{pct}%"));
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
                CacheHealth::Checking => ("CHECKING...", SUBTEXT, 86),
                CacheHealth::Cold => ("CACHE COLD", AMBER, 86),
                CacheHealth::NeedsWork(_) => ("REBUILD CACHE", AMBER, 104),
                CacheHealth::Warm(_) => ("CACHE WARM", TEAL, 88),
            };
            // What was detected: the card's maker and the processor's.
            let pc = found();
            let badges: [(&str, u32, i32); 5] = [
                cache_badge,
                if s.choices.safe() { ("SAFE MODE", AMBER, 80) } else { ("FAST MODE", TEAL, 80) },
                if s.choices.prepare {
                    ("AUTO-WARM", ROSE, 84)
                } else if s.choices.log {
                    ("LOGS ON", SUBTEXT, 68)
                } else {
                    ("LOGS OFF", FAINT, 72)
                },
                (pc.card.as_str(), TEAL, 90),
                (pc.cpu.as_str(), TEAL, 76),
            ];
            for (label, col, bw) in badges {
                let chip = [cx, row1_y + 1, bw, 20];
                c.round_argb(chip, 3, 0x2200_0000 | col);
                c.stroke_round_argb(chip, 3, 1.0, 0x5500_0000 | col);
                c.text(label, chip, 10, 700, col, LINE | DT_CENTER);
                cx += bw + 8;
            }

            // Row 2: hover help, active job / post-run message, cache alert, or live telemetry.
            let has_live_msg = !s.status.is_empty()
                && s.status != "Ready."
                && !s.status.starts_with("Choose the game");
            let hovered_help = s
                .hot
                .map(|idx| &WIDGETS[idx])
                .filter(|w| w.what != What::StatusArea && (w.scope == Scope::Global || s.tab == Tab::Home))
                .map(|w| w.help);

            let (detail, detail_col): (String, u32) = if let Some(help) = hovered_help {
                (help.to_owned(), DIM)
            } else if busy {
                (s.status.clone(), ROSE)
            } else if is_error {
                (s.status.clone(), AMBER)
            } else if has_live_msg {
                (s.status.clone(), TEAL)
            } else if !exe_ok {
                (format!("Click here to locate {TITLE} and enable launch."), AMBER)
            } else if matches!(s.cache, CacheHealth::Cold | CacheHealth::NeedsWork(_)) {
                let (msg, col) = cache_summary(s.cache);
                (format!("{msg}  \u{00b7}  Click here to open Game & Tools"), col)
            } else {
                let overrides = extra(&s.choices.extra).len();
                let mut parts = vec![found().line.clone()];
                if overrides > 0 {
                    parts.push(format!("{overrides} override{}", if overrides == 1 { "" } else { "s" }));
                } else {
                    parts.push("Game binary verified".to_owned());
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
        if has_progress {
            let (fill, border, fg) = if hot {
                (0xff00_0000 | CLOSE_HOT, 0xffffffff, INK)
            } else {
                (0x3000_0000 | CLOSE_HOT, 0xcc00_0000 | ROSE_BRIGHT, ROSE_BRIGHT)
            };
            c.round_argb(w.at, 4, fill);
            c.stroke_round_argb(w.at, 4, 1.0, border);
            c.text("CANCEL", w.at, 17, 700, fg, LINE | DT_CENTER);
        } else if on {
            let (l, r) = if hot { (ROSE_HOT, ORANGE_HOT) } else { (ROSE_BRIGHT, ORANGE) };
            c.gradient_h_argb(w.at, 4, 0xff00_0000 | l, 0xff00_0000 | r);
            c.stroke_round_argb(w.at, 4, 1.0, if hot { 0x90ffffff } else { 0x44ffffff });
            // Crisp vector play triangle.
            let tx = w.at[0] as f32 + 72.0;
            let ty = w.at[1] as f32 + (w.at[3] as f32) * 0.5;
            c.triangle_argb([(tx, ty - 7.5), (tx, ty + 7.5), (tx + 12.5, ty)], 0xff00_0000 | INK_DARK);
            c.text("PLAY", [w.at[0] + 20, w.at[1], w.at[2] - 20, w.at[3]], 19, 700, INK_DARK, LINE | DT_CENTER);
        } else {
            c.round_argb(w.at, 4, 0xff2b1f3f);
            c.stroke_round_argb(w.at, 4, 1.0, HAIRLINE_ARGB);
            c.text("BUSY...", w.at, 17, 700, FAINT, LINE | DT_CENTER);
        }
    }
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
        Tab::Graphics | Tab::Performance | Tab::Tools => draw_settings_stage(c, s),
    }

    draw_top_bar(c, s);
    draw_bottom_bar(c, s);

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
    // SAFETY: child EDIT controls of our window; only shown on the tab that hosts them.
    unsafe {
        let exe = GetDlgItem(window, EXE);
        let extra = GetDlgItem(window, EXTRA);
        let target = GetDlgItem(window, TARGET);
        if !exe.is_null() {
            ShowWindow(exe, if tab == Tab::Tools { SW_SHOW } else { SW_HIDE });
        }
        if !target.is_null() {
            ShowWindow(target, if tab == Tab::Graphics { SW_SHOW } else { SW_HIDE });
        }
        if !extra.is_null() {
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
        s.selected = first_inspectable(tab);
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
    let (mut found, fixed) = doctor::before_play(&c, card);
    // Other programs holding the card's memory (2026-12-06: Discord and its
    // Clips recorder on an RX 9070 XT, a black, broken picture in play).
    let users = mudskipper_hle::card_users().unwrap_or_default();
    found.extend(doctor::sharing(&c, card, &users));
    if found.is_empty() {
        return Some(c);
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
    let text = doctor::tail(&h.join("logs").join("launcher-output.txt"), 256 << 10);
    match doctor::explain(&text, Some(code)) {
        Some(f) => {
            status(window, &format!("Stopped: {}", f.issue));
            say(window, &format!("{}\n\nFix: {}", f.issue, f.fix));
            true
        }
        None => false,
    }
}

pub(super) fn hide(window: HWND) {
    // SAFETY: our window.
    unsafe { ShowWindow(window, SW_HIDE) };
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
    // package's manifest beside it.
    let filter = format!("The game ({TITLE})\0*.exe\0");
    let Some(picked) = pick_file(window, &filter, "Where the game is") else { return };
    set_text(window, EXE, &picked);
    with(|s| {
        s.choices.exe = picked;
        if s.status.starts_with("Choose the game") {
            s.status = "Ready.".to_owned();
        }
    });
    again(window);
}

/// The visible widget at `(x, y)` (96-DPI logical coordinates) for `tab`.
fn under(tab: Tab, x: i32, y: i32) -> Option<usize> {
    WIDGETS.iter().position(|w| {
        (w.scope == Scope::Global || w.scope == Scope::Tab(tab))
            && (w.at[0]..w.at[0] + w.at[2]).contains(&x)
            && (w.at[1]..w.at[1] + w.at[3]).contains(&y)
    })
}

fn pressed(window: HWND, n: usize, x: i32, back: bool) {
    let w = &WIDGETS[n];
    if !with(|s| usable(w.what, &s.choices, s.progress.is_some())).unwrap_or(false) {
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
        Kind::Step => {
            // Clicking the back arrow (`‹`) steps back; the forward arrow (`›`) or the value steps forward.
            let (back_arrow, _) = arrows(w.at);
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
        What::ToolsLogs => return open_logs(window),
        What::DlssFiles => {
            let filter = "NVIDIA Streamline (sl.interposer.dll)\0sl.interposer.dll\0All files\0*.*\0";
            let Some(picked) = pick_file(window, filter, "Pick sl.interposer.dll in NVIDIA's Streamline folder") else { return };
            let Some(folder) = mudskipper_hle::modules::dlss::folder() else {
                return say(window, "There is no folder beside this program to put the DLSS files in.");
            };
            match copy_dlss_files(Path::new(&picked), &folder) {
                Result::Ok((0, to)) => status(window, &format!("The DLSS files are already in {}.", to.display())),
                Result::Ok((n, to)) => status(window, &format!("{n} DLSS files copied to {}.", to.display())),
                Err(e) => say(window, &format!("The DLSS files could not be copied: {e:#}")),
            }
            return;
        }
        What::Shaders => vec![Job::Shaders],
        What::Warm => vec![Job::Warm],
        What::WarmAll => vec![Job::WarmAll],
        What::Play if with(|s| s.progress.is_some()).unwrap_or(false) => {
            cancel();
            status(window, "Cancelling...");
            return;
        }
        What::Play if with(|s| s.choices.prepare).unwrap_or(false) => vec![Job::Shaders, Job::Warm, Job::Play],
        What::Play => vec![Job::Play],
        _ => return,
    };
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
        say(window, &format!("The settings could not be saved: {e:#}"));
    }
    start(window, jobs, c);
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
            let now = with(|s| under(s.tab, x, y)).flatten();
            let changed = with(|s| {
                let prev = std::mem::replace(&mut s.hot, now);
                if let Some(i) = now
                    && WIDGETS[i].scope == Scope::Tab(s.tab)
                    && matches!(WIDGETS[i].kind, Kind::Step | Kind::Switch | Kind::Button)
                {
                    s.selected = Some(i);
                }
                prev != now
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
            with(|s| s.hot = None);
            again(window);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => {
            let (x, y) = place();
            // SAFETY: our window.
            unsafe { SetFocus(window) };
            let hit = with(|s| under(s.tab, x, y)).flatten();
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
                    under(s.tab, cx, cy).is_some_and(|n| {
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
            if !BUSY.load(Ordering::Acquire) {
                act(window, What::Play);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(VK_ESCAPE) => {
            let on_home = with(|s| s.tab == Tab::Home).unwrap_or(true);
            if on_home {
                // SAFETY: a message to our window.
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            } else {
                switch_tab(window, Tab::Home);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(b'Q') || w == usize::from(b'E') => {
            if let Some(cur) = with(|s| s.tab) {
                switch_tab(window, if w == usize::from(b'Q') { cur.prev() } else { cur.next() });
            }
            0
        }
        DONE if CLOSE_WHEN_DONE.load(Ordering::Acquire) => {
            // Closed while it ran (WM_CLOSE): now that it has stopped.
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        DONE => {
            let (code, play) = (w as u32, l == Job::Play as LPARAM);
            show(window, kept());
            refresh_cache(window);
            // SAFETY: our window.
            unsafe {
                ShowWindow(window, SW_SHOW);
                SetForegroundWindow(window);
            }
            match code {
                0 => status(window, if play { "The game has ended." } else { "Done." }),
                // Cancelled, or the game's window closed while its pipelines
                // were made (2026-12-06): what was made is kept.
                CANCELLED_CODE => status(window, "Stopped. The pipelines made so far are kept: Play goes on from there."),
                u32::MAX => status(window, "Not started."),
                // What went wrong, in plain words with its fix, where the run's output says.
                _ if play && explain_failure(window, code) => {}
                _ => status(
                    window,
                    &format!("Ended with {code:#010X}. If it happens again, send launcher-output.txt (Tools: Open logs folder)."),
                ),
            }
            0
        }
        WM_CLOSE => {
            // Closing the launcher while something runs stops it and then
            // closes (2026-12-06). It used to refuse ("wait until what is
            // running has ended") while larp's pipeline passes went on,
            // the game's window opening again with each: "when you close
            // the launcher it will reopen it, dont do this". A game being
            // played is not ended: the launcher is hidden then, and closes
            // once the game has.
            if BUSY.load(Ordering::Acquire) {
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
        (TARGET, [440, GFX_A + 4 * ROW_STEP + (ROW_H - 18) / 2, 100, 18], 14, "e.g. 60"),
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
    let ready = if first.exe.is_empty() { "Choose the game's executable to begin." } else { "Ready." };
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        choices: first.clone(),
        tab: Tab::Home,
        hot: None,
        selected: None,
        status: ready.to_owned(),
        cache: CacheHealth::Checking,
        progress: None,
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
        show(window, first);
        refresh_cache(window);
        ShowWindow(window, SW_SHOW);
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

    #[test]
    fn nothing_lies_over_anything_else_or_outside() {
        for tab in Tab::ALL {
            let visible: Vec<(usize, &Widget)> = WIDGETS
                .iter()
                .enumerate()
                .filter(|(_, w)| w.scope == Scope::Global || w.scope == Scope::Tab(tab))
                .collect();
            for (pos, &(n, a)) in visible.iter().enumerate() {
                let [x, y, w, h] = a.at;
                assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT, "{tab:?} {:?}", a.what);
                for &(_, b) in &visible[pos + 1..] {
                    let apart = x + w <= b.at[0]
                        || b.at[0] + b.at[2] <= x
                        || y + h <= b.at[1]
                        || b.at[1] + b.at[3] <= y;
                    assert!(apart, "{tab:?}: {:?} and {:?}", a.what, b.what);
                }
                assert_eq!(under(tab, x + w / 2, y + h / 2), Some(n), "{tab:?} {:?}", a.what);
            }
        }
    }

    #[test]
    fn values_are_gone_through() {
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
        for &(tab, title, hy) in HEADINGS {
            assert!(hy >= TOP_H && hy + HEADING_H <= BOTTOM_Y, "{title}");
            for w in WIDGETS.iter().filter(|w| w.scope == Scope::Tab(tab) && w.at[0] < 682) {
                let clear = w.at[1] >= hy + HEADING_H || w.at[1] + w.at[3] <= hy;
                assert!(clear, "{tab:?}: {title} over {:?}", w.what);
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
        let c = Choices { fsr: 2, framegen: true, ..Choices::default() };
        let rows = settings_rows(&c);
        let value = |name: &str| rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
        assert_eq!((value("UPSCALER").as_str(), value("FRAME GENERATION").as_str()), ("Balanced", "On, 2x"));
        assert_eq!((value("RENDERER").as_str(), value("CONSOLE").as_str()), ("Fast", "Xbox Series X"));
        assert!(rows.len() <= 11, "{} rows fit the panel", rows.len());
        let own = settings_rows(&Choices { fsr: 0, ..Choices::default() });
        assert_eq!(own.iter().find(|r| r.0 == "UPSCALER").unwrap().1, "Game's own");
        assert!(own.iter().all(|r| r.0 != "UPSCALED BY"));
        // This PC's rows: a card or none, a processor, and nothing empty.
        let f = found();
        assert!(f.rows.iter().any(|r| r.0 == "PROCESSOR") && f.rows.iter().all(|r| !r.1.is_empty()));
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

        for tab in Tab::ALL {
            let state = State {
                choices: sample.clone(),
                tab,
                hot: None,
                selected: first_inspectable(tab),
                status: "Ready.".into(),
                cache: CacheHealth::Warm(crate::launcher::CacheCounts {
                    shaders_fresh: true,
                    shaders_any: true,
                    shaders_count: 15_000,
                    used_total: 2_100,
                    used_missing: 0,
                    known_total: 84_000,
                    known_missing: 81_900,
                }),
                progress: None,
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
                    let name = format!("{tab:?}.bgra").to_ascii_lowercase();
                    let _ = std::fs::write(dir.join(name), raw);
                }

                SelectObject(dc, old);
                DeleteObject(dib);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
        }

        // Also exercise the stale-cache alert and live progress bar + CANCEL button paths.
        for extra_state in [
            State {
                choices: sample.clone(),
                tab: Tab::Tools,
                hot: None,
                selected: first_inspectable(Tab::Tools),
                status: "Ready.".into(),
                cache: CacheHealth::NeedsWork(crate::launcher::CacheCounts {
                    shaders_fresh: false,
                    shaders_any: true,
                    shaders_count: 0,
                    used_total: 2_100,
                    used_missing: 1_842,
                    known_total: 84_000,
                    known_missing: 84_000,
                }),
                progress: None,
            },
            State {
                choices: sample,
                tab: Tab::Home,
                hot: None,
                selected: None,
                status: "Warming the pipelines you have used ...".into(),
                cache: CacheHealth::Checking,
                progress: Some(Progress {
                    step: 2,
                    steps: 2,
                    title: "Warming the pipelines you have used".into(),
                    done: 1_280,
                    total: 2_000,
                    detail: "1,280 / 2,000  \u{00b7}  420 cached, 860 compiled  \u{00b7}  14s".into(),
                }),
            },
        ] {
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
                SelectObject(dc, old);
                DeleteObject(dib);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
        }
    }
}
