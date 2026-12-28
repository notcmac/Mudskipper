//! The launcher's window, drawn by us (GDI+ for artwork, translucent dusk-plum
//! layers, and vector shapes; GDI for ClearType text). Styled after the game's
//! native Settings & Pause UI: Mudskipper's logo in the middle of Home with
//! the PC's hardware as detected on the left and the next run's settings on
//! the right, the logo again in the top-left corner, and a persistent bottom
//! launch dock with Play on the right.


use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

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
    EnableWindow, GetDoubleClickTime, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_ESCAPE,
    VK_F11, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use mudskipper_core::i18n::{format as tf, text as t};

// (`AMD_ENGINES` went with CMAC for AMD, 2026-12-11.)
use super::choices::{
    ANTILAG, CAPS, CONSOLE_GRAPHICS, Choices, GRAPHICS, Maker, NV_LADDER, OUTPUTS, PERF_OVERLAY, PROFILES, REFLEX, RT_LEVELS,
    RT_PARTS, SHARPEN, fsr_label, profiles_for, screen, shown,
};
use super::{
    BUSY, CANCELLED_CODE, CacheHealth, Job, PLAY_NOW, Progress, TITLE, cancel, compile, compile_question,
    copy_dlss_files, doctor, fmt_num, game_to_play, here, home, keep, kept, play_now, probe_cache, start, whole, wide,
};

/// The shapes and text of a painting pass, and the kit every page is drawn
/// with (2026-12-10, the launcher rework).
mod canvas;
mod kit;
/// The launcher's text in the display language.
mod lang;
/// The pages that are files of their own (2026-12-10, the launcher rework):
/// each with `draw`, `click` and `wheel`.
mod page_checks;
mod page_console;
mod page_home;
mod page_info;
/// The Settings page: Graphics, Performance and Game & tools.
mod settings;
/// The compile-before-play question over the window.
mod ask;
/// The fish's glow on Home, which breathes and follows the game's music
/// (2026-12-12).
mod glow;
// The opening film (2026-12-26).
mod film;
/// The achievements' card on Home: what the NVIDIA engine has recorded, read
/// only (2026-12-22).
mod achievements;
// The Achievements page (2026-12-22): browse them, open one.
mod page_achievements;
// The Benchmark page (2026-12-22, after vodka v0.9.0).
mod page_benchmark;
// The Marketplace page (2026-12-28).
mod page_market;
/// The window's frame: the top bar, the left panel, the bottom bar and what stands behind
/// the pages (2026-12-10, the launcher rework).
mod shell;
// 2026-12-17. Shared 1.6 trial pages use the same controls on both vendors.
mod hub;
pub(super) mod library;
// 2026-12-19. Add-on data packs, drawn on the Mods page.
mod addon_packs;
pub(super) mod profiles;
mod controls;
/// The launcher's five skins (2026-12-18, the launcher revamp).
mod skin;
/// Play settings, beside PLAY: how the next start goes (2026-12-18).
mod play_menu;
/// The last session's card on Home, from the engines' own log (2026-12-18).
mod session;
/// The guided first setup, in the window's place until it is done (2026-12-22).
mod setup;

use canvas::Canvas;
use kit::{Hit, Rect, Tables, Tone, Ui};

/// A job is over: its exit code, and what it was.
pub(super) const DONE: u32 = WM_APP + 1;
/// An update check is done, its finding in `update::seen()` (`WPARAM` 1
/// where the player asked); then the new executable is in place
/// (2026-12-10, from vodka's updater).
pub(super) const UPDATE_CHECKED: u32 = WM_APP + 2;
pub(super) const UPDATE_READY: u32 = WM_APP + 3;
/// Something a page shows has changed (a look at this PC is done, lines came
/// in): posted from any thread, the window paints again (2026-12-10, the
/// launcher rework; `super::pcchecks`, `super::runtimes`, `super::console`).
pub(super) const REFRESH: u32 = WM_APP + 4;
/// "Copy diagnostics": the report is put together and waits to be put on the
/// clipboard ([`copy_report`], 2026-12-22).
const REPORT_READY: u32 = WM_APP + 5;
/// The file of "Report a problem" is made, for the window's thread
/// ([`problem_ready`], 2026-12-26).
const PROBLEM_READY: u32 = WM_APP + 6;
const MOUSE_LEAVE: u32 = 0x2a3;
const EXE: i32 = 100;
const EXTRA: i32 = 101;
/// The target frame rate's box (Graphics tab).
const TARGET: i32 = 102;
/// The Settings page's search (2026-12-18, `settings::keys`).
const SEARCH: i32 = 103;
/// The Marketplace's search (2026-12-28, `page_market::typed`).
const MARKET_SEARCH: i32 = 104;

// The window, 1260 x 760 layout units since 2026-12-11 (the user: (words left out)
//; 1160 x
// 700 from the launcher rework of 2026-12-10, 1152 x 648 before): about 8%
// more each way, all of it the open page's. Where the screen's work area is
// smaller than that at its scale (1366 x 768 at 100%, 1920 x 1080 at 150%)
// the whole window is drawn smaller to fit ([`fit_dpi`]). The top bar with
// the pages' tabs across the whole width (the window is dragged by its
// empty parts), a slim panel down the left, the bottom bar across the
// whole width, and the open page in the rest.
const WIDTH: i32 = 1260;
const HEIGHT: i32 = 760;
const TOP_H: i32 = 52;
// 240 since 2026-12-11 (200 before): the left panel holds "Next run" under
// "Your PC" (the user: (words left out)
//), a name and its value on one line where they fit.
const SIDE_W: i32 = 240;
const BOTTOM_H: i32 = 80;
// (At the window's own size: `bottom_y` and `page_area` are the layout's as
// it is now, the screen's where the window fills it, 2026-12-11. These two
// are the tests' and the pictures'.)
#[cfg(test)]
const BOTTOM_Y: i32 = HEIGHT - BOTTOM_H;
/// The open page's area.
#[cfg(test)]
const PAGE: Rect = [SIDE_W, TOP_H, WIDTH - SIDE_W, BOTTOM_Y - TOP_H];

// Where cmac plays (an NVIDIA card's, or any but AMD's), 2026-12-08, the
// user: (words left out)
//, (words left out)
//. Each engine and card has its own rows on the Settings page
// since the launcher rework (2026-12-10, `settings::items`): the fixed
// table of widgets at fixed places, with its second set of places for
// cmac, is gone.

/// Where the Discord button leads (2026-12-10: the server's invite link,
/// live since the launcher rework), and GitHub's once the repository is
/// public: empty until then, and it says "coming soon".
const DISCORD_URL: &str = "https://discord.gg/UjhwgXUuue";
// (The public repository since 2026-12-12 late evening, the user: (words left out)
//, (words left out).)
const GITHUB_URL: &str = "https://github.com/notcmac/Mudskipper";

/// The keys in the game on the Info page: the keys, what they do (a catalog
/// key), and whether cmac's engine (CMAC) alone has them. From cmac's
/// `gameinput` (F1, F10, F3, F9, F2, F4, F5), `gameinput/mouse.rs` (F6, F8),
/// Mudskipper's own hotkeys, VISE's menu key (Insert, its default since our
/// own F11 mod menu went on 2026-12-18), and the README's "Keys in the game".
// (For the Info page, `page_info.rs`.)
#[allow(dead_code)]
const INFO_KEYS: [(&str, &str, bool); 9] = [
    ("F1 / F10", "launcher.info.key.menu", false),
    ("F2", "launcher.info.key.record", false),
    ("F3 / F9", "launcher.info.key.perf", false),
    ("F4", "launcher.info.key.mark", false),
    ("F5", "launcher.info.key.specs", false),
    // F6 and F8 on Mudskipper's AMD engine too since 2026-12-11 (the user's
    // request to bring cmac's keys to the Mudskipper AMD build): no longer
    // CMAC alone.
    ("F6", "launcher.info.key.mouse", false),
    ("F7", "launcher.info.key.first_person", false),
    ("F8", "launcher.info.key.car_camera", false),
    ("Insert", "launcher.info.key.mod_menu", false),
];

/// The link behind a button, once there is one.
fn link_of(what: What) -> Option<&'static str> {
    let url = match what {
        What::Discord => DISCORD_URL,
        What::Github => GITHUB_URL,
        _ => "",
    };
    (!url.is_empty()).then_some(url)
}

/// Mudskipper's logo (`apps/mudskipper/assets/mudskipper.png`: the project's
/// own picture, 1024 x 1024 with rounded corners; docs/asset-policy.md),
/// decoded when first drawn. The executable's icon is the same picture
/// (build.rs).
const LOGO_PNG: &[u8] = include_bytes!("../../assets/mudskipper.png");
#[cfg(test)]
const LOGO_SIZE: (u32, u32) = (1024, 1024);
/// The icon in the program's own resources (the first; build.rs): the
/// window's and its taskbar button's.
const ICON_RESOURCE: usize = 1;
// (The black placeholder that stood behind everything, 1024 x 576, went with
// the launcher rework, 2026-12-10: the kit paints the ground itself. The
// repository holds no picture but the logo; docs/asset-policy.md.)

// The dusk violet-plum palette is the kit's (`kit.rs`) since the launcher
// rework (2026-12-10): the same colours for every page. (The night's own
// fill under a frame went with the kept ground, 2026-12-11: `render`.)
use kit::{AMBER, DIM, FIELD as FIELD_RGB, INK, ROSE, TEAL};

/// The launcher's pages (2026-12-10, the launcher rework).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Page {
    /// Home (`page_home.rs`).
    Home,
    /// Dedicated save and native extension pages in the 1.6 trial.
    Saves,
    Mods,
    /// Mods from the player's own sources (2026-12-28, `page_market.rs`).
    Market,
    /// The game's achievements (2026-12-22, `page_achievements.rs`).
    Achievements,
    /// Measuring the game, and comparing (2026-12-22, `page_benchmark.rs`).
    Benchmark,
    /// PC Checks (`page_checks.rs`).
    Checks,
    /// Shown as "Components" (`page_runtimes.rs`; the user: (words left out)
    ///). No tab since 2026-12-11 (the
    /// user: (words left out)): the bottom bar's Engine and
    /// upscaler chips open it, where their files are missing.
    Runtimes,
    /// Every setting, by topic (`settings.rs`).
    Settings,
    /// What the game and the launcher print (`page_console.rs`): not a tab,
    /// Home's Console button opens it (2026-12-23, the owner: (words left out)
    /// 
    ///; a Settings sub-tab from 2026-12-11 until then).
    Console,
    /// Info (`page_info.rs`): not a tab, the left panel's button opens it.
    Info,
}

impl Page {
    /// The tabs along the top, in their order. Q and E and Ctrl+Tab go
    /// through these. (Components and Console went from here on 2026-12-11.)
    const TABS: [Page; 8] = [Page::Home, Page::Checks, Page::Saves, Page::Mods, Page::Market, Page::Achievements, Page::Benchmark, Page::Settings];
    /// Every page (for the tests and pictures).
    #[cfg(test)]
    const ALL: [Page; 11] = [
        Page::Home,
        Page::Checks,
        Page::Saves,
        Page::Mods,
        Page::Market,
        Page::Achievements,
        Page::Benchmark,
        Page::Runtimes,
        Page::Settings,
        Page::Console,
        Page::Info,
    ];

    /// The tab before this one, round the end. (Info and the Console are no
    /// tabs: the window asks for the last tab open before them, [`Trail::tab`].)
    fn prev(self) -> Page {
        let i = Self::TABS.iter().position(|&p| p == self).unwrap_or(0);
        Self::TABS[(i + Self::TABS.len() - 1) % Self::TABS.len()]
    }

    fn next(self) -> Page {
        let i = Self::TABS.iter().position(|&p| p == self).unwrap_or(0);
        Self::TABS[(i + 1) % Self::TABS.len()]
    }

    /// Its name on its tab (a catalog key).
    fn name(self) -> &'static str {
        match self {
            Page::Home => "launcher.nav.home",
            Page::Saves => "launcher.heading.saves",
            Page::Mods => "launcher.hub.mods",
            Page::Market => "launcher.nav.market",
            Page::Achievements => "launcher.nav.achievements",
            Page::Benchmark => "launcher.nav.benchmark",
            Page::Checks => "launcher.nav.checks",
            Page::Settings => "launcher.nav.settings",
            Page::Console => "launcher.nav.console",
            Page::Info => "launcher.nav.info",
            Page::Runtimes => "launcher.nav.runtimes",
        }
    }
}

/// The pages behind the open one and, after a step back, ahead of it
/// (2026-12-23, the owner: (words left out)
/// 
///), as a browser keeps them.
#[derive(Default)]
struct Trail {
    behind: Vec<Page>,
    ahead: Vec<Page>,
}

impl Trail {
    /// The most pages kept behind.
    const MOST: usize = 32;

    /// Another page is opened from `page`.
    fn leave(&mut self, page: Page) {
        self.behind.push(page);
        if self.behind.len() > Self::MOST {
            self.behind.remove(0);
        }
        self.ahead.clear();
    }

    /// The page a step back from `page` leads to: the one before it, else
    /// Home; none on Home with nothing before it.
    fn back(&mut self, page: Page) -> Option<Page> {
        let to = self.behind.pop().or((page != Page::Home).then_some(Page::Home))?;
        self.ahead.push(page);
        Some(to)
    }

    /// The page a step back was taken from, again.
    fn forward(&mut self, page: Page) -> Option<Page> {
        let to = self.ahead.pop()?;
        self.behind.push(page);
        Some(to)
    }

    /// The tab open last, `page` itself where it is one.
    fn tab(&self, page: Page) -> Page {
        std::iter::once(page).chain(self.behind.iter().rev().copied()).find(|p| Page::TABS.contains(p)).unwrap_or(Page::Home)
    }

    /// Whether there is anywhere to go back to from `page`.
    fn leads_back(&self, page: Page) -> bool {
        page != Page::Home || !self.behind.is_empty()
    }
}

/// The window's own clickable things, registered while they are drawn
/// ([`kit::Hit::Own`]; 2026-12-10, the launcher rework: the fixed table of
/// widgets at fixed places is gone).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Own {
    /// 2026-12-17. Shared actions are kept distinct from page-local row ids.
    Hub(hub::Action),
    Answer(i32),
    /// A page's tab in the top bar, or the left panel's Info button.
    Nav(Page),
    Minimize,
    /// The window's maximise button: fills the screen or comes back (2026-12-11).
    Maximize,
    Close,
    /// PLAY, or CANCEL while a job runs.
    Play,
    /// PLAY NOW beside CANCEL while the pipelines are compiled before play.
    PlayNow,
    /// Play settings beside PLAY: opens or closes its menu (2026-12-18).
    PlaySettings,
    /// One of the Play settings menu's choices (`play_menu`).
    PlayChoice(u8),
    /// A readiness chip in the bottom bar, by its place ([`shell::readiness`]).
    Chip(u8),
    /// The left panel's "Report a problem" (2026-12-26) and Discord buttons.
    Problem,
    Discord,
    /// "Change" on the left panel's "Next run" card: opens Settings
    /// (2026-12-11; Home's card's before).
    NextRun,
    /// The left panel's handle: slides it in or out (2026-12-12).
    Panel,
    /// The top bar's arrow: one step back (2026-12-23, [`go_back`]).
    Back,
    /// A scroll view's thumb, to drag ([`kit::Ui::scroll_end`]).
    Thumb(&'static str),
    /// A tab of the Settings page.
    SubTab(Tab),
    /// A row's switch.
    Toggle(What),
    /// A stepper's arrow: back where `true`, else forward. (The right
    /// mouse button steps back from either.)
    Step(What, bool),
    /// One of a segmented choice's options, by its place.
    Pick(What, u8),
    /// A button: [`act`].
    Do(What),
    /// A text box's frame: the box takes the typing (its control's number).
    Field(i32),
}

/// The Settings page's places, down its left side since 2026-12-25 (tabs along its top since
/// the 23rd, after vodka's): Quick setup, the player's own profiles, then one topic each, which
/// stand for groups of the catalog (`settings::groups_of`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Tab {
    /// The presets and the few settings that matter most.
    Start,
    /// The player's saved profiles.
    Profiles,
    Upscaling,
    Quality,
    Display,
    Controller,
    Game,
    Launcher,
    Advanced,
}

impl Tab {
    /// In the page's order; the last shows with every setting alone (settings::View::All).
    const ALL: [Tab; 9] = [Tab::Start, Tab::Profiles, Tab::Quality, Tab::Upscaling, Tab::Display, Tab::Game, Tab::Controller, Tab::Launcher, Tab::Advanced];

    /// Its name (a catalog key).
    fn name(self) -> &'static str {
        match self {
            Tab::Start => "launcher.settings.tab.start",
            Tab::Profiles => "launcher.settings.tab.profiles",
            Tab::Upscaling => "launcher.settings.tab.performance",
            Tab::Quality => "launcher.settings.tab.graphics",
            Tab::Display => "look.tab.display",
            Tab::Controller => "look.section.pad",
            Tab::Game => "launcher.ready.game",
            Tab::Launcher => "launcher.hub.launcher",
            Tab::Advanced => "launcher.hub.advanced",
        }
    }
}
/// What a row sets or a button does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum What {
    // (`Engine`, the engine an AMD card played, Mudskipper or CMAC, went
    // with CMAC for AMD on 2026-12-11, the user: (words left out)
    // 
    //: an AMD card plays Mudskipper's engine alone.)
    // Settings: Graphics
    Fsr,
    FsrVersion,
    Framegen,
    FramegenTimes,
    FramegenTarget,
    /// Frame generation as one row, Off, 2x, 3x or 4x, where cmac plays
    /// (2026-12-08): in place of the switch and the count.
    FramegenLevel,
    /// NVIDIA Reflex, Off, On or On + Boost, where cmac plays (2026-12-08).
    Reflex,
    /// AMD Anti-Lag 2, Off or On, on an AMD card (2026-12-10).
    AntiLag,
    Sharpen,
    /// DLSS 5 neural rendering on an RTX card (2026-12-19).
    Neural,
    /// DLSS 5's eight live controls (2026-12-22, from vodka 10616aa), in
    /// the order of `choices::NEURAL_ROWS` ([`neural_row`]).
    NeuralPasses,
    NeuralStyle,
    NeuralStrength,
    NeuralDetail,
    NeuralLocalTone,
    NeuralSkinDetail,
    NeuralAutoMask,
    NeuralPreset,
    /// The optional components' rows (2026-12-19, the components audit):
    /// Intel XeSS frame generation, Off to 4x, where cmac plays.
    XessFg,
    /// Frame generation by CMAC's own pacer or NVIDIA Streamline (RTX).
    FgBackend,
    /// The third-party MFG Unlocker (RTX 20 to 40, with Streamline).
    MfgUnlocker,
    /// DLSS INT8 acceleration (RTX 20 and 30, upscaling by DLSS).
    Int8,
    /// Draw distance where the NVIDIA engine plays (2026-12-19).
    Draw,
    // (HDR's row removed: Round 5 R5-5, 2026-12-07; both engines show SDR.)
    Output,
    Cap,
    Console,
    Borderless,
    RayTracing,
    /// The sort of ray tracing, where Mudskipper plays with Ray tracing on
    /// (2026-12-13): Ray-traced reflections, Ray-traced shadows and
    /// reflections, or Full ray tracing (`choices::RT_PARTS`, F1's
    /// `rt_parts`).
    RtParts,
    MediumGraphics,
    // Settings: Performance
    Fast,
    Stream,
    Soft,
    Log,
    GpuOpt,
    SlowCores,
    /// Cmac's performance panel at the start, where cmac plays (2026-12-08).
    PerfOverlay,
    Safe,
    // (Its row gave way to Settings' Reset all, 2026-12-18.)
    #[allow(dead_code)]
    Defaults,
    // (`Tier`, "FIT MY CARD", the card-memory tier's preset, gone
    // 2026-12-08 with the tier system, at the user's word.)
    /// The launch overrides' text box (2026-12-10: a row of its own).
    Overrides,
    // Settings: Game & tools
    /// Where the game is: its text box and Browse. (Home's game card has its
    /// own Change since the Settings page of 2026-12-18; kept for its label.)
    #[allow(dead_code)]
    Browse,
    Prepare,
    /// The compile-before-play question's "Always do this" (2026-12-06).
    CompileFirst,
    /// The opening tune when the launcher opens (2026-12-12, Game & tools,
    /// Sound; `super::music::theme`).
    ThemeTune,
    /// The film when the launcher opens (2026-12-26, [`film`]).
    OpeningFilm,
    /// The saves the next Play starts with (2026-12-12, Game & tools, Saves;
    /// `super::saves`): a fresh game, or a save imported from a folder.
    FreshGame,
    ImportSave,
    Shaders,
    Warm,
    WarmAll,
    // (`ToolsLogs` and `BugReport`, the Game & tools tab's Open logs folder
    // and Bug report rows, went on 2026-12-11: both are buttons of the
    // Console tab's toolbar now, `page_console.rs`.)
    DlssFiles,
    // The left panel and the Info page (2026-12-10)
    Discord,
    Github,
    /// "Check for updates" (2026-12-10, from vodka's updater).
    UpdateCheck,
    // The bottom bar
    Play,
}

/// Decoded GDI+ bitmaps kept for the process's life.
struct Assets {
    logo: usize,
    // (Its size is read by the test that the picture decodes.)
    #[cfg_attr(not(test), allow(dead_code))]
    logo_w: u32,
    #[cfg_attr(not(test), allow(dead_code))]
    logo_h: u32,
}

static ASSETS: OnceLock<Assets> = OnceLock::new();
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
        let (logo, logo_w, logo_h) = png_bitmap(LOGO_PNG);
        Assets { logo, logo_w, logo_h }
    })
}

struct State {
    choices: Choices,
    /// The open page (2026-12-10, the launcher rework).
    page: Page,
    /// The pages before it, for a step back (2026-12-23; the page before
    /// Info alone until then).
    trail: Trail,
    // (Whether the engine was in place, for the bottom bar's "Engine", was
    // kept here until 2026-12-10, the shell's joins: the chip now follows
    // the Components page's engine row, `runtimes::level_of`.)
    /// What the bars show of the pages and the PC in place of the real
    /// thing, for the pictures.
    #[cfg(test)]
    sample: Option<Sample>,
    /// The Settings page's open tab.
    tab: Tab,
    /// Where the three text boxes stand in this paint, by their place in
    /// [`EDITS`]; `None` where one is not to be seen. Filled while the
    /// Settings page is drawn, read after the paint ([`place_edits`]).
    edits: std::cell::Cell<[Option<Rect>; EDITS.len()]>,
    status: String,
    cache: CacheHealth,
    progress: Option<Progress>,
    /// The compile-before-play question and PLAY NOW (2026-12-06).
    compile: CompileUi,
    /// The left panel (Your PC, Next run) is slid in (2026-12-12, the user:
    /// (words left out)
    ///): out at every
    /// start, its handle slides it in and out ([`Own::Panel`]).
    panel: bool,
}

/// The pages' summaries and the Components page's rows the chips follow,
/// as a picture is to show them ([`State::sample`]).
#[cfg(test)]
#[derive(Clone, Copy)]
struct Sample {
    checks: super::health::Summary,
    runtimes: super::health::Summary,
    /// The colours of the engine's row and the upscaler's (`shell::rows`;
    /// whether DLSS's files were there until 2026-12-10, the shell's joins).
    rows: [Option<super::runtimes::Level>; 2],
    /// The graphics card's name and its memory in GB, for "Your PC".
    card: &'static str,
    vram: &'static str,
}

/// PLAY NOW beside CANCEL while the pipelines are compiled before play
/// (2026-12-06, the master plan's S2.2, `super::compile`). (The question that
/// stood here, and its drawing, went on 2026-12-22: it had not been asked
/// since 2026-12-19, when Play began to prepare everything without asking.)
#[derive(Default)]
struct CompileUi {
    /// The pipelines are being compiled before play: PLAY NOW is shown.
    first: bool,
}

/// The text boxes' numbers, in the order of [`State::edits`]: the game's
/// place, the launch overrides, the target frame rate, the two searches.
const EDITS: [i32; 5] = [EXE, EXTRA, TARGET, SEARCH, MARKET_SEARCH];
/// No text box anywhere ([`State::edits`]).
const NO_EDITS: [Option<Rect>; EDITS.len()] = [None; EDITS.len()];

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DPI: AtomicU32 = AtomicU32::new(96);
/// The kit's tables between paints: the animation values, the scroll views
/// and the regions of the last paint (2026-12-10, the launcher rework).
static KIT: LazyLock<Mutex<Tables>> = LazyLock::new(|| Mutex::new(Tables::default()));

fn kit_tables() -> std::sync::MutexGuard<'static, Tables> {
    KIT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Milliseconds since the launcher started: the animations' clock.
fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// The page-change animation's key: 0.0 as a page opens, 1.0 once it is in
/// place (it slides up 12 units and fades in meanwhile).
fn page_key() -> u64 {
    kit::key("page", 0)
}

/// The first-show animation's key: the side bar's items come in one after
/// the other.
fn intro_key() -> u64 {
    kit::key("intro", 0)
}

// The launcher's opening (2026-12-12, the user: (words left out)
//; shortened the same
// afternoon, the user: (words left out)
//): the opening
// tune begins as the window shows (where Sound has it on), the window stands
// black for [`OPEN_DARK_MS`], and then the whole launcher fades in from black
// over [`OPEN_FADE_MS`], the side bar's items and the page easing in as
// before. Where Visual effects is off it comes in at once after the black, as
// every other movement does. (Until then: two seconds of silent black, the
// tune, and the fade a quarter of a second into it.)

/// How long the window stands black at the opening (half a second since
/// 2026-12-12 afternoon; was 2 s).
const OPEN_DARK_MS: u32 = 500;
/// How long the launcher takes to come in from black.
const OPEN_FADE_MS: u32 = 900;
/// The opening's timer.
const OPEN_TICK: usize = 3;
/// The opening's stages ([`OPENING`]): black (the tune already begun), and
/// the launcher in (or coming in). (The stage of black with the tune begun,
/// between the two, went on 2026-12-12 afternoon: the tune begins with the
/// black now.)
const OPEN_DARK: u8 = 0;
/// The opening film plays ([`film`], 2026-12-26): the launcher is under it.
const OPEN_FILM: u8 = 1;
const OPEN_IN: u8 = 2;
/// Where the opening is. The launcher is in unless `run` begins an opening,
/// so the tests' pictures and every paint after the opening draw it.
static OPENING: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(OPEN_IN);
// (`OPEN_TUNE`, whether the opening's timer began the tune, went on 2026-12-12
// afternoon: `run` begins it as the window shows.)
/// The window's dusk-plum border, black while the opening is.
const FRAME_BORDER: u32 = 0x4a2968;

/// Windows' border around the window in the skin's colour (2026-12-18).
fn frame_border(window: HWND) {
    let border = colour(skin::rgb(FRAME_BORDER));
    // SAFETY: an attribute of our own window, from a value that outlives the call.
    unsafe { DwmSetWindowAttribute(window, 34, (&raw const border).cast(), 4) };
}

/// The opening's next stage after `stage`, and how long until the one after
/// it (none once the launcher is in). (Since 2026-12-12 afternoon the black
/// leads straight to the launcher: the tune no longer waits for the black.)
fn opening_step(stage: u8) -> (u8, Option<u32>) {
    let _ = stage;
    (OPEN_IN, None)
}

/// The black sheet's key over the whole launcher as it comes in: 0.0 as the
/// fade begins, 1.0 once it is in.
fn open_key() -> u64 {
    kit::key("opening", 0)
}

/// The opening's timer fired: the launcher comes in. (The tune began here
/// until 2026-12-12 afternoon; it begins as the window shows now, `run`.)
fn open_step(window: HWND) {
    if OPENING.load(Ordering::Relaxed) == OPEN_FILM {
        // (The film has had its time to begin, 2026-12-26: with a picture
        // shown it goes on, without one the launcher opens as it does alone.)
        if film::seen() {
            // SAFETY: our window's own timer.
            unsafe { KillTimer(window, OPEN_TICK) };
            return;
        }
        film::stop();
    }
    let (next, after) = opening_step(OPENING.load(Ordering::Relaxed));
    OPENING.store(next, Ordering::Relaxed);
    // SAFETY: our window's own timer and attributes.
    unsafe {
        match after {
            Some(ms) => {
                // (The same timer again, for a next stage; none now.)
                SetTimer(window, OPEN_TICK, ms, None);
            }
            None => {
                KillTimer(window, OPEN_TICK);
                frame_border(window);
                {
                    let (mut tables, now) = (kit_tables(), now_ms());
                    tables.restart(page_key(), 0.0, now);
                    tables.restart(intro_key(), 0.0, now);
                    tables.restart(open_key(), 0.0, now);
                }
                again(window);
                // (What waits for the opening to be over: [`profiles::renew`].)
                PostMessageW(window, REFRESH, 0, 0);
            }
        }
    }
}

/// The film is over (2026-12-26): `seen`, the launcher is there already; not
/// seen (it could not be made), it comes in as it does without one.
fn film_over(window: HWND, seen: bool) {
    film::end();
    if OPENING.load(Ordering::Relaxed) == OPEN_IN {
        return;
    }
    if !seen {
        OPENING.store(OPEN_DARK, Ordering::Relaxed);
        open_step(window);
        return;
    }
    OPENING.store(OPEN_IN, Ordering::Relaxed);
    // SAFETY: our window's own timer, and a wakeup for what waits for the
    // opening to be over ([`profiles::renew`]).
    unsafe {
        KillTimer(window, OPEN_TICK);
        PostMessageW(window, REFRESH, 0, 0);
    }
    frame_border(window);
    again(window);
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn px(v: i32) -> i32 {
    v * DPI.load(Ordering::Relaxed) as i32 / 96
}

/// Where the drawing starts in the window, in pixels (2026-12-11, the user:
/// (words left out)): (0, 0) at the window's
/// own size; maximised or full screen, the launcher is drawn as large as the
/// screen takes it whole, in the middle, with the night around it.
static ORIGIN: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
/// The scale the window opens at ([`fit_dpi`]); restored, it goes back to it.
static NORMAL_DPI: AtomicU32 = AtomicU32::new(96);
/// Full screen (F11, 2026-12-11): the window's style and place before it, to
/// go back to.
static FULL: Mutex<Option<(isize, WINDOWPLACEMENT)>> = Mutex::new(None);
/// The last press on the top bar's empty part, to tell a double-click there
/// (the first press starts Windows' own drag, which takes the button's
/// release, so the system's double-click may not come).
static LAST_BAR_PRESS: Mutex<Option<(std::time::Instant, i32, i32)>> = Mutex::new(None);

fn origin() -> (i32, i32) {
    (ORIGIN[0].load(Ordering::Relaxed), ORIGIN[1].load(Ordering::Relaxed))
}

// Interface size (2026-12-22, Settings > Launcher; `comfort::SIZES`, after
// vodka v0.9.0's `launcher/src/scale.ts`). The launcher is drawn at the
// system's scale, smaller where the window would not fit the screen
// ([`fit_dpi`]) and larger where it fills it ([`fill_dpi`]): that is
// Automatic, and it is as it was. A size of the player's own is that many
// percent of the system's scale in its place; the window is as large as its
// layout at that scale, and still never larger than the screen takes.

/// The interface size chosen, in percent; 0 is automatic.
static SIZE: AtomicU32 = AtomicU32::new(0);

/// The interface size chosen, in percent (0: automatic), for its row.
fn size_chosen() -> u32 {
    SIZE.load(Ordering::Relaxed)
}

/// The size `percent` chosen in Settings; [`fit_size`] gives it to the window.
fn choose_size(percent: u32) {
    SIZE.store(percent, Ordering::Relaxed);
}

/// The scale to draw at where the system's is `system`, at the size chosen:
/// the system's own at Automatic.
fn sized(system: u32) -> u32 {
    let made = (WIDTH as f32, HEIGHT as f32);
    scaled(system, super::comfort::size_for(SIZE.load(Ordering::Relaxed), made, made))
}

/// `percent` of the scale `system`; never under the least [`fit_dpi`] gives.
fn scaled(system: u32, percent: u32) -> u32 {
    (system.saturating_mul(percent) / 100).max(48)
}

/// The window at the interface size chosen, where that is not the size it
/// has: its own layout at the new scale, about the middle it stood at, on
/// its screen's work area; maximised or full screen, the drawing alone
/// changes (its size to go back to is held to the new least by
/// `WM_GETMINMAXINFO`). Called after every change in Settings
/// (`profiles::act`): nothing happens where the scale is as it was.
fn fit_size(window: HWND) {
    // SAFETY: our window; filled descriptions of it and of its monitor.
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return;
        }
        let work = info.rcWork;
        let normal = fit_dpi(sized(GetDpiForSystem().max(96)), work.right - work.left, work.bottom - work.top);
        if NORMAL_DPI.swap(normal, Ordering::Relaxed) == normal {
            return;
        }
        let mut r = RECT::default();
        if !filled() && GetWindowRect(window, &mut r) != 0 {
            let (w, h) = (WIDTH * normal as i32 / 96, HEIGHT * normal as i32 / 96);
            let x = ((r.left + r.right - w) / 2).min(work.right - w).max(work.left);
            let y = ((r.top + r.bottom - h) / 2).min(work.bottom - h).max(work.top);
            SetWindowPos(window, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    // (A window that had that size already gets no WM_SIZE.)
    fit_window(window);
}

/// The layout's size now, in layout units (2026-12-11, the user: (words left out)
/// 
///): [`WIDTH`] x [`HEIGHT`] at the window's
/// own size; filling the screen, the whole screen at the scale
/// [`fill_dpi`] picks, so the bars, the left panel and PLAY stand at the
/// screen's edges and the open page takes the room between them (the
/// whole launcher was drawn larger in the middle, with the night round it,
/// before). Never smaller than the window's own.
static LAYOUT: [AtomicI32; 2] = [AtomicI32::new(WIDTH), AtomicI32::new(HEIGHT)];

/// The layout's width and height now ([`LAYOUT`]).
fn lw() -> i32 {
    LAYOUT[0].load(Ordering::Relaxed)
}

fn lh() -> i32 {
    LAYOUT[1].load(Ordering::Relaxed)
}

/// The bottom bar's top now: [`BOTTOM_Y`] at the window's own size.
fn bottom_y() -> i32 {
    lh() - BOTTOM_H
}

/// The open page's area now: [`PAGE`] at the window's own size, the room
/// between the bars and the left panel where the window fills the screen
/// (2026-12-11), beside the panel as far as it is slid in (2026-12-12,
/// [`SIDE_NOW`]).
fn page_area() -> Rect {
    page_area_at(SIDE_NOW.load(Ordering::Relaxed))
}

/// The open page's area beside a left panel `side` wide (2026-12-12).
fn page_area_at(side: i32) -> Rect {
    [side, TOP_H, lw() - side, bottom_y() - TOP_H]
}

// The left panel slides in and out (2026-12-12, the user: (words left out)
// 
//): out of the way when the launcher
// opens, so the page has the whole width; a handle on its edge slides it in
// and out, and the open page makes room as it comes (the text boxes, real
// controls, follow their rows).

/// How wide the left panel stands in the last paint, layout units: 0 slid
/// out, [`SIDE_W`] in. For the mouse (the wheel's page, the drag by the
/// panel's empty parts); the paint works it out from [`State::panel`].
static SIDE_NOW: AtomicI32 = AtomicI32::new(0);
/// How long the panel takes to slide, ms.
const PANEL_MS: u32 = 300;

/// The panel's slide's animation.
fn panel_key() -> u64 {
    kit::key("panel.slide", 0)
}

/// Whether the window is full screen (F11).
fn full() -> bool {
    FULL.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Whether the window fills the screen: maximised or full screen.
fn filled() -> bool {
    let window = WINDOW.load(Ordering::Relaxed);
    // SAFETY: a window handle or null; IsZoomed takes either.
    full() || (!window.is_null() && unsafe { IsZoomed(window) } != 0)
}

/// The launcher's window, for [`filled`] (set as it is made).
static WINDOW: std::sync::atomic::AtomicPtr<core::ffi::c_void> = std::sync::atomic::AtomicPtr::new(null_mut());

/// The scale and size of the drawing for the window's size now: its own
/// scale at its own size; filling the screen, the scale [`fill_dpi`] picks
/// and the layout as large as the screen at it, anchored to its edges
/// (2026-12-11: the largest scale that fit the window's own layout whole, in
/// the middle, earlier the same day). The text boxes take the new scale's
/// font.
fn fit_window(window: HWND) {
    let mut client = RECT::default();
    // SAFETY: our window.
    if unsafe { GetClientRect(window, &mut client) } == 0 {
        return;
    }
    let (cw, ch) = (client.right - client.left, client.bottom - client.top);
    if cw <= 0 || ch <= 0 {
        return;
    }
    let normal = NORMAL_DPI.load(Ordering::Relaxed);
    let big = filled();
    let dpi = if big { fill_dpi(normal, cw, ch) } else { normal };
    // Filling the screen, the layout is the screen (at least the window's
    // own), drawn from its top left: everything anchored to its edges
    // (2026-12-11). The origin stays for a screen too small for the window's
    // own layout even at half size (it is then in the middle).
    // Sized by its edges (2026-12-18), the layout takes the window's room
    // at its own scale the same way, anchored to its edges.
    let (lw, lh) = ((cw * 96 / dpi as i32).max(WIDTH), (ch * 96 / dpi as i32).max(HEIGHT));
    let (w, h) = (lw * dpi as i32 / 96, lh * dpi as i32 / 96);
    let (ox, oy) = if big { (((cw - w) / 2).max(0), ((ch - h) / 2).max(0)) } else { (0, 0) };
    let was = DPI.swap(dpi, Ordering::Relaxed);
    LAYOUT[0].store(lw, Ordering::Relaxed);
    LAYOUT[1].store(lh, Ordering::Relaxed);
    ORIGIN[0].store(ox, Ordering::Relaxed);
    ORIGIN[1].store(oy, Ordering::Relaxed);
    if was != dpi {
        refont_edits(window);
    }
    again(window);
}

/// What the mouse at `l` (screen coordinates, as WM_NCHITTEST gives them)
/// is over: an edge or a corner that sizes the window, 6 pixels in, where it
/// is neither maximised nor full screen; else the window's own (2026-12-18).
fn edge_at(window: HWND, l: LPARAM) -> u32 {
    let (mx, my) = ((l & 0xffff) as i16 as i32, ((l >> 16) & 0xffff) as i16 as i32);
    let mut r = RECT::default();
    // SAFETY: our window.
    if filled() || unsafe { GetWindowRect(window, &mut r) } == 0 {
        return HTCLIENT;
    }
    let band = px(6).max(4);
    let (left, right, top, bottom) = (mx < r.left + band, mx >= r.right - band, my < r.top + band, my >= r.bottom - band);
    match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ => HTCLIENT,
    }
}

/// The maximise button, and a double-click on the top bar: maximised or
/// back; out of full screen first where it is that (2026-12-11).
fn toggle_maximise(window: HWND) {
    if full() {
        toggle_full(window);
        return;
    }
    // SAFETY: our window.
    unsafe { ShowWindow(window, if IsZoomed(window) != 0 { SW_RESTORE } else { SW_MAXIMIZE }) };
}

/// F11: full screen, over the taskbar too, or back to where it was (as
/// Windows' own guidance does it: the caption's style off, the monitor's
/// whole rectangle; the style and place kept to go back to; 2026-12-11).
fn toggle_full(window: HWND) {
    let saved = FULL.lock().unwrap_or_else(|e| e.into_inner()).take();
    // SAFETY: our window, filled descriptions of its place and its monitor.
    unsafe {
        match saved {
            Some((style, place)) => {
                SetWindowLongPtrW(window, GWL_STYLE, style);
                SetWindowPlacement(window, &place);
                SetWindowPos(window, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
                // (Rounded corners again, as the window was made.)
                let round = 2i32;
                DwmSetWindowAttribute(window, 33, (&raw const round).cast(), 4);
            }
            None => {
                let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                if GetWindowPlacement(window, &mut place) == 0 || GetMonitorInfoW(monitor, &mut info) == 0 {
                    return;
                }
                let style = GetWindowLongPtrW(window, GWL_STYLE);
                // (Kept before the window is moved: the WM_SIZE that comes
                // with it fits the drawing to full screen.)
                *FULL.lock().unwrap_or_else(|e| e.into_inner()) = Some((style, place));
                let caption = (WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_THICKFRAME) as isize;
                SetWindowLongPtrW(window, GWL_STYLE, (style & !caption) | WS_POPUP as isize);
                // (Square corners over the whole screen.)
                let square = 1i32;
                DwmSetWindowAttribute(window, 33, (&raw const square).cast(), 4);
                let r = info.rcMonitor;
                SetWindowPos(window, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
            }
        }
    }
    fit_window(window);
}

/// The text boxes' font at the scale now (2026-12-11: the scale changes as
/// the window fills the screen or comes back); the old font is let go.
fn refont_edits(window: HWND) {
    for id in EDITS {
        // SAFETY: child controls of our window; their old font was ours.
        unsafe {
            let edit = GetDlgItem(window, id);
            if edit.is_null() {
                continue;
            }
            let old = SendMessageW(edit, WM_GETFONT, 0, 0);
            SendMessageW(edit, WM_SETFONT, edit_font() as usize, 1);
            if old != 0 {
                DeleteObject(old as HGDIOBJ);
            }
        }
    }
}

/// The text boxes' font at the scale now.
fn edit_font() -> HFONT {
    // SAFETY: a font by name; the caller keeps or lets it go.
    unsafe { CreateFontW(-px(EDIT_SIZE), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide("Segoe UI").as_ptr()) }
}

/// The scale the window is drawn at (as a DPI: 96 is 100%) on a screen of
/// the system's `system` DPI whose work area (the screen less the taskbar)
/// is `work_w` x `work_h` pixels: the system's own where the window fits at
/// it, else as large as fits the work area whole, so no part of it is off
/// the screen (2026-12-11, with the larger window: 1366 x 768 at 100% and
/// 1920 x 1080 at 150% draw it a little smaller). Never under half size.
fn fit_dpi(system: u32, work_w: i32, work_h: i32) -> u32 {
    // (Sizes in pixels are `px`'s, rounded down: the largest scale whose
    // sizes fit, tried from the system's down.)
    let fits = |dpi: u32| WIDTH * dpi as i32 / 96 <= work_w && HEIGHT * dpi as i32 / 96 <= work_h;
    (48..=system.max(48)).rev().find(|&dpi| fits(dpi)).unwrap_or(48)
}

/// The scale the launcher is drawn at where it fills a screen of `w` x `h`
/// pixels, from the window's own scale `normal` (2026-12-11, the user:
/// (words left out)
///): half way between its own scale (everything as small as
/// in the window: "zoomed out") and the largest at which the window's own
/// layout fits the screen whole (what it was: "zoomed in"). The layout then
/// takes the rest of the screen ([`LAYOUT`]). 1440p at 100% draws at 144%,
/// 1080p at 100% at 121%.
fn fill_dpi(normal: u32, w: i32, h: i32) -> u32 {
    let most = fit_dpi(normal.saturating_mul(4), w, h);
    if most <= normal {
        return most;
    }
    normal + (most - normal) / 2
}

fn colour(rgb: u32) -> COLORREF {
    (rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16
}

/// Whether the upscaler row offers Intel XeSS (vodka 0.8.1's XeSS upscaler,
/// 2026-12-19): where cmac plays, with the XeSS component Ready Check
/// installs (`libxess.dll`, handed over as `CMAC_XESS_PATH`). Without it
/// the row's line points to Ready Check (`settings::catalog::why`).
pub(super) fn xess_sr_offered(_c: &Choices) -> bool {
    super::addons::installed("xess").is_some()
}

/// The values of cmac's frame generation row (`What::FramegenLevel`): off,
/// then the frames shown to each of the game's. 5x and 6x since 2026-12-22,
/// as LARP More Better v0.8.1 (GPL-3.0-or-later) offers them in its row
/// (`crates/larp-game/src/settings.rs` `frame_generation`): cmac generates
/// what the card and its driver give (2x on RTX 40, up to 6x where an RTX 50
/// driver reports five generated frames) and its F1 row says where that is
/// fewer than chosen. The place in the list is the frames shown less one.
const FRAMEGEN_LEVELS: &[&str] = &["Off", "2x", "3x", "4x", "5x", "6x"];

/// Which of DLSS 5's eight controls (`choices::NEURAL_ROWS`) a row is
/// (2026-12-22); none for any other row.
fn neural_row(what: What) -> Option<usize> {
    Some(match what {
        What::NeuralPasses => 0,
        What::NeuralStyle => 1,
        What::NeuralStrength => 2,
        What::NeuralDetail => 3,
        What::NeuralLocalTone => 4,
        What::NeuralSkinDetail => 5,
        What::NeuralAutoMask => 6,
        What::NeuralPreset => 7,
        _ => return None,
    })
}

/// The text shown for one of F1's words of DLSS 5's controls (2026-12-22):
/// the styles, Auto and the switch by name in the display language, the
/// rest (1x, 75%, A) as they are.
fn neural_name(word: &'static str) -> &'static str {
    match word {
        "natural" => t("menu.choice.natural"),
        "standard" => t("menu.choice.standard"),
        "cinematic" => t("menu.choice.cinematic"),
        "auto" => t("menu.choice.auto"),
        "on" => t("launcher.value.on"),
        "off" => t("launcher.value.off"),
        other => other,
    }
}

/// The texts a [`Kind::Step`] goes through, and which is shown.
fn values(what: What, c: &Choices) -> (Vec<String>, usize) {
    // DLSS 5's eight controls (2026-12-22): F1's own values, the default first.
    if let Some(n) = neural_row(what) {
        let words = super::choices::NEURAL_ROWS[n].values;
        return (words.iter().map(|&w| neural_name(w).to_owned()).collect(), c.neural_more[n].min(words.len() - 1));
    }
    let fixed = |names: &[&'static str], at: usize| (names.iter().map(|n| shown(n).to_owned()).collect(), at);
    match what {
        // Where cmac plays, from native down ([`NV_LADDER`], 2026-12-08, the
        // user: (words left out)
        //).
        What::Fsr => (
            NV_LADDER
                .iter()
                .map(|&p| {
                    let label = fsr_label(p, c.output_in_effect(), c.uses_dlss());
                    // XeSS chosen (2026-12-19): its name on the profiles.
                    if c.xess_sr && xess_sr_offered(c) { label.replacen(if c.uses_dlss() { "DLSS" } else { "FSR" }, "XeSS", 1) } else { label }
                })
                .collect(),
            NV_LADDER.iter().position(|&p| p == c.fsr).unwrap_or(NV_LADDER.len() - 1),
        ),
        // Frame generation in one row, the frames shown to each of the
        // game's; Reflex; the performance panel (2026-12-08, cmac's).
        // (Cmac on an AMD card's Off or 2x went with CMAC for AMD,
        // 2026-12-11: cmac plays on every card but AMD's.)
        // (5x and 6x, 2026-12-22: the values LARP More Better v0.8.1 offers.
        // The row is cmac's alone; the engine generates what the card and its
        // driver give and its F1 row says where that is fewer.)
        What::FramegenLevel => {
            // (To 4x on a card without DLSS's frame generation, 2026-12-23.)
            let at = if c.framegen && c.fsr != 0 { usize::from(c.framegen_times_in_effect() - 1) } else { 0 };
            fixed(&FRAMEGEN_LEVELS[..usize::from(c.framegen_times_most())], at)
        }
        // 2026-12-17. Keep existing advanced values until explicitly changed.
        What::Reflex => fixed(&["Off", "On"], usize::from(c.reflex > 0)),
        // AMD Anti-Lag 2 (2026-12-10). (The engine an AMD card played went
        // with CMAC for AMD, 2026-12-11.)
        What::AntiLag => fixed(&ANTILAG.map(|(_, name)| name), usize::from(c.antilag)),
        What::PerfOverlay => fixed(&PERF_OVERLAY.map(|(.., name)| name), c.perf_overlay.min(PERF_OVERLAY.len() - 1)),
        What::FsrVersion => {
            let (mut names, at) = match c.maker {
                Maker::Amd if c.fsr4_offered() => fixed(&["FSR 4", "FSR 3.1"], usize::from(!c.fsr4)),
                // (A card not made for FSR 4: FSR 3.1 by itself, 2026-12-26.)
                Maker::Amd => fixed(&["FSR 3.1"], 0),
                Maker::NvidiaRtx => {
                    let ready = crate::launcher::pc::dlss::folder()
                        .is_some_and(|d| crate::launcher::pc::dlss::missing(&d).is_empty());
                    let dlss = if ready { "DLSS" } else { t("launcher.dlss.files_missing") };
                    fixed(&[dlss, "FSR 3.1"], usize::from(!c.dlss))
                }
                Maker::Other => fixed(&["FSR 3.1"], 0),
            };
            // Intel XeSS last, where cmac plays with Ready Check's XeSS
            // (vodka 0.8.1's XeSS upscaler, 2026-12-19).
            if !xess_sr_offered(c) {
                return (names, at);
            }
            names.push("XeSS".to_owned());
            let at = if c.xess_sr { names.len() - 1 } else { at };
            (names, at)
        }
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
        // (LARP More Better's five only where cmac plays, 2026-12-22.)
        What::MediumGraphics => {
            let offered = super::more_better::offered(c);
            fixed(&GRAPHICS.map(|(_, name, _)| name)[..offered], if c.graphics < offered { c.graphics } else { CONSOLE_GRAPHICS })
        }
        // Levels where cmac plays, Off / On on an AMD card (2026-12-06).
        What::RayTracing => fixed(&RT_LEVELS.map(|(_, name)| name), c.rt_level.min(RT_LEVELS.len() - 1)),
        // The sort of ray tracing (2026-12-13): a value of F1's the three do
        // not name shows as its nearest.
        What::RtParts => fixed(&RT_PARTS.map(|(_, name)| name), c.rt_parts_shown()),
        What::Sharpen => fixed(&SHARPEN.map(|(_, name)| name), c.sharpen.min(SHARPEN.len() - 1)),
        What::Neural => fixed(&super::choices::NEURAL.map(|(_, name)| name), c.neural.min(super::choices::NEURAL.len() - 1)),
        What::XessFg => fixed(&super::choices::XESS_FG.map(|(_, name)| name), c.xess_fg.min(super::choices::XESS_FG.len() - 1)),
        What::FgBackend => fixed(&super::choices::FG_BACKEND.map(|(_, name)| name), c.fg_backend.min(super::choices::FG_BACKEND.len() - 1)),
        What::MfgUnlocker => fixed(&["Off", "On"], usize::from(c.mfg_unlocker)),
        What::Int8 => fixed(&super::choices::INT8.map(|(_, name)| name), c.int8.min(super::choices::INT8.len() - 1)),
        What::Draw => fixed(&super::choices::DRAW.map(|(_, name)| name), c.draw.min(super::choices::DRAW.len() - 1)),
        // PS5 Pro where cmac plays (2026-12-19, vodka 0.8.0's console
        // profile): the Series X with the Pro's levels (`profiles::PRO`).
        What::Console => fixed(&["Xbox Series X", "Xbox Series S", "PS5 Pro"], if profiles::pro_active(c) { 2 } else { usize::from(c.series_s) }),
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
    // DLSS 5's eight controls (2026-12-22).
    if let Some(n) = neural_row(what) {
        c.neural_more[n] = at.min(super::choices::NEURAL_ROWS[n].values.len() - 1);
        return;
    }
    match what {
        // (Cmac's order, [`NV_LADDER`], 2026-12-08.)
        What::Fsr => c.fsr = NV_LADDER[at.min(NV_LADDER.len() - 1)],
        // Off, or the frames shown to each of the game's (2026-12-08).
        What::FramegenLevel => {
            c.framegen = at > 0;
            if at > 0 {
                // (Up to 6x since 2026-12-22, 4x before: the 2x cap of cmac
                // on an AMD card went with CMAC for AMD, 2026-12-11.)
                c.framegen_times = (at + 1).min(usize::from(c.framegen_times_most())) as u8;
            }
        }
        What::Reflex => c.reflex = at.min(REFLEX.len() - 1),
        What::AntiLag => c.antilag = at == 1,
        What::PerfOverlay => c.perf_overlay = at.min(PERF_OVERLAY.len() - 1),
        What::FsrVersion => {
            // XeSS is the one after the maker's ([`xess_sr_offered`]).
            let makers = if c.maker == Maker::Other || c.maker == Maker::Amd && !c.fsr4_offered() { 1 } else { 2 };
            c.xess_sr = xess_sr_offered(c) && at >= makers;
            if !c.xess_sr {
                match c.maker {
                    Maker::Amd => c.fsr4 = at == 0 && c.fsr4_offered(),
                    Maker::NvidiaRtx => c.dlss = at == 0,
                    Maker::Other => {}
                }
            }
        }
        What::FramegenTimes => c.framegen_times = 2 + at.min(2) as u8,
        What::Output => c.output = at.min(OUTPUTS.len() - 1),
        What::MediumGraphics => super::more_better::choose(c, at.min(super::more_better::offered(c) - 1)),
        What::RayTracing => {
            c.rt_level = at.min(RT_LEVELS.len() - 1);
            c.ray_tracing = c.rt_level > 0;
        }
        // (Only a pick changes the kept value: F1's shadows alone stays
        // until another is picked here, 2026-12-13.)
        What::RtParts => c.rt_parts = RT_PARTS[at.min(RT_PARTS.len() - 1)].0.to_owned(),
        What::Sharpen => c.sharpen = at.min(SHARPEN.len() - 1),
        What::Neural => c.neural = at.min(super::choices::NEURAL.len() - 1),
        What::XessFg => c.xess_fg = at.min(super::choices::XESS_FG.len() - 1),
        What::FgBackend => c.fg_backend = at.min(super::choices::FG_BACKEND.len() - 1),
        What::MfgUnlocker => c.mfg_unlocker = at == 1,
        What::Int8 => c.int8 = at.min(super::choices::INT8.len() - 1),
        What::Draw => c.draw = at.min(super::choices::DRAW.len() - 1),
        What::Console => profiles::console(c, at),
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
        // The opening tune (2026-12-12).
        What::ThemeTune => &mut c.theme_tune,
        What::OpeningFilm => &mut c.opening_film,
        // The saves choice for the next Play (2026-12-12; Import a save is
        // turned on through its folder, `toggle_saves`).
        What::FreshGame => &mut c.fresh_game,
        What::ImportSave => &mut c.import_save,
        _ => return None,
    })
}

/// A click on the saves choice's switches (2026-12-12, `super::saves`): one
/// at a time; Import a save asks for its folder as it is turned on, and stays
/// off where none is picked. The rest of the switches just flip.
fn toggle_saves(window: HWND, what: What) {
    let import_on = with(|s| s.choices.import_save).unwrap_or(false);
    let folder = if what == What::ImportSave && !import_on {
        match pick_folder(window, t("launcher.pick.save_title")) {
            Some(folder) => Some(folder),
            None => return,
        }
    } else {
        None
    };
    with(|s| {
        let c = &mut s.choices;
        match what {
            What::FreshGame => {
                c.fresh_game = !c.fresh_game;
                if c.fresh_game {
                    c.import_save = false;
                }
            }
            _ => match folder {
                Some(folder) => {
                    c.import_from = folder;
                    c.import_save = true;
                    c.fresh_game = false;
                }
                None => c.import_save = false,
            },
        }
    });
}

/// The saves choice was taken by the Play now starting (`super::start`,
/// 2026-12-12): turned off and kept so, so the next Play starts with the
/// saves as this one leaves them.
pub(super) fn saves_used(window: HWND) {
    let Some(c) = with(|s| {
        s.choices.fresh_game = false;
        s.choices.import_save = false;
        s.choices.clone()
    }) else {
        return;
    };
    if let Err(e) = keep(&c) {
        ask::tell(window, not_saved_box(&e));
    }
    again(window);
}

/// A folder picked in Windows' own Explorer-style folder dialog (its
/// address bar, side panel, search and recent places), with `title` over it,
/// or `None` if none was picked. Since 2026-12-18 (the owner: (words left out)
///):
/// the old tree dialog only where this one cannot be made.
fn pick_folder(window: HWND, title: &str) -> Option<String> {
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND as Owner};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    use windows::core::{HRESULT, HSTRING};
    // SAFETY: COM for this thread around the dialog, balanced; the dialog
    // and its result are released when dropped; the path it gives is ours to
    // free, read up to its end first.
    let picked = unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let picked = (|| -> windows::core::Result<String> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.Show(Some(Owner(window)))?;
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0 as *const _));
            text.map_err(|_| windows::core::Error::from(HRESULT(-1)))
        })();
        if com.is_ok() {
            CoUninitialize();
        }
        picked
    };
    match picked {
        Result::Ok(path) => (!path.is_empty()).then_some(path),
        // Closed or cancelled: nothing picked.
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => None,
        Err(e) => {
            tracing::warn!(error = %e, "the folder dialog could not be shown; the older one is used");
            pick_folder_tree(window, title)
        }
    }
}

/// The older tree dialog (2026-12-12 to 2026-12-18), where Windows cannot
/// make the Explorer-style one.
fn pick_folder_tree(window: HWND, title: &str) -> Option<String> {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Shell::{BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW};
    let title = wide(title);
    let mut path = vec![0u16; 1024];
    let info = BROWSEINFOW { hwndOwner: window, lpszTitle: title.as_ptr(), ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE, ..Default::default() };
    // SAFETY: COM for this thread around the dialog (its new style needs
    // it), balanced; a filled description whose buffers outlive the call; the
    // item list the dialog gives is ours to free.
    unsafe {
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let list = SHBrowseForFolderW(&info);
        let got = !list.is_null() && SHGetPathFromIDListW(list, path.as_mut_ptr()) != 0;
        if !list.is_null() {
            CoTaskMemFree(list as *const _);
        }
        if com >= 0 {
            CoUninitialize();
        }
        if !got {
            return None;
        }
    }
    let n = path.iter().position(|&c| c == 0).unwrap_or(0);
    (n > 0).then(|| String::from_utf16_lossy(&path[..n]))
}

/// Whether it can be used: some need the upscaler, some nothing running
/// (except `Play`, which acts as `CANCEL` while a build/warm progress job runs).
/// A stepper row's choice `at` made in `c` ([`choose`]), as the page's arrows and
/// segments make it; the Extra box's new text where the choice changed `c.extra`.
/// (2026-12-22, the user on an RX 7900 XTX: PS5 Pro (words left out). The Console
/// row's Pro writes its levels into `extra`, and [`saved`] reads `extra` back from
/// the Extra box: the box still held the old text, so the levels went and the row
/// showed the Series X again, on every card.) The console row is one of Undo's, as
/// on the profile menu's path.
fn pick(what: What, at: usize, c: &mut Choices) -> Option<String> {
    if what == What::Console {
        profiles::keep_for_undo(c);
    }
    let before = c.extra.clone();
    choose(what, at, c);
    (c.extra != before).then(|| c.extra.clone())
}

/// After [`pick`]: the Extra box given the choice's new text (`extra`) before the
/// choices are kept from the boxes ([`saved`]).
fn picked(window: HWND, extra: Option<String>) {
    if let Some(extra) = extra {
        set_text(window, EXTRA, &extra);
    }
    saved(window);
}

fn usable(what: What, c: &Choices, has_progress: bool) -> bool {
    // The upscaler and frame generation stay usable as a Series S where the
    // CMAC engine plays (2026-12-12, the to-do list: "fg in launcher is locked
    // and unable to use when on series s ... make sure you can change and not
    // greyed out"): it runs DLSS and its frame generation with the Series S
    // console (`cmac::cmac_env`, since 2026-12-06), so only the rows were
    // locked (every card since 2026-12-22, one engine for both makers).
    match what {
        What::Fsr => true,
        What::FsrVersion | What::Framegen | What::FramegenLevel | What::Sharpen => c.fsr != 0,
        // DLSS 5 runs on DLSS's picture: an RTX card upscaling by DLSS.
        // (With a DLSS 5 runtime installed in Ready Check since 2026-12-19,
        // the add-ons audit, as the other components' rows: without one the
        // engine has nothing to load. Its line says what to install.)
        What::Neural => c.maker == Maker::NvidiaRtx && c.fsr != 0 && c.uses_dlss() && super::cmac::neural_installed(),
        // DLSS 5's eight controls (2026-12-22): where DLSS 5 can be used, and
        // with it on (as vodka 10616aa: `catalog::entries` shows them only
        // then, and they are greyed where DLSS 5's own row is).
        row if neural_row(row).is_some() => c.neural != 0 && usable(What::Neural, c, has_progress),
        // The optional components' rows (2026-12-19): each with its
        // component installed in Ready Check, on a card it works on, with
        // what it needs on (as `cmac::menu_component_choices` hands them).
        What::XessFg => c.fsr != 0 && super::addons::installed("xess").is_some(),
        What::FgBackend => c.maker == Maker::NvidiaRtx && super::addons::installed("streamline").is_some(),
        What::MfgUnlocker => {
            c.maker == Maker::NvidiaRtx
                && super::cmac::this_card_takes_mfg_unlocker()
                && c.fg_backend == 1
                && super::addons::installed("streamline").is_some()
                && super::addons::installed("mfg").is_some()
        }
        What::Int8 => {
            c.maker == Maker::NvidiaRtx
                && !super::cmac::this_card_runs_dlss_g()
                && c.fsr != 0
                && c.uses_dlss()

                && super::addons::installed("dlss-int8").is_some()
        }
        What::Draw => true,
        // (Reflex is NVIDIA's: an RTX card's alone, 2026-12-08.)
        What::Reflex => c.maker == Maker::NvidiaRtx,
        // (AMD Anti-Lag 2: an AMD card's, 2026-12-10.)
        What::AntiLag => c.maker == Maker::Amd,
        // (The engine row, 2026-12-10, went with CMAC for AMD, 2026-12-11.)
        // (As a Series S too where the CMAC engine plays, 2026-12-12, above.)
        What::FramegenTimes | What::FramegenTarget => c.fsr != 0 && c.framegen,
        // (Not while an update is put in place, 2026-12-10.)
        What::Play => (!BUSY.load(Ordering::Acquire) || has_progress) && !super::update::installing(),
        // (Never while updates are off, `update::LIVE`, 2026-12-10.)
        What::UpdateCheck => super::update::LIVE && !BUSY.load(Ordering::Acquire) && !super::update::installing(),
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
/// finds it), in a line with the card's and the processor's names (in
/// English: it goes to the log; [`found_rows`] are the rows people read).
pub(super) struct Found {
    pub line: String,
}

pub(super) fn found() -> &'static Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(|| {
        use crate::launcher::pc as maker;
        let pc = maker::pc();
        let mut line = format!("Detected: {}", maker::found());
        if !pc.cpu.may_use_e_cores() {
            line.push_str("  \u{b7}  E-cores off (AMD CPU)");
        }
        Found { line }
    })
}

/// A play's line in its log: which of Home's choices of the picture it is played with
/// (2026-12-23, `session::PICTURE`).
pub(super) fn picture_line(c: &Choices) -> String {
    format!("{}{}", session::PICTURE, profiles::look_word(c))
}

/// The Home screen's "Detected hardware" rows: name, value, colour (in the
/// display language, made when drawn).
///
/// Where cmac plays (2026-12-08, the user: (words left out)
///): the card, its memory, the
/// processor, its cores, the memory, the screen and the DLSS files (an RTX
/// card's) or the upscaler; not the makers (the names say them) nor the
/// E-cores, which Mudskipper's engine's thread placement alone reads. On
/// every engine since 2026-12-10 (the user: (words left out)
///).
fn found_rows(c: &Choices) -> Vec<(String, String, u32)> {
    use crate::launcher::pc::{self as maker, gigabytes};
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
        // (What is fitted since 2026-12-22, `pcchecks::memory_gb`: 32 GB stood here as 31.)
        let fitted = super::pcchecks::memory_gb(ram, super::pcchecks::fitted_memory_kb());
        rows.push((t("launcher.row.memory").into(), format!("{fitted} GB"), INK));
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
    use crate::launcher::pc::dlss;
    match dlss::folder() {
        Some(dir) => {
            let lacking = dlss::missing(&dir);
            (lacking.is_empty(), dir, lacking)
        }
        None => (false, std::path::PathBuf::new(), dlss::FILES.to_vec()),
    }
}

/// The Home screen's "Current settings" rows for `c`: what the next run gets
/// (2026-12-08 where cmac plays, the user: (words left out)
///; on every engine since 2026-12-10, "same for current
/// settings"): the upscaler with what upscales in one, frame generation, the
/// cap, Reflex on an RTX card or Anti-Lag 2 on an AMD one, the output, ray
/// tracing and the graphics; the console only when it is the Series S.
fn settings_rows(c: &Choices) -> Vec<(String, String, u32)> {
    // (The upscaler as a Series S too where the CMAC engine plays, which runs
    // it there; 2026-12-12, as in `usable`.)
    let fsr_on = c.fsr != 0;
    let mut rows: Vec<(String, String, u32)> = Vec::new();
    // What upscales with the profile in one ("DLSS Balanced", "FSR 4
    // Balanced"), teal where it is the card's own (DLSS, FSR 4 on AMD).
    let name = shown(PROFILES[c.fsr.min(PROFILES.len() - 1)].1);
    let fsr4 = c.uses_fsr4();
    let upscaler = if !fsr_on {
        t("launcher.value.game_own").to_owned()
    } else if c.uses_dlss() {
        name.replacen("FSR", "DLSS", 1)
    } else {
        name.replacen("FSR", if fsr4 { "FSR 4" } else { "FSR 3.1" }, 1)
    };
    rows.push((t("launcher.row.upscaler").into(), upscaler, if fsr_on && (c.uses_dlss() || fsr4) { TEAL } else { INK }));
    let framegen = c.framegen && fsr_on;
    // (2x, 3x or 4x: cmac on an AMD card's 2x cap went with CMAC for AMD,
    // 2026-12-11.)
    // (Up to 6x where cmac plays, 2026-12-22: `framegen_times_in_effect`.)
    let times = c.framegen_times_in_effect();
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

/// The engine the next run plays, as the top bar and Home say it under the name.
fn engine_tag(c: &Choices) -> &'static str {
    if super::cmac::native::chosen(c) { super::cmac::native::NAME } else { t("launcher.engine.cmac") }
}


/// The launcher's version as shown: "v1.0" for 1.0.0 (2026-12-08, the user:
/// (words left out)), and the third number too once it is not 0:
/// "v1.1.1" for 1.1.1 (2026-12-08 evening, the user: (words left out)
///; before, a patch release still read "v1.1").
fn version() -> &'static str {
    // 2026-12-17. Distinguish the local trial from the public package,
    // without changing Cargo's version or the public updater channel.
    if option_env!("MUD_COMPONENTS_HASH").is_some() {
        // (From the package version since 2.0, 2026-12-18.)
        return concat!("v", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"), " trial");
    }
    const SHORT: &str = concat!("v", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
    // (With its `-rc.1`, 2026-12-26: a release candidate is told apart from the release.)
    const FULL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
    if env!("CARGO_PKG_VERSION_PATCH") == "0" && env!("CARGO_PKG_VERSION_PRE").is_empty() { SHORT } else { FULL }
}

/// What the next start passes to the engine it plays, in a line (2026-12-07,
/// plan UI-11: it stood under Play's help; the Settings page shows it with the
/// launch overrides).
fn passes(c: &Choices) -> String {
    let passed: Vec<String> = super::cmac::passed(c);
    if passed.is_empty() { String::new() } else { tf("launcher.passes", &[&passed.join(", ")]) }
}

// ---- For the pages (2026-12-10, the launcher rework) -----------------------
//
// What the pages that are files of their own (`page_home.rs`, `page_info.rs`
// and the three others) may use of the window. A function that takes a
// window locks the window's state: those are for a page's `click` and
// `wheel`, never for its `draw`. The others only read what they are given,
// and are safe anywhere. Besides these: `status`, `say`, `yes`, `browse`,
// `open_link`, `open_folder`, `open_logs`, `pick_file`, `switch_page` and
// `again` (all take the window; a folder is picked with
// `runtimes::pick_folder` since 2026-12-10), and `engine_tag`,
// `version`, `DISCORD_URL` and `INFO_KEYS` (safe anywhere).

// (`HEADLINE`, the bottom bar's line kept for Home's line of state, went
// with that line, 2026-12-11: the user found it "too messy".)

/// Home: what the launcher found of this PC, one row each: its name, its
/// value, and the value's colour (`0xRRGGBB`). Safe in `draw`.
// (For the Home page.)
#[allow(dead_code)]
fn pc_rows(c: &Choices) -> Vec<(String, String, u32)> {
    found_rows(c)
}

/// "Next run": what the next run gets, one row each: its name, its value,
/// and the value's colour (`0xRRGGBB`). Safe in `draw`. (For the left
/// panel since 2026-12-11; Home's before.)
fn next_run_rows(c: &Choices) -> Vec<(String, String, u32)> {
    let mut rows = settings_rows(c);
    // 2026-12-17. Reflect the short-lived RTX selector in Next run. The
    // persistent Settings page remains editable independently. Where a
    // manual override is present, flag it instead of promising a value.
    // (2026-12-18: a named mode alone; the default one takes the player's
    // Settings for these, `cmac::trial_pins`.)
    if super::cmac::trial_pins(c) {
        let mode = super::cmac::trial_mode(c).unwrap_or_default();
        let reflex = if matches!(mode.as_str(), "r16-best" | "r16-queue" | "r16-trace" | "r16-promoted" | "r16-play") { "Off" } else { "On" };
        let extra = c.extra.to_ascii_uppercase();
        for (row, (value, key)) in rows.iter_mut().zip([
            (if c.uses_dlss() { "DLSS Quality K" } else { "Quality" }, "CMAC_UPSCALER"),
            ("Off", "CMAC_FRAME_GENERATION"), ("Uncapped", "CMAC_FRAME_RATE"), (reflex, "CMAC_REFLEX")
        ]) {
            row.1 = if extra.contains(key) { "Extra".into() } else { value.into() };
            row.2 = TEAL;
        }
    }
    rows
}

/// Whether the game is chosen: its executable is there. Safe in `draw`.
// (For the Home page.)
#[allow(dead_code)]
fn game_chosen(c: &Choices) -> bool {
    Path::new(&c.exe).is_file()
}

// (`EngineChoice`, `engine_choice` and `choose_engine`, the engine choice an
// AMD card had on Home, went with CMAC for AMD on 2026-12-11.)

// (`headline_now`, the bottom bar's line for Home's line of state, went
// with that line, 2026-12-11.)

/// The logo's picture, for `ui.c.image(logo(), at)` (square). Safe in `draw`.
// (For the Home and Info pages.)
#[allow(dead_code)]
fn logo() -> usize {
    assets().logo
}

/// Opens the Settings page at a tab, with the whole of it to be seen: no
/// search and no filter left on. Takes the window: for `click`.
fn open_settings(window: HWND, tab: Tab) {
    settings::whole(window);
    if with(|s| std::mem::replace(&mut s.tab, tab) != tab).unwrap_or(false) {
        kit::scroll_to(settings::ROWS, 0);
        kit_tables().restart(settings::tab_key(), 0.0, now_ms());
    }
    switch_page(window, Page::Settings);
    again(window);
}

/// Where the GitHub button leads; `None` until the repository is public:
/// the button then says "coming soon". Safe in `draw`.
// (For the Info page.)
#[allow(dead_code)]
fn github_link() -> Option<&'static str> {
    link_of(What::Github)
}

/// Whether the launcher looks for updates (`update::LIVE`); `false` while
/// the repository is private: Updates then says "coming soon". Safe in `draw`.
// (For the Info page.)
#[allow(dead_code)]
fn updates_live() -> bool {
    super::update::LIVE
}

/// Looks for a newer Mudskipper because the player asked, and says what it
/// found; nothing where updates are off ([`updates_live`]). Takes the
/// window: for `click`.
// (For the Info page.)
#[allow(dead_code)]
fn check_for_updates(window: HWND) {
    if updates_live() && with(|s| usable(What::UpdateCheck, &s.choices, s.progress.is_some())).unwrap_or(false) {
        act(window, What::UpdateCheck);
    }
}

/// Rows that set Mudskipper's own renderer, which the NVIDIA engine (cmac,
/// its own renderer) does not take.
fn mudskipper_only(what: What) -> bool {
    matches!(
        what,
        What::Fast | What::Stream | What::Soft | What::GpuOpt | What::SlowCores | What::Safe | What::FramegenTarget
    )
}
// (Restore defaults left the list 2026-12-08: it sets cmac's choices too.)

/// The variable a row sets, for the inspector's Advanced line: Mudskipper's
/// (`choices.rs`), or the NVIDIA engine's (`cmac.rs`).
fn advanced(what: What, cmac: bool) -> Option<&'static str> {
    if cmac {
        return match what {
            What::Fsr => Some("CMAC_UPSCALER_SCALE"),
            What::FsrVersion => Some("CMAC_UPSCALER, CMAC_FSR_VERSION"),
            What::Framegen | What::FramegenTimes | What::FramegenLevel => Some("CMAC_FRAME_GENERATION"),
            // (Cmac's own rows, 2026-12-08.)
            What::Reflex => Some("CMAC_REFLEX"),
            // (`CMAC_ANTILAG2`, cmac on an AMD card's, went with CMAC for
            // AMD, 2026-12-11; back 2026-12-22, one engine for both makers.)
            What::AntiLag => Some("CMAC_ANTILAG2"),
            What::PerfOverlay => Some("CMAC_PERF_OVERLAY"),
            What::Output => Some("CMAC_RESOLUTION"),
            What::Cap => Some("CMAC_FRAME_RATE"),
            What::Console => Some("--console series-s"),
            What::Borderless => Some("CMAC_DISPLAY_MODE"),
            What::RayTracing => Some("CMAC_RT"),
            What::MediumGraphics => Some("CMAC_GRAPHICS_PRESET"),
            What::Sharpen => Some("CMAC_SHARPENING"),
            // (The optional components' rows, 2026-12-19.)
            What::XessFg => Some("CMAC_XESS_FG, CMAC_XESS_PATH"),
            What::FgBackend => Some("CMAC_FG_BACKEND, CMAC_STREAMLINE_DIR"),
            What::MfgUnlocker => Some("CMAC_MFG_UNLOCKER, CMAC_MFG_UNLOCKER_DIR"),
            What::Int8 => Some("CMAC_DLSS_INT8, CMAC_DLSS_INT8_DIR"),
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
        What::RayTracing => Some("MUD_RT_HOST, MUD_BVH_BUILDER"),
        // (Taken from the menu's file at the start, 2026-12-13.)
        What::RtParts => Some("MUD_RT_PARTS"),
        What::MediumGraphics => Some("MUD_TITLE_QUALITY"),
        What::SlowCores => Some("MUD_TITLE_SLOW_CORES"),
        // (AMD Anti-Lag 2 on Mudskipper's own engine, 2026-12-10.)
        What::AntiLag => Some("MUD_ANTILAG"),
        What::Stream => Some("MUD_TITLE_STREAM_RING"),
        What::Soft => Some("MUD_SOFT_PAGES"),
        _ => None,
    }
}

/// A row's help for the engine the next run plays: where the NVIDIA engine
/// (cmac) does a thing otherwise, or its F1 menu has it otherwise, it says so.
/// (Cmac on an AMD card's own help, 2026-12-10, went with CMAC for AMD on
/// 2026-12-11.)
fn help_text(what: What, cmac: bool) -> String {
    if !cmac {
        return lang::help(what).to_owned();
    }
    let own = match what {
        What::FsrVersion => Some("launcher.cmac.fsr_version"),
        What::Framegen => Some("launcher.cmac.framegen"),
        What::FramegenTimes => Some("launcher.cmac.framegen_times"),
        What::FramegenTarget => Some("launcher.cmac.framegen_target"),
        What::Sharpen => Some("launcher.cmac.sharpen"),
        What::Neural => Some("launcher.cmac.neural"),
        What::Draw => Some("launcher.cmac.draw"),
        What::Cap => Some("launcher.cmac.cap"),
        What::MediumGraphics => Some("launcher.cmac.graphics"),
        What::Log => Some("launcher.cmac.log"),
        _ => None,
    };
    match own {
        Some(key) => t(key).to_owned(),
        None if mudskipper_only(what) => tf("launcher.cmac.only", &[&lang::help(what)]),
        None => lang::help(what).to_owned(),
    }
}

// (`dlss_ready`, the bottom bar's own look at DLSS's files, went on
// 2026-12-10, the shell's joins: the chip follows the Components page.)


/// The whole window, through the kit (2026-12-10, the launcher rework):
/// what stands behind, the open page, the top bar with the tabs, the left
/// panel, the bottom bar, the toasts, and a box over it all (`ask`).
// (The window itself draws all but the ground since 2026-12-11, `render`:
// the whole is the pictures' and the tests'.)
#[cfg(test)]
fn draw(ui: &mut Ui, s: &State) {
    shell::backdrop(ui);
    draw_over(ui, s);
}

/// `draw` less what stands behind the pages, which the window keeps drawn
/// from one frame to the next ([`render`], 2026-12-11).
fn draw_over(ui: &mut Ui, s: &State) {
    s.edits.set(NO_EDITS);
    // The first setup stands in the window's place (2026-12-22, `setup`).
    if setup::open() {
        setup::draw(ui, s);
        toasts_over(ui, s);
        return over_all(ui, s);
    }
    // The open page slides up 12 units and fades in as it opens. Text has
    // no alpha of its own: a sheet of the ground's colour over the page,
    // thinner and thinner, is the fade.
    let shown = ui.anim(page_key(), 1.0, kit::PAGE_MS);
    // How far the left panel is slid in (2026-12-12): the page beside it.
    let side = (SIDE_W as f32 * ui.anim(panel_key(), if s.panel { 1.0 } else { 0.0 }, PANEL_MS)).round() as i32;
    SIDE_NOW.store(side, Ordering::Relaxed);
    // (The page's area as large as the layout is now: 2026-12-11.)
    // (Less the first setup's quiet offer under Home, 2026-12-22.)
    let whole_page = page_area_at(side);
    let page = setup::offer_room(s.page, whole_page);
    let area = [page[0], page[1] + ((1.0 - shown) * 12.0).round() as i32, page[2], page[3]];
    ui.bound(page);
    // The readiness checks, once for this paint: the bottom bar's. (No page
    // asks for its line since Home's line of state went, 2026-12-11.)
    let checks = shell::readiness(&shell::seen(s));
    // (The progress banner over the page went on 2026-12-18, the user:
    // (words left out): the bottom bar
    // shows the same progress.)
    match s.page {
        Page::Home => page_home::draw(ui, area, &s.choices),
        Page::Saves | Page::Mods => library::draw(ui, area, s),
        Page::Market => page_market::draw(ui, area, s),
        Page::Achievements => page_achievements::draw(ui, area),
        Page::Benchmark => page_benchmark::draw(ui, area, &s.choices),
        Page::Checks => page_checks::draw(ui, area, &s.choices),
        // (Components fold into Ready Check, 2026-12-18.)
        Page::Runtimes => page_checks::draw(ui, area, &s.choices),
        Page::Info => page_info::draw(ui, area, &s.choices),
        Page::Console => {
            let inner = ui.page_header(area, t("launcher.nav.console"), t("launcher.console.subtitle"));
            page_console::draw(ui, inner, &s.choices);
        }
        Page::Settings => settings::draw(ui, area, s),
    }
    ui.unbound();
    setup::offer(ui, s.page, whole_page);
    ui.sheet(whole_page, kit::NIGHT, 1.0 - shown);
    // The text boxes are real controls over the painting, which neither
    // slide nor fade: they come once the page is in place.
    if shown < 1.0 {
        s.edits.set(NO_EDITS);
    }
    shell::top_bar(ui, s, side);
    // (The handle first: the panel covers its inner end, 2026-12-12.)
    shell::panel_handle(ui, s, side);
    shell::left_panel(ui, s, side);
    shell::bottom_bar(ui, s, &checks);
    toasts_over(ui, s);
    // The Play settings menu over it all while it is open (2026-12-18):
    // only its choices answer the mouse and the keys.
    if play_menu::is_open() && !ask::modal() {
        ui.cover();
        play_menu::draw(ui);
    }
    over_all(ui, s);
}

/// The toasts over the page, or over the first setup (2026-12-22, `ask`),
/// under the Play settings menu and a box. A text box under one is a control
/// of its own that would stand over it: gone meanwhile.
fn toasts_over(ui: &mut Ui, s: &State) {
    if let Some(at) = ask::toasts(ui) {
        let under = |r: &Rect| r[0] < at[0] + at[2] && at[0] < r[0] + r[2] && r[1] < at[1] + at[3] && at[1] < r[1] + r[3];
        s.edits.set(s.edits.get().map(|r| r.filter(|r| !under(r))));
    }
}

/// What lies over the pages and over the first setup alike: a box, the keys'
/// ring, the window's edge and the opening's fade.
fn over_all(ui: &mut Ui, s: &State) {
    // A box over everything while it is open (2026-12-22, `ask`; it covers
    // what is under it itself, and fades as it goes).
    if ask::modal() {
        s.edits.set(NO_EDITS);
    }
    ask::draw(ui, s.progress.as_ref());
    controls::ring(ui);
    // A thin edge around the frameless window.
    ui.c.stroke_round_argb([0, 0, lw() - 1, lh() - 1], 0, 1.0, 0x26ffffff);
    // The opening's fade from black over it all (2026-12-12, [`OPENING`]);
    // the text boxes, real controls that cannot fade, come once it is done.
    let dark = 1.0 - ui.anim(open_key(), 1.0, OPEN_FADE_MS);
    ui.sheet([0, 0, lw(), lh()], 0x000000, dark);
    if dark > 0.004 {
        s.edits.set(NO_EDITS);
    }
}

/// The window's timer, which runs only while something moves slowly (a
/// pulse, a job's sheen) and as a stand-in where the frame clock cannot run
/// ([`paint`]).
const TICK: usize = 1;

// The fish's glow and what can be seen of the window (2026-12-12, the user:
// (words left out)
//): the glow breathes only while the launcher is the window in
// front, and follows the game's music only while nothing covers it, so a
// launcher behind the game never paints for it (the game may need the
// processor). Where the glow would move and may not, a slow look (twice a
// second, [`SIGHT_TICK`]) paints again once it may.

/// The window cannot be seen (hidden, minimised, or covered by the window in
/// front), can be seen, or is the window in front: [`sight_of`].
const HIDDEN: u8 = 0;
const SEEN: u8 = 1;
const FRONT: u8 = 2;
/// What the last paint found of the window ([`sight_of`]); hidden in the
/// tests, where the glow stands still.
static SIGHT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(HIDDEN);
/// The last paint held the glow still for want of sight.
static GLOW_HELD: AtomicBool = AtomicBool::new(false);
/// The timer that looks again ([`GLOW_HELD`]).
const SIGHT_TICK: usize = 2;

/// What can be seen of `window` now ([`HIDDEN`], [`SEEN`], [`FRONT`]).
fn sight_of(window: HWND) -> u8 {
    // SAFETY: plain questions about windows; a closed one answers no.
    unsafe {
        if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return HIDDEN;
        }
        let front = GetForegroundWindow();
        if front == window || front.is_null() {
            return FRONT;
        }
        let (mut ours, mut theirs) = (RECT::default(), RECT::default());
        if GetWindowRect(window, &mut ours) == 0 || GetWindowRect(front, &mut theirs) == 0 {
            return SEEN;
        }
        let covered = theirs.left <= ours.left && theirs.top <= ours.top && theirs.right >= ours.right && theirs.bottom >= ours.bottom;
        if covered { HIDDEN } else { SEEN }
    }
}

/// What the paint now under way found of the window, for the glow.
fn sight() -> u8 {
    SIGHT.load(Ordering::Relaxed)
}

/// The glow would move but may not ([`GLOW_HELD`]).
fn glow_held() {
    GLOW_HELD.store(true, Ordering::Relaxed);
}

/// Whether the glow may move with the window at `sight`: with the game's
/// `music`, wherever it can be seen; its breath wherever it can be seen too,
/// but only in front while a game is `playing` (its processor is the game's).
/// (The breath was in front only until 2026-12-12, the user: (words left out)
///: a launcher beside another window
/// stood still.)
fn glow_may_move(sight: u8, music: bool, playing: bool) -> bool {
    if music || !playing { sight >= SEEN } else { sight == FRONT }
}

// The frame clock (2026-12-11, the user: (words left out)
//): while something eases to
// its place, a thread of its own asks the window for a frame once each of
// the screen's refreshes (60 a second at least), on time to the
// millisecond: Rust's `thread::sleep` waits on Windows' high-resolution
// timer, so neither `timeBeginPeriod` nor the 15.6 ms system tick is in the
// way. A frame is painted when the window's thread is free (a paint takes
// about 5 ms since the same day, `render`); the clock stops as soon as a
// paint shows nothing moving, so an idle window costs nothing.

/// The frame clock runs.
static TICKING: AtomicBool = AtomicBool::new(false);
/// The frame clock's period now, in microseconds.
static PERIOD_US: AtomicU32 = AtomicU32::new(16_667);
/// The window the frame clock asks for frames (its handle as a number).
static TICKS_FOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The frame clock's thread, once started; `None` where it could not be.
static TICKER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();

/// The refresh rate of the screen `window` is on (Hz); 0 where Windows does
/// not say.
fn refresh_hz(window: HWND) -> u32 {
    // SAFETY: structures of ours for Windows to fill, sized as it asks.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
        let device = if !monitor.is_null() && GetMonitorInfoW(monitor, (&raw mut info).cast()) != 0 { info.szDevice.as_ptr() } else { null() };
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        if EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &mut mode) != 0 { mode.dmDisplayFrequency } else { 0 }
    }
}

/// How long a frame takes to paint lately, in microseconds (0 before the
/// first), kept by [`render`] (2026-12-11).
static PAINT_US: AtomicU32 = AtomicU32::new(0);

/// The time between two frames on a screen refreshed `hz` times a second
/// where a paint takes `paint_us`: a whole number of refreshes, the fewest
/// a paint fits in with a quarter to spare (frames that keep in step with
/// the screen look smoother than more frames out of step: on a 240 Hz
/// screen a 5.6 ms paint is shown every second refresh, 120 a second,
/// 2026-12-11), never longer than a 60th of a second. A screen slower than
/// 60 Hz or that does not say is taken as 60, one faster than 240 as 240.
fn frame_period(hz: u32, paint_us: u32) -> std::time::Duration {
    let hz = if hz <= 1 { 60 } else { hz.clamp(60, 240) };
    let refresh = 1_000_000 / u64::from(hz);
    let need = u64::from(paint_us) * 5 / 4;
    let most = (16_667 / refresh).max(1);
    let refreshes = need.div_ceil(refresh).clamp(1, most);
    std::time::Duration::from_micros(refresh * refreshes)
}

/// The time between two frames for something that moves all the time
/// (`kit::Motion::Steady`: the fish's breath, a job's sheen; 2026-12-12
/// afternoon, the user: (words left out)): the most whole refreshes of the
/// screen that still make 60 frames a second or more (one on a 60 Hz screen,
/// two on 120 and 144 Hz, four on 240 Hz), or longer where a paint needs it
/// ([`frame_period`]), so an idle launcher in front paints 60 to 120 times
/// a second, in step with the screen, not at every refresh of a fast one.
fn steady_period(hz: u32, paint_us: u32) -> std::time::Duration {
    let hz = if hz <= 1 { 60 } else { hz.clamp(60, 240) };
    let refresh = 1_000_000 / u64::from(hz);
    let refreshes = (u64::from(hz) / 60).max(1);
    frame_period(hz, paint_us).max(std::time::Duration::from_micros(refresh * refreshes))
}

/// Calls `each` once every `period()` while `on` holds, on time: each tick
/// is due a period after the last was due, so a late one does not move the
/// rest; one that falls a whole period behind starts the count again
/// rather than catching up in a burst. (The period is asked again at every
/// tick since 2026-12-12 afternoon: the clock goes between every refresh
/// and about 60 a second, [`steady_period`], without stopping.)
fn tick(period: impl Fn() -> std::time::Duration, on: &AtomicBool, mut each: impl FnMut()) {
    let mut due = std::time::Instant::now() + period();
    while on.load(Ordering::Acquire) {
        let now = std::time::Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        if !on.load(Ordering::Acquire) {
            break;
        }
        each();
        let period = period();
        due += period;
        let now = std::time::Instant::now();
        if due <= now {
            due = now + period;
        }
    }
}

/// The refresh rate the frame clock was started for (Hz, as [`refresh_hz`]
/// gave it), so going between its two paces asks Windows nothing
/// (2026-12-12 afternoon).
static TICK_HZ: AtomicU32 = AtomicU32::new(0);
/// Whether the frame clock runs at the steady pace ([`steady_period`]) or
/// at every refresh a paint fits in ([`frame_period`]) (2026-12-12
/// afternoon).
static TICK_STEADY: AtomicBool = AtomicBool::new(false);

/// Starts the frame clock for `window`, at its screen's refresh (or about
/// 60 a second where `steady`, [`steady_period`]: something that moves all
/// the time, 2026-12-12 afternoon), where it is not running at that pace.
/// False where its thread cannot run (the window's own 15 ms timer stands
/// in then).
fn start_ticking(window: HWND, steady: bool) -> bool {
    let ticker = TICKER.get_or_init(|| {
        let clock = || {
            before_the_workers();
            loop {
                while !TICKING.load(Ordering::Acquire) {
                    std::thread::park();
                }
                // (The pace read at every tick since 2026-12-12 afternoon:
                // it changes as things start and stop easing.)
                let period = || std::time::Duration::from_micros(u64::from(PERIOD_US.load(Ordering::Relaxed)));
                // SAFETY: a window handle may be asked to paint from any
                // thread; one closed by now is refused, harmlessly.
                tick(period, &TICKING, || unsafe {
                    InvalidateRect(TICKS_FOR.load(Ordering::Acquire) as HWND, null(), 0);
                });
            }
        };
        std::thread::Builder::new().name("launcher frames".into()).spawn(clock).ok().map(|h| h.thread().clone())
    });
    let Some(ticker) = ticker else { return false };
    let starting = !TICKING.load(Ordering::Acquire) || TICKS_FOR.load(Ordering::Acquire) != window as usize;
    if starting || TICK_STEADY.load(Ordering::Relaxed) != steady {
        if starting {
            TICK_HZ.store(refresh_hz(window), Ordering::Relaxed);
        }
        let (hz, paint_us) = (TICK_HZ.load(Ordering::Relaxed), PAINT_US.load(Ordering::Relaxed));
        let period = if steady { steady_period(hz, paint_us) } else { frame_period(hz, paint_us) };
        PERIOD_US.store(period.as_micros() as u32, Ordering::Relaxed);
        TICK_STEADY.store(steady, Ordering::Relaxed);
    }
    if starting {
        TICKS_FOR.store(window as usize, Ordering::Release);
        TICKING.store(true, Ordering::Release);
        ticker.unpark();
    }
    true
}

/// Puts this thread (the window's own, or its frame clock's) over the work
/// that fills every core while the game is prepared (2026-12-23, the owner:
/// (words left out)). Both only draw, a millisecond or two a frame.
fn before_the_workers() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    // SAFETY: this thread's own handle; refused, it stays as it was.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
}

/// Stops the frame clock: nothing moves any more.
fn stop_ticking() {
    TICKING.store(false, Ordering::Release);
}

/// A 32-bit picture of ours in memory with a device context over it: GDI+
/// draws straight into its pixels (2026-12-11; a picture in the display's
/// own form, which the window drew into before, has GDI+ read back and
/// write through every shape it draws).
struct Layer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    /// Its pixels, row by row from the top (the film lies over them, 2026-12-26).
    bits: *mut std::ffi::c_void,
}

impl Layer {
    /// A layer `w` x `h` pixels, or `None` where Windows cannot make one.
    fn new(w: i32, h: i32) -> Option<Layer> {
        let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut std::ffi::c_void = null_mut();
        // SAFETY: a memory DC and a DIB section of ours, released in `drop`
        // (or here where one of them could not be made).
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            Some(Layer { dc, bitmap, old, bits })
        }
    }

    /// `what` drawn onto the layer through the kit with `tables` at `now`.
    fn draw(&self, tables: &mut Tables, now: u64, what: impl FnOnce(&mut Ui)) {
        let mut graphics = null_mut();
        // SAFETY: GDI+ over our own live DC, deleted here.
        unsafe {
            if GdipCreateFromHDC(self.dc, &mut graphics) != Ok {
                return;
            }
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            {
                let canvas = Canvas::new(graphics, self.dc);
                let mut ui = Ui::new(&canvas, tables, now);
                what(&mut ui);
                ui.finish();
            }
            GdipDeleteGraphics(graphics);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: our own objects, the bitmap selected out before it goes.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// What a frame is drawn into, kept from one frame to the next (2026-12-11,
/// the user: (words left out)
///; a full paint took 28 ms at the new size, so the
/// window could not keep up with 60 frames a second): the frame itself,
/// and the ground behind every page (the night, its gradient and its two
/// glows, `shell::backdrop`), which never changes and was drawn anew at
/// every paint. Both are made again when the size or the scale changes.
struct Frames {
    /// The size, the scale and the skin it was made for (the skin since
    /// 2026-12-18: a new one is made at once when another is chosen).
    size: (i32, i32, u32, usize),
    frame: Layer,
    ground: Layer,
}

thread_local! {
    /// The window's frames, on the thread that paints (and each test's own).
    static FRAMES: std::cell::RefCell<Option<Frames>> = const { std::cell::RefCell::new(None) };
}

/// One frame of the window, drawn off screen and copied whole to `target`
/// (`w` x `h` pixels) so nothing flickers: the kept ground copied in, then
/// `what` (all but the ground: [`draw_over`]) drawn over it through the kit
/// with `tables` at the time `now`. Taken out of [`paint`] on 2026-12-11 so
/// the frame-time test measures the very code the window paints with.
///
/// # Safety
/// `target` is a live device context `w` x `h` pixels or larger, and GDI+
/// is started.
unsafe fn render(target: HDC, w: i32, h: i32, tables: &mut Tables, now: u64, what: impl FnOnce(&mut Ui)) {
    // (Its time is kept, an eighth of each new one in it, for the frame
    // clock's pace: `frame_period`.)
    let began = std::time::Instant::now();
    let size = (w, h, DPI.load(Ordering::Relaxed), skin::look());
    let mut made = false;
    FRAMES.with_borrow_mut(|frames| {
        if frames.as_ref().is_none_or(|f| f.size != size) {
            made = true;
            *frames = None;
            let made = Layer::new(w, h).zip(Layer::new(w, h));
            *frames = made.map(|(frame, ground)| {
                ground.draw(&mut Tables::default(), 0, shell::backdrop);
                Frames { size, frame, ground }
            });
        }
        let Some(f) = frames.as_ref() else { return };
        // SAFETY: our own live layers, and `target` as the caller promises.
        unsafe {
            BitBlt(f.frame.dc, 0, 0, w, h, f.ground.dc, 0, 0, SRCCOPY);
            f.frame.draw(tables, now, what);
            GdiFlush();
            BitBlt(target, 0, 0, w, h, f.frame.dc, 0, 0, SRCCOPY);
        }
    });
    // (Not a frame that made its layers and drew the ground: that is once.)
    if !made {
        let took = began.elapsed().as_micros().min(1_000_000) as u32;
        let was = PAINT_US.load(Ordering::Relaxed);
        PAINT_US.store(if was == 0 { took } else { (was * 7 + took) / 8 }, Ordering::Relaxed);
    }
}

fn paint(window: HWND) {
    let mut p = PAINTSTRUCT::default();
    // SAFETY: one off-screen painting of our window, blitted once to prevent flicker.
    unsafe {
        let dc = BeginPaint(window, &mut p);
        // Fully black while the opening is (2026-12-12, [`OPENING`]): no
        // launcher, no text boxes, nothing to click.
        if OPENING.load(Ordering::Relaxed) == OPEN_FILM {
            film::paint(window, dc);
            EndPaint(window, &p);
            return;
        }
        if OPENING.load(Ordering::Relaxed) != OPEN_IN {
            let mut client = RECT::default();
            GetClientRect(window, &mut client);
            let brush = CreateSolidBrush(0);
            FillRect(dc, &client, brush);
            DeleteObject(brush);
            EndPaint(window, &p);
            return;
        }
        let mut client = RECT::default();
        GetClientRect(window, &mut client);
        paint_page(window, dc, client);
        EndPaint(window, &p);
        // The glow held still for want of sight: look again twice a second
        // (2026-12-12).
        if GLOW_HELD.load(Ordering::Relaxed) {
            SetTimer(window, SIGHT_TICK, 500, None);
        } else {
            KillTimer(window, SIGHT_TICK);
        }
        // The timer runs only while something moves: every frame while a
        // value eases to its place, slowly for a pulse or a job's sheen,
        // not at all while the window sits idle (2026-12-10). Every frame is
        // the frame clock's since 2026-12-11 ([`start_ticking`]: the
        // screen's refresh, 60 a second at least); the 15 ms window timer
        // it replaces ticked at 64 a second at best and often at 32.
        // (About 60 a second for what moves all the time, seen in front,
        // since 2026-12-12 afternoon: `kit::Motion::Steady`.)
        match kit_tables().motion() {
            motion @ (kit::Motion::Fast | kit::Motion::Steady) => {
                if start_ticking(window, motion == kit::Motion::Steady) {
                    KillTimer(window, TICK);
                } else {
                    SetTimer(window, TICK, 15, None);
                }
            }
            kit::Motion::Slow => {
                stop_ticking();
                SetTimer(window, TICK, 50, None);
            }
            kit::Motion::Still => {
                stop_ticking();
                KillTimer(window, TICK);
            }
        }
    }
    place_edits(window);
}

/// The launcher itself onto `dc`, which is as large as the window's `client`
/// area: the night around it where the window fills the screen, and the page
/// with everything over it. (Out of [`paint`] on 2026-12-26: the opening film
/// draws it under itself.)
///
/// # Safety
/// `dc` is a live device context of that size, and GDI+ is started.
unsafe fn paint_page(window: HWND, dc: HDC, client: RECT) {
    // SAFETY: drawing onto the caller's device context.
    unsafe {
        // (The layout's size now: the screen's where the window fills it,
        // 2026-12-11.)
        let (w, h) = (px(lw()), px(lh()));
        // Filling the screen (2026-12-11): the night around the launcher,
        // then the launcher drawn from its place in the middle.
        let (ox, oy) = origin();
        if (ox, oy) != (0, 0) {
            let brush = CreateSolidBrush(colour(skin::rgb(kit::NIGHT)));
            let (right, bottom) = (client.right, client.bottom);
            for r in [
                RECT { left: 0, top: 0, right, bottom: oy },
                RECT { left: 0, top: oy + h, right, bottom },
                RECT { left: 0, top: oy, right: ox, bottom: oy + h },
                RECT { left: ox + w, top: oy, right, bottom: oy + h },
            ] {
                if r.right > r.left && r.bottom > r.top {
                    FillRect(dc, &r, brush);
                }
            }
            DeleteObject(brush);
            SetViewportOrgEx(dc, ox, oy, null_mut());
        }
        // (What can be seen of the window, for the fish's glow, 2026-12-12.)
        SIGHT.store(sight_of(window), Ordering::Relaxed);
        GLOW_HELD.store(false, Ordering::Relaxed);
        {
            let mut tables = kit_tables();
            render(dc, w, h, &mut tables, now_ms(), |ui| {
                with(|s| draw_over(ui, s));
            });
        }
        SetViewportOrgEx(dc, 0, 0, null_mut());
    }
}

fn again(window: HWND) {
    // SAFETY: our window.
    unsafe { InvalidateRect(window, null(), 0) };
}

/// The three text boxes are real controls over the painting: each is put
/// where its row was drawn in the paint just done, and hidden where it was
/// not (another page or sub-tab, scrolled out of sight, a page still
/// sliding in, the question over the window). They follow their rows when
/// the page scrolls (2026-12-10, the launcher rework).
fn place_edits(window: HWND) {
    static PLACED: Mutex<[Option<Rect>; EDITS.len()]> = Mutex::new(NO_EDITS);
    // (Placed again when the scale or the drawing's place changes: the
    // window filled the screen or came back, 2026-12-11.)
    static AT: Mutex<(u32, i32, i32, i32, i32)> = Mutex::new((0, 0, 0, 0, 0));
    let Some(now) = with(|s| s.edits.get()) else { return };
    let mut placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
    let (ox, oy) = origin();
    {
        let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
        // (And when the layout's size changes, 2026-12-11.)
        let scale = (DPI.load(Ordering::Relaxed), ox, oy, lw(), lh());
        if *at != scale {
            *at = scale;
            *placed = NO_EDITS;
            for id in EDITS {
                // SAFETY: child controls of our window.
                unsafe { ShowWindow(GetDlgItem(window, id), SW_HIDE) };
            }
        }
    }
    for ((id, at), was) in EDITS.into_iter().zip(now).zip(placed.iter_mut()) {
        if at == *was {
            continue;
        }
        *was = at;
        // SAFETY: child EDIT controls of our window.
        unsafe {
            let edit = GetDlgItem(window, id);
            if edit.is_null() {
                continue;
            }
            match at {
                Some([x, y, w, h]) => {
                    SetWindowPos(edit, null_mut(), ox + px(x), oy + px(y), px(w), px(h), SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                }
                None => {
                    // (A box that goes while it is typed in gives the keys
                    // back to the window: Q, E, Enter and Esc work again.)
                    if GetFocus() == edit {
                        SetFocus(window);
                    }
                    ShowWindow(edit, SW_HIDE);
                }
            }
        }
    }
}

/// Opens `page`; the one left stands behind it for a step back.
fn switch_page(window: HWND, page: Page) {
    show_page(window, page, true);
}

/// One step back (2026-12-23): the mouse's back button, a keyboard's
/// browser-back key and the arrow in the top bar. An open menu goes first,
/// then what the page itself has open, then the page. It never closes the
/// window.
fn go_back(window: HWND) {
    if play_menu::is_open() {
        close_play_menu();
        return again(window);
    }
    if setup::open() {
        setup::back(window);
        return again(window);
    }
    let Some(page) = with(|s| s.page) else { return };
    let inside = match page {
        Page::Market => page_market::back(),
        Page::Achievements => page_achievements::back(),
        Page::Benchmark => page_benchmark::back(),
        _ => false,
    };
    if inside {
        return again(window);
    }
    if let Some(to) = with(|s| s.trail.back(page)).flatten() {
        show_page(window, to, false);
    }
}

/// The page a step back was taken from, again: the mouse's forward button.
fn go_forward(window: HWND) {
    if play_menu::is_open() || setup::open() {
        return;
    }
    if let Some(to) = with(|s| s.trail.forward(s.page)).flatten() {
        show_page(window, to, false);
    }
}

/// Opens `page`: it slides and fades in ([`draw`]). `kept`: the page left
/// goes behind it ([`Trail::leave`]); not where a step along the trail
/// opened it.
fn show_page(window: HWND, page: Page, kept: bool) {
    // 2026-12-18: the Components page folds into Ready Check; opening it
    // (a bottom chip) opens Ready Check at its components.
    let page = if page == Page::Runtimes {
        page_checks::to_components();
        Page::Checks
    } else {
        page
    };
    // 2026-12-17. Scan saves and extensions on entry, never from paint.
    if matches!(page, Page::Saves | Page::Mods | Page::Home) {
        library::refresh(&chosen(window));
    }
    if page == Page::Market {
        page_market::opened(window);
    }
    if page == Page::Achievements {
        achievements::look(window);
        page_achievements::opened();
    }
    if page == Page::Benchmark {
        super::benchmark::look(window);
    }
    controls::clear();
    let changed = with(|s| {
        s.page != page && {
            if kept {
                s.trail.leave(s.page);
            }
            s.page = page;
            true
        }
    })
    .unwrap_or(false);
    if changed {
        kit_tables().restart(page_key(), 0.0, now_ms());
        // SAFETY: return focus to main window so Q/E/Enter/Esc keep working cleanly.
        unsafe { SetFocus(window) };
        again(window);
    }
}

/// A click on a region of the last paint (2026-12-10, the launcher rework).
/// A page's own goes to its `click` with the number it gave; the window's
/// own is done here. `right`: the right mouse button.
fn clicked(window: HWND, hit: Hit, y: i32, right: bool) {
    if ask::modal() && !matches!(hit, Hit::Own(Own::Answer(_) | Own::Thumb(ask::VIEW))) {
        return;
    }
    let own = match hit {
        Hit::Page(id) => {
            if right {
                return;
            }
            // (The first setup's own places, and its offer's on Home, 2026-12-22.)
            if id >= setup::BASE || setup::open() {
                setup::click(window, id);
                return again(window);
            }
            let Some((page, c)) = with(|s| (s.page, s.choices.clone())) else { return };
            match page {
                Page::Home => page_home::click(window, id, &c),
                Page::Saves | Page::Mods => {}
                Page::Market => page_market::click(window, id),
                Page::Achievements => page_achievements::click(id),
                Page::Benchmark => page_benchmark::click(window, id, &c),
                Page::Checks => page_checks::click(window, id, &c),
                Page::Runtimes => page_checks::click(window, id, &c),
                Page::Info => page_info::click(window, id, &c),
                Page::Console => page_console::click(window, id, &c),
                // (Its buttons are the window's own.)
                Page::Settings => {}
            }
            return again(window);
        }
        Hit::Own(own) => own,
    };
    // (The right button steps a stepper back, and does nothing else.)
    if right && !matches!(own, Own::Step(..)) {
        return;
    }
    match own {
        Own::Hub(action) => hub::act(window, action),
        Own::Answer(id) => ask::pressed(window, id),
        Own::SubTab(tab) => {
            open_settings(window, tab);
            // SAFETY: the keys go back to the window from a text box.
            unsafe { SetFocus(window) };
        }
        Own::Back => go_back(window),
        Own::Toggle(what) => {
            if with(|s| usable(what, &s.choices, s.progress.is_some())).unwrap_or(false) {
                // (The saves choice: one at a time, the import with its
                // folder, 2026-12-12.)
                if matches!(what, What::FreshGame | What::ImportSave) {
                    toggle_saves(window, what);
                } else {
                    with(|s| {
                        if let Some(b) = switch_of(what, &mut s.choices) {
                            *b = !*b;
                        }
                    });
                }
                if matches!(what, What::Fast | What::GpuOpt) {
                    refresh_cache(window);
                }
                saved(window);
            }
        }
        // A stepper's arrow: the next choice, or the one before (the back
        // arrow, or the right mouse button on either).
        Own::Step(what, back) => {
            if with(|s| usable(what, &s.choices, s.progress.is_some())).unwrap_or(false) {
                let extra = with(|s| {
                    let (all, at) = values(what, &s.choices);
                    let len = all.len().max(1);
                    pick(what, if back || right { (at + len - 1) % len } else { (at + 1) % len }, &mut s.choices)
                });
                picked(window, extra.flatten());
            }
        }
        Own::Pick(what, n) => {
            if with(|s| usable(what, &s.choices, s.progress.is_some())).unwrap_or(false) {
                let extra = with(|s| pick(what, usize::from(n), &mut s.choices));
                picked(window, extra.flatten());
            }
        }
        Own::Do(what) => {
            if with(|s| usable(what, &s.choices, s.progress.is_some())).unwrap_or(false) {
                act(window, what);
            }
        }
        // SAFETY: a control of our window: the box itself takes the typing.
        Own::Field(id) => unsafe {
            SetFocus(GetDlgItem(window, id));
        },
        Own::Nav(page) => switch_page(window, page),
        // SAFETY: our own window.
        Own::Minimize => unsafe {
            ShowWindow(window, SW_MINIMIZE);
        },
        Own::Maximize => toggle_maximise(window),
        // SAFETY: a message to our window.
        Own::Close => unsafe {
            PostMessageW(window, WM_CLOSE, 0, 0);
        },
        // STOP stands there while the game runs (2026-12-22): none of PLAY's
        // own questions come before its own.
        Own::Play if PLAYING.load(Ordering::Acquire) => stop_pressed(window),
        // (A scene flight, whose game is the tool's: STOP stands there too,
        // 2026-12-23.)
        Own::Play if super::benchmark::running().is_some() => super::benchmark::stop(),
        Own::Play => {
            if with(|s| usable(What::Play, &s.choices, s.progress.is_some())).unwrap_or(false) {
                play_menu::forget();
                // (Not over a run already on its way: a press then cancels it.)
                let idle = with(|s| s.progress.is_none()).unwrap_or(true);
                let maker = with(|s| s.choices.maker).unwrap_or(Maker::NvidiaRtx);
                if idle && !cfg!(test) && !hub::before_play(window, maker) {
                    return;
                }
                act(window, What::Play);
            }
        }
        // Play settings (2026-12-18): its menu opens, with the keys' focus on
        // its first choice where the keys or a controller pressed it.
        Own::PlaySettings => {
            let open = !play_menu::is_open();
            play_menu::set_open(open);
            if open && controls::focused() == Some(Hit::Own(Own::PlaySettings)) {
                controls::focus(Hit::Own(Own::PlayChoice(0)));
            }
        }
        Own::PlayChoice(n) => play_choice(window, n),
        // PLAY NOW while the pipelines are compiled before play (2026-12-06,
        // the plan's S2.2): the compile is ended, the game starts.
        Own::PlayNow => {
            // (Toasts since 2026-12-22: the job's bar stands where a status
            // line would be, so neither answer was ever seen.)
            if play_now() {
                ask::toast_about(window, "job", Tone::Accent, t("launcher.pop.toast.now"));
            } else {
                ask::toast_about(window, "job", Tone::Warn, t("launcher.pop.toast.now_waits"));
            }
        }

        // A readiness check opens the page that fixes it.
        Own::Chip(n) => {
            if let Some(page) = with(|s| shell::readiness(&shell::seen(s)).get(usize::from(n)).map(|c| c.opens)).flatten() {
                switch_page(window, page);
            }
        }
        Own::Discord => act(window, What::Discord),
        Own::Problem => bug_report(window),
        // (2026-12-11: "Next run" is the left panel's.)
        Own::NextRun => open_settings(window, Tab::Start),
        // The left panel slides in or out (2026-12-12).
        Own::Panel => {
            with(|s| s.panel = !s.panel);
            again(window);
        }
        // A scroll view's thumb is taken hold of: it follows the mouse until
        // the button is let go (`WM_MOUSEMOVE`, `WM_LBUTTONUP`).
        Own::Thumb(key) => {
            let thumb = kit_tables().thumb_of(key, now_ms());
            if let Some((_, bar)) = thumb {
                *DRAG.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, y - bar[1]));
                // SAFETY: our window takes the mouse until the button is let go.
                unsafe { SetCapture(window) };
            }
        }
    }
    again(window);
}

/// A choice was changed on a page: it is kept at once, so that nothing is
/// lost if the launcher is closed another way than by its button
/// (2026-12-10: "changes are saved by themselves"; they were kept on Play
/// and on closing). Not while something runs: the game's own menu writes
/// the same settings then, and what the window shows is read again when the
/// run is over (`DONE`).
fn saved(window: HWND) {
    if !BUSY.load(Ordering::Acquire) {
        let _ = keep(&chosen(window));
    }
    // (2026-12-10, the shell's joins: a choice that changes what the next
    // run needs, the engine or DLSS, is looked at again at once.)
    look_again(window, false);
}

/// The Components page and the PC checks looked at again for the choices
/// shown, where they are for another engine or DLSS choice than their last
/// look (each module knows its own; nothing is done otherwise). Where
/// `game_moved` the PC checks look again whatever: they read the game's
/// place (its drive). (2026-12-10, the shell's joins: before, a choice
/// changed on Settings was seen on those pages and their chips only once
/// the page was opened again.)
fn look_again(window: HWND, game_moved: bool) {
    let c = chosen(window);
    super::runtimes::look(window, &c, false);
    super::pcchecks::look(window, &c, game_moved);
    super::addons::look(window, c.maker, false);
}

/// The scroll view whose thumb is being dragged, and where on the thumb the
/// mouse took hold (layout units from its top).
static DRAG: Mutex<Option<(&'static str, i32)>> = Mutex::new(None);

fn text(window: HWND, id: i32) -> String {
    // (All of it: the Extra box can pass 4,096 characters with the PS5 Pro's
    // levels and a few typed settings; it was cut there before 2026-12-22.)
    // SAFETY: a control of our window.
    let control = unsafe { GetDlgItem(window, id) };
    // SAFETY: as above.
    let len = usize::try_from(unsafe { GetWindowTextLengthW(control) }).unwrap_or(0);
    let mut buffer = vec![0u16; len.max(4095) + 1];
    // SAFETY: a control of our window, and the buffer's length.
    let n = unsafe { GetWindowTextW(control, buffer.as_mut_ptr(), buffer.len() as i32) };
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
    // (The bottom bar's "Engine" was looked for here too until 2026-12-10,
    // the shell's joins: it follows the Components page's engine row now,
    // which looks without unpacking anything.)
    with(|s| s.cache = health);
    again(window);
}

/// Cmac's listed pipelines when the cache line has them all made (the
/// probe's `cmac::cache_health`), else `None` (2026-12-08).
fn cmac_all_made() -> Option<String> {
    match with(|s| s.cache)? {
        CacheHealth::Warm(c) if c.used_total > 0 => Some(fmt_num(c.used_total)),
        _ => None,
    }
}

/// The launch overrides the cache was last looked at with: they are looked
/// at again when the box is left with another text (`EN_KILLFOCUS`).
static EXTRA_LOOKED: Mutex<String> = Mutex::new(String::new());

fn refresh_cache(window: HWND) {
    with(|s| s.cache = CacheHealth::Checking);
    again(window);
    let c = chosen(window);
    // 2026-12-17. Reuse discovery while the player reviews Ready Check.
    // (Not before the first setup has told what it is and asked, 2026-12-22.)
    if !cfg!(test) && whole(Path::new(&c.exe)) && !setup::holds() {
        super::cmac::prepare_early(window, &c);
    }
    *EXTRA_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = c.extra.clone();
    probe_cache(window, c);
}

/// `text` said in a box, from any thread (2026-12-17). Its first short
/// paragraph is the box's title; a caller with more to say than one text
/// makes its own (`ask::Popup`, 2026-12-22). (Every caller of this tree does:
/// it stays for those that come with other work.)
#[allow(dead_code)]
pub(super) fn say(window: HWND, text: &str) {
    ask::tell(window, ask::Popup::plain(text).ok(t("launcher.pop.close")));
}

/// `title` did not work, for the launcher's other modules (2026-12-22): the
/// reason under it, what led to it under Details. From any thread.
pub(super) fn say_failed(window: HWND, title: &str, e: &anyhow::Error) {
    ask::tell(window, ask::failed(title, e));
}

/// What needs no answer, for the launcher's other modules (2026-12-22):
/// `text` for a few seconds at the bottom right. From any thread.
pub(super) fn toast(window: HWND, text: &str) {
    ask::toast(window, Tone::Accent, text);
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
    let card = crate::launcher::pc::pc().card.as_ref().map(|(vendor, name, memory)| (*vendor, name.as_str(), *memory));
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
        ask::tell(window, cannot_box(&found));
        return None;
    }
    let keys = doctor::keys(&found);
    let declined = home().ok().and_then(|h| std::fs::read_to_string(h.join(DECLINED)).ok()).unwrap_or_default();
    if declined.trim() == keys {
        return Some(c);
    }
    // Findings the launcher can fix (a choice), or only tell (a card the game
    // cannot run on, missing game files).
    let fixable = fixed != c;
    let answer = ask::ask(window, if fixable { fix_first_box(&found) } else { warn_first_box(&found) });
    match answer {
        IDYES => {
            show(window, fixed.clone());
            ask::toast(window, Tone::Good, t("launcher.pop.toast.fixed"));
            Some(fixed)
        }
        // (As it is, or started although only told: not asked again.)
        IDNO | IDOK => {
            if let Result::Ok(h) = home() {
                let _ = std::fs::create_dir_all(&h);
                let _ = std::fs::write(h.join(DECLINED), &keys);
            }
            Some(c)
        }
        _ => None,
    }
}

/// `found` in a box, a line each: what it is and what to do about it.
fn with_findings(popup: ask::Popup, found: &[doctor::Finding]) -> ask::Popup {
    found.iter().fold(popup, |p, f| p.line(f.issue.as_str(), f.fix.as_str()))
}

/// Play waits until this is put right (`doctor::blocking`).
fn cannot_box(found: &[doctor::Finding]) -> ask::Popup {
    with_findings(ask::Popup::warning(t("launcher.pop.cannot.title")), found).note(t("launcher.pop.cannot.note")).ok(t("launcher.pop.close"))
}

/// The launcher can put this right itself: fixed and played (Yes), played as
/// it is and not asked again (No, which is Enter), or back.
fn fix_first_box(found: &[doctor::Finding]) -> ask::Popup {
    with_findings(ask::Popup::warning(t("launcher.pop.checked.title")).text(t("launcher.pop.checked.text")), found)
        .note(t("launcher.pop.checked.note"))
        .yes(t("launcher.pop.checked.fix"))
        .no(t("launcher.pop.checked.as_is"))
        .cancel(t("launcher.pop.back"))
}

/// The launcher can only say this: started anyway and not asked again, or
/// back (which is Enter).
fn warn_first_box(found: &[doctor::Finding]) -> ask::Popup {
    with_findings(ask::Popup::warning(t("launcher.pop.warn.title")).text(t("launcher.pop.warn.text")), found)
        .note(t("launcher.pop.warn.note"))
        .go_on(t("launcher.pop.warn.go"))
        .cancel(t("launcher.pop.back"))
}

/// After a run that ended badly: what its output says went wrong and how to
/// fix it ([`doctor::explain`]), told to the player; whether there was any.
fn explain_failure(window: HWND, code: u32) -> bool {
    let Result::Ok(h) = home() else { return false };
    // The run's own output (2026-12-12, `super::latest_output`).
    let output = doctor::tail(&super::latest_output(&h.join("logs")), 256 << 10);
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 3de473b and 570d8d6,
    // skuza: the engine's own crash log of the last two minutes is read
    // too, and the likely cause told in plain words in the display language
    // by the exit code ([`super::crash`]); the doctor's findings that name a
    // place or a file stay first (2026-12-10).
    let crash_log = super::crash::recent_crash_tail(&h, std::time::SystemTime::now()).unwrap_or_default();
    let text = format!("{output}\n{crash_log}");
    let found = doctor::explain(&text, Some(code));
    let (issue, fix, likely) = if found.as_ref().is_none_or(|f| super::crash::general(f.key))
        && let Some(cause) = super::crash::cause_of(code, &text, Maker::of_this_pc())
    {
        (t(cause.issue).to_owned(), t(cause.fix).to_owned(), true)
    } else if let Some(f) = found {
        (f.issue, f.fix, false)
    } else {
        return false;
    };
    status(window, &tf("launcher.crash.status", &[&issue]));
    // In red under the run's last lines on the Console page too, where it
    // stays after the box is closed (2026-12-10, the shell's joins).
    for line in issue.lines().chain(fix.lines()).filter(|l| !l.trim().is_empty()) {
        super::console::note(super::console::Level::Error, line);
    }
    ask::tell(window, crash_box(code, &issue, &fix, likely, &text));
    true
}

/// The game ended by itself: what happened (`likely`: told from its exit
/// code alone), what to do, and the exit code with the end of its log under
/// Details. "Make a bug report" (2026-12-22) makes the zip Settings > Console
/// > Bug report makes, for the run that just ended (`ask::tell`).
///
/// "Copy diagnostics" beside it puts the short text for a chat on the
/// clipboard, names and folders hidden ([`copy_report`]).
fn crash_box(code: u32, issue: &str, fix: &str, likely: bool, log: &str) -> ask::Popup {
    let popup = ask::Popup::trouble(t("launcher.pop.crash.title"));
    let popup = if likely { popup.line(t("launcher.pop.crash.likely"), issue) } else { popup.text(issue) };
    let mut lines: Vec<&str> = log.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).rev().take(LAST_LINES).collect();
    lines.reverse();
    let mut details = tf("launcher.pop.crash.code", &[&format!("{code:#010X}")]);
    if !lines.is_empty() {
        details = format!("{details}\n\n{}\n{}", t("launcher.pop.crash.log"), lines.join("\n"));
    }
    popup.line(t("launcher.pop.crash.fix"), fix).details(details).report().copy_report().ok(t("launcher.pop.close"))
}

/// How many of a log's last lines are under the crash box's Details.
const LAST_LINES: usize = 14;

fn hide(window: HWND) {
    // SAFETY: our window.
    unsafe { ShowWindow(window, SW_HIDE) };
}

/// Whether the game is being played (its process started, not yet ended).
static PLAYING: AtomicBool = AtomicBool::new(false);

/// The game has started: the launcher stays open and says so (2026-12-07,
/// the user's word: (words left out)). It was hidden
/// until the game ended and then shown again; now it closes with the game
/// instead (`DONE`), and closing it meanwhile only hides it (`WM_CLOSE`).
/// The same on both engines. (Since 2026-12-08 it no longer closes with
/// the game: it stays open and comes back to the front when the game ends.)
///
/// `pid` is the game's process: the fish's glow follows its music for its
/// first minutes (2026-12-12, the user: (words left out)
///; `super::music`).
pub(super) fn playing(window: HWND, pid: u32) {
    PLAYING.store(true, Ordering::Release);
    // 2026-12-17. Opt in only. A worker posts the request on the UI thread.
    if profiles::MINIMISE.load(Ordering::Acquire) {
        // SAFETY: this is the launcher's own top-level window.
        unsafe { PostMessageW(window, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0); }
    }
    super::music::listen(pid);
    // (2026-12-08: the launcher no longer closes with the game; see
    // `closes_with_the_game`.)
    // (2026-12-22. A box that asked about the preparing has nothing left to ask.)
    // SAFETY: a message to our window (gone: not delivered).
    unsafe { PostMessageW(window, ask::WAKE, 1, 0) };
    status(window, t("launcher.pop.status.running"));
}

/// Whether the launcher closes when a run of `job` ends with `code`, the
/// game having been played. Never since 2026-12-08, the user's word: (words left out)
/// 
///. From 2026-12-07 it closed when the game ended as a
/// player closing it ends it (Alt+F4 or its window: exit code 0); now the
/// launcher stays open and comes to the front, saying the game ended, ready
/// to play again. Closing the launcher itself while the game runs still
/// closes it once the game has ended (`CLOSE_WHEN_DONE`). Both engines.
fn closes_with_the_game(_was_playing: bool, _play: bool, _code: u32) -> bool {
    false
}

/// The player pressed Check for updates and has not been answered yet.
static UPDATE_ASKED: AtomicBool = AtomicBool::new(false);

/// An update check is done (`UPDATE_CHECKED`; 2026-12-10, from vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) dd127ce, skuza). A newer release is offered with a
/// question, never installed without it; while the game or a job runs it is
/// only said. Up to date or not reachable is only said, calmly, where the
/// player asked (2026-12-22: at the start "Couldn't check for updates" stood
/// in place of "Ready.", about something nobody had asked for).
// (Since 2026-12-18, the launcher revamp, Home's updater shows what was
// found, from vodka's updater card: a newer release is offered there with
// Install, and only Install asks the question with its notes; nothing
// opens a box by itself at the start or every six hours any more.)
fn update_checked(window: HWND, asked: bool) {
    use super::update::Seen;
    // (Asked while the launcher's own check ran, which starts no second one:
    // that one's answer is the player's too.)
    let asked = UPDATE_ASKED.swap(false, Ordering::Relaxed) || asked;
    match super::update::seen() {
        Seen::Newer(release) => {
            // (A state that lasts: it stays in the bottom bar and on Home.)
            status(window, &tf("launcher.update.later", &[&release.version]));
            ask::toast_gone(window, "update");
        }
        Seen::UpToDate if asked => ask::toast_about(window, "update", Tone::Good, &tf("launcher.update.up_to_date", &[&version()])),
        Seen::Failed if asked => ask::toast_about(window, "update", Tone::Warn, t("launcher.update.failed")),
        _ => {}
    }
    again(window);
}

/// Install on Home's updater (2026-12-18): the release found is offered
/// with its notes, and put in place only on Yes (the question that came by
/// itself until then, `update_checked`). While the game or a job runs it
/// waits; a release without a checksum list is only offered as its page.
fn install_update(window: HWND) {
    use super::update::Seen;
    let Seen::Newer(release) = super::update::seen() else { return };
    if BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire) {
        return ask::toast_about(window, "update", Tone::Warn, t("launcher.pop.toast.update_busy"));
    }
    if !release.checkable() {
        if ask::yes(window, update_page_box(&release.version)) && !release.page.is_empty() {
            open_link(window, &release.page);
        }
        return;
    }
    if ask::yes(window, update_box(&release.version, super::update::release_notes().as_deref())) {
        super::update::install_soon(window, release);
    }
    again(window);
}

/// The new release offered, with what is new in it (2026-12-17: in the same
/// box, which scrolls).
fn update_box(version_new: &str, notes: Option<&str>) -> ask::Popup {
    let text = format!("{}\n\n{}", tf("launcher.pop.update.text", &[&version()]), t("launcher.pop.update.note"));
    let popup = ask::Popup::question(tf("launcher.pop.update.title", &[&version_new])).icon(kit::Icon::Sync).text(text);
    let popup = match notes.map(str::trim).filter(|notes| !notes.is_empty()) {
        Some(notes) => popup.line(t("launcher.pop.update.news"), notes),
        None => popup,
    };
    popup.yes(t("launcher.pop.update.go")).cancel(t("launcher.pop.later"))
}

/// A release without a checksum list is only offered as its page.
fn update_page_box(version_new: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.pop.update.page_title", &[&version_new]))
        .text(t("launcher.pop.update.page_text"))
        .yes(t("launcher.pop.update.page_go"))
        .cancel(t("launcher.pop.later"))
}

/// The new launcher is in place (`UPDATE_READY`, or Restart now on Home's
/// updater): kept choices, the new one started, this one closed. Not while
/// the game runs: Home says it is ready, with Restart now (2026-12-18).
fn restart_for_update(window: HWND) {
    if PLAYING.load(Ordering::Acquire) {
        return again(window);
    }
    let _ = keep(&chosen(window));
    status(window, t("launcher.update.restarting"));
    if let Err(e) = super::update::restart() {
        // (It stays ready: Restart now tries again.)
        status(window, t("launcher.status.ready"));
        let popup = ask::Popup::trouble(t("launcher.pop.update.not_restarted")).text(t("launcher.pop.update.not_restarted_text"));
        return ask::tell(window, popup.details(format!("{e:#}")).ok(t("launcher.pop.close")));
    }
    // SAFETY: our window.
    unsafe { DestroyWindow(window) };
}

/// Settings > Launcher > Earlier version (2026-12-22; `update::history`, from
/// vodka v0.9.0's updater history): a way back where an update turned out
/// worse on somebody's PC. The versions that can be put back are asked of
/// GitHub (a toast says so, and [`earlier_listed`] goes on when they
/// are here), then offered one at a time, the newest first, each with its
/// notes and the question ([`earlier_offered`]). Nothing is installed
/// without the player's Install in that box. Not while the game or a job
/// runs, or an update is put in place.
pub(super) fn earlier_pressed(window: HWND) {
    use super::update::history::{self, Earlier};
    if !updates_live() {
        return;
    }
    if BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire) || super::update::installing() {
        return earlier_said(window, Tone::Warn, "launcher.update.earlier.waits");
    }
    match history::earlier() {
        Earlier::Known(list) => earlier_offered(window, &list),
        Earlier::Looking => earlier_said(window, Tone::Busy, "launcher.update.earlier.looking"),
        // (Not asked yet, or not reached the last time: asked now.)
        Earlier::NotAsked | Earlier::Failed => {
            EARLIER_ASKED.store(true, Ordering::Release);
            earlier_said(window, Tone::Busy, "launcher.update.earlier.looking");
            history::look(window);
        }
    }
}

/// What is said of the earlier versions, each in the last one's place (a
/// toast: the bottom line is a job's bar while one runs).
fn earlier_said(window: HWND, tone: Tone, key: &'static str) {
    ask::toast_about(window, "earlier", tone, t(key));
}

/// The player pressed Earlier version and waits for the list.
static EARLIER_ASKED: AtomicBool = AtomicBool::new(false);

/// `REFRESH`: where the player waits for the earlier versions and they are
/// here (or could not be listed), the first is offered (or that is said).
/// With another box open, or a game or a job started meanwhile, it is only
/// said that they are listed: the button offers them then.
fn earlier_listed(window: HWND) {
    use super::update::history::{self, Earlier};
    if !EARLIER_ASKED.load(Ordering::Acquire) {
        return;
    }
    let found = history::earlier();
    if matches!(found, Earlier::Looking | Earlier::NotAsked) {
        return;
    }
    EARLIER_ASKED.store(false, Ordering::Release);
    match found {
        Earlier::Known(list) if list.is_empty() => earlier_said(window, Tone::Accent, "launcher.update.earlier.none"),
        Earlier::Known(_) if ask::modal() || BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire) => earlier_said(window, Tone::Good, "launcher.update.earlier.listed"),
        Earlier::Known(list) => {
            ask::toast_gone(window, "earlier");
            earlier_offered(window, &list);
        }
        _ => earlier_said(window, Tone::Warn, "launcher.update.earlier.failed"),
    }
}

/// The box for the earlier version `version`, the `at`-th of `of` (from 0):
/// the question with its number, what going back means, its `notes` as an
/// update's box shows an update's (under "In this version": they are not
/// news), and which of how many it is. Install;
/// Another version where there is more than one, which is Enter's; and the
/// way back, which is Enter's where there is one alone. Never Install.
fn earlier_box(version: &str, notes: &str, at: usize, of: usize) -> ask::Popup {
    let popup = ask::Popup::question(tf("launcher.pop.earlier.title", &[&version])).icon(kit::Icon::Sync).text(t("launcher.pop.earlier.text"));
    let popup = match notes.trim() {
        "" => popup,
        notes => popup.line(t("launcher.pop.earlier.notes"), notes),
    };
    let popup = popup.yes(t("launcher.pop.earlier.go"));
    if of > 1 {
        popup.note(tf("launcher.pop.earlier.place", &[&(at + 1), &of])).no(t("launcher.pop.earlier.other")).cancel(t("launcher.pop.cancel"))
    } else {
        popup.cancel(t("launcher.pop.cancel"))
    }
}

/// The earlier versions `list` (newest first), offered one at a time until
/// one is installed or the box is left. Install puts it in place as an
/// update is (`history::install_soon`: downloaded from GitHub, checked, this
/// launcher kept beside it as `.old`, the settings files copied first), and
/// the launcher starts again as that version (`UPDATE_READY`).
fn earlier_offered(window: HWND, list: &[super::update::Release]) {
    if list.is_empty() {
        return earlier_said(window, Tone::Accent, "launcher.update.earlier.none");
    }
    let mut at = 0;
    loop {
        // (Where another box is open the answer is the way back at once,
        // `ask::ask`: this never turns round and round.)
        match ask::ask(window, earlier_box(&list[at].version, list[at].notes(), at, list.len())) {
            IDNO => at = (at + 1) % list.len(),
            IDYES => {
                // (Something may have started while the box stood.)
                if BUSY.load(Ordering::Acquire) || PLAYING.load(Ordering::Acquire) || super::update::installing() {
                    return earlier_said(window, Tone::Warn, "launcher.update.earlier.waits");
                }
                super::update::history::install_soon(window, list[at].clone());
                return again(window);
            }
            _ => return,
        }
    }
}

/// The button on Home's updater (2026-12-18): Check for updates, Check
/// again or Retry a check; Install or Retry an install; Restart now.
fn update_pressed(window: HWND) {
    use super::update::Seen;
    match super::update::seen() {
        Seen::Newer(_) => install_update(window),
        Seen::Ready(_) => restart_for_update(window),
        Seen::Checking | Seen::Downloading => {}
        Seen::NotYet | Seen::UpToDate | Seen::Failed => check_for_updates(window),
    }
}

/// The update was not put in place (2026-12-10): said, and nothing changed.
pub(super) fn update_failed(window: HWND, why: &str) {
    // (The bottom bar counted the download: nothing is on its way any more.)
    status(window, t("launcher.status.ready"));
    let popup = ask::Popup::trouble(t("launcher.pop.update.not_installed")).text(t("launcher.pop.update.not_installed_text"));
    ask::tell(window, popup.details(why).ok(t("launcher.pop.close")));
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

/// What a folder picked for the game holds (2026-12-22, [`browse`]).
#[derive(Debug, PartialEq, Eq)]
enum Picked {
    /// The whole game (`super::whole`): its executable.
    Game(std::path::PathBuf),
    /// A PC game's package (`super::for_pc_only`), which is never the game.
    PcGame,
    /// No game the launcher can tell.
    Nothing,
}

/// What `folder` holds: the whole game in it, or in a folder straight under
/// it (the folder a package was extracted to, picked in place of the one its
/// files are in), by the manifest alone, as [`super::game_to_play`] tells one.
fn picked_game(folder: &Path) -> Picked {
    let mut under: Vec<std::path::PathBuf> =
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    under.sort();
    if let Some(game) = super::game_in(folder).or_else(|| under.iter().find_map(|dir| super::game_in(dir))) {
        Picked::Game(game)
    // (The manifest as the start itself finds it, 2026-12-22: also where an
    // editor or a download named it `MicrosoftGame.config.txt`.)
    } else if super::manifest_bytes(folder).is_some_and(|bytes| super::for_pc_only(&super::manifest_text(&bytes))) {
        Picked::PcGame
    } else {
        Picked::Nothing
    }
}

/// The folder picked is the PC game's ([`Picked::PcGame`]).
fn pc_game_box(folder: &str) -> ask::Popup {
    ask::Popup::warning(t("launcher.pop.pick.pc_title")).text(t("launcher.pop.pick.pc_text")).place(folder).ok(t("launcher.pop.close"))
}

/// No game the launcher can tell is in the folder picked: its program can be
/// picked by hand.
fn no_game_box(folder: &str) -> ask::Popup {
    ask::Popup::question(t("launcher.pop.pick.none_title"))
        .text(t("launcher.pop.pick.none_text"))
        .place(folder)
        .yes(t("launcher.pop.pick.none_go"))
        .cancel(t("launcher.pop.cancel"))
}

/// The game is not where it was: its folder can be chosen there and then.
fn game_gone_box() -> ask::Popup {
    ask::Popup::warning(t("launcher.pop.game.title")).text(t("launcher.pop.game.text")).yes(t("launcher.pop.game.go")).cancel(t("launcher.pop.close"))
}

fn browse(window: HWND) {
    // 2026-12-22. The game's folder is asked for, as the README and Home's
    // card say, and looked at there and then ([`picked_game`]). Until now
    // the dialog asked for an `.exe`: a new player had to know which of a
    // folder's programs the game is, any program at all was taken as "Game
    // chosen", and a wrong one was refused only at Play. A folder that is
    // not the game's is told at once and nothing is changed; the program
    // can still be picked by hand, for a folder whose manifest is missing.
    let Some(folder) = pick_folder(window, t("launcher.pick.game_title")) else { return };
    let picked = match picked_game(Path::new(&folder)) {
        Picked::Game(game) => game.to_string_lossy().into_owned(),
        Picked::PcGame => return ask::tell(window, pc_game_box(&folder)),
        Picked::Nothing => {
            if !ask::yes(window, no_game_box(&folder)) {
                return;
            }
            // Any program: the game's file name is not written in the repository
            // (2026-12-06); the launcher checks the one picked against the
            // package's manifest beside it. In the display language since the
            // Mudskipper(1) merge (2026-12-06).
            let filter = format!("{}\0*.exe\0", tf("launcher.pick.game", &[&TITLE]));
            let Some(picked) = pick_file(window, &filter, t("launcher.pick.game_title")) else { return };
            picked
        }
    };
    take_game(window, picked);
}

/// The game at `picked` is the one from now on: shown, and everything that
/// depends on it looked at again. (Out of [`browse`] for the first setup too,
/// 2026-12-22.)
fn take_game(window: HWND, picked: String) {
    set_text(window, EXE, &picked);
    with(|s| {
        s.choices.exe = picked;
        if s.status == t("launcher.status.choose") {
            s.status = t("launcher.status.ready").to_owned();
        }
    });
    again(window);
    // The game's new place: its drive is in the PC checks (2026-12-10, the
    // shell's joins).
    *GAME_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = chosen(window).exe;
    look_again(window, true);
    // 2026-12-17. Start discovery for a newly selected game too.
    refresh_cache(window);
}

/// The game's place the PC checks last looked at (2026-12-10, the shell's
/// joins): typed in its box, they look again only where it changed.
static GAME_LOOKED: Mutex<String> = Mutex::new(String::new());


/// Opens the logs folder (`%LOCALAPPDATA%\mudskipper\logs`); says its path
/// where it cannot be opened (its window says it where it was, 2026-12-22).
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
        ask::tell(window, link_box(url));
    }
}

/// A page the browser did not open: its address to copy.
fn link_box(url: &str) -> ask::Popup {
    ask::Popup::trouble(t("launcher.pop.link.title")).text(t("launcher.pop.link.text")).place(url).ok(t("launcher.pop.close"))
}

/// A folder File Explorer did not open: its path to copy.
fn folder_box(folder: &Path) -> ask::Popup {
    let path = folder.to_string_lossy().replace('/', "\\");
    ask::Popup::trouble(t("launcher.pop.folder.title")).text(t("launcher.pop.folder.text")).place(path).ok(t("launcher.pop.close"))
}

/// Opens `folder` in File Explorer: the Windows shell opens it as a
/// double-click would, else Explorer from the Windows folder by its full
/// path. Whether one of them did. (Out of [`open_logs`] for the pages too,
/// 2026-12-10: Runtimes' "Open folder".)
fn open_folder(window: HWND, folder: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let text = folder.to_string_lossy().replace('/', "\\");
    // SAFETY: NUL-terminated texts that live across the call; the result
    // is a number (above 32 when the folder was opened).
    let shell = unsafe {
        ShellExecuteW(window, wide("open").as_ptr(), wide(&text).as_ptr(), null(), null(), SW_SHOWNORMAL) as isize
    };
    let explorer = || {
        let windows = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).unwrap_or_else(|| "C:\\Windows".into());
        std::process::Command::new(Path::new(&windows).join("explorer.exe")).arg(&text).spawn().is_ok()
    };
    shell > 32 || explorer()
}

// (The window's own folder picker, the shell's older folder tree, went on
// 2026-12-10, the shell's joins: the launcher has one, Windows' file window
// set to folders, `runtimes::pick_folder`.)

fn open_logs(window: HWND) {
    let Result::Ok(home) = home() else {
        let popup = ask::Popup::trouble(t("launcher.pop.logs.title")).text(t("launcher.pop.logs.text"));
        return ask::tell(window, popup.ok(t("launcher.pop.close")));
    };
    let logs = home.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    if !open_folder(window, &logs) {
        ask::tell(window, folder_box(&logs));
    }
}

/// When the last report was begun, while one is made and for a minute
/// after (Round 5 R5-1.7, 2026-12-07: the 7 Dec reports came as two to four
/// identical zips made within a minute, one a click).
static BUG_REPORT_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// How long after a report is begun another click makes no new one.
const BUG_REPORT_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a click at `now` makes a new report, the last begun at `last`.
fn bug_report_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= BUG_REPORT_AGAIN_AFTER)
}

/// What becomes of a report that is made (`super::reportsend`, 2026-12-26).
#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// It went by itself.
    Sent,
    /// The player pastes it.
    Paste,
    /// The player pastes it: one went from here a moment ago, or enough today.
    Limit,
    /// The player pastes it, for it did not go; why.
    NotSent(String),
}

/// "Report a problem": what the player may say about it, and what goes with
/// it. `sends`: it goes by itself.
fn problem_box(sends: bool) -> ask::Popup {
    ask::Popup::info(t("launcher.problem.title"))
        .icon(kit::Icon::Chat)
        .text(t("launcher.problem.text"))
        .story(t("launcher.problem.hint"))
        .note(t(if sends { "launcher.problem.note_send" } else { "launcher.problem.note" }))
        .ok(t(if sends { "launcher.problem.send" } else { "launcher.problem.go" }))
        .cancel(t("launcher.pop.cancel"))
}

/// The report is made: `path` is the file, `copied` whether it is on the
/// clipboard, `way` what became of it.
fn problem_ready_box(path: &str, copied: bool, way: &Way) -> ask::Popup {
    let how = t(if copied { "launcher.problem.paste" } else { "launcher.problem.drop" });
    let popup = match way {
        Way::Sent => return ask::Popup::info(t("launcher.problem.sent")).icon(kit::Icon::Check).text(t("launcher.problem.sent_text")).ok(t("launcher.pop.close")),
        Way::NotSent(why) => ask::Popup::warning(t("launcher.problem.not_sent")).text(how).details(why.as_str()),
        Way::Paste | Way::Limit => {
            let title = t(if copied { "launcher.problem.ready" } else { "launcher.problem.made" });
            let popup = ask::Popup::info(title).icon(kit::Icon::Check).text(how);
            if *way == Way::Limit { popup.note(t("launcher.problem.limit")) } else { popup }
        }
    };
    popup.place(path).discord().cancel(t("launcher.pop.close"))
}

/// The report's file that is made and what became of it, until the window's
/// thread has taken it.
static PROBLEM: Mutex<Option<(std::path::PathBuf, Way)>> = Mutex::new(None);

/// "Report a problem" (2026-12-26, the user: (words left out)
/// 
///; the "SEND A BUG
/// REPORT" of 2026-12-06 before): one box to write in, or not; then the logs,
/// what `mudskipper doctor` prints (from this program run again without a
/// window), the diagnostics and the player's words in one zip on the Desktop
/// (`crate::ziplogs::bug_report`), and that file on the clipboard, so that
/// Ctrl+V in Discord sends it. Off the window's thread: the card's memory
/// counters can take a moment. Where this launcher has an address for it, the
/// player's Send sends it (`super::reportsend`, 2026-12-26).
fn bug_report(window: HWND) {
    let due = || bug_report_due(*BUG_REPORT_AT.lock().unwrap_or_else(|e| e.into_inner()), std::time::Instant::now());
    if !due() {
        // The one made already is the report (R5-1.7, 2026-12-07).
        ask::toast_about(window, "report", Tone::Warn, t("launcher.pop.toast.report_soon"));
        return;
    }
    let has_address = super::reportsend::available();
    let sends = has_address && super::reportsend::may_send();
    let wrong = |words: &str| {
        if !sends {
            None
        } else if super::reportsend::rude(words) {
            Some(t("launcher.problem.words").to_owned())
        } else {
            super::reportsend::again(words).then(|| t("launcher.problem.same").to_owned())
        }
    };
    let Some(story) = ask::ask_text(window, problem_box(sends), "", &wrong) else { return };
    let story = super::reportsend::clean(&story);
    *BUG_REPORT_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    // (Toasts since 2026-12-22: the status line had a path of 100 letters in
    // it, cut off, and nothing at all while a job's bar stood there.)
    ask::toast_about(window, "report", Tone::Busy, t("launcher.pop.toast.report"));
    let (target, c) = (window as usize, chosen(window));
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
        let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, _)| name.clone()).unwrap_or_default();
        let diagnostics = super::diagnostics::report(&c);
        match crate::ziplogs::bug_report(&card, &[("what-happened.txt", &story), ("diagnostics.txt", &diagnostics), ("doctor.txt", &doctor)]) {
            Result::Ok(zip) => {
                let way = if sends {
                    ask::toast_about(window, "report", Tone::Busy, t("launcher.pop.toast.report_send"));
                    super::reportsend::send(&zip, &story, &super::reportsend::Origin::this_pc()).map_or_else(|e| Way::NotSent(format!("{e:#}")), |()| Way::Sent)
                } else if has_address {
                    Way::Limit
                } else {
                    Way::Paste
                };
                *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = Some((zip, way));
                // SAFETY: a message to our window (gone: not delivered).
                unsafe { PostMessageW(window, PROBLEM_READY, 0, 0) };
            }
            Err(e) => {
                // (Nothing was made: the next click may try again at once.)
                *BUG_REPORT_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
                ask::toast_gone(window, "report");
                ask::tell(window, ask::failed(t("launcher.pop.failed.report"), &e));
            }
        }
    });
}

/// [`PROBLEM_READY`]: the file goes on the clipboard, and a box says what to
/// do with it.
fn problem_ready(window: HWND) {
    let Some((zip, way)) = PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    // (What went by itself needs no clipboard. A few tries, as [`report_ready`]'s.)
    let copied = way != Way::Sent && (0..5).any(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        kit::copy_file(window, &zip)
    });
    ask::toast_gone(window, "report");
    ask::tell(window, problem_ready_box(&zip.to_string_lossy().replace('/', "\\"), copied, &way));
}

/// "Copy diagnostics" (2026-12-22, from vodka v0.9.0's; `super::diagnostics`):
/// one text that says what a helper asks first (the version, the PC, the
/// choices `c`, the last failure, the console's last lines), with names,
/// folders and addresses hidden, on the clipboard for the player to paste.
/// Nothing is sent anywhere.
///
/// It is put together off the window's thread (it reads logs and asks
/// Windows) and handed back to it with [`REPORT_READY`]: the clipboard is the
/// window's own thread's ([`report_ready`]).
fn copy_report(window: HWND, c: &Choices) {
    // (One at a time: a second press while it is made is the same report.)
    if REPORT_MAKING.swap(true, Ordering::AcqRel) {
        return;
    }
    ask::toast_about(window, "diagnostics", Tone::Busy, t("launcher.status.report_making"));
    let (target, c) = (window as usize, c.clone());
    std::thread::spawn(move || {
        let text = super::diagnostics::report(&c);
        *REPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, REPORT_READY, 0, 0) };
    });
}

/// A report is being put together ([`copy_report`]).
static REPORT_MAKING: AtomicBool = AtomicBool::new(false);
/// The report that is ready, until the window's thread has taken it.
static REPORT: Mutex<Option<String>> = Mutex::new(None);

/// [`REPORT_READY`]: the report is put on the clipboard, and a toast says so
/// (or that the clipboard would not take it, as the Console's Copy says it).
fn report_ready(window: HWND) {
    let text = REPORT.lock().unwrap_or_else(|e| e.into_inner()).take();
    REPORT_MAKING.store(false, Ordering::Release);
    let Some(text) = text else { return };
    // Another program may hold the clipboard for a moment (a clipboard
    // manager reading the last copy): a few tries, a tenth of a second in all.
    let put = (0..5).any(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        kit::copy_text(window, &text)
    });
    let (tone, said) = if put { (Tone::Good, "launcher.status.report_copied") } else { (Tone::Warn, "launcher.console.copy_failed") };
    ask::toast_about(window, "diagnostics", tone, t(said));
}

/// The question before Stop: what a Yes does. The answer that closes the
/// game is red and never Enter's: Enter and Escape keep playing.
fn stop_game_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.stop_game.title"))
        .text(t("launcher.pop.stop_game.text"))
        .yes_danger(t("launcher.pop.stop_game.go"))
        .cancel(t("launcher.pop.stop_game.back"))
}

/// STOP, in PLAY's place while the game runs (2026-12-22; `super::stop`, from
/// vodka v0.9.0's Stop). Asked first: the button stands where PLAY stood a
/// moment before, and a second press of the mouse would close the game. On
/// Yes the game is asked to close as its own window's close button asks it
/// (the engine then lets a save that is being written finish), and is ended
/// only where it has not closed ten seconds later. The bottom line counts
/// those seconds (`stop::wait` says them), and says what became of it when
/// the run is over (`DONE`). (That the game itself saves when it is closed
/// was not seen in the game: the words promise nothing of it.)
///
/// The other engine's game has no Stop (`stop::Shown::Nothing`): its button
/// says "Playing" and cannot be pressed, as before.
fn stop_pressed(window: HWND) {
    if super::stop::shown() != super::stop::Shown::Running || !ask::yes(window, stop_game_box()) {
        return;
    }
    // (Where the game ended by itself while the question stood, there is
    // nothing to ask and nothing is said: `DONE` has said that it ended.)
    super::stop::request();
    again(window);
}

/// A run is over: what became of the game after Stop in the bottom line
/// (`stop::said`), `otherwise` where Stop was not pressed. A game that had
/// to be ended is said in a toast too, whole: the bottom line cuts a sentence
/// that long, and its end is what matters (what it was saving may be
/// missing; seen in the pictures, 2026-12-22).
fn stop_said(window: HWND, otherwise: &str) {
    use super::stop::{Ended, Forced};
    let how = super::stop::last();
    let said = how.and_then(super::stop::said);
    if let (Some(Ended::Forced(Forced::Late)), Some(text)) = (how, said.as_deref()) {
        ask::toast_about(window, "stop", Tone::Warn, text);
    }
    status(window, said.as_deref().unwrap_or(otherwise));
}

/// CANCEL was pressed: the preparing goes on until the player says Stop, and
/// Enter goes on with it.
fn stop_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.stop.title"))
        .text(t("launcher.pop.stop.text"))
        .with_job()
        .yes_danger(t("launcher.pop.stop.go"))
        .cancel(t("launcher.pop.stop.back"))
}

fn act(window: HWND, what: What) {
    // 2026-12-22. No key and no pad button plays past the first setup.
    if what == What::Play && setup::open() {
        return;
    }
    // (Nor does one start anything while the game runs: Stop is the button's
    // own press, `stop_pressed`.)
    if what == What::Play && PLAYING.load(Ordering::Acquire) {
        return;
    }
    // 2026-12-17. Enter and pad shortcuts use the first-run gate too.
    if what == What::Play && let Some(p) = with(|s| hub::required(s)).flatten() {
        return switch_page(window, p);
    }
    let mut jobs = match what {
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
                super::more_better::choose(c, CONSOLE_GRAPHICS);
            });
            refresh_cache(window);
            return;
        }
        // (What::Tier, FIT MY CARD's tier preset, gone 2026-12-08 with the tier system.)
        What::Discord | What::Github => {
            if let Some(url) = link_of(what) {
                open_link(window, url);
            }
            return;
        }
        // The player asked (2026-12-10, from vodka's updater): found or not,
        // it is said ([`update_checked`]).
        What::UpdateCheck => {
            if super::update::installing() {
                return ask::toast_about(window, "update", Tone::Warn, t("launcher.update.waits"));
            }
            UPDATE_ASKED.store(true, Ordering::Relaxed);
            ask::toast_about(window, "update", Tone::Busy, t("launcher.update.checking"));
            super::update::check_soon(window, super::update::test_builds(&chosen(window)), true);
            return;
        }
        What::DlssFiles => {
            let filter = format!("NVIDIA Streamline (sl.interposer.dll)\0sl.interposer.dll\0{}\0*.*\0", t("launcher.pick.all_files"));
            let Some(picked) = pick_file(window, &filter, t("launcher.pick.dlss_title")) else { return };
            let Some(folder) = crate::launcher::pc::dlss::folder() else {
                let popup = ask::Popup::trouble(t("launcher.pop.dlss.title")).text(t("launcher.say.no_dlss_folder"));
                return ask::tell(window, popup.ok(t("launcher.pop.close")));
            };
            match copy_dlss_files(Path::new(&picked), &folder) {
                Result::Ok((0, to)) => ask::toast(window, Tone::Good, &tf("launcher.status.dlss_already", &[&to.display()])),
                Result::Ok((n, to)) => ask::toast(window, Tone::Good, &tf("launcher.status.dlss_copied", &[&n, &to.display()])),
                Err(e) => ask::tell(window, ask::failed(t("launcher.pop.dlss.title"), &e)),
            }
            return;
        }
        // NVIDIA's engine (cmac), 2026-12-08, the user: (words left out)
        //. Translate
        // has nothing to do there (cmac translates as the game asks), which
        // is now said; Warm makes cmac's pipelines ahead (`cmac::warm`), or
        // says they are all made.
        What::Shaders => {
            return ask::toast(window, Tone::Accent, &tf("launcher.pop.toast.no_shaders", &[&t("launcher.warm.button")]));
        }
        What::Warm | What::WarmAll if cmac_all_made().is_some() => {
            let all = cmac_all_made().unwrap_or_default();
            return ask::toast(window, Tone::Good, &tf("launcher.pop.toast.all_made", &[&all]));
        }
        What::Warm => vec![Job::Warm],
        What::WarmAll => vec![Job::WarmAll],
        // 2026-12-17. Only explicit foreground jobs can be cancelled here.
        // 2026-12-19: never on one press. The owner's Play of 14:23:14 had
        // its first pipeline pass cancelled 9 s in, and a second Play was
        // needed: the big button turns to CANCEL in Play's place, where a
        // mouse, Enter or a controller's press lands again. 2026-12-22: asked
        // once in a box, with the bar in it. (A second press within some
        // seconds was the rule, told in a status line that the job's own bar
        // stands in place of: nobody could have read it.)
        What::Play if BUSY.load(Ordering::Acquire) && with(|s| s.progress.is_some()).unwrap_or(false) => {
            let stop = ask::yes(window, stop_box());
            // (Over meanwhile, or the game is up: nothing to stop.)
            if stop && BUSY.load(Ordering::Acquire) && !PLAYING.load(Ordering::Acquire) {
                cancel();
                ask::toast_about(window, "job", Tone::Busy, t("launcher.status.cancelling"));
            }
            return;
        }
        // (On cmac, Play alone: its start makes the pipelines first, and the
        // translate and warm steps before it were passed over anyway,
        // 2026-12-08.)
        What::Play => vec![Job::Play],
        _ => return,
    };
    // Nothing starts while an update is put in place (2026-12-10; Enter
    // reaches here without `usable`).
    if super::update::installing() {
        play_menu::forget();
        return ask::toast_about(window, "update", Tone::Warn, t("launcher.update.waits"));
    }
    // What Play settings asked of this start (2026-12-18, `play_menu`):
    // Play now leaves out the preparing steps before the game.
    let how = if jobs.contains(&Job::Play) { play_menu::take_how() } else { None };
    if how == Some(play_menu::NOW) {
        jobs.retain(|j| *j == Job::Play);
    }
    let mut c = chosen(window);
    // The game: a whole one found near this program where the one shown is
    // not whole (a lone copy of the executable), without asking.
    if !whole(Path::new(&c.exe))
        && let Some(game) = game_to_play(&c.exe, &here()).filter(|g| whole(g))
    {
        c.exe = game.to_string_lossy().into_owned();
        set_text(window, EXE, &c.exe);
        ask::toast(window, Tone::Good, t("launcher.pop.toast.found"));
    }
    if !Path::new(&c.exe).is_file() {
        // (2026-12-22. The box chooses the folder there and then; it had OK
        // alone and sent the player to Home.)
        if ask::yes(window, game_gone_box()) {
            browse(window);
        }
        return;
    }
    if jobs.contains(&Job::Play) {
        match checked(window, c) {
            Some(fit) => c = fit,
            None => return,
        }
    }
    if let Err(e) = keep(&c) {
        ask::tell(window, not_saved_box(&e));
    }
    // The compile-before-play choice (2026-12-06, the master plan's S2.2,
    // `super::compile`): where many pipelines are still to be made, they are
    // compiled first with "Always compile pipelines before playing" on.
    // Off, Play plays: no question since 2026-12-07 (the user's word: with
    // the switch off the question stopped Play, its Play now held back by the
    // memory check). Cmac's preload passes are left out where what is left
    // fits in this PC's memory; where it does not (cmac failed at the
    // commit limit compiling ~9,000 in the game, 2026-12-05) they still run,
    // and PLAY NOW starts the game as soon as the rest fits.
    // 2026-12-19, the owner: (words left out)
    // Play
    // makes every pipeline and shader before the game, on both engines,
    // whatever "Always compile pipelines before playing" says (that switch
    // now only keeps the start screen's input held while the few kept in
    // memory are loaded). No question and no offer stands between Play and
    // that: a player's "Not now" (or the first start's "No") left CMAC's
    // passes out, and on 2026-12-18 a friend's RTX 5080 then remade 83,548
    // pipelines at the game's menu for four and a half minutes, with hitches
    // in play after. Only Play settings' explicit "Play now" leaves them out.
    if jobs.contains(&Job::Play) && how == Some(play_menu::NOW) {
        if !BUSY.load(Ordering::Acquire) {
            PLAY_NOW.store(true, Ordering::Release);
        }
        return start(window, jobs, c);
    }
    if jobs.contains(&Job::Play)
        && let Some(question) = compile_question(&c)
    {
        return compile_first(window, question.engine, jobs, c);
    }
    // (Cmac's start runs its passes itself, `cmac::preload`, a first start's
    // discovery included; few or none left, they end at once.)
    start(window, jobs, c);
}

/// The settings could not be written: they go with the launcher.
fn not_saved_box(e: &anyhow::Error) -> ask::Popup {
    ask::Popup::trouble(t("launcher.pop.not_saved.title")).text(t("launcher.pop.not_saved.text")).details(format!("{e:#}")).ok(t("launcher.pop.close"))
}

/// `c` for a start of the game that is beginning (`super::start`): with
/// Play settings' Play without mods for it, where asked (2026-12-18), and the
/// preset in use named (2026-12-24, `Choices::preset`).
pub(super) fn for_this_start(c: Choices) -> Choices {
    let preset = profiles::preset_for_start(&c);
    Choices { preset, ..play_menu::for_this_start(c) }
}

/// The Play settings menu put away (Escape, a click outside it, a choice);
/// the keys' focus back on its button where it was in the menu.
fn close_play_menu() {
    play_menu::set_open(false);
    if matches!(controls::focused(), Some(Hit::Own(Own::PlayChoice(_)))) {
        controls::focus(Hit::Own(Own::PlaySettings));
    }
}

/// A choice in the Play settings menu (2026-12-18, `play_menu`): each is
/// PLAY with one thing changed for this start, or the Mods page.
fn play_choice(window: HWND, n: u8) {
    close_play_menu();
    play_menu::forget();
    if n == play_menu::MODS {
        return switch_page(window, Page::Mods);
    }
    if !with(|s| usable(What::Play, &s.choices, s.progress.is_some())).unwrap_or(false) || BUSY.load(Ordering::Acquire) {
        return;
    }
    match n {
        play_menu::PREPARE | play_menu::NOW => play_menu::ask(n),
        play_menu::NO_MODS => play_menu::without_mods(),
        _ => return,
    }
    act(window, What::Play);
}

/// The start with the pipelines compiled first (Compile now, Always do
/// this; 2026-12-06): Mudskipper's shaders translated and every known
/// pipeline warmed before the run; cmac's start as it is (its preload
/// passes are part of it). PLAY NOW is shown beside CANCEL meanwhile.
fn compile_first(window: HWND, engine: compile::Engine, jobs: Vec<Job>, c: Choices) {
    let _ = engine;
    with(|s| s.compile.first = true);
    start(window, jobs, c);
}

/// Whether Windows' "show animations" setting is on (Settings, Accessibility,
/// Visual effects): where it is off nothing slides or fades, everything
/// jumps to its place (2026-12-10).
fn read_motion() {
    let mut on: i32 = 1;
    // SAFETY: a BOOL of ours for the system to fill.
    let asked = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    kit_tables().instant = asked != 0 && on == 0;
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let place = || {
        let dpi = DPI.load(Ordering::Relaxed) as i32;
        // (Less the drawing's place where the window fills the screen, 2026-12-11.)
        let (ox, oy) = origin();
        let [x, y] = [(l & 0xffff, ox), (l >> 16 & 0xffff, oy)].map(|(v, o)| (i32::from(v as u16 as i16) - o) * 96 / dpi);
        (x, y)
    };
    match message {
        WM_PAINT => {
            paint(window);
            0
        }
        // 2026-12-17. Keyboard and controller input operate the same hit regions as the mouse.
        // The opening film (2026-12-26): any click, key or controller button
        // ends it and does nothing else, not even where it is held down.
        film::OVER => { film_over(window, w == 1); 0 }
        WM_KEYDOWN if film::on() => { film::skip(true); 0 }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN if film::on() => { film::skip(false); 0 }
        WM_CHAR | WM_LBUTTONUP | WM_MOUSEWHEEL if film::on() => 0,
        WM_KEYDOWN if film::held(l & (1 << 30) != 0) => 0,
        ask::NOTICE => { ask::notice(window); 0 }
        ask::WAKE => { ask::wake(window, w == 1); 0 }
        WM_TIMER if w == ask::TOAST_TICK => { ask::tick(window); 0 }
        WM_TIMER if w == controls::POLL => { controls::poll(window); 0 }
        WM_TIMER if w == hub::WELCOME => { hub::welcome(window); 0 }
        // (Bit 30: the key was down already, so it repeats.)
        WM_KEYDOWN | WM_CHAR | WM_CLOSE if ask::modal() => { ask::key(window, message, w, l & (1 << 30) != 0); 0 }
        // (The first setup's, 2026-12-22: no key reaches the page behind it.)
        WM_TIMER if w == setup::LOOK => { setup::tick(window); 0 }
        WM_KEYDOWN if setup::keys(window, w, l) => 0,
        WM_KEYDOWN if settings::keys(window, w) => 0,
        WM_KEYDOWN if controls::key(window, w) => 0,
        // (A letter typed in an open list, 2026-12-22.)
        WM_CHAR if controls::typed(window, w) => 0,
        WM_ERASEBKGND => 1,
        // The window has a caption's style so that Windows opens, closes and
        // minimises it with its own animations, shadow and rounded corners,
        // like any app's; its client area is the whole window all the same,
        // drawn by us (2026-12-10, the launcher rework: it was a bare popup
        // that just appeared).
        WM_NCCALCSIZE => 0,
        // Its edges and corners size it while it is neither maximised nor
        // full screen (2026-12-18, the user: (words left out)).
        WM_NCHITTEST => edge_at(window, l) as LRESULT,
        // (No caption is painted when the window gains or loses the focus.)
        // SAFETY: as the system called us; -1 says "do not repaint the frame".
        WM_NCACTIVATE => unsafe { DefWindowProcW(window, message, w, -1) },
        // The animations' tick: it runs only while something moves (`paint`).
        WM_TIMER if w == TICK => {
            again(window);
            0
        }
        // The fish's glow held still: paint again once it may move, as more
        // of the window can be seen or the game's music has begun
        // (2026-12-12).
        // The opening's stages (2026-12-12, [`OPENING`]).
        WM_TIMER if w == OPEN_TICK => {
            open_step(window);
            0
        }
        // No key does anything while the opening is black (2026-12-12): there
        // is nothing to see it act on yet.
        WM_KEYDOWN | WM_CHAR if OPENING.load(Ordering::Relaxed) != OPEN_IN => 0,
        WM_TIMER if w == SIGHT_TICK => {
            // (With whether a game runs, 2026-12-12 midday: the breath goes on
            // wherever it is seen until a game starts.)
            if glow_may_move(sight_of(window), super::music::heard().is_some(), PLAYING.load(Ordering::Relaxed)) {
                again(window);
            }
            0
        }
        WM_SETTINGCHANGE => {
            read_motion();
            // SAFETY: as the system called us.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        WM_MOUSEMOVE => {
            controls::clear();
            let (x, y) = place();
            // A scroll view's thumb in hand follows the mouse (2026-12-10).
            let dragged = *DRAG.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((key, grab)) = dragged {
                kit_tables().drag_thumb(key, y - grab, now_ms());
                again(window);
                return 0;
            }
            // The region under the mouse, of the last paint's (2026-12-10,
            // the launcher rework). While a box is open only its own regions
            // are there.
            if kit_tables().moved(Some((x, y))) {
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
            kit_tables().moved(None);
            again(window);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => {
            let (x, y) = place();
            // SAFETY: our window.
            unsafe { SetFocus(window) };
            let hit = kit_tables().at(x, y);
            // A click outside the Play settings menu closes it, and does
            // nothing else (2026-12-18).
            if play_menu::is_open() && !matches!(hit, Some(Hit::Own(Own::PlayChoice(_)))) {
                close_play_menu();
                again(window);
                return 0;
            }
            match hit {
                Some(hit) => clicked(window, hit, y, message == WM_RBUTTONDOWN),
                // The window is dragged by the empty parts of its top bar
                // and of its left panel.
                // A double-click on the top bar's empty part maximises the
                // window or brings it back (2026-12-11, the user: (words left out)
                //); the first press
                // started the drag, so the second is told by its time here.
                None if (message == WM_LBUTTONDOWN || message == WM_LBUTTONDBLCLK) && (0..lw()).contains(&x) && (0..TOP_H).contains(&y) && second_bar_press(message, x, y) => {
                    toggle_maximise(window);
                }
                // (Not in full screen, nor from the night around the launcher
                // where it fills the screen, 2026-12-11.)
                // (The panel as far as it is slid in, 2026-12-12.)
                None if message == WM_LBUTTONDOWN && !full() && (0..lw()).contains(&x) && (0..bottom_y()).contains(&y) && (y < TOP_H || x < SIDE_NOW.load(Ordering::Relaxed)) => {
                    // SAFETY: standard Win32 title-bar drag initiation for our window.
                    unsafe {
                        ReleaseCapture();
                        SendMessageW(window, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                    }
                }
                None => {}
            }
            0
        }
        WM_LBUTTONUP => {
            // A scroll view's thumb is let go.
            if DRAG.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
                // SAFETY: the capture `clicked` took.
                unsafe { ReleaseCapture() };
                again(window);
            }
            0
        }
        WM_CAPTURECHANGED => {
            *DRAG.lock().unwrap_or_else(|e| e.into_inner()) = None;
            0
        }
        // The wheel scrolls the page under the mouse (2026-12-10): the page
        // is told first, then the kit moves the scroll view there.
        WM_MOUSEWHEEL => {
            let mut at = POINT { x: i32::from(l as u16 as i16), y: i32::from((l >> 16) as u16 as i16) };
            // SAFETY: the wheel's place is the screen's; ours is the window's.
            unsafe { ScreenToClient(window, &mut at) };
            let dpi = DPI.load(Ordering::Relaxed) as i32;
            let (ox, oy) = origin();
            let (x, y) = ((at.x - ox) * 96 / dpi, (at.y - oy) * 96 / dpi);
            let by = -i32::from((w >> 16) as u16 as i16) * kit::WHEEL_STEP / 120;
            if ask::modal() {
                kit_tables().scroll_by(ask::VIEW, by, now_ms());
                again(window);
                return 0;
            }
            if setup::open() {
                kit_tables().wheel(x, y, by, now_ms());
                again(window);
                return 0;
            }
            let Some(page) = with(|s| s.page) else { return 0 };
            if by == 0 {
                return 0;
            }
            let taken = kit::inside(page_area(), x, y)
                && match page {
                    Page::Home => page_home::wheel(by),
                    Page::Saves | Page::Mods | Page::Market | Page::Achievements | Page::Benchmark => false,
                    Page::Checks => page_checks::wheel(by),
                    Page::Runtimes => page_checks::wheel(by),
                    Page::Info => page_info::wheel(by),
                    Page::Console => page_console::wheel(by),
                    Page::Settings => false,
                };
            if !taken {
                kit_tables().wheel(x, y, by, now_ms());
            }
            again(window);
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
                kit_tables().at(cx, cy).is_some()
            };
            // SAFETY: a standard system cursor.
            unsafe { SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW })) };
            1
        }
        WM_CTLCOLOREDIT => {
            // (A brush for each skin, made once, 2026-12-18.)
            static BRUSH: [OnceLock<usize>; skin::ALL.len()] = [const { OnceLock::new() }; skin::ALL.len()];
            let field = skin::rgb(FIELD_RGB);
            // SAFETY: the edit's own device context; a brush for the process's life.
            unsafe {
                SetTextColor(w as HDC, colour(INK));
                SetBkColor(w as HDC, colour(field));
                *BRUSH[skin::current()].get_or_init(|| CreateSolidBrush(colour(field)) as usize) as LRESULT
            }
        }
        WM_COMMAND if (w >> 16) as u32 == EN_CHANGE => {
            // What is typed is the choice at once: the bottom bar's "Game"
            // follows the game's place as it is typed, and the boxes' text
            // is what the page draws under them (2026-12-10: the overrides
            // and the target rate too, which were read when Play was pressed).
            let id = (w & 0xffff) as i32;
            let typed = text(window, id);
            with(|s| match id {
                EXE => s.choices.exe = typed.trim().trim_matches('"').to_owned(),
                EXTRA => s.choices.extra = typed.trim().to_owned(),
                TARGET => s.choices.target_fps = typed.trim().to_owned(),
                SEARCH => settings::typed(&typed),
                MARKET_SEARCH => page_market::typed(&typed),
                _ => {}
            });
            again(window);
            0
        }
        // The overrides may name another engine or cache: looked at again
        // once they are typed (it was done on leaving the Performance tab).
        WM_COMMAND if (w >> 16) as u32 == EN_KILLFOCUS && (w & 0xffff) as i32 == EXTRA => {
            // (Only where they were changed since the last look.)
            let typed = text(window, EXTRA).trim().to_owned();
            let changed = *EXTRA_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) != typed;
            if changed {
                refresh_cache(window);
            }
            saved(window);
            0
        }
        WM_COMMAND if (w >> 16) as u32 == EN_KILLFOCUS && (w & 0xffff) as i32 == EXE => {
            // The game's place typed: the PC checks read its drive, so they
            // look again where it changed since their last look (2026-12-10,
            // the shell's joins).
            let typed = text(window, EXE).trim().trim_matches('"').to_owned();
            let moved = *GAME_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) != typed;
            saved(window);
            if moved {
                *GAME_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = typed;
                look_again(window, true);
            }
            0
        }
        WM_COMMAND if (w >> 16) as u32 == EN_KILLFOCUS => {
            saved(window);
            0
        }
        WM_KEYDOWN if w == usize::from(VK_RETURN) => {
            if !BUSY.load(Ordering::Acquire) && !play_menu::is_open() {
                play_menu::forget();
                act(window, What::Play);
            }
            0
        }
        WM_KEYDOWN if w == usize::from(VK_ESCAPE) && play_menu::is_open() => {
            close_play_menu();
            again(window);
            0
        }
        WM_KEYDOWN if w == usize::from(VK_ESCAPE) => {
            // From Info and the Console back to the page before them; back to
            // Home from any other page; on Home it closes.
            match with(|s| s.page).unwrap_or(Page::Home) {
                // SAFETY: a message to our window.
                Page::Home => unsafe {
                    PostMessageW(window, WM_CLOSE, 0, 0);
                },
                Page::Info | Page::Console => go_back(window),
                Page::Runtimes => switch_page(window, Page::Checks),
                Page::Market if page_market::back() => again(window),
                Page::Achievements if page_achievements::back() => again(window),
                Page::Benchmark if page_benchmark::back() => again(window),
                _ => switch_page(window, Page::Home),
            }
            0
        }
        // The mouse's back and forward buttons (2026-12-23), as a browser
        // takes them. (Not passed on: Windows would make the message below of
        // it as well.) Over a text box, and from a keyboard's own keys for
        // them, they come as that message.
        WM_XBUTTONUP | WM_APPCOMMAND => {
            let (back, forward) = if message == WM_XBUTTONUP {
                let button = (w >> 16) as u16;
                (button == XBUTTON1, button == XBUTTON2)
            } else {
                // (The top four bits say which device it came from.)
                let command = (l >> 16) as u32 & 0x0fff;
                (command == BROWSER_BACKWARD, command == BROWSER_FORWARD)
            };
            if !back && !forward {
                // SAFETY: as the system called us.
                return unsafe { DefWindowProcW(window, message, w, l) };
            }
            // (Nothing behind a box that asks, nor while the opening is black.)
            if !ask::modal() && OPENING.load(Ordering::Relaxed) == OPEN_IN {
                if back { go_back(window) } else { go_forward(window) }
            }
            1
        }
        // Q and E, and Ctrl+Tab with or without Shift, move between the
        // pages (2026-12-10: the pages, where the five tabs were).
        WM_KEYDOWN if w == usize::from(b'Q') || w == usize::from(b'E') || w == usize::from(VK_TAB) => {
            // SAFETY: the keys' state as this message found it.
            let (ctrl, shift) = unsafe { (GetKeyState(i32::from(VK_CONTROL)) < 0, GetKeyState(i32::from(VK_SHIFT)) < 0) };
            let back = if w == usize::from(VK_TAB) {
                if !ctrl {
                    return 0;
                }
                shift
            } else {
                w == usize::from(b'Q')
            };
            // (From Info and the Console, which are no tabs, they go on from
            // the tab that was open before.)
            let at = with(|s| s.trail.tab(s.page));
            if let Some(cur) = at {
                switch_page(window, if back { cur.prev() } else { cur.next() });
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
            // the user's word: (words left out)
            //). Both engines.
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        DONE => {
            let (code, play) = (w as u32, l == Job::Play as LPARAM);
            // The compile before play is over (2026-12-06): PLAY again. A box
            // that asked about it goes, and what was said of it (2026-12-22).
            with(|s| s.compile.first = false);
            ask::job_over();
            ask::toast_gone(window, "job");
            super::choose_language();
            show(window, kept());
            refresh_cache(window);
            // (The run just played is Home's last session now, 2026-12-18.)
            if play {
                session::look(window);
                // (And what it recorded of the achievements, 2026-12-22.)
                achievements::look(window);
            }
            // SAFETY: our window.
            unsafe {
                ShowWindow(window, SW_SHOW);
                SetForegroundWindow(window);
            }
            match code {
                // (A job that simply finished says nothing, 2026-12-18, the user:
                // (words left out).)
                // (After Stop, what became of it, 2026-12-22: closed by itself,
                // stopped while it started, or ended after the wait.)
                0 if play => stop_said(window, t("launcher.status.game_ended")),
                0 => status(window, ""),
                // Cancelled, or the game's window closed while its pipelines
                // were made (2026-12-06): what was made is kept. (Where STOP
                // ended the game, what became of it: `stop::said`.)
                CANCELLED_CODE => stop_said(window, t("launcher.pop.status.stopped")),
                // (A cache pack that was not saved or used: its box said why, 2026-12-22.)
                u32::MAX if l == Job::PackSave as LPARAM || l == Job::PackUse as LPARAM => status(window, ""),
                u32::MAX => status(window, t("launcher.status.not_started")),
                _ => {
                    // A run of the game that failed: the Console page, with
                    // its last lines and what went wrong in red under them
                    // (2026-12-10, the shell's joins).
                    if play {
                        switch_page(window, Page::Console);
                    }
                    // What went wrong, in plain words with its fix, where the run's output says.
                    if !(play && explain_failure(window, code)) {
                        // (The logs folder's button is on the Console page
                        // since 2026-12-10, the launcher rework.)
                        // (2026-12-22. The bug report, not one log to find by hand: the
                        // newest output is a later pass's as soon as one has started.)
                        status(window, &tf("launcher.status.ended", &[&format!("{code:#010X}")]));
                    }
                }
            }
            // (What the first setup's preparing came to, 2026-12-22.)
            setup::after_job(window, code);
            0
        }
        // The launcher's own updates (2026-12-10, from vodka's updater).
        UPDATE_CHECKED => {
            update_checked(window, w == 1);
            0
        }
        UPDATE_READY => {
            // The new executable is in place: it is started, this one closes
            // (where a game runs, once Restart now is pressed, 2026-12-18).
            restart_for_update(window);
            0
        }
        // "Copy diagnostics": the report is made (2026-12-22).
        REPORT_READY => {
            report_ready(window);
            0
        }
        PROBLEM_READY => {
            problem_ready(window);
            0
        }
        // A page's own module has something new to show (2026-12-10, the
        // launcher rework).
        REFRESH => {
            // 2026-12-17. Consume the completed Ready Check outside paint.
            hub::fix_result(window);
            // (The earlier versions the player asked for, 2026-12-22.)
            earlier_listed(window);
            // (What the Marketplace has to say, 2026-12-28.)
            page_market::landed(window);
            again(window);
            // (A preset whose own settings changed, 2026-12-26: asked once.)
            profiles::renew(window);
            0
        }
        // (Not closed while the executables are being renamed, 2026-12-10.)
        WM_CLOSE if super::update::swapping() => 0,
        WM_CLOSE => {
            // Closing the launcher while something runs stops it and then
            // closes (2026-12-06). It used to refuse ("wait until what is
            // running has ended") while cmac's pipeline passes went on,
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
                ask::toast_about(window, "job", Tone::Busy, t("launcher.pop.toast.closing"));
                return 0;
            }
            let _ = keep(&chosen(window));
            // SAFETY: our window.
            unsafe { DestroyWindow(window) };
            0
        }
        // Minimised, nothing is seen: the frame clock stops (2026-12-11); the
        // paint that comes when the window is back starts it where needed.
        WM_SIZE if w == SIZE_MINIMIZED as WPARAM => {
            stop_ticking();
            // SAFETY: as the system called us.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        // Maximised, full screen or back: the drawing's scale and place
        // (2026-12-11, the user: (words left out)).
        WM_SIZE => {
            fit_window(window);
            // SAFETY: as the system called us.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        // Maximised, the window fills its screen's work area exactly (the
        // screen less the taskbar): its client area is the whole window
        // (WM_NCCALCSIZE), so Windows' own maximised size would spill over
        // the edges (2026-12-11).
        WM_GETMINMAXINFO if l != 0 => {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            // SAFETY: our window; l is the system's MINMAXINFO for it.
            unsafe {
                if GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) != 0 {
                    let limits = &mut *(l as *mut MINMAXINFO);
                    let (work, screen) = (info.rcWork, info.rcMonitor);
                    limits.ptMaxPosition = POINT { x: work.left - screen.left, y: work.top - screen.top };
                    limits.ptMaxSize = POINT { x: work.right - work.left, y: work.bottom - work.top };
                    // Never smaller than its own layout at its own scale
                    // (sized by its edges, 2026-12-18).
                    let normal = NORMAL_DPI.load(Ordering::Relaxed) as i32;
                    limits.ptMinTrackSize = POINT { x: (WIDTH * normal / 96).min(work.right - work.left), y: (HEIGHT * normal / 96).min(work.bottom - work.top) };
                }
            }
            0
        }
        // F11: full screen, over the taskbar too, or back (2026-12-11).
        WM_KEYDOWN if w == usize::from(VK_F11) => {
            toggle_full(window);
            0
        }
        WM_DESTROY => {
            film::stop();
            settings::window_place::keep(window);
            // 2026-12-17. Never orphan a speculative preparation job.
            super::cmac::stop_preparing();
            super::update::stop_periodic();
            // (The frame clock stops with the window, 2026-12-11.)
            stop_ticking();
            // SAFETY: our window's timer; ends this thread's message loop.
            unsafe {
                KillTimer(window, TICK);
                PostQuitMessage(0);
            }
            0
        }
        // SAFETY: as the system called us.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// Whether a press on the top bar's empty part is the second of a double-
/// click: the system's own, or one within its double-click time and a few
/// units of the last (2026-12-11). The first is kept for the next.
fn second_bar_press(message: u32, x: i32, y: i32) -> bool {
    let mut last = LAST_BAR_PRESS.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a plain query.
    let within = std::time::Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
    let second = message == WM_LBUTTONDBLCLK
        || last.is_some_and(|(when, lx, ly)| when.elapsed() <= within && (x - lx).abs() <= 4 && (y - ly).abs() <= 4);
    *last = if second { None } else { Some((std::time::Instant::now(), x, y)) };
    second
}

/// What a text box says while it is empty (its number): what belongs in it.
fn edit_hint(id: i32) -> &'static str {
    match id {
        EXE => t("launcher.browse.hint"),
        EXTRA => "MUD_NAME=value; MUD_OTHER=value",
        SEARCH => t("look.sheet.find"),
        MARKET_SEARCH => t("launcher.market.search"),
        _ => t("launcher.target.hint"),
    }
}

/// The text boxes' text size, the boxes' and the page's own under them
/// ([`settings::field`]).
const EDIT_SIZE: i32 = 14;
/// `APPCOMMAND_BROWSER_BACKWARD` and `_FORWARD` (winuser.h), of `WM_APPCOMMAND`.
const BROWSER_BACKWARD: u32 = 1;
const BROWSER_FORWARD: u32 = 2;
/// `EM_SETMARGINS` (winuser.h): a text box's left and right margins.
const EM_SETMARGINS: u32 = 0x00d3;

/// The three text boxes: real controls, made hidden; each paint says where
/// they stand ([`place_edits`]).
fn edits(window: HWND) {
    for id in EDITS {
        // SAFETY: a control in our window, with a font for the process's life.
        unsafe {
            let edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                0,
                0,
                px(100),
                px(20),
                window,
                id as usize as _,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(edit, WM_SETFONT, edit_font() as usize, 1);
            // (No margins of its own: its text starts where the page draws
            // the same text under it.)
            SendMessageW(edit, EM_SETMARGINS, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, 0);
            SendMessageW(edit, EM_SETCUEBANNER, 1, wide(edit_hint(id)).as_ptr() as isize);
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
    // (Since 2026-12-12 mudskipper.exe is a Windows program with no console,
    // `main.rs`, so this finds none; kept for a console build.)
    unsafe {
        if GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32) == 1 {
            FreeConsole();
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        DPI.store(GetDpiForSystem().max(96), Ordering::Relaxed);
        anyhow::ensure!(GdiplusStartup(&mut token, &startup, null_mut()) == Ok, "GDI+ could not be started");
    }
    // Whether this is the first time ever, asked before the settings are read
    // (`kept` may write them; 2026-12-22, `setup`).
    setup::begin();
    let mut first = kept();
    if first.opening_film {
        film::prepare();
    }
    // A new player starts in a preset, Medium (2026-12-24: the Series X, the
    // launcher's console before the presets), not in Custom; the first setup's
    // own choice still comes after.
    if setup::new_pc() {
        profiles::start_new(&mut first);
    }
    let ready = if first.exe.is_empty() { t("launcher.status.choose") } else { t("launcher.status.ready") };
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        choices: first.clone(),
        page: Page::Home,
        trail: Trail::default(),
        #[cfg(test)]
        sample: None,
        tab: Tab::Start,
        edits: std::cell::Cell::new(NO_EDITS),
        status: ready.to_owned(),
        cache: CacheHealth::Checking,
        progress: None,
        compile: CompileUi::default(),
        // (Slid out at the start, 2026-12-12.)
        panel: false,
    });
    read_motion();
    let class = wide("MudskipperLauncher");
    // SAFETY: a window class and the launcher's window; messages are handled on this thread.
    unsafe {
        let instance = GetModuleHandleW(null());
        let description = WNDCLASSW {
            // (CS_DROPSHADOW left out since 2026-12-10: the shadow is
            // Windows' own for a window with a caption's style.)
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            // (The logo from the executable's resources; null without them.)
            hIcon: LoadIconW(instance, ICON_RESOURCE as *const u16),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        anyhow::ensure!(RegisterClassW(&description) != 0, "the launcher's window class was refused");
        // A caption's style without a thick frame (2026-12-10, the launcher
        // rework; WS_POPUP before): Windows then opens, closes and minimises
        // the window with its own animations, and gives it its shadow and
        // rounded corners. `WM_NCCALCSIZE` makes the whole window ours to
        // draw, so no caption shows.
        // (WS_MAXIMIZEBOX since 2026-12-11, the user: (words left out)
        //: Windows maximises it too, Win+Up and Win+Down.)
        // (WS_THICKFRAME since 2026-12-18: the window can be sized by its
        // edges, `edge_at`; the layout takes the room, `fit_window`.)
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_THICKFRAME | WS_CLIPCHILDREN;
        // In the middle of the screen's work area (the screen less the
        // taskbar), drawn smaller where it would not fit there whole at the
        // system's scale (2026-12-11, [`fit_dpi`]): every place and size is
        // `px` of the scale, so the whole window shrinks as one.
        let mut work = RECT::default();
        let have_work = SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0) != 0 && work.right > work.left;
        if !have_work {
            work = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
        }
        // (The interface size chosen, 2026-12-22: that many percent of the
        // system's scale; the system's own at Automatic, as it was.)
        SIZE.store(settings::window_place::size_kept(), Ordering::Relaxed);
        DPI.store(sized(DPI.load(Ordering::Relaxed)), Ordering::Relaxed);
        if work.right > work.left && work.bottom > work.top {
            let system = DPI.load(Ordering::Relaxed);
            DPI.store(fit_dpi(system, work.right - work.left, work.bottom - work.top), Ordering::Relaxed);
        }
        // (The scale it comes back to from maximised or full screen, kept before
        // the window is made: its first WM_SIZE comes from CreateWindowExW.)
        NORMAL_DPI.store(DPI.load(Ordering::Relaxed), Ordering::Relaxed);
        let (w, h) = (px(WIDTH), px(HEIGHT));
        let (x, y) = (work.left + ((work.right - work.left - w) / 2).max(0), work.top + ((work.bottom - work.top - h) / 2).max(0));
        let name = wide("Mudskipper");
        let window =
            CreateWindowExW(0, class.as_ptr(), name.as_ptr(), style, x, y, w, h, null_mut(), null_mut(), instance, null());
        anyhow::ensure!(!window.is_null(), "the launcher's window could not be made");
        WINDOW.store(window, Ordering::Relaxed);
        // Windows 11: rounded corners, a dark dusk-plum border, and a dark
        // frame for whatever the system still draws of it.
        let corner_round = 2i32; // DWMWCP_ROUND
        // (Black while the opening is, then the plum, 2026-12-12: [`OPENING`].)
        let border = colour(0);
        let dark = 1i32;
        DwmSetWindowAttribute(window, 20, (&raw const dark).cast(), 4);
        DwmSetWindowAttribute(window, 33, (&raw const corner_round).cast(), 4);
        DwmSetWindowAttribute(window, 34, (&raw const border).cast(), 4);
        // (The frame is worked out again now that the window is there: the
        // client area is the whole window, `WM_NCCALCSIZE`.)
        SetWindowPos(window, null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        edits(window);
        // The update check at the start (2026-12-10, from vodka's updater:
        // 1.2 s after the window shows; it asks before anything).
        let test_builds = super::update::test_builds(&first);
        show(window, first.clone());
        refresh_cache(window);
        // The pages' own looks at this PC begin as the window opens: the
        // side bar's numbers and the bottom bar's checks fill in as each is
        // done (2026-12-10, the launcher rework).
        super::pcchecks::look(window, &first, false);
        super::runtimes::look(window, &first, false);
        super::addons::look(window, first.maker, false);
        // (The game's place they looked at, 2026-12-10, the shell's joins.)
        *GAME_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = first.exe.clone();
        // The opening (2026-12-12, the user: (words left out)
        //; that afternoon:
        // "the black is like half a second maybe and then the launcher fades
        // in, dont wait for black to go to play music"; [`OPENING`]): the
        // tune (the fish's glow following it; the user: (words left out)
        //; Settings > Game & tools > Sound turns it off) begins now,
        // as the window shows black (asked before the window shows: it is
        // decoded on its own thread first), and after [`OPEN_DARK_MS`] the
        // content eases in from black: the side bar's items one after the
        // other, the page sliding up a little ([`open_step`]).
        OPENING.store(OPEN_DARK, Ordering::Relaxed);
        hub::init(window, &first);
        session::look(window);
        achievements::look(window);
        setup::opened(window);
        settings::window_place::restore(window);
        // The opening film in the black's place (2026-12-26, the owner:
        // (words left out), (words left out)
        //; [`film`]): the window
        // opens with its first picture. Not with Windows' animations off.
        let film = first.opening_film && !kit_tables().instant && !PLAYING.load(Ordering::Relaxed) && film::begin(window);
        if film {
            OPENING.store(OPEN_FILM, Ordering::Relaxed);
            film::first_picture(std::time::Duration::from_millis(400));
        } else {
            film::never_mind();
        }
        // (The first opening ever has its tune, the later ones where it is
        // asked for; the owner, 2026-12-26.)
        if first.theme_tune || setup::new_pc() {
            super::music::theme();
        }
        ShowWindow(window, SW_SHOW);
        // The black at once: a WM_PAINT waits until no other message is
        // queued, so UpdateWindow paints it now, before the checks begin.
        UpdateWindow(window);
        SetTimer(window, OPEN_TICK, if film { film::PATIENCE_MS } else { OPEN_DARK_MS }, None);
        super::update::check_soon(window, test_builds, false);
        before_the_workers();
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            // Return and Escape in a text field go to the window, and
            // Ctrl+Tab too (the pages); Q/E stay free for typing.
            if message.message == WM_KEYDOWN
                && message.hwnd != window
                && (message.wParam == usize::from(VK_RETURN)
                    || message.wParam == usize::from(VK_ESCAPE)
                    || (message.wParam == usize::from(VK_TAB) && GetKeyState(i32::from(VK_CONTROL)) < 0))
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

    /// Every box, toast and banner (2026-12-22): what each decides, its
    /// pictures, and that its words fit in every language.
    mod popups;

    /// The shown version is the package's with a trailing ".0" left off:
    /// "v1.1.1" for 1.1.1, "v1.1" for 1.1.0 (2026-12-08 evening, the user:
    /// (words left out)).
    /// The opening (2026-12-12, the user: (words left out)
    ///; that afternoon: "the
    /// black is like half a second maybe and then the launcher fades in,
    /// dont wait for black to go to play music"): half a second of black
    /// with the tune already begun, then the launcher fades in; a paint
    /// without an opening (the tests', every one after it) is the launcher
    /// itself, not black.
    #[test]
    fn the_opening_is_half_a_second_of_black_then_the_launcher() {
        assert_eq!(OPEN_DARK_MS, 500);
        assert_eq!(opening_step(OPEN_DARK), (OPEN_IN, None), "the launcher comes in after the black");
        assert_eq!(opening_step(OPEN_IN), (OPEN_IN, None), "and stays in");
        // (The fade's length, checked as the program is built: one that can
        // be seen.)
        const { assert!(OPEN_FADE_MS >= 500) };
        assert_eq!(OPENING.load(Ordering::Relaxed), OPEN_IN, "no opening unless the window's run begins one");
    }

    #[test]
    fn the_version_shows_the_third_number_unless_it_is_zero() {
        let full = format!("v{}", env!("CARGO_PKG_VERSION"));
        let shown = full.strip_suffix(".0").unwrap_or(&full);
        assert_eq!(version(), if option_env!("MUD_COMPONENTS_HASH").is_some() { format!("v{}.{} trial", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")) } else { shown.to_owned() });
    }

    /// The larger window (2026-12-11) fits every screen's work area whole:
    /// at the system's scale where there is room, a little smaller on
    /// 1366 x 768 at 100% and 1920 x 1080 at 150% (taskbars of 40 and 72
    /// pixels), never off the screen.
    /// The frame clock's pace (2026-12-11): every refresh of a 60 or
    /// 144 Hz screen where the paint fits, every second of a 240 Hz one
    /// for the launcher's 5.6 ms paint, never under 60 frames a second.
    #[test]
    fn frames_come_at_60_a_second_or_more_in_step_with_the_screen() {
        let us = |hz, paint| frame_period(hz, paint).as_micros();
        assert_eq!(us(60, 5_000), 16_666);
        assert_eq!(us(144, 5_000), 6_944);
        assert_eq!(us(144, 6_000), 13_888);
        assert_eq!(us(240, 5_600), 8_332);
        assert_eq!(us(240, 0), 4_166);
        // A paint slower than a 60th of a second still asks for 60.
        assert_eq!(us(240, 40_000), 16_664);
        assert_eq!(us(60, 40_000), 16_666);
        // A screen that does not say, or a slow one, is taken as 60 Hz.
        assert_eq!(us(0, 0), 16_666);
        assert_eq!(us(30, 0), 16_666);
    }

    /// What moves all the time (the fish's breath, a job's sheen) paints
    /// 60 to 120 times a second in step with the screen, never every
    /// refresh of a fast one, and less often only where a paint needs
    /// longer (2026-12-12 afternoon, the user: (words left out)).
    #[test]
    fn a_steady_motion_paints_about_60_a_second_in_step_with_the_screen() {
        let us = |hz, paint| steady_period(hz, paint).as_micros();
        assert_eq!(us(60, 5_000), 16_666);
        assert_eq!(us(120, 5_000), 16_666);
        assert_eq!(us(144, 5_000), 13_888);
        assert_eq!(us(240, 5_000), 16_664);
        assert_eq!(us(0, 0), 16_666);
        // A slow paint: as the frame clock's own pace.
        assert_eq!(us(144, 12_000), frame_period(144, 12_000).as_micros());
        for hz in [60, 75, 90, 100, 120, 144, 165, 240, 360] {
            let fps = 1_000_000 / us(hz, 4_000);
            assert!((60..=120).contains(&fps), "{hz} Hz: {fps} a second");
        }
    }

    /// The frame clock keeps time: ticks a period apart on average, and it
    /// stops when told to (2026-12-11).
    #[test]
    fn the_frame_clock_keeps_time_and_stops() {
        let on = AtomicBool::new(true);
        let period = std::time::Duration::from_millis(4);
        let mut ticks = Vec::new();
        let began = std::time::Instant::now();
        tick(|| period, &on, || {
            ticks.push(std::time::Instant::now());
            if ticks.len() == 50 {
                on.store(false, Ordering::Release);
            }
        });
        assert_eq!(ticks.len(), 50);
        // 50 ticks of 4 ms: 200 ms, and not much more on a busy machine.
        let took = began.elapsed().as_millis();
        assert!((195..600).contains(&took), "{took} ms");
    }

    /// Interface size (2026-12-22): Automatic is the system's scale as it
    /// was; a size of the player's own is that many percent of it, never
    /// under half size, and the window still fits the screen.
    #[test]
    fn the_interface_size_is_a_share_of_the_systems_scale() {
        assert_eq!(SIZE.load(Ordering::Relaxed), 0, "automatic unless chosen");
        for system in [96, 120, 144, 192] {
            assert_eq!(sized(system), system, "automatic: as it was");
            assert_eq!(scaled(system, 100), system);
        }
        assert_eq!((scaled(96, 130), scaled(144, 90), scaled(96, 150), scaled(96, 10)), (124, 129, 144, 48));
        // (150 % on a 1080p screen: as large as the screen takes it whole.)
        assert_eq!(fit_dpi(scaled(96, 150), 1920, 1040), 131);
        for percent in super::super::comfort::SIZES {
            let made = (WIDTH as f32, HEIGHT as f32);
            assert_eq!(super::super::comfort::size_for(percent, made, made), if percent == 0 { 100 } else { percent });
        }
    }

    #[test]
    fn the_window_fits_the_work_area_at_any_scale() {
        let size = |dpi: u32| (WIDTH * dpi as i32 / 96, HEIGHT * dpi as i32 / 96);
        for (system, work_w, work_h) in [(96, 1366, 728), (144, 1920, 1008), (96, 1920, 1040), (120, 1920, 1040), (144, 2560, 1392), (192, 3840, 2064), (96, 1280, 680)] {
            let dpi = fit_dpi(system, work_w, work_h);
            let (w, h) = size(dpi);
            assert!(dpi <= system && w <= work_w && h <= work_h, "{system} dpi on {work_w}x{work_h}: {dpi} dpi, {w}x{h}");
            // As large as fits: one step more would not.
            if dpi < system {
                let (w, h) = size(dpi + 1);
                assert!(w > work_w || h > work_h, "{system} dpi on {work_w}x{work_h}: {dpi} is not the most that fits");
            }
        }
        assert_eq!(fit_dpi(96, 1920, 1040), 96, "a 1080p screen at 100% has room");
        assert_eq!(fit_dpi(96, 1366, 728), 92);
        assert_eq!(fit_dpi(144, 1920, 1008), 127);
        assert_eq!(fit_dpi(96, 0, 0), 48, "never under half size");
    }

    /// Filling the screen (2026-12-11, the user: (words left out)
    /// 
    ///): half way between the window's own scale and the largest
    /// at which its layout fits whole; the layout at that scale covers the
    /// whole screen and is never smaller than the window's own.
    #[test]
    fn filling_the_screen_zooms_half_way_and_covers_it() {
        assert_eq!(fill_dpi(96, 1920, 1080), 116, "1080p at 100%: 121%");
        for (normal, w, h) in [(96, 2560, 1440), (96, 1920, 1080), (144, 3840, 2160), (120, 2560, 1600), (96, 3440, 1440), (96, 1366, 768)] {
            let most = fit_dpi(normal * 4, w, h);
            let dpi = fill_dpi(normal, w, h);
            assert!(dpi >= normal.min(most) && dpi <= most, "{normal} on {w}x{h}: {dpi} (most {most})");
            if most > normal {
                assert_eq!(dpi, normal + (most - normal) / 2, "{normal} on {w}x{h}: half way");
            }
            // The layout in layout units at that scale: at least the
            // window's own, so every page has its room.
            let (lw, lh) = (w * 96 / dpi as i32, h * 96 / dpi as i32);
            assert!(lw >= WIDTH && lh >= HEIGHT, "{normal} on {w}x{h}: {lw}x{lh}");
        }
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

    /// 2026-12-22. Browse takes the game's folder and tells at once what it
    /// holds: the whole game in it or straight under it, a PC game's
    /// package, or nothing (a program alone, which the file dialog took
    /// until then, is not the game).
    #[test]
    fn a_picked_folder_is_looked_at_for_the_whole_game() {
        let manifest =
            |exe: &str, family: &str| format!("<Game><ExecutableList><Executable Name=\"{exe}\" Id=\"Game\"{family} /></ExecutableList></Game>");
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("package").join("Content");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("game.exe"), b"MZ").unwrap();
        assert_eq!(picked_game(&game), Picked::Nothing);
        std::fs::write(game.join("MicrosoftGame.config"), manifest("game.exe", "")).unwrap();
        assert_eq!(picked_game(&game), Picked::Game(game.join("game.exe")));
        // The folder the package was extracted to, one above: found under it.
        assert_eq!(picked_game(&dir.path().join("package")), Picked::Game(game.join("game.exe")));
        // Two above is not looked through.
        assert_eq!(picked_game(dir.path()), Picked::Nothing);
        // The manifest names a program that is not there: not the whole game.
        std::fs::remove_file(game.join("game.exe")).unwrap();
        assert_eq!(picked_game(&game), Picked::Nothing);
        // A PC game the Xbox app installed is told as one.
        std::fs::write(game.join("game.exe"), b"MZ").unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), manifest("game.exe", " TargetDeviceFamily=\"PC\"")).unwrap();
        assert_eq!(picked_game(&game), Picked::PcGame);
        // Also where its manifest got the `.txt` ending Windows does not show.
        std::fs::rename(game.join("MicrosoftGame.config"), game.join("MicrosoftGame.config.txt")).unwrap();
        assert_eq!(picked_game(&game), Picked::PcGame);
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

    #[test]
    fn values_are_gone_through() {
        // (Cmac's own rows and its upscaler ladder too, 2026-12-08.)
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
        // Where cmac plays the upscaler reads from native down, the game's own last.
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

    /// Cmac's frame generation row (2026-12-22, 5x and 6x from LARP More
    /// Better v0.8.1): Off and 2x to 6x, each place kept as the frames shown;
    /// off until the player turns it on, as before. A card without DLSS's frame
    /// generation has 2x to 4x (2026-12-23).
    #[test]
    fn cmacs_frame_generation_row_goes_to_six_times() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let (names, at) = values(What::FramegenLevel, &c);
        assert_eq!(names, ["Off", "2x", "3x", "4x", "5x", "6x"]);
        assert_eq!(at, 0, "off by default, as before");
        for (at, times) in [(1, 2u8), (2, 3), (3, 4), (4, 5), (5, 6)] {
            choose(What::FramegenLevel, at, &mut c);
            assert_eq!((c.framegen, c.framegen_times, values(What::FramegenLevel, &c).1), (true, times, at));
        }
        // A place past the list is its last, never a count the engine has no word for.
        choose(What::FramegenLevel, 9, &mut c);
        assert_eq!(c.framegen_times, 6);
        choose(What::FramegenLevel, 0, &mut c);
        assert!(!c.framegen);
        assert_eq!(values(What::FramegenLevel, &c).1, 0);
        let amd = Choices { maker: Maker::Amd, fsr: 1, framegen: true, framegen_times: 6, ..Choices::default() };
        let (names, at) = values(What::FramegenLevel, &amd);
        assert_eq!((names.as_slice(), at), (["Off", "2x", "3x", "4x"].map(str::to_owned).as_slice(), 3));
        let (names, at) = values(What::FramegenTimes, &amd);
        assert_eq!(names, ["2x", "3x", "4x"]);
        assert_eq!(at, 2, "a 6x kept from the other engine shows as 4x here");
    }

    /// 2026-12-22, the user on an RX 7900 XTX: PS5 Pro (words left out). The page's
    /// pick goes through [`pick`], the Extra box takes what it returns ([`picked`]),
    /// and [`saved`] keeps the choices with `extra` read back from that box
    /// ([`chosen`]) into `launcher.txt`. The Pro stays picked after the round trip, on
    /// both makers; with the box left as it was (before the fix) it was gone.
    #[test]
    fn the_ps5_pro_stays_picked_through_the_extra_box_and_launcher_txt() {
        for maker in [Maker::Amd, Maker::NvidiaRtx] {
            for start in [0, 1] {
                let mut c = Choices::default().for_maker(maker);
                choose(What::Console, start, &mut c);
                // The Extra box as `show` left it.
                let mut a_box = c.extra.clone();
                // A step forward from the Series S, or a pick of the third segment.
                let at = if start == 1 { (values(What::Console, &c).1 + 1) % 3 } else { 2 };
                let extra = pick(What::Console, at, &mut c);
                assert_eq!(at, 2, "{maker:?}");
                // Before: the box kept its text and `chosen` took it back.
                let mut lost = c.clone();
                lost.extra = a_box.trim().to_owned();
                assert!(!profiles::pro_active(&lost), "{maker:?}: the stale box loses the Pro");
                // `picked`: the box gets the new text; `chosen` reads it back.
                a_box = extra.expect("the Pro's levels change Extra");
                c.extra = a_box.trim().to_owned();
                // Kept in `launcher.txt` and read again.
                let read = Choices::read(&c.own(), &c.menu(""));
                assert!(profiles::pro_active(&read), "{maker:?} from {start}: {}", read.extra);
                assert_eq!(values(What::Console, &read).1, 2, "{maker:?}: the row shows PS5 Pro");
                assert!(!read.series_s);
                // Every one of the Pro's levels reaches cmac's settings file.
                let ini = super::super::cmac::experimental::chosen(&read.extra);
                for (k, v) in profiles::PRO {
                    assert!(ini.iter().any(|(key, value)| *key == k && value == v), "{maker:?}: {k}={v}");
                }
                // And back to the Series X: the Pro's levels go.
                let extra = pick(What::Console, 0, &mut c.clone());
                assert!(extra.is_some(), "{maker:?}: leaving the Pro changes Extra too");
            }
        }
        // A pick that changes nothing typed leaves the box alone.
        let mut c = Choices::default();
        assert_eq!(pick(What::Cap, 1, &mut c), None);
    }

    /// The sort of ray tracing's row (2026-12-13): the user's three, in
    /// their order, each picked kept as F1's value; F1's shadows alone shown
    /// as Shadows and reflections and kept until another is picked.
    #[test]
    fn the_sort_of_ray_tracing_steps_through_the_three() {
        let mut c = Choices { ray_tracing: true, ..Choices::default() };
        let (names, at) = values(What::RtParts, &c);
        assert_eq!(names, ["Ray-traced reflections", "Ray-traced shadows and reflections", "Full ray tracing"]);
        assert_eq!(at, 1, "shadows and reflections with nothing kept");
        for (at, value) in [(0, "reflect"), (1, "reflect,shadow"), (2, "all")] {
            choose(What::RtParts, at, &mut c);
            assert_eq!((c.rt_parts.as_str(), values(What::RtParts, &c).1), (value, at));
        }
        // Ray tracing itself is not changed by it.
        assert!(c.ray_tracing);
        // F1's shadows alone: the nearest, and left as it is by looking.
        c.rt_parts = "shadow".into();
        assert_eq!(values(What::RtParts, &c).1, 1);
        assert_eq!(c.rt_parts, "shadow");
        choose(What::RtParts, 2, &mut c);
        assert_eq!(c.rt_parts, "all");
        // Turning ray tracing off keeps the sort for when it is on again.
        choose(What::RayTracing, 0, &mut c);
        choose(What::RayTracing, 1, &mut c);
        assert_eq!(c.rt_parts, "all");
        assert_eq!(advanced(What::RtParts, false), Some("MUD_RT_PARTS"));
    }

    #[test]
    fn the_home_screen_says_what_was_found_and_chosen() {
        assert_eq!(short_cpu("AMD Ryzen 7 9800X3D 8-Core Processor"), "AMD Ryzen 7 9800X3D");
        assert_eq!(short_cpu("Intel(R) Core(TM) i9-14900KF"), "Intel Core i9-14900KF");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "Intel Core i7-8700K");
        // An AMD card's (the same rows as NVIDIA's since 2026-12-10): the
        // FSR version with the profile, Anti-Lag 2 in Reflex's place, no
        // renderer, threads or Series X console. (Mudskipper's engine alone
        // since 2026-12-11: CMAC for AMD removed.)
        {
            let c = Choices { maker: Maker::Amd, fsr: 2, fsr4: true, framegen: true, antilag: true, ..Choices::default() };
            let rows = settings_rows(&c);
            let value = |name: &str| rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
            assert_eq!((value("Upscaler").as_str(), value("Frame generation").as_str()), ("FSR 4 Balanced", "On, 2x"));
            assert_eq!(value("Anti-Lag 2"), "On");
            assert!(rows.iter().all(|r| !matches!(r.0.as_str(), "Renderer" | "Game threads" | "Console" | "Upscaled by" | "Reflex")));
            assert!(rows.len() <= 8, "{} rows fit the panel", rows.len());
            let fsr3 = settings_rows(&Choices { fsr4: false, ..c.clone() });
            assert_eq!(fsr3.iter().find(|r| r.0 == "Upscaler").unwrap().1, "FSR 3.1 Balanced");
            assert!(settings_rows(&Choices { series_s: true, ..c.clone() }).len() <= 8);
            let rows = found_rows(&c);
            assert!(rows.len() <= 8 && rows.iter().all(|r| !matches!(r.0.as_str(), "Card maker" | "CPU maker" | "E-cores" | "DLSS files")));
        }
        let own = settings_rows(&Choices { fsr: 0, ..Choices::default() });
        assert_eq!(own.iter().find(|r| r.0 == "Upscaler").unwrap().1, "Game's own");
        // This PC's rows: a card or none, a processor, and nothing empty.
        let rows = found_rows(&Choices::default());
        assert!(rows.iter().any(|r| r.0 == "Processor") && rows.iter().all(|r| !r.1.is_empty()));
        // Where cmac plays (2026-12-08): DLSS's name with the profile, Reflex,
        // no renderer or threads, the console only on the Series S; eight
        // rows at most, as its panels hold.
        let nv = Choices { maker: Maker::NvidiaRtx, fsr: 2, framegen: true, dlss: true, ..Choices::default() };
        let rows = settings_rows(&nv);
        let value = |name: &str| rows.iter().find(|r| r.0 == name).map(|r| r.1.clone()).unwrap_or_default();
        // (Reflex on by default with the CMAC profile, 2026-12-20.)
        assert_eq!((value("Upscaler").as_str(), value("Reflex").as_str()), ("DLSS Balanced", "On"));
        assert!(rows.iter().all(|r| r.0 != "Renderer" && r.0 != "Game threads" && r.0 != "Console"));
        assert!(settings_rows(&Choices { series_s: true, ..nv.clone() }).len() <= 8);
        assert!(found_rows(&nv).len() <= 8);
    }

    /// The upscaler and frame generation as a Series S (2026-12-12, the to-do
    /// list: "fg in launcher is locked ... when on series s"): usable where
    /// the CMAC engine plays, an AMD card's too since 2026-12-22 (one engine
    /// for both makers; locked there before, on Mudskipper's engine).
    #[test]
    fn a_series_s_keeps_frame_generation_where_the_cmac_engine_plays() {
        let nv = Choices { maker: Maker::NvidiaRtx, series_s: true, fsr: 2, framegen: true, dlss: true, ..Choices::default() };
        let amd = Choices { maker: Maker::Amd, ..nv.clone() };
        for what in [What::Fsr, What::Framegen, What::FramegenTarget, What::Sharpen] {
            assert!(usable(what, &nv, false), "usable on the CMAC engine as a Series S");
            assert!(usable(what, &amd, false), "usable on an AMD card as a Series S, cmac plays there");
        }
        let rows = settings_rows(&nv);
        assert!(rows.iter().any(|r| r.0 == "Upscaler" && r.1.contains("DLSS")), "{rows:?}");
    }

    /// A picture of the window, drawn off screen exactly as `paint` draws
    /// it (through `draw`, or `what` in its place), every animation at rest;
    /// written to the shots folder as `name`.bgra where one is asked for.
    /// The regions the paint registered are left in `tables`.
    fn picture(name: &str, tables: &mut Tables, what: impl FnOnce(&mut Ui)) {
        let dump_dir = std::env::var_os("MUD_LAUNCHER_SHOTS").map(std::path::PathBuf::from);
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
            let began = std::time::Instant::now();
            {
                let canvas = Canvas::new(graphics, dc);
                tables.instant = true;
                let mut ui = Ui::new(&canvas, tables, 5_000);
                what(&mut ui);
                ui.finish();
            }
            GdipDeleteGraphics(graphics);
            GdiFlush();
            if let Some(dir) = &dump_dir {
                // (How long a paint takes, for who looks at the pictures:
                // a paint may come sixty times a second while something moves.)
                eprintln!("{name}: drawn in {:.1} ms", began.elapsed().as_secs_f64() * 1000.0);
                let _ = std::fs::create_dir_all(dir);
                let raw = std::slice::from_raw_parts(bits as *const u8, (WIDTH * HEIGHT * 4) as usize);
                let _ = std::fs::write(dir.join(format!("{name}.bgra")), raw);
            }
            SelectObject(dc, old);
            DeleteObject(dib);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
        // (But for a picture of something on its way, `Ui::moment`.)
        if tables.instant {
            assert_eq!(tables.motion(), kit::Motion::Still, "{name}: nothing moves once everything is at rest");
        }
    }

    /// A step back goes the way the pages were opened and, taken back, the
    /// same way again; it ends on Home; another page opened from there
    /// forgets what lay ahead; Q and E go on from the last tab.
    #[test]
    fn a_step_back_goes_the_way_the_pages_were_opened() {
        let (mut trail, mut page) = (Trail::default(), Page::Home);
        assert!(!trail.leads_back(page) && trail.back(page).is_none(), "nowhere to go back to at the start");
        for to in [Page::Settings, Page::Checks, Page::Info] {
            trail.leave(page);
            page = to;
        }
        assert_eq!(trail.tab(page), Page::Checks, "Info is no tab");
        for to in [Page::Checks, Page::Settings, Page::Home] {
            assert!(trail.leads_back(page));
            page = trail.back(page).unwrap();
            assert_eq!(page, to);
        }
        assert!(trail.back(page).is_none());
        page = trail.forward(page).unwrap();
        assert_eq!(page, Page::Settings);
        trail.leave(page);
        page = Page::Console;
        assert!(trail.forward(page).is_none(), "another page was opened");
        assert_eq!((trail.tab(page), trail.back(page)), (Page::Settings, Some(Page::Settings)));
        for _ in 0..100 {
            trail.leave(Page::Mods);
        }
        assert!(trail.behind.len() <= Trail::MOST);
        // (A page opened with nothing before it: Home.)
        assert_eq!(Trail::default().back(Page::Console), Some(Page::Home));
    }

    /// The Settings rows' controls (switches, choices, steppers, buttons,
    /// text boxes) of a paint lie clear of each other.
    fn controls_lie_clear(tables: &Tables, name: &str) {
        let control = |hit: &Hit| matches!(hit, Hit::Own(Own::Toggle(_) | Own::Step(..) | Own::Pick(..) | Own::Do(_) | Own::Field(_) | Own::Hub(_)));
        let regions: Vec<&kit::Region> = tables.regions().iter().filter(|r| control(&r.hit)).collect();
        assert!(regions.iter().any(|r| control(&r.hit)), "{name}: no control at all");
        for (n, a) in regions.iter().enumerate() {
            for b in &regions[n + 1..] {
                // (A stepper's own three parts and a choice's options touch
                // but do not overlap; two names never meet.)
                assert!(kit::meet(a.at, b.at).is_none(), "{name}: {a:?} lies over {b:?}");
            }
        }
    }

   /// The window in `state`, as a picture named `name`.
    fn shot(name: &str, state: &State) -> Tables {
        let mut tables = Tables::default();
        picture(name, &mut tables, |ui| draw(ui, state));
        tables
    }

    /// The time a frame of the window takes, through `render` as `paint`
    /// calls it, into a picture that stands for the window (2026-12-11, the
    /// user: (words left out)
    ///): each page of the NVIDIA sample, frames 16 ms
    /// apart after a few to warm up; the mean and the median in ms are
    /// printed for each page and for all. Run by hand:
    /// `cargo test -p mudskipper paint_times -- --ignored --nocapture`
    /// (with `--release` for the shipped program's times).
    /// GDI+ for the timing tests (2026-12-11), started once.
    fn gdiplus() {
        static GDIPLUS: std::sync::Once = std::sync::Once::new();
        GDIPLUS.call_once(|| {
            let mut token = 0;
            let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            // SAFETY: GDI+ for this test process.
            unsafe { assert_eq!(GdiplusStartup(&mut token, &startup, null_mut()), Ok) };
        });
    }

    /// The window on `page` with the NVIDIA sample, for the timing tests
    /// (2026-12-11).
    fn timed_state(page: Page) -> State {
        let here = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let c = Choices { maker: Maker::NvidiaRtx, exe: here, fsr: 2, dlss: true, framegen: true, cap: "8.333".into(), ..Choices::default() };
        let good = super::super::health::Summary { known: true, problems: 0, recommended: 0 };
        State {
            choices: c,
            page,
            trail: Trail::default(),
            sample: Some(Sample { checks: good, runtimes: good, rows: [Some(super::super::runtimes::Level::Good); 2], card: "NVIDIA GeForce RTX 5070 Ti", vram: "16" }),
            tab: Tab::Upscaling,
            edits: std::cell::Cell::new(NO_EDITS),
            status: t("launcher.status.ready").into(),
            cache: CacheHealth::Checking,
            progress: None,
            compile: CompileUi::default(),
            // (The panel in, as the timings were taken, 2026-12-12.)
            panel: true,
        }
    }

    /// The mean, the median and the slowest of `times` (ms), sorted here.
    fn spread(times: &mut [f64]) -> (f64, f64, f64) {
        times.sort_by(f64::total_cmp);
        (times.iter().sum::<f64>() / times.len().max(1) as f64, times[times.len() / 2], times[times.len() - 1])
    }

    /// A frame drawn over the kept ground (`render`, as the window paints
    /// since 2026-12-11) is the very picture drawn whole (`draw`, as the
    /// pictures are): the same colour in every pixel, on three pages.
    #[test]
    fn a_frame_on_the_kept_ground_is_the_whole_picture() {
        gdiplus();
        /// A 32-bit picture of `WIDTH` x `HEIGHT` with a DC over it, and
        /// its pixels.
        unsafe fn dib() -> (HDC, HBITMAP, HGDIOBJ, *const u8) {
            let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: WIDTH, biHeight: -HEIGHT, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default() };
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let mut bits: *mut std::ffi::c_void = null_mut();
            // SAFETY: as the caller promises (released by the caller).
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                assert!(!bitmap.is_null() && !bits.is_null());
                let old = SelectObject(dc, bitmap);
                SetBkMode(dc, TRANSPARENT as i32);
                (dc, bitmap, old, bits as *const u8)
            }
        }
        for page in [Page::Home, Page::Settings, Page::Info] {
            let state = timed_state(page);
            // SAFETY: pictures of the test's own, released here.
            unsafe {
                let (whole, whole_bitmap, whole_old, whole_bits) = dib();
                let mut graphics = null_mut();
                assert_eq!(GdipCreateFromHDC(whole, &mut graphics), Ok);
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
                {
                    let canvas = Canvas::new(graphics, whole);
                    let mut tables = Tables::default();
                    tables.instant = true;
                    let mut ui = Ui::new(&canvas, &mut tables, 5_000);
                    draw(&mut ui, &state);
                    ui.finish();
                }
                GdipDeleteGraphics(graphics);
                GdiFlush();
                let (framed, framed_bitmap, framed_old, framed_bits) = dib();
                let mut tables = Tables::default();
                tables.instant = true;
                render(framed, WIDTH, HEIGHT, &mut tables, 5_000, |ui| draw_over(ui, &state));
                GdiFlush();
                let size = (WIDTH * HEIGHT * 4) as usize;
                let (a, b) = (std::slice::from_raw_parts(whole_bits, size), std::slice::from_raw_parts(framed_bits, size));
                // (The colour only: GDI's text leaves the fourth byte alone.)
                let differ = (0..size).filter(|i| i % 4 != 3 && a[*i] != b[*i]).count();
                assert_eq!(differ, 0, "{page:?}: {differ} bytes differ");
                for (dc, bitmap, old) in [(whole, whole_bitmap, whole_old), (framed, framed_bitmap, framed_old)] {
                    SelectObject(dc, old);
                    DeleteObject(bitmap);
                    DeleteDC(dc);
                }
            }
        }
    }

    #[test]
    #[ignore = "measures paint times; run by hand with --nocapture"]
    fn paint_times() {
        gdiplus();
        const WARM: usize = 5;
        const FRAMES: usize = 60;
        let mut all = Vec::new();
        // (The Console is a Settings tab since 2026-12-11.)
        for page in [Page::Home, Page::Checks, Page::Settings, Page::Runtimes, Page::Info] {
            let state = timed_state(page);
            let mut tables = Tables::default();
            let mut times = Vec::new();
            // SAFETY: a 32-bit picture of ours standing for the window,
            // drawn into through `render` and released here.
            unsafe {
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
                let old = SelectObject(dc, bitmap);
                for frame in 0..WARM + FRAMES {
                    let began = std::time::Instant::now();
                    render(dc, WIDTH, HEIGHT, &mut tables, 10_000 + 16 * frame as u64, |ui| draw_over(ui, &state));
                    GdiFlush();
                    if frame >= WARM {
                        times.push(began.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                SelectObject(dc, old);
                DeleteObject(bitmap);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
            let (mean, median, slowest) = spread(&mut times);
            eprintln!("paint {page:?}: mean {mean:.2} ms, median {median:.2} ms, slowest {slowest:.2} ms");
            all.extend(times);
        }
        let (mean, median, _) = spread(&mut all);
        eprintln!("paint, every page ({WIDTH} x {HEIGHT}): mean {mean:.2} ms, median {median:.2} ms");
    }

    /// The frames a window shows while something moves (2026-12-11, the
    /// user: (words left out)): a
    /// real window on the screen, see-through and never focused, paints the
    /// Settings page as the launcher's own does, for two seconds paced by
    /// the frame clock and two by the 15 ms window timer it replaced (set
    /// again at every paint, as the launcher did). The time between frames
    /// and the paints' own times are printed. Run by hand:
    /// `cargo test -p mudskipper frame_times -- --ignored --nocapture`.
    #[test]
    #[ignore = "opens a see-through window for four seconds; run by hand with --nocapture"]
    fn frame_times() {
        use std::cell::RefCell;
        use std::time::{Duration, Instant};
        gdiplus();
        struct Run {
            clock: bool,
            state: State,
            tables: Tables,
            began: Instant,
            frames: Vec<Instant>,
            paints: Vec<f64>,
        }
        thread_local! {
            static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
        }
        const LONG: Duration = Duration::from_secs(2);
        unsafe extern "system" fn proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: as the system called us, on the test's own window.
            unsafe {
                match message {
                    WM_PAINT => {
                        let mut p = PAINTSTRUCT::default();
                        let dc = BeginPaint(window, &mut p);
                        let (more, clock) = RUN.with_borrow_mut(|run| {
                            let Some(run) = run.as_mut() else { return (false, false) };
                            let began = Instant::now();
                            render(dc, WIDTH, HEIGHT, &mut run.tables, now_ms(), |ui| draw_over(ui, &run.state));
                            run.paints.push(began.elapsed().as_secs_f64() * 1000.0);
                            run.frames.push(Instant::now());
                            (run.began.elapsed() < LONG, run.clock)
                        });
                        EndPaint(window, &p);
                        match (more, clock) {
                            (true, true) => {
                                start_ticking(window, false);
                            }
                            (true, false) => {
                                SetTimer(window, TICK, 15, None);
                            }
                            (false, _) => {
                                stop_ticking();
                                KillTimer(window, TICK);
                                DestroyWindow(window);
                            }
                        }
                        0
                    }
                    WM_TIMER => {
                        InvalidateRect(window, null(), 0);
                        0
                    }
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        0
                    }
                    _ => DefWindowProcW(window, message, w, l),
                }
            }
        }
        let class = wide("mudskipper frame times");
        // SAFETY: a window class and windows of this test's own, each
        // destroyed when its run is over, and the thread's message loop.
        unsafe {
            // A few frames first, off the screen, as the launcher has painted
            // a few before anything moves: the clock's pace follows the
            // paints' time ([`PAINT_US`]).
            {
                let (state, mut tables) = (timed_state(Page::Settings), Tables::default());
                let screen = GetDC(null_mut());
                let dc = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
                let old = SelectObject(dc, bitmap);
                for frame in 0..10 {
                    render(dc, WIDTH, HEIGHT, &mut tables, 1_000 + 16 * frame, |ui| draw_over(ui, &state));
                }
                SelectObject(dc, old);
                DeleteObject(bitmap);
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
            }
            let instance = GetModuleHandleW(null());
            let description = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
            assert_ne!(RegisterClassW(&description), 0);
            for clock in [true, false] {
                RUN.set(Some(Run { clock, state: timed_state(Page::Settings), tables: Tables::default(), began: Instant::now(), frames: Vec::new(), paints: Vec::new() }));
                let window = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, WIDTH, HEIGHT, null_mut(), null_mut(), instance, null());
                assert!(!window.is_null());
                SetLayeredWindowAttributes(window, 0, 1, LWA_ALPHA);
                ShowWindow(window, SW_SHOWNOACTIVATE);
                let mut message = MSG::default();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                let run = RUN.take().expect("the run");
                // (The first few frames, while the window appears, left out.)
                let mut gaps: Vec<f64> = run.frames.windows(2).skip(5).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
                let mut paints = run.paints;
                let (mean, median, slowest) = spread(&mut gaps);
                let (paint_mean, paint_median, _) = spread(&mut paints);
                let by = if clock { format!("frame clock at {:.2} ms", f64::from(PERIOD_US.load(Ordering::Relaxed)) / 1000.0) } else { "15 ms window timer".into() };
                eprintln!(
                    "frames by the {by}: {} in 2 s, between frames mean {mean:.2} ms ({:.0} a second), median {median:.2} ms, slowest {slowest:.2} ms; paint mean {paint_mean:.2} ms, median {paint_median:.2} ms",
                    gaps.len() + 1,
                    1000.0 / mean
                );
            }
        }
    }

    #[test]
    fn embedded_assets_decode_and_tabs_render() {
        use super::super::health::Summary;
        let mut token = 0;
        let startup = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        // SAFETY: initialize GDI+ for headless bitmap verification.
        unsafe {
            assert_eq!(GdiplusStartup(&mut token, &startup, null_mut()), Ok);
        }
        let a = assets();
        assert_ne!(a.logo, 0, "the logo did not decode");
        assert_eq!((a.logo_w, a.logo_h), LOGO_SIZE);
        // Pictures in another language, to see that its words fit: where a
        // shots folder is asked for, the display language's own variable is
        // followed (as the launcher follows it). Never in a plain test run:
        // the language is the whole process's, and other tests read English.
        if std::env::var_os("MUD_LAUNCHER_SHOTS").is_some()
            && let Result::Ok(language) = std::env::var(mudskipper_core::i18n::LANGUAGE)
        {
            mudskipper_core::i18n::set_language(&language);
        }

        // The game's place in the pictures: a file that is there, so "Game"
        // reads as found. This test's own program, except (2026-12-11) when
        // pictures are written (`MUD_LAUNCHER_SHOTS`): then an empty stand-in
        // under Windows' shared Public folder. Since the window grew, Home
        // shows the whole path, and the README's pictures must not carry a
        // user's folder name.
        let stand_in = std::env::var_os("MUD_LAUNCHER_SHOTS")
            .and(std::env::var_os("PUBLIC"))
            .map(|p| std::path::PathBuf::from(p).join(r"Games\Mudskipper sample\game.exe"))
            .filter(|p| p.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(p, b"").is_ok());
        let here = match stand_in {
            Some(p) => p.to_string_lossy().into_owned(),
            None => std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        let sample = Choices { exe: here, fsr: 1, fsr4: true, framegen: true, cap: "16.667".into(), ..Choices::default() };
        // An NVIDIA RTX card's too, where cmac plays (2026-12-08), its
        // pictures named "nv-..."; the AMD sample's "amd-...".
        let nv_sample = Choices { maker: Maker::NvidiaRtx, fsr: 2, dlss: true, cap: "8.333".into(), ..sample.clone() };
        let good = Summary { known: true, problems: 0, recommended: 0 };
        let warm = CacheHealth::Warm(crate::launcher::CacheCounts {
            shaders_fresh: true,
            shaders_any: true,
            shaders_count: 15_000,
            used_total: 2_100,
            used_missing: 0,
            known_total: 84_000,
            known_missing: 81_900,
            // (S1.3b's flag, 2026-12-06: not lost.)
            ..Default::default()
        });
        // "Your PC" in the pictures: a card of the sample's maker.
        let pc_of = |c: &Choices| if c.maker == Maker::NvidiaRtx { ("NVIDIA GeForce RTX 5070 Ti", "16") } else { ("AMD Radeon RX 9070 XT", "16") };
        // The chips' rows of the Components page (2026-12-10, the shell's
        // joins): the engine's and the upscaler's, all green.
        let green = [Some(super::super::runtimes::Level::Good); 2];
        let sample_of = |c: &Choices, checks: Summary, runtimes: Summary, rows| {
            let (card, vram) = pc_of(c);
            Some(Sample { checks, runtimes, rows, card, vram })
        };
        let state_of = |c: &Choices, page: Page| State {
            choices: c.clone(),
            page,
            trail: Trail::default(),
            sample: sample_of(c, good, good, green),
            tab: Tab::Upscaling,
            edits: std::cell::Cell::new(NO_EDITS),
            // (In the display language, as the window starts with it: the
            // English word showed beside the bar's line in the German
            // pictures, 2026-12-10.)
            status: t("launcher.status.ready").into(),
            cache: warm,
            progress: None,
            compile: CompileUi::default(),
            // (The panel slid in, as the pictures were before 2026-12-12; the
            // panel out has its own pictures below.)
            panel: true,
        };

        // Every page, for the NVIDIA sample and the AMD one, all green.
        for (prefix, c) in [("nv", &nv_sample), ("amd", &sample)] {
            for page in Page::ALL {
                let tables = shot(&format!("{prefix}-{page:?}").to_ascii_lowercase(), &state_of(c, page));
                // The three tabs and the Info button, the window's three
                // buttons (maximise since 2026-12-11), Discord, PLAY and the
                // five checks are there to click on every page (Components
                // and Console have no tab since 2026-12-11).
                for page in Page::TABS.into_iter().chain([Page::Info]) {
                    assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Nav(page))), "{prefix} {page:?}");
                }
                assert!(!tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Nav(Page::Runtimes))), "{prefix} {page:?}: no Components tab");
                // (The tabs end before the window's three buttons begin.)
                for r in tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::Nav(_))) && r.at[1] < TOP_H) {
                    assert!(r.at[0] + r.at[2] <= WIDTH - 46 * 3, "{prefix} {page:?}: {r:?}");
                }
                // (The GitHub link too since 2026-12-12 late evening, the
                // repository public: "update launcher so it shows github link too".)
                for own in [Own::Minimize, Own::Maximize, Own::Close, Own::Play, Own::Problem, Own::Discord, Own::Do(What::Github), Own::Chip(0), Own::Chip(shell::CHECKS as u8 - 1)] {
                    assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(own)), "{prefix} {page:?}: {own:?}");
                }
                // Nothing clickable lies outside the window.
                for r in tables.regions() {
                    let [x, y, w, h] = r.at;
                    assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT, "{prefix} {page:?}: {r:?}");
                }
            }
            // The pages that are files of their own, with more to show
            // (their own samples).
            page_home::sample(1);
            page_checks::sample(1);
            page_console::sample(1);
            page_info::sample(1);
            for page in [Page::Home, Page::Checks, Page::Runtimes, Page::Info] {
                shot(&format!("{prefix}-{page:?}-1").to_ascii_lowercase(), &state_of(c, page));
            }
            page_home::sample(0);
            // The five skins (2026-12-18): Home and Settings > Launcher in
            // each, its swatches there to click; then Dusk again.
            for (n, skin) in skin::ALL.iter().enumerate() {
                skin::set(n);
                shot(&format!("{prefix}-skin-{}-home", skin.id), &state_of(c, Page::Home));
                let tools = State { tab: Tab::Launcher, ..state_of(c, Page::Settings) };
                shot(&format!("{prefix}-skin-{}-settings", skin.id), &tools);
            }
            skin::set(0);
            // Play settings beside PLAY, and its menu open over the bottom
            // bar (2026-12-18): only its four choices answer the mouse then,
            // and they stand inside the window, above the bar.
            // A question in the middle of the window, its answers inside it.
            // (All the boxes have their pictures in `tests::popups`, 2026-12-22.)
            ask::open_for_test(Some(hub::restart_box()), None, false, "");
            let tables = shot(&format!("{prefix}-dialog"), &state_of(c, Page::Checks));
            ask::open_for_test(None, None, false, "");
            let answers: Vec<_> = tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::Answer(_)))).map(|r| r.at).collect();
            assert_eq!(answers.len(), 2, "{prefix}: the dialog's answers");
            let (left, right) = (answers.iter().map(|a| a[0]).min().unwrap_or(0), answers.iter().map(|a| a[0] + a[2]).max().unwrap_or(0));
            assert!(left > WIDTH / 3 && right < WIDTH - 200, "{prefix}: the dialog in the middle: {left}..{right}");
            let tables = shot(&format!("{prefix}-play-settings"), &state_of(c, Page::Home));
            assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::PlaySettings)), "{prefix}: Play settings");
            play_menu::set_open(true);
            let tables = shot(&format!("{prefix}-play-menu"), &state_of(c, Page::Home));
            play_menu::set_open(false);
            let choices: Vec<_> = tables.regions().iter().filter(|r| matches!(r.hit, Hit::Own(Own::PlayChoice(_)))).collect();
            assert_eq!(choices.len(), 4, "{prefix}: the menu's choices");
            for r in &choices {
                let [x, y, w, h] = r.at;
                assert!(x >= 0 && y >= TOP_H && x + w <= WIDTH && y + h <= bottom_y(), "{prefix}: {r:?}");
            }
            assert!(!tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Play)), "{prefix}: PLAY is under the menu");
            // Mods and Saves (2026-12-18, vodka's pages): nothing there, then
            // mods on, off and with warnings, VISE, other installs and
            // backups, then an import waiting for Play.
            for n in 0..3 {
                library::sample(n);
                let mut s = state_of(c, Page::Mods);
                if n == 2 {
                    s.choices.import_save = true;
                    s.choices.import_from = r"C:\Users\Player\AppData\Local\vodka\data".into();
                }
                if n < 2 {
                    shot(&format!("{prefix}-mods-s{n}"), &s);
                }
                s.page = Page::Saves;
                shot(&format!("{prefix}-saves-s{n}"), &s);
            }
            // The achievements (2026-12-22): filtered, then one opened of each
            // kind (the list as it opens is among the pages above).
            for n in 1..=6 {
                page_achievements::sample(n);
                let tables = shot(&format!("{prefix}-achievements-{n}"), &state_of(c, Page::Achievements));
                assert!(tables.regions().iter().any(|r| matches!(r.hit, Hit::Page(_))), "{prefix} achievements {n}");
            }
            page_achievements::sample(0);
            // The Marketplace (2026-12-28): empty, the list, one opened, the
            // installed, the updates, the sources.
            for n in 0..=5 {
                page_market::sample(n);
                let tables = shot(&format!("{prefix}-market-{n}"), &state_of(c, Page::Market));
                assert!(tables.regions().iter().any(|r| matches!(r.hit, Hit::Page(_))), "{prefix} market {n}");
            }
            page_market::sample(0);

            // The left panel slid out, as at the start (2026-12-12): the page
            // has the whole width, the handle stands at the left edge, and
            // Your PC and Next run are gone until it is slid in.
            for page in [Page::Home, Page::Settings] {
                let out = State { panel: false, ..state_of(c, page) };
                let tables = shot(&format!("{prefix}-{page:?}-panel-out").to_ascii_lowercase(), &out);
                let handle = tables.regions().iter().find(|r| r.hit == Hit::Own(Own::Panel)).map(|r| r.at);
                assert!(handle.is_some_and(|[x, y, ..]| x == 0 && y >= TOP_H), "{prefix} {page:?}: {handle:?}");
                assert!(!tables.regions().iter().any(|r| matches!(r.hit, Hit::Own(Own::NextRun | Own::Discord))), "{prefix} {page:?}: the panel is out");
                for r in tables.regions() {
                    let [x, y, w, h] = r.at;
                    assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT, "{prefix} {page:?}: {r:?}");
                }
            }
            // Slid in, the handle stands on the panel's edge.
            let tables = shot(&format!("{prefix}-home-panel-in"), &state_of(c, Page::Home));
            assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Panel) && r.at[0] == SIDE_W), "{prefix}: the handle on the edge");
            // The Console with a run, then read further up a long run:
            // Auto-scroll off, and its button back to the newest line
            // (2026-12-10). Open logs folder and Bug report are in its toolbar.
            let console = state_of(c, Page::Console);
            let tables = shot(&format!("{prefix}-console-1"), &console);
            // (And Copy diagnostics, 7, since 2026-12-22.)
            for id in [4, 6, 7] {
                assert!(tables.regions().iter().any(|r| r.hit == Hit::Page(id)), "{prefix} console: {id}");
            }
            page_console::sample(2);
            shot(&format!("{prefix}-console-2"), &console);
            // The Components page's other states (2026-12-10: all ready;
            // files beside the program; on the AMD card the Agility SDK's
            // runtime beside it since CMAC for AMD went, 2026-12-11).
            for n in 2..=3 {
                page_checks::sample(if n == 2 { 8 } else { 7 });
                shot(&format!("{prefix}-runtimes-{n}"), &state_of(c, Page::Runtimes));
            }
            page_home::sample(0);
            page_checks::sample(0);
            page_console::sample(0);
            page_info::sample(0);
            // The PC Checks page's states (its own samples: with things to
            // look at, the first look running, after "Fix all", while a fix
            // is made), each with what it offers to click; since 2026-12-11
            // also its recommended settings' (5 to 8: the review with lines,
            // with nothing to change, cmac not read, after Apply).
            for n in 1..=8 {
                page_checks::sample(n);
                let name = format!("{prefix}-checks-{n}");
                let mut tables = shot(&name, &state_of(c, Page::Checks));
                // (The card's recommendation stands under the components since 2026-12-25.)
                if n == 6 {
                    kit::scroll_to("checks", 100_000);
                    let state = state_of(c, Page::Checks);
                    picture(&format!("{name}-end"), &mut tables, |ui| draw(ui, &state));
                }
                let ids: Vec<u32> = tables.regions().iter().filter_map(|r| if let Hit::Page(id) = r.hit { Some(id) } else { None }).collect();
                // (Sample 8 shows optional components to install: an AMD
                // card is offered none since 2026-12-19, as Mudskipper's
                // engine loads none of them.)
                if !(n == 8 && c.maker == Maker::Amd) {
                    page_checks::offered(n, &ids);
                }
            }
            page_checks::sample(0);

            // The game not chosen yet: red, and "Choose your game".
            let none = State { choices: Choices { exe: String::new(), ..c.clone() }, status: t("launcher.status.choose").into(), ..state_of(c, Page::Home) };
            shot(&format!("{prefix}-state-no-game"), &none);
            // Things to look at: the side bar's numbers, amber and red checks.
            let attention = State {
                // (DLSS's files missing where DLSS is chosen: amber, as its
                // row on the Components page.)
                sample: sample_of(
                    c,
                    Summary { known: true, problems: 1, recommended: 2 },
                    Summary { known: true, problems: 0, recommended: 1 },
                    [green[0], Some(if c.uses_dlss() { super::super::runtimes::Level::Recommended } else { super::super::runtimes::Level::Good })],
                ),
                cache: CacheHealth::NeedsWork(crate::launcher::CacheCounts {
                    shaders_fresh: false,
                    shaders_any: true,
                    used_total: 2_100,
                    used_missing: 1_842,
                    known_total: 84_000,
                    known_missing: 84_000,
                    ..Default::default()
                }),
                status: "Logs: D:\\Games\\mudskipper\\logs".into(),
                ..state_of(c, Page::Checks)
            };
            shot(&format!("{prefix}-state-attention"), &attention);
            // Still being looked at: grey checks.
            let checking = State {
                sample: sample_of(c, Summary::default(), Summary::default(), [None; 2]),
                cache: CacheHealth::Checking,
                ..state_of(c, Page::Runtimes)
            };
            shot(&format!("{prefix}-state-checking"), &checking);
        }

        // A job running with its progress, and CANCEL.
        let warming = Progress {
            step: 2,
            steps: 2,
            title: "Warming the pipelines you have used".into(),
            done: 1_280,
            total: 2_000,
            detail: "1,280 / 2,000  \u{00b7}  420 cached, 860 compiled  \u{00b7}  14s".into(),
        };
        let running = State { status: "Warming the pipelines you have used ...".into(), cache: CacheHealth::Checking, progress: Some(warming.clone()), ..state_of(&sample, Page::Home) };
        let tables = shot("state-progress", &running);
        assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Play)), "CANCEL is PLAY's place");
        assert!(!tables.regions().iter().any(|r| matches!(r.hit, Hit::Own(Own::Chip(_)))), "the progress stands where the checks were");
        // Compiling before play: PLAY NOW beside CANCEL (2026-12-06).
        let first = State { compile: CompileUi { first: true }, ..State { progress: Some(warming), ..state_of(&nv_sample, Page::Home) } };
        let tables = shot("state-play-now", &first);
        assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::PlayNow)));

        // While the game is played (2026-12-22, `launcher::stop`): STOP in
        // PLAY's place where the NVIDIA engine plays; "Closing..." with
        // nothing to press and the seconds beside the line; what became of
        // the game; "Playing" where the other engine plays, as before. (The
        // question before Stop, the box after a crash, the earlier version's
        // and the colour's are among the boxes: `tests::popups`.)
        {
            use super::super::stop::Shown;
            let home = |c: &Choices, status: String| State { status, ..state_of(c, Page::Home) };
            let ready = || t("launcher.status.ready").to_owned();
            shell::playing_for_test(Some(Shown::Running));
            let tables = shot("state-stop", &home(&nv_sample, ready()));
            assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Play)), "STOP is in PLAY's place");
            shell::playing_for_test(Some(Shown::Closing(7)));
            let tables = shot("state-stop-closing", &home(&nv_sample, tf("launcher.status.closing_game", &[&7])));
            assert!(!tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Play)), "nothing to press while it closes");
            shell::playing_for_test(Some(Shown::Nothing));
            shot("state-playing", &home(&sample, ready()));
            shell::playing_for_test(None);
            shot("state-stop-closed", &home(&nv_sample, t("launcher.status.game_closed").to_owned()));
            // (Ended after the wait: the bottom line and, whole, a toast.)
            let forced = tf("launcher.status.game_forced", &[&10]);
            ask::toasts_for_test(&[(Tone::Warn, forced.as_str())]);
            let tables = shot("state-stop-forced", &home(&nv_sample, forced.clone()));
            ask::toasts_for_test(&[]);
            assert!(tables.regions().iter().any(|r| matches!(r.hit, Hit::Own(Own::Answer(_)))), "the toast is there");
        }
        // The Settings page (2026-12-23, after vodka's): for an NVIDIA RTX
        // card and an AMD card, every tab from the top and at its end, a
        // search, the settings changed and the profile menu.
        use settings::Id;
        for (prefix, c) in [("nv", &nv_sample), ("amd", &sample)] {
            let state = state_of(c, Page::Settings);
            settings::look_as("", false, None);
            kit::scroll_to(settings::ROWS, 0);
            // 2026-12-25. Each preset with its settings, all of them there to change; a search
            // finds the expert ones too.
            let row_of = |tables: &Tables, w: What| tables.regions().iter().any(|r| matches!(r.hit, Hit::Own(Own::Step(at, _) | Own::Toggle(at) | Own::Pick(at, _)) if at == w));
            let every = Hit::Own(Own::Hub(hub::Action::Profile(profiles::Action::Advanced)));
            let pick = |n: usize| Hit::Own(Own::Hub(hub::Action::Profile(profiles::Action::Pick(n))));
            settings::advanced_as(false);
            for n in 0..=profiles::CUSTOM {
                let mut p = c.clone();
                if n < profiles::CUSTOM {
                    profiles::preset(&mut p, n);
                }
                profiles::use_for_test(Some(n), None);
                for (tab, there) in [(Tab::Quality, What::RayTracing), (Tab::Upscaling, What::Fsr), (Tab::Display, What::Output)] {
                    settings::look_as("", false, None);
                    let name = format!("{prefix}-settings-preset-{n}-{tab:?}").to_ascii_lowercase();
                    let state = State { tab, panel: false, ..state_of(&p, Page::Settings) };
                    let mut tables = shot(&name, &state);
                    controls_lie_clear(&tables, &name);
                    assert!(row_of(&tables, there), "{name}: {there:?}");
                    assert!(tables.regions().iter().any(|r| r.hit == every), "{name}: every setting");
                    for other in [Tab::Start, Tab::Profiles, Tab::Quality, Tab::Upscaling, Tab::Display, Tab::Game, Tab::Controller, Tab::Launcher] {
                        assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::SubTab(other))), "{name}: the tab {other:?}");
                    }
                    assert!(!tables.regions().iter().any(|r| r.hit == Hit::Own(Own::SubTab(Tab::Advanced))), "{name}");
                    if n == profiles::MEDIUM {
                        kit::scroll_to(settings::ROWS, 100_000);
                        picture(&format!("{name}-end"), &mut tables, |ui| draw(ui, &state));
                        controls_lie_clear(&tables, &name);
                        kit::scroll_to(settings::ROWS, 0);
                    }
                }
                // The Quick setup: every preset, and nothing else to set (2026-12-26).
                for panel in [false, true] {
                    settings::look_as("", false, None);
                    let name = format!("{prefix}-settings-start-{n}{}", if panel { "-narrow" } else { "" });
                    let state = State { tab: Tab::Start, panel, ..state_of(&p, Page::Settings) };
                    let mut tables = shot(&name, &state);
                    controls_lie_clear(&tables, &name);
                    for b in 0..profiles::CUSTOM {
                        assert!(tables.regions().iter().any(|r| r.hit == pick(b)), "{name}: the preset {b}");
                    }
                    kit::scroll_to(settings::ROWS, 100_000);
                    picture(&format!("{name}-end"), &mut tables, |ui| draw(ui, &state));
                    controls_lie_clear(&tables, &name);
                    for gone in [What::Output, What::Fsr, What::FramegenLevel, What::RayTracing] {
                        assert!(!row_of(&tables, gone), "{name}: {gone:?}");
                    }
                    kit::scroll_to(settings::ROWS, 0);
                }
                for (query, there) in [("sharpen", What::Sharpen), ("upscal", What::Fsr), ("ray tracing", What::RayTracing)] {
                    settings::look_as(query, false, None);
                    let tables = shot(&format!("{prefix}-settings-preset-{n}-search-{}", query.replace(' ', "-")), &state_of(&p, Page::Settings));
                    assert!(row_of(&tables, there), "{prefix} {n}: {there:?} found by a search");
                }
            }
            profiles::use_for_test(None, None);
            settings::advanced_as(true);
            for tab in Tab::ALL {
                settings::look_as("", false, None);
                let state = State { tab, panel: false, ..state_of(c, Page::Settings) };
                let name = format!("{prefix}-settings-{tab:?}").to_ascii_lowercase();
                let mut tables = shot(&name, &state);
                controls_lie_clear(&tables, &name);
                assert!(state.edits.get()[3].is_some(), "{name}: the search box");
                for other in Tab::ALL {
                    assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::SubTab(other))), "{name}: the tab {other:?}");
                }
                // (Its first control stands high on the page, right of the places.)
                let first = tables.regions().iter().filter(|r| r.at[1] > TOP_H && r.at[0] > 260 && r.at[1] < bottom_y()).map(|r| r.at[1]).min();
                assert!(first.is_some_and(|y| y < 160), "{name}: {first:?}");
                kit::scroll_to(settings::ROWS, 100_000);
                picture(&format!("{name}-end"), &mut tables, |ui| draw(ui, &state));
                controls_lie_clear(&tables, &name);
                kit::scroll_to(settings::ROWS, 0);
            }
            // With the left panel slid in: the narrowest the page gets.
            settings::look_as("", false, Some(Id::Row(What::Fsr)));
            let name = format!("{prefix}-settings-narrow");
            controls_lie_clear(&shot(&name, &state), &name);
            // Every output size open under its setting.
            settings::look_as("", false, Some(Id::Row(What::Output)));
            let name = format!("{prefix}-settings-sizes");
            controls_lie_clear(&shot(&name, &State { tab: Tab::Display, panel: false, ..state_of(c, Page::Settings) }), &name);
            // The other engine chosen: the top bar and Home name it, where a card has it.
            let other = Choices { native_engine: true, ..c.clone() };
            assert_eq!(engine_tag(&other) == crate::launcher::cmac::native::NAME, crate::launcher::cmac::native::offered(&other), "{prefix}");
            for (page, name) in [(Page::Settings, "settings"), (Page::Home, "home")] {
                shot(&format!("{prefix}-engine-{name}"), &State { tab: Tab::Game, panel: false, ..state_of(&other, page) });
            }
            // The keys on a setting: it is the one explained.
            settings::look_as("", false, None);
            controls::focus(Hit::Own(Own::Step(What::Cap, false)));
            shot(&format!("{prefix}-settings-keys"), &state);
            assert_eq!(settings::explained(), Some(Id::Row(What::Cap)), "{prefix}: the setting the keys are on");
            controls::clear();
            // A search looks through every tab.
            settings::look_as("frame", false, None);
            let tables = shot(&format!("{prefix}-settings-search"), &state);
            controls_lie_clear(&tables, "search");
            settings::look_as("qqqq", false, None);
            shot(&format!("{prefix}-settings-nothing"), &state);
            // The search goes to the pages too (2026-12-22): "Go to" over
            // what is found, the Saves page a button in the page.
            settings::look_as(t(Page::Saves.name()), false, None);
            let name = format!("{prefix}-settings-goto");
            let tables = shot(&name, &state);
            controls_lie_clear(&tables, &name);
            assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Nav(Page::Saves)) && r.at[1] > TOP_H && r.at[0] > 260), "{name}: the Saves page among what is found");
            // Some settings changed, and the filter on them.
            let mut changed = c.clone();
            changed.borderless = false;
            changed.series_s = true;
            super::profiles::set(&mut changed, "CMAC_VSYNC", "1");
            super::profiles::set(&mut changed, "ini.water_reflection_quality", "low");
            let changed = State { tab: Tab::Display, ..state_of(&changed, Page::Settings) };
            settings::look_as("", false, None);
            shot(&format!("{prefix}-settings-changes"), &changed);
            settings::look_as("", true, None);
            let tables = shot(&format!("{prefix}-settings-changed"), &changed);
            controls_lie_clear(&tables, "changed");
            // 2026-12-19, after vodka 0.8.0: a preset taken back with Undo
            // on the Quick setup, the PS5 Pro console profile, and 4K with ray
            // tracing over the memory bar's aim, with Trim to fit.
            let mut pro = c.clone();
            super::profiles::keep_for_undo(&pro);
            super::profiles::console(&mut pro, 2);
            assert!(super::profiles::pro_active(&pro), "{prefix}: PS5 Pro");
            pro.output = 3;
            pro.ray_tracing = true;
            pro.rt_level = RT_LEVELS.len() - 1;
            settings::look_as("", false, None);
            let tables = shot(&format!("{prefix}-settings-undo-pro"), &State { tab: Tab::Start, ..state_of(&pro, Page::Settings) });
            controls_lie_clear(&shot(&format!("{prefix}-settings-over"), &State { tab: Tab::Quality, panel: false, ..state_of(&pro, Page::Settings) }), "over");
            controls_lie_clear(&tables, "undo-pro");
            assert!(tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Hub(hub::Action::Profile(profiles::Action::Undo)))), "{prefix}: Undo");
            // 2026-12-24: a preset changed (by the in-game menu) can be put back, and is
            // never saved over; a saved profile changed, with its buttons.
            let has = |tables: &Tables, a: profiles::Action| tables.regions().iter().any(|r| r.hit == Hit::Own(Own::Hub(hub::Action::Profile(a))));
            super::profiles::use_for_test(Some(super::profiles::MEDIUM), None);
            let tables = shot(&format!("{prefix}-settings-profile-changed"), &State { tab: Tab::Start, panel: false, ..state_of(&pro, Page::Settings) });
            controls_lie_clear(&tables, "profile changed");
            assert!(has(&tables, profiles::Action::Use(super::profiles::MEDIUM)) && !has(&tables, profiles::Action::Save), "{prefix}");
            // My profiles (2026-12-25): each with what can be done with it, in use or not, and the
            // one in use with its changes to be saved; none yet.
            super::profiles::use_for_test(None, Some((c, "Rainy night drive")));
            super::profiles::add_for_test(&pro, "Benchmarks");
            let (first, second) = (profiles::CUSTOM + 1, profiles::CUSTOM + 2);
            for panel in [true, false] {
                let name = format!("{prefix}-settings-profile-saved{}", if panel { "" } else { "-out" });
                let tables = shot(&name, &State { tab: Tab::Profiles, panel, ..state_of(&pro, Page::Settings) });
                controls_lie_clear(&tables, &name);
                assert!(has(&tables, profiles::Action::Save) && has(&tables, profiles::Action::Use(first)) && !has(&tables, profiles::Action::Duplicate(first)), "{name}");
                assert!(has(&tables, profiles::Action::Pick(second)) && has(&tables, profiles::Action::Duplicate(second)), "{name}");
                for n in [first, second] {
                    assert!(has(&tables, profiles::Action::Rename(n)) && has(&tables, profiles::Action::Delete(n)), "{name}: {n}");
                }
            }
            let tables = shot(&format!("{prefix}-settings-profile-same"), &State { tab: Tab::Profiles, panel: false, ..state_of(c, Page::Settings) });
            assert!(!has(&tables, profiles::Action::Save) && has(&tables, profiles::Action::Duplicate(first)), "{prefix}: nothing changed");
            super::profiles::use_for_test(None, None);
            let tables = shot(&format!("{prefix}-settings-profile-none"), &State { tab: Tab::Profiles, panel: false, ..state_of(c, Page::Settings) });
            assert!(has(&tables, profiles::Action::Create) && has(&tables, profiles::Action::Import) && has(&tables, profiles::Action::Export), "{prefix}");
            super::profiles::forget_undo();
            // 2026-12-22: Beer RR's one click and its row around Ray
            // Reconstruction's (LARP More Better v0.8.1): greyed without the
            // component; with it the click alone can be used; after it all three
            // are on. Then PS5 Pro and Low Spec 8 GB of its presets.
            use super::super::more_better;
            use profiles::Action::Choose;
            use settings::Mine;
            use settings::catalog::RR_THERE;
            let (once, row) = (Id::Mine(Mine::BeerRr), Id::Key(more_better::BEER));
            let mut c = Choices { ray_tracing: true, rt_level: 2, ..c.clone() };
            // (On by default since 2026-12-23: turned off first.)
            more_better::set_ray_reconstruction_whole(&mut c, false);
            // (Beer RR is Ray Reconstruction's, so an RTX card's alone, 2026-12-23: the same
            // engine on another card has its presets without the one click.)
            let steps: &[(&str, bool)] = if c.maker == Maker::NvidiaRtx { &[("greyed", false), ("off", true), ("on", true)] } else { &[] };
            for &(name, there) in steps {
                RR_THERE.set(Some(there));
                if name == "on" {
                    more_better::beer(&mut c, true);
                }
                settings::look_as("beer", false, Some(once));
                kit::scroll_to(settings::ROWS, 0);
                let name = format!("{prefix}-settings-beer-rr-{name}");
                let tables = shot(&name, &state_of(&c, Page::Settings));
                controls_lie_clear(&tables, &name);
                let on = more_better::beer_on(&c);
                assert_eq!(has(&tables, Choose(once, u16::from(!on))), there, "{name}: the one click");
                // (On by default: Off, on the left, is what is left to choose.)
                assert_eq!(has(&tables, Choose(row, 0)), on, "{name}: its own row");
            }
            more_better::beer(&mut c, false);
            for preset in ["ps5_pro", "low_spec_8gb"] {
                let at = GRAPHICS.iter().position(|g| g.0 == preset).unwrap();
                more_better::choose(&mut c, at);
                settings::look_as("", false, Some(Id::Row(What::MediumGraphics)));
                kit::scroll_to(settings::ROWS, 0);
                let name = format!("{prefix}-settings-preset-{preset}");
                controls_lie_clear(&shot(&name, &State { tab: Tab::Quality, ..state_of(&c, Page::Settings) }), &name);
            }
            RR_THERE.set(None);
            settings::look_as("", false, None);
        }
        // No text box shows on another page, or under a box that asks.
        let home = state_of(&sample, Page::Home);
        shot("amd-home", &home);
        assert_eq!(home.edits.get(), NO_EDITS);
        let asked = State { tab: Tab::Launcher, ..state_of(&sample, Page::Settings) };
        ask::open_for_test(Some(hub::restart_box()), None, false, "");
        let tables = shot("state-ask-over-settings", &asked);
        ask::open_for_test(None, None, false, "");
        assert_eq!(asked.edits.get(), NO_EDITS);
        assert!(tables.regions().iter().all(|r| matches!(r.hit, Hit::Own(Own::Answer(_) | Own::Thumb(_)))), "under the box nothing answers the mouse");
        // The Info page open from Settings: its button is marked, no tab is.
        let info = State { trail: Trail { behind: vec![Page::Home, Page::Settings], ahead: Vec::new() }, ..state_of(&nv_sample, Page::Info) };
        shot("state-info-open", &info);
        // The mouse over a tab and over PLAY: their hover looks.
        let mut tables = Tables::with_hot(Hit::Own(Own::Nav(Page::Settings)));
        picture("state-hover-nav", &mut tables, |ui| draw(ui, &state_of(&nv_sample, Page::Home)));
        let mut tables = Tables::with_hot(Hit::Own(Own::Play));
        picture("state-hover-play", &mut tables, |ui| draw(ui, &state_of(&nv_sample, Page::Home)));

        // The kit's components, all on one sheet.
        let mut tables = Tables::default();
        picture("kit", &mut tables, |ui| {
            shell::backdrop(ui);
            kit::gallery(ui, [0, 0, WIDTH, HEIGHT]);
        });
        assert!(tables.regions().len() > 10);
        // The logo was drawn from copies made once at its sizes, and no
        // more are kept than the cache holds (2026-12-10, the launcher
        // rework's polish: it was scaled down from 1024 pixels at every paint).
        let kept = canvas::SCALED.lock().unwrap_or_else(|e| e.into_inner()).count();
        assert!((1..=6).contains(&kept), "{kept}");
    }
}
