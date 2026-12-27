//! The PC Checks page's checks of this PC, each made for the card and the
//! engine in use, with a fix where one can safely be made (2026-12-10, the
//! launcher rework).
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 63c69fa and 570d8d6,
//! skuza: its launcher's PC Setup page (`launcher/src-tauri/src/pcsetup.rs`).
//! Compared first with what this launcher had: `doctor`'s page file and disk
//! (64 GB of memory and page file together, 20 GB free), its rule for a card
//! the game cannot run on, and cmac's NVIDIA shader heap (asked once at
//! Play). Each check here is read as Windows itself has it, not from a
//! program's printed text:
//! - the graphics chips present, their drivers' versions and whether
//!   hardware-accelerated GPU scheduling is on come from the display kernel
//!   (`D3DKMT`), so a setting Windows has on by itself reads as on (the
//!   registry value vodka read is absent on such a PC);
//! - NVIDIA's shader cache size is read from the driver's own settings
//!   (NvAPI, as cmac's `nvprofile.rs` reads the heap, ported there from
//!   Darner, GPL-3.0-or-later);
//! - an AMD card gets its own driver check (AMD Software's version, with what
//!   FSR 4 and Anti-Lag 2 need) and its own shader cache check.
//!
//! Beside vodka's: Game Mode, what saves power (the battery, the Power saver
//! plan, Windows 11's power mode) and the memory's speed against its rated
//! one (`crate::advisor`'s reading), each only where Windows says it plainly.
//!
//! Taken out on 2026-12-11, for NVIDIA and AMD alike (the user: (words left out)
//!): the checks of the graphics
//! card itself, Windows' version, the overlays running and the amount of
//! memory, with their texts and tests. "Graphics card for the game" (the
//! chip Windows runs the engine on), "Memory speed" and "Controller
//! remappers" stay. A card the game cannot run on is still stopped at Play
//! (`doctor::before_play`).
//!
//! 2026-12-18, the launcher revamp (Ready Check rebuilt after vodka 0.7.7's
//! System page, GPL-3.0-or-later, on the owner's word): the graphics card,
//! the overlays (RTSS, MSI Afterburner), the replacement shaders against
//! this program's own pack (with Restore) and the memory beside the disk
//! are checked again; "Graphics card for the game" is vodka's "GPU used by
//! <program>"; a page file set but not yet in use is said so; and each
//! Windows setting a fix changes is kept for Undo. vodka's settings-for-VRAM
//! preset is `super::recommend`'s, applied only by the player's Apply.
//!
//! Not ported: its warning that AMD cards are untested
//! (both engines play on them here) and its save import. Its game files check
//! names no file here: the folder is whole when its manifest names the
//! executable (`super::whole`).
//!
//! Nothing is changed without the player's word: the page asks
//! ([`question`]) before [`apply`], and Windows asks again where a change
//! needs an administrator.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use super::choices::{Choices, Maker};
use super::health::Summary;

/// How a check came out: its dot's colour and state word on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Level {
    Good,
    /// Said for what it is, nothing to fix (grey; vodka's `Info`,
    /// 2026-12-18): counted with the passed ones.
    Info,
    /// Worth fixing; does not stop a run (amber).
    Recommended,
    /// Stops a run or will very likely break it (red).
    Problem,
}

impl Level {
    /// The small state word beside a check's name.
    pub(super) fn word(self) -> &'static str {
        t(match self {
            Level::Good => "launcher.checks.level.good",
            Level::Info => "launcher.checks.level.info",
            Level::Recommended => "launcher.checks.level.recommended",
            Level::Problem => "launcher.checks.level.problem",
        })
    }
}

/// Which check a row is. (Card, Windows, Overlays and Memory taken out,
/// 2026-12-11: the user asked for those four checks to go.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    /// The graphics card itself, its overlays and the replacement shaders
    /// (back on 2026-12-18, the launcher revamp after vodka 0.7.7's System
    /// page, on the owner's word).
    Card,
    Overlays,
    Shaders,
    Driver,
    PageFile,
    ShaderHeap,
    ShaderCache,
    /// NVIDIA's DXR setting in the driver's global profile (2026-12-19,
    /// after vodka 0.8.0's DXR health check).
    Dxr,
    Scheduling,
    GameMode,
    /// The graphics memory Windows keeps back (2026-12-24).
    CardMemory,
    Power,
    Game,
    Remappers,
    MemorySpeed,
    Disk,
}

/// A page a fix opens: a maker's driver page in the browser (nothing is
/// downloaded here). (Windows Update's page went with the Windows check,
/// its only user, 2026-12-11.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    NvidiaDrivers,
    AmdDrivers,
}

impl Page {
    fn url(self) -> &'static str {
        match self {
            Page::NvidiaDrivers => "https://www.nvidia.com/en-us/drivers/",
            Page::AmdDrivers => "https://www.amd.com/en/support/download/drivers.html",
        }
    }
}

/// What a check's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    /// The page file set to a fixed size, [`page_target_mb`] (administrator,
    /// then a restart; since 2026-12-13, sized by Windows before).
    PageFile,
    /// Hardware-accelerated GPU scheduling on (administrator, then a restart).
    Scheduling,
    /// NVIDIA's shader heap raised for the NVIDIA engine (administrator).
    ShaderHeap,
    /// Windows told to run the engine on the fast chip (this user's own
    /// setting: no administrator).
    GpuChoice,
    /// Windows' Game Mode on (this user's own setting).
    GameMode,
    /// The Balanced power plan in place of Power saver (no administrator).
    PowerPlan,
    /// A page opened (a maker's drivers): changes nothing.
    Open(Page),
    /// The replacement shaders written out again whole from this program's
    /// own pack (2026-12-18, vodka 0.7.7's "Restore"; no administrator).
    Shaders,
    /// Windows told to keep less of the card's memory back ([`KEPT_BACK`];
    /// administrator, then a restart; 2026-12-24).
    CardMemory,
}

impl Fix {
    /// Every fix there is, for the page to number its buttons by
    /// ([`Fix::index`]). (Eight since Windows Update's page went, 2026-12-11.)
    pub(super) const ALL: [Fix; 10] = [
        Fix::PageFile,
        Fix::Scheduling,
        Fix::ShaderHeap,
        Fix::GpuChoice,
        Fix::GameMode,
        Fix::PowerPlan,
        Fix::Open(Page::NvidiaDrivers),
        Fix::Open(Page::AmdDrivers),
        Fix::Shaders,
        Fix::CardMemory,
    ];

    /// Its place in [`Fix::ALL`].
    pub(super) fn index(self) -> usize {
        match self {
            Fix::PageFile => 0,
            Fix::Scheduling => 1,
            Fix::ShaderHeap => 2,
            Fix::GpuChoice => 3,
            Fix::GameMode => 4,
            Fix::PowerPlan => 5,
            Fix::Open(Page::NvidiaDrivers) => 6,
            Fix::Open(Page::AmdDrivers) => 7,
            Fix::Shaders => 8,
            Fix::CardMemory => 9,
        }
    }

    /// The button's text.
    pub(super) fn label(self) -> &'static str {
        t(match self {
            Fix::PageFile => "launcher.checks.fix.page_file",
            Fix::Scheduling => "launcher.checks.fix.hags",
            Fix::ShaderHeap => "launcher.checks.fix.heap",
            Fix::GpuChoice => "launcher.checks.fix.gpu_pref",
            Fix::GameMode => "launcher.checks.fix.game_mode",
            Fix::PowerPlan => "launcher.checks.fix.power",
            Fix::Open(_) => "launcher.checks.fix.driver",
            Fix::Shaders => "launcher.checks.fix.shaders",
            Fix::CardMemory => "launcher.checks.fix.card_memory",
        })
    }

    /// Whether Windows asks for an administrator's rights for it.
    pub(super) fn admin(self) -> bool {
        matches!(self, Fix::PageFile | Fix::Scheduling | Fix::ShaderHeap | Fix::CardMemory)
    }

    /// Whether it takes effect only after Windows is restarted.
    pub(super) fn restart(self) -> bool {
        matches!(self, Fix::PageFile | Fix::Scheduling | Fix::CardMemory)
    }

    /// Whether it changes this PC (a page opened in the browser does not):
    /// such a fix is asked about first, and "Fix all" makes only these.
    pub(super) fn changes(self) -> bool {
        !matches!(self, Fix::Open(_))
    }

    /// The small lines under the button: what it asks of the player (that
    /// Windows asks for an administrator, that a restart is needed).
    pub(super) fn notes(self) -> Vec<&'static str> {
        let mut lines = Vec::new();
        if self.admin() {
            lines.push(t("launcher.checks.note.admin"));
        }
        if self.restart() {
            lines.push(t("launcher.checks.note.restart"));
        }
        lines
    }

    /// What it changes, in a line of the question asked first.
    fn does(self) -> String {
        match self {
            // Its drive and size named (2026-12-13: a fixed size now).
            Fix::PageFile => {
                let (drive, mb) = page_wanted_now();
                tf("launcher.checks.does.page_file", &[&drive, &mb])
            }
            Fix::Scheduling => t("launcher.checks.does.hags").to_owned(),
            Fix::ShaderHeap => tf("launcher.checks.does.heap", &[&heap_wanted()]),
            Fix::GpuChoice => t("launcher.checks.does.gpu").to_owned(),
            Fix::GameMode => t("launcher.checks.does.game_mode").to_owned(),
            Fix::PowerPlan => t("launcher.checks.does.power").to_owned(),
            Fix::Shaders => t("launcher.checks.does.shaders").to_owned(),
            Fix::CardMemory => t("launcher.checks.does.card_memory").to_owned(),
            Fix::Open(_) => String::new(),
        }
    }
}

/// What [`apply`] would change on this PC, for the box that asks first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    /// Each change, in a sentence.
    pub(super) lines: Vec<String>,
    /// What they ask of the player: an administrator's yes, a restart; and
    /// that Undo puts them back.
    pub(super) notes: Vec<&'static str>,
}

/// What to ask before [`apply`] makes `fixes`: each change, then whether
/// Windows asks for an administrator and whether a restart is needed. `None`
/// where nothing of `fixes` changes this PC.
pub(super) fn question(fixes: &[Fix]) -> Option<Asked> {
    let changing: Vec<Fix> = fixes.iter().copied().filter(|f| f.changes()).collect();
    if changing.is_empty() {
        return None;
    }
    let mut notes = Vec::new();
    if changing.iter().any(|f| f.admin()) {
        notes.push(t("launcher.checks.ask.admin"));
    }
    if changing.iter().any(|f| f.restart()) {
        notes.push(t("launcher.checks.ask.restart"));
    }
    // 2026-12-18: what Undo can put back.
    if changing.iter().any(|f| !matches!(f, Fix::ShaderHeap | Fix::Shaders)) {
        notes.push(t("launcher.checks.ask.undo"));
    }
    Some(Asked { lines: changing.iter().map(|fix| fix.does()).collect(), notes })
}

/// One check: its short name, what was found in a plain sentence, and its
/// fix where there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Check {
    pub(super) id: Id,
    pub(super) level: Level,
    pub(super) name: String,
    pub(super) found: String,
    pub(super) fix: Option<Fix>,
}

fn check(id: Id, name: &'static str, level: Level, found: String, fix: Option<Fix>) -> Check {
    Check { id, level, name: t(name).to_owned(), found, fix }
}

/// What the last fix came to, for the page to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Said {
    pub(super) ok: bool,
    pub(super) text: String,
}

/// The page's view of the checks: the last look's, and what is going on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) checks: Vec<Check>,
    /// A look has been finished at least once.
    pub(super) looked: bool,
    /// A look is being made now.
    pub(super) looking: bool,
    /// A fix is being made now.
    pub(super) fixing: bool,
    /// The checks are switched off (`MUD_PC_CHECKS=0`).
    pub(super) off: bool,
    pub(super) said: Option<Said>,
}

static REPORT: Mutex<Report> =
    Mutex::new(Report { checks: Vec::new(), looked: false, looking: false, fixing: false, off: false, said: None });

fn cache() -> std::sync::MutexGuard<'static, Report> {
    REPORT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The checks as last looked at, and whether a look or a fix is running;
/// never blocks.
pub(super) fn report() -> Report {
    cache().clone()
}

/// The fixes "Fix all recommended" makes: every fix of `checks` that changes
/// this PC, each once. (Not what Windows keeps back of the card's memory: an
/// offer, for the whole PC and not documented, so only its own button sets it.)
pub(super) fn fixable(checks: &[Check]) -> Vec<Fix> {
    let mut out: Vec<Fix> = Vec::new();
    for fix in checks.iter().filter(|c| c.level != Level::Good).filter_map(|c| c.fix).filter(|f| f.changes() && *f != Fix::CardMemory) {
        if !out.contains(&fix) {
            out.push(fix);
        }
    }
    out
}

/// The problems and the recommended among `checks`.
fn counts(checks: &[Check]) -> (u32, u32) {
    let of = |level: Level| checks.iter().filter(|c| c.level == level).count() as u32;
    (of(Level::Problem), of(Level::Recommended))
}

/// The last look in short; never blocks (the window asks at every paint).
pub(super) fn summary() -> Summary {
    let r = cache();
    let (problems, recommended) = counts(&r.checks);
    Summary { known: r.looked || r.off, problems, recommended }
}

/// Whether the checks are made: `MUD_PC_CHECKS=0` in Extra settings or the
/// environment switches them off (read as `doctor::system_checks` reads its
/// switch). On by default, as vodka's page: a look only reads.
fn on(c: &Choices) -> bool {
    c.settings(false).get("MUD_PC_CHECKS").cloned().or_else(|| std::env::var("MUD_PC_CHECKS").ok()).is_none_or(|v| v.trim() != "0")
}

/// Posts `window::REFRESH`, so the window paints what was found.
fn refresh(window: usize) {
    if window != 0 {
        // SAFETY: a message posted to a window handle; Windows refuses a dead one.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window as HWND, super::window::REFRESH, 0, 0) };
    }
}

/// The card's maker and the engine (cmac's or not) the last look was made
/// for: some checks are the engine's own (which program Windows gives the
/// fast chip, the shader heap), so another engine asks for another look.
static LOOKED_FOR: Mutex<Option<(Maker, bool)>> = Mutex::new(None);

/// Looks on a worker thread (once, or again where `again`, or where the
/// engine chosen is another than at the last look), and posts
/// `super::window::REFRESH` to `window` when the look is done. Cheap to
/// call again with `again` false: nothing is done where nothing changed.
pub(super) fn look(window: HWND, c: &Choices, again: bool) {
    let engine = (c.maker, true);
    let first = {
        let mut r = cache();
        r.off = !on(c);
        if r.off {
            r.checks.clear();
            return;
        }
        let mut looked_for = LOOKED_FOR.lock().unwrap_or_else(|e| e.into_inner());
        let other_engine = looked_for.is_some_and(|was| was != engine);
        if r.looking || r.fixing || (r.looked && !again && !other_engine) {
            return;
        }
        *looked_for = Some(engine);
        r.looking = true;
        !r.looked
    };
    let (target, c) = (window as usize, c.clone());
    let started = std::thread::Builder::new().name("pc-checks".to_owned()).spawn(move || {
        let found = all(&facts(&c, first));
        {
            let mut r = cache();
            r.checks = found;
            r.looked = true;
            r.looking = false;
        }
        refresh(target);
    });
    if started.is_err() {
        cache().looking = false;
    }
}

/// Makes `fixes` on a worker thread, the player having said Yes to
/// [`question`]: pages are opened at once, changes are made, the checks are
/// looked at again and `window::REFRESH` is posted. False where a look or a
/// fix is still running (nothing is changed then).
pub(super) fn apply(window: HWND, c: &Choices, fixes: &[Fix]) -> bool {
    for fix in fixes {
        if let Fix::Open(page) = fix {
            open(window, page.url());
        }
    }
    let changing: Vec<Fix> = fixes.iter().copied().filter(|f| f.changes()).collect();
    if changing.is_empty() {
        return true;
    }
    {
        let mut r = cache();
        if r.looking || r.fixing {
            return false;
        }
        r.fixing = true;
        r.said = None;
    }
    let (target, c) = (window as usize, c.clone());
    let started = std::thread::Builder::new().name("pc-checks-fix".to_owned()).spawn(move || {
        let (why, page, read_back) = make(&changing, &c, target as HWND);
        let found = all(&facts(&c, false));
        // A fix is made when its check no longer offers it. The page file's
        // since 2026-12-17 when its setting read back as asked ([`make`]):
        // its check still offers it where another drive's page file is
        // Windows' to size, which the fix keeps; and it needs no restart
        // where what is in use is already what was asked.
        let made = |f: &Fix| match (f, page) {
            (Fix::PageFile, Some(outcome)) => outcome != PageOutcome::NotHeld,
            _ => !found.iter().any(|k| k.fix == Some(*f)),
        };
        let left = changing.iter().filter(|f| !made(f)).count();
        let restart = changing.iter().any(|f| f.restart() && !(*f == Fix::PageFile && page == Some(PageOutcome::Holds)));
        let mut told = said(changing.len(), left, restart, why);
        // 2026-12-18 (the launcher revamp: "says it changed but does not"):
        // the page file's setting as read back from Windows after the run,
        // and whether Windows uses it now or after a restart, said as such.
        if let Some(outcome) = page {
            told.text.push(' ');
            told.text.push_str(&page_told(outcome, read_back.as_deref()));
        }
        {
            let mut r = cache();
            r.checks = found;
            r.looked = true;
            r.fixing = false;
            r.said = Some(told);
        }
        refresh(target);
    });
    if started.is_err() {
        cache().fixing = false;
    }
    started.is_ok()
}

/// What to say after `asked` fixes of which `left` are still to make, with
/// `why` where Windows said why not.
fn said(asked: usize, left: usize, restart: bool, why: Option<String>) -> Said {
    let why = why.unwrap_or_else(|| t("launcher.checks.why.failed").to_owned());
    match left {
        0 if restart => Said { ok: true, text: t("launcher.checks.done.restart").to_owned() },
        0 => Said { ok: true, text: t("launcher.checks.done.ok").to_owned() },
        n if n < asked => Said { ok: false, text: tf("launcher.checks.done.some", &[&why]) },
        _ => Said { ok: false, text: tf("launcher.checks.done.none", &[&why]) },
    }
}

/// What the page says of the page file after its fix (2026-12-18): the
/// setting read back from Windows, and when Windows uses it.
fn page_told(outcome: PageOutcome, read_back: Option<&str>) -> String {
    let read = read_back.and_then(page_entries).map(|e| e.join(", ")).filter(|e| !e.is_empty());
    let read = read.unwrap_or_else(|| t("launcher.checks.page_file.unreadable").to_owned());
    match outcome {
        PageOutcome::Holds => tf("launcher.checks.page_file.read_holds", &[&read]),
        PageOutcome::Pending => tf("launcher.checks.page_file.read_pending", &[&read]),
        PageOutcome::NotHeld => tf("launcher.checks.page_file.read_not_held", &[&read]),
    }
}

/// Opens `url` in the browser, as the window opens its links.
fn open(window: HWND, url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // SAFETY: NUL-terminated texts that live across the call.
    unsafe {
        ShellExecuteW(window, super::wide("open").as_ptr(), super::wide(url).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
    };
}

/// AMD's PCI vendor id (its chip among the adapters).
const AMD: u32 = 0x1002;
const GB: u64 = 1 << 30;
// (`gb`, the whole GB the card and memory checks told, went with them,
// 2026-12-11.)

/// `bytes` in GB with one decimal.
fn gb_tenths(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / GB as f64)
}

/// A graphics chip Windows has running (not a software or a virtual one).
#[derive(Clone, Debug, Default, PartialEq)]
struct Adapter {
    vendor: u32,
    name: String,
    /// Its driver's version, as Windows numbers it (`32.0.15.7216` packed).
    driver: u64,
    /// Hardware-accelerated GPU scheduling: offered, and on now.
    hags: Option<(bool, bool)>,
}

/// NVIDIA's shader cache size, from the driver's own settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NvCache {
    Off,
    /// Never changed: the driver's own size, about 4 GB.
    Default,
    Mb(u32),
    Unlimited,
}

/// What the checks look at, read once.
#[derive(Debug)]
struct Facts {
    maker: Maker,
    /// Whether cmac's engine plays (every card but an AMD one; CMAC for AMD
    /// went on 2026-12-11).
    cmac: bool,
    /// The card the game runs on: vendor, name, its own memory. (Kept for
    /// the driver checks; whether it can run the game at all went with the
    /// card's own check, 2026-12-11.)
    card: Option<(u32, String, u64)>,
    adapters: Vec<Adapter>,
    /// AMD Software's version of the card's driver (`25.3.1`).
    amd_software: Option<String>,
    ram: Option<u64>,
    /// The memory fitted, in kilobytes ([`fitted_memory_kb`]; 2026-12-22,
    /// for the figure shown alone: [`memory_gb`]).
    ram_fitted: Option<u64>,
    /// `PagingFiles` (entries NUL-separated); `None`: not readable.
    paging: Option<String>,
    /// The page files' size now, in bytes ([`memory_now`]; 2026-12-13, for
    /// one Windows sizes).
    page_now: Option<u64>,
    system_drive: char,
    /// Free bytes of the drives looked at.
    free: Vec<(char, u64)>,
    /// The drive of the user's app data, where the caches are.
    cache_drive: Option<char>,
    /// Running programs' names, lower-case.
    running: Vec<String>,
    /// `HwSchMode` in the registry (2: asked for).
    hags_setting: Option<u32>,
    /// What Windows is told to keep back of the card's memory ([`KEPT_BACK`]).
    kept_back: KeptBack,
    /// Cmac's `nv-profile`: `Some(Some(mb))` set, `Some(None)` the driver's
    /// 512 MB, `None` not read.
    heap: Option<Option<u32>>,
    nv_cache: Option<NvCache>,
    /// NVIDIA's DXR setting in the global profile: `Some(false)` hidden
    /// from games (0), `Some(true)` set or the driver's own, `None` not read.
    nv_dxr: Option<bool>,
    amd_cache_off: bool,
    /// The driver's shader cache on disk, in bytes.
    cache_bytes: Option<u64>,
    /// Whether the chosen game's folder is whole (`None`: none chosen).
    /// (Windows' build number went with the Windows check, 2026-12-11.)
    game: Option<bool>,
    /// The drive the game is on, where that is a hard disk with moving heads (2026-12-26).
    hard_disk: Option<char>,
    /// Whether Windows' Game Mode is switched off.
    game_mode_off: bool,
    power: Option<Power>,
    /// The memory's speed now and the speed it is rated for (MT/s), where
    /// it runs below it (`crate::advisor`).
    ram_speed: Option<(u16, u16)>,
    /// The replacement shaders against this program's pack (2026-12-18):
    /// `None` none carried, `Some(None)` not unpacked yet, else the files,
    /// changed, missing and foreign ones.
    shaders: Option<Option<(usize, usize, usize, usize)>>,
}

/// What holds the PC's speed back to save power.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Power {
    /// Running on its battery.
    battery: bool,
    /// The Power saver plan is the one in use.
    saver: bool,
    /// Windows 11's power mode is Best power efficiency.
    efficiency: bool,
    /// The plan in use, by the name Windows shows.
    plan: Option<String>,
}

impl Facts {
    /// The chip of `adapters` the game runs on: the card's maker's, by name
    /// where two are of one maker.
    fn adapter(&self) -> Option<&Adapter> {
        let (vendor, name, _) = self.card.as_ref()?;
        let same: Vec<&Adapter> = self.adapters.iter().filter(|a| a.vendor == *vendor).collect();
        same.iter().find(|a| a.name.eq_ignore_ascii_case(name)).or(same.first()).copied()
    }

    fn free_on(&self, drive: char) -> Option<u64> {
        self.free.iter().find(|(d, _)| *d == drive).map(|&(_, bytes)| bytes)
    }
}

/// Every check for `f`, those that do not apply to its card left out. (The
/// graphics card, Windows, overlays and memory checks taken out, 2026-12-11,
/// on the user's word: the list starts with the driver now.)
fn all(f: &Facts) -> Vec<Check> {
    let nvidia = f.maker == Maker::NvidiaRtx;
    let adapter = f.adapter();
    let mut out = Vec::new();
    // vodka 0.7.7's order (2026-12-18): the shaders, the card, its driver.
    out.extend(f.shaders.map(shaders));
    out.extend(f.card.as_ref().map(|(_, name, vram)| card(f.maker, name, *vram)));
    if let Some((_, name, _)) = &f.card {
        out.extend(match f.maker {
            Maker::NvidiaRtx => adapter.and_then(|a| nvidia_driver(a.driver)),
            Maker::Amd => f.amd_software.as_deref().and_then(|v| amd_driver(name, v)),
            Maker::Other => None,
        });
    }
    out.extend(page_file(f.paging.as_deref(), f.ram.unwrap_or(0), f.page_now, f.system_drive, &f.free));
    if nvidia && f.cmac {
        out.extend(shader_heap(f.heap));
    }
    if nvidia {
        out.extend(dxr(f.nv_dxr));
    }
    out.extend(match f.maker {
        Maker::NvidiaRtx => nvidia_cache(f.nv_cache, f.cache_bytes),
        Maker::Amd => Some(amd_cache(f.amd_cache_off, f.cache_bytes)),
        Maker::Other => None,
    });
    // (The "GPU used by cmac.exe" check went on 2026-12-18, the user: (words left out)
    //: the engine
    // is unpacked to a new folder for each version, so Windows' choice for
    // the last one never held for the next.)
    let dlss_g = nvidia && f.card.as_ref().is_none_or(|(_, name, _)| super::cmac::runs_dlss_g(name));
    out.extend(scheduling(adapter.and_then(|a| a.hags), f.hags_setting, nvidia, dlss_g));
    out.push(game_mode(f.game_mode_off));
    out.extend(f.card.as_ref().and_then(|(_, _, bytes)| card_memory(*bytes, f.kept_back)));
    out.extend(f.power.as_ref().map(power));
    out.extend(game(f.game, f.hard_disk));
    out.push(remappers(&f.running));
    out.extend(overlays(&f.running));
    out.extend(memory_speed(f.ram_speed));
    out.extend(disk(f.cache_drive.and_then(|d| Some((d, f.free_on(d)?)))).map(|k| with_memory(k, f.ram, f.ram_fitted)));
    out
}

/// The graphics card (vodka's "Graphics card", 2026-12-18): its name and
/// memory; good on an NVIDIA RTX or AMD card, the engines' two, else said.
fn card(maker: Maker, name: &str, vram: u64) -> Check {
    const NAME: &str = "launcher.checks.name.card";
    let gb = (vram + GB / 2) / GB;
    match maker {
        Maker::NvidiaRtx | Maker::Amd => check(Id::Card, NAME, Level::Good, tf("launcher.checks.card.ok", &[&name, &gb]), None),
        Maker::Other => check(Id::Card, NAME, Level::Recommended, tf("launcher.checks.card.other", &[&name, &gb]), None),
    }
}

/// Overlays that hook the game's frames (vodka's list).
const OVERLAYS: [(&str, &str); 2] = [("rtss.exe", "RivaTuner Statistics Server"), ("msiafterburner.exe", "MSI Afterburner")];

/// Information, not a check (2026-12-18, the user: (words left out)
///): a line only while one
/// runs, never counted, never on the tab's badge.
fn overlays(running: &[String]) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.overlays";
    let found = found_in(&OVERLAYS, running);
    (!found.is_empty()).then(|| check(Id::Overlays, NAME, Level::Info, tf("launcher.checks.overlays.found", &[&found.join(", ")]), None))
}

/// The replacement shaders the engine reads against this program's pack
/// (vodka's "Shader replacements"): `None` not unpacked yet, else the
/// files, changed, missing and foreign ones.
fn shaders(audit: Option<(usize, usize, usize, usize)>) -> Check {
    const NAME: &str = "launcher.checks.name.shaders";
    match audit {
        None => check(Id::Shaders, NAME, Level::Info, t("launcher.checks.shaders.later").to_owned(), None),
        Some((files, 0, 0, 0)) => check(Id::Shaders, NAME, Level::Good, tf("launcher.checks.shaders.ok", &[&files]), None),
        Some((_, changed, missing, foreign)) => {
            check(Id::Shaders, NAME, Level::Problem, tf("launcher.checks.shaders.differ", &[&changed, &missing, &foreign]), Some(Fix::Shaders))
        }
    }
}

/// vodka's "Memory and disk" (2026-12-18): the PC's memory beside the free
/// space; under 15 GB of memory is worth a look.
/// (2026-12-22. Where there is enough, the figure is what is fitted
/// ([`memory_gb`] of `fitted_kb`): a PC's 32 GB stood here as "31 GB of
/// memory". Where it is low it stays what Windows can use, which the 16 GB
/// asked for are measured against.)
fn with_memory(mut disk: Check, ram: Option<u64>, fitted_kb: Option<u64>) -> Check {
    disk.name = t("launcher.checks.name.memory_disk").to_owned();
    let Some(ram) = ram.filter(|&r| r > 0) else { return disk };
    let gb = (ram + GB / 2) / GB;
    if ram < 15 * GB {
        disk.found = format!("{} {}", tf("launcher.checks.memory.low", &[&gb]), disk.found);
        disk.level = disk.level.max(Level::Recommended);
    } else {
        disk.found = format!("{} {}", tf("launcher.checks.memory.ok", &[&memory_gb(ram, fitted_kb)]), disk.found);
    }
    disk
}

/// Whether Game Mode is off, from its two values of the registry
/// (`AutoGameModeEnabled`, and `AllowAutoGameMode` of older Windows 10): on
/// unless one says 0 (neither is there until the player changes it).
fn game_mode_is_off(auto: Option<u32>, allow: Option<u32>) -> bool {
    auto.or(allow) == Some(0)
}

/// Windows' Game Mode: it gives the game priority and holds back driver
/// installs and restart prompts while one plays.
fn game_mode(off: bool) -> Check {
    const NAME: &str = "launcher.checks.name.game_mode";
    if off {
        check(Id::GameMode, NAME, Level::Recommended, t("launcher.checks.game_mode.off").to_owned(), Some(Fix::GameMode))
    } else {
        check(Id::GameMode, NAME, Level::Good, t("launcher.checks.game_mode.on").to_owned(), None)
    }
}

/// What holds the PC back to save power: its battery, the Power saver plan
/// (which the fix changes to Balanced), or Windows 11's power mode.
fn power(p: &Power) -> Check {
    const NAME: &str = "launcher.checks.name.power";
    let (level, found, fix) = if p.battery {
        (Level::Recommended, t("launcher.checks.power.battery").to_owned(), None)
    } else if p.saver {
        (Level::Recommended, t("launcher.checks.power.saver").to_owned(), Some(Fix::PowerPlan))
    } else if p.efficiency {
        (Level::Recommended, t("launcher.checks.power.efficiency").to_owned(), None)
    } else {
        let found = p.plan.as_ref().map_or_else(|| t("launcher.checks.power.ok_plain").to_owned(), |plan| tf("launcher.checks.power.ok", &[plan]));
        (Level::Good, found, None)
    };
    check(Id::Power, NAME, level, found, fix)
}

/// Memory left below the speed it is rated for (XMP or EXPO off in the
/// firmware: `crate::advisor`'s check, told here for both engines). Left
/// out where it runs as rated or the firmware does not say.
fn memory_speed(speed: Option<(u16, u16)>) -> Option<Check> {
    let (now, rated) = speed?;
    let found = tf("launcher.checks.memory_speed.low", &[&now, &rated]);
    Some(check(Id::MemorySpeed, "launcher.checks.name.memory_speed", Level::Recommended, found, None))
}

/// NVIDIA's version from the driver's own (`32.0.15.7216` is 572.16): the
/// last digit of the third part and the four of the fourth (vodka's
/// `nvidia_version`).
fn nvidia_version(driver: u64) -> (u32, u32) {
    let (c, d) = (((driver >> 16) & 0xffff) as u32, (driver & 0xffff) as u32);
    let joined = (c % 10) * 10_000 + d;
    (joined / 100, joined % 100)
}

/// The oldest NVIDIA driver taken as up to date (vodka's 572.16: DLSS 4 and
/// its frame generation).
const NVIDIA_DRIVER_MIN: (u32, u32) = (572, 16);

fn nvidia_driver(driver: u64) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.driver_nvidia";
    if driver == 0 {
        return None;
    }
    let (major, minor) = nvidia_version(driver);
    let version = format!("{major}.{minor:02}");
    Some(if (major, minor) >= NVIDIA_DRIVER_MIN {
        check(Id::Driver, NAME, Level::Good, tf("launcher.checks.driver.nvidia_ok", &[&version]), None)
    } else {
        let min = format!("{}.{:02}", NVIDIA_DRIVER_MIN.0, NVIDIA_DRIVER_MIN.1);
        let found = tf("launcher.checks.driver.nvidia_old", &[&version, &min]);
        check(Id::Driver, NAME, Level::Recommended, found, Some(Fix::Open(Page::NvidiaDrivers)))
    })
}

/// The first AMD Software with Anti-Lag 2, and the first with FSR 4 (the
/// Radeon RX 9000 cards' first driver).
const ANTILAG2_MIN: [u32; 3] = [24, 6, 1];
const FSR4_MIN: [u32; 3] = [25, 3, 1];

/// The numbers of an AMD driver's version: AMD Software's own (`25.3.1`) or,
/// from a PC maker's or Windows Update's driver, its package's
/// (`25.10.30.02`).
fn amd_version(text: &str) -> Option<Vec<u32>> {
    let parts: Vec<u32> = text.trim().split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    matches!(parts.len(), 3 | 4).then_some(parts)
}

/// Whether an AMD driver of `version` is AMD Software `min` or newer;
/// `None` where it cannot be told. A package's version says only its year:
/// packages of 2025 on are newer than both of the versions asked about here,
/// those up to 2023 older.
fn amd_at_least(version: &[u32], min: [u32; 3]) -> Option<bool> {
    match version {
        [y, m, p] => Some([*y, *m, *p] >= min),
        [y, ..] if *y >= 25 => Some(true),
        [y, ..] if *y <= 23 => Some(false),
        _ => None,
    }
}

/// The series of a Radeon card by its name (`AMD Radeon RX 9070 XT` is 9).
fn rx_series(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    let after = upper[upper.find("RX ")? + 3..].trim_start();
    after.chars().next()?.to_digit(10)
}

/// An AMD card's driver against what its features need: FSR 4 on a Radeon
/// RX 9000 card, Anti-Lag 2 on every card.
fn amd_driver(name: &str, software: &str) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.driver_amd";
    let version = amd_version(software)?;
    let (min, ok, old) = if rx_series(name) == Some(9) {
        (FSR4_MIN, "launcher.checks.driver.amd_ok_fsr4", "launcher.checks.driver.amd_old_fsr4")
    } else {
        (ANTILAG2_MIN, "launcher.checks.driver.amd_ok", "launcher.checks.driver.amd_old")
    };
    Some(match amd_at_least(&version, min) {
        Some(true) => check(Id::Driver, NAME, Level::Good, tf(ok, &[&software]), None),
        Some(false) => {
            let min = format!("{}.{}.{}", min[0], min[1], min[2]);
            check(Id::Driver, NAME, Level::Recommended, tf(old, &[&software, &min]), Some(Fix::Open(Page::AmdDrivers)))
        }
        None => check(Id::Driver, NAME, Level::Good, tf("launcher.checks.driver.amd_plain", &[&software]), None),
    })
}

/// How the page file is set (vodka's `Pagefile`).
#[derive(Debug, PartialEq)]
enum Paging {
    None,
    /// Sized by Windows, on these drives (`?`: where Windows chooses).
    Managed(Vec<char>),
    /// Sizes set by hand: their first (initial) sizes together and their
    /// largest sizes together, in MB. (The first size since 2026-12-13: a
    /// page file set to start small is grown by Windows while the game
    /// plays, as one Windows sizes.)
    Custom(u64, u64),
}

/// The least page file the check is content with, in MB, on both engines
/// (2026-12-13, the user, after a friend's RTX 5080 benchmarks with Windows
/// sizing it, a 1% low of 11.9 fps against 29.1 once set to 28 GB by hand:
/// "can you add a check in launcher so that the page file is set to 28000mb
/// or hiher could be 50gb what you think is best").
pub(super) const PAGE_FLOOR_MB: u64 = 28_000;

/// The page file the fix sets and the how-to asks for, in MB (2026-12-13,
/// as [`PAGE_FLOOR_MB`]): 32 GB, more on a PC of under 24 GB of memory so the
/// two make 56 GB. The friend's PC committed about 47 GB in play, the game
/// about 25 and the programs beside it about 22, and cmac's commit valve
/// wants 4 GB left above that. A fixed size: one Windows sizes, or one set
/// to start small, is grown while the game plays (the friend's hitch).
pub(super) fn page_target_mb(ram: u64) -> u64 {
    let ram_gb = (ram + GB / 2) / GB;
    32.max(56u64.saturating_sub(ram_gb)) * 1024
}

/// The drive the fix puts the page file on (2026-12-13): the one drive it is
/// on now where it names one, else the system drive.
fn page_drive(setting: &str, system: char) -> char {
    let drives: Vec<char> =
        setting.split(['\0', '\n']).map(str::trim).filter_map(|e| e.chars().next()).map(|d| d.to_ascii_uppercase()).collect();
    match drives.as_slice() {
        [d] if d.is_ascii_alphabetic() => *d,
        _ => system,
    }
}

/// The system drive's letter (`SystemDrive`, else C).
fn system_drive() -> char {
    std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).unwrap_or('C').to_ascii_uppercase()
}

/// The PC's memory and its page files' size now, in bytes (the commit limit
/// less the memory): what Windows has made so far of a page file it sizes
/// (2026-12-13).
fn memory_now() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain structure of numbers, its length set as the call asks.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `m` is ours and of the stated length.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then(|| (m.ullTotalPhys, m.ullTotalPageFile.saturating_sub(m.ullTotalPhys)))
}

/// The PC's memory in whole GB as it is shown (Home, "Your PC" and the
/// Memory and disk check): what is fitted (2026-12-22). `usable` is what
/// Windows can use, in bytes (`mudskipper_gpu::maker::Pc::ram`), which is
/// less than what is fitted by what the firmware and a processor's own
/// graphics keep for themselves: a PC with 32 GB fitted was shown as 31 GB
/// (33,346,146,304 bytes usable). `fitted_kb` is the modules' own size
/// ([`fitted_memory_kb`]); where it is not known, or is less than Windows
/// uses, the usable memory to the nearest, as before. Only the figure shown:
/// the page file's size and what fits in memory are still worked out from
/// what Windows can use.
pub(super) fn memory_gb(usable: u64, fitted_kb: Option<u64>) -> u64 {
    let usable = usable.saturating_add(GB / 2) / GB;
    // (A gigabyte is 2^20 kilobytes.)
    fitted_kb.map(|kb| kb.saturating_add(1 << 19) >> 20).filter(|&fitted| fitted >= usable).unwrap_or(usable)
}

/// The memory fitted in this PC in kilobytes, as its firmware's tables have
/// it, read once (`None`: they do not say, as in some virtual machines).
pub(super) fn fitted_memory_kb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
    static FITTED: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *FITTED.get_or_init(|| {
        let mut kb = 0u64;
        // SAFETY: a number of ours, which the call fills.
        (unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) } != 0 && kb > 0).then_some(kb)
    })
}

/// The page file's drive and size for this PC now (2026-12-13): what the
/// question before the fix names and what the fix writes.
fn page_wanted_now() -> (char, u64) {
    let setting = super::cmac::paging_files().unwrap_or_default();
    let ram = memory_now().map_or(0, |(ram, _)| ram);
    (page_drive(&setting, system_drive()), page_target_mb(ram))
}

/// `PagingFiles` read (vodka's `parse_pagefile`; entries NUL-separated
/// here, as the registry gives them).
fn paging(setting: &str) -> Paging {
    let entries: Vec<&str> = setting.split(['\0', '\n']).map(str::trim).filter(|e| !e.is_empty()).collect();
    if entries.is_empty() {
        return Paging::None;
    }
    let (mut managed, mut first, mut most) = (Vec::new(), 0u64, 0u64);
    for entry in entries {
        let sizes: Vec<u64> = entry.split_whitespace().skip(1).filter_map(|p| p.parse().ok()).collect();
        if entry.starts_with('?') || sizes.is_empty() || sizes.iter().all(|&s| s == 0) {
            managed.push(entry.chars().next().unwrap_or('?').to_ascii_uppercase());
        } else {
            first += sizes.first().copied().unwrap_or(0);
            most += sizes.last().copied().unwrap_or(0);
        }
    }
    if managed.is_empty() { Paging::Custom(first, most) } else { Paging::Managed(managed) }
}

/// The page file, on both engines. Since 2026-12-13 (the user's 28000 MB,
/// [`PAGE_FLOOR_MB`]) it is good only at a set size of that or more, from
/// the start: one Windows sizes is good only once it has grown that large
/// (`now`, its size now in bytes), and one set to start smaller is grown
/// while the game plays. Below that the fix sets a fixed
/// [`page_target_mb`] (administrator, restart) where its drive has room for
/// it and the caches' 16 GB, and the row says how to set it by hand. Before:
/// Windows sizing it was good with 20 GB free on its drive (vodka 570d8d6),
/// a size set by hand with the memory 64 GB, and a problem under 36 GB
/// (vodka's), which stays.
fn page_file(setting: Option<&str>, ram: u64, now: Option<u64>, system: char, free: &[(char, u64)]) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.page_file";
    let setting = setting?;
    let free_on = |drive: char| free.iter().find(|(d, _)| *d == drive).map(|&(_, bytes)| bytes);
    let now = now.unwrap_or(0);
    let (drive, want) = (page_drive(setting, system), page_target_mb(ram));
    let need = (want << 20).saturating_sub(now) + 16 * GB;
    let fix = free_on(drive).is_none_or(|bytes| bytes >= need).then_some(Fix::PageFile);
    // Short of the floor: what is wrong, then how to set it by hand.
    let short = |level: Level, found: String| {
        let how = tf("launcher.checks.page_file.how", &[&drive, &want]);
        check(Id::PageFile, NAME, level, format!("{found} {how}"), fix)
    };
    Some(match paging(setting) {
        Paging::Managed(drives) => {
            let on = |d: &char| if *d == '?' { system } else { *d };
            let room = drives.iter().filter_map(|d| Some((on(d), free_on(on(d))?))).max_by_key(|&(_, bytes)| bytes);
            match room {
                Some((drive, bytes)) if bytes < 20 * GB => {
                    let found = tf("launcher.checks.page_file.managed_low", &[&drive, &(bytes / GB)]);
                    check(Id::PageFile, NAME, Level::Recommended, found, None)
                }
                _ if now >= PAGE_FLOOR_MB << 20 => {
                    check(Id::PageFile, NAME, Level::Good, tf("launcher.checks.page_file.managed", &[&(now >> 20)]), None)
                }
                _ => short(Level::Recommended, tf("launcher.checks.page_file.managed_small", &[&(now >> 20)])),
            }
        }
        Paging::Custom(first, most) => {
            let all = (ram + (most << 20)) / GB;
            // 2026-12-18 ("says it changed but does not"): the setting is
            // what Windows makes at its next start; where the page file in
            // use is still smaller, it is said so, not passed.
            if first >= PAGE_FLOOR_MB && now > 0 && (now >> 20) + 1024 < first {
                check(Id::PageFile, NAME, Level::Recommended, tf("launcher.checks.page_file.pending", &[&most, &(now >> 20)]), None)
            } else if first >= PAGE_FLOOR_MB && most >= PAGE_FLOOR_MB {
                check(Id::PageFile, NAME, Level::Good, tf("launcher.checks.page_file.custom_ok", &[&most]), None)
            } else if most >= PAGE_FLOOR_MB {
                short(Level::Recommended, tf("launcher.checks.page_file.custom_grows", &[&first, &most]))
            } else if all >= 36 {
                short(Level::Recommended, tf("launcher.checks.page_file.custom_tight", &[&most, &all]))
            } else {
                short(Level::Problem, tf("launcher.checks.page_file.custom_small", &[&most, &all]))
            }
        }
        Paging::None => short(Level::Problem, t("launcher.checks.page_file.none").to_owned()),
    })
}

/// The shader heap to ask for: cmac's rule (1024 MB under 10 GB of card
/// memory, else 2048).
fn heap_wanted() -> u32 {
    super::cmac::heap_for(crate::launcher::pc::pc().card.as_ref().map_or(0, |&(_, _, bytes)| bytes >> 20))
}

/// NVIDIA's shader heap for cmac's program (vodka's "shader cache
/// profile"): at the driver's 512 MB the card can be lost in play.
fn shader_heap(heap: Option<Option<u32>>) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.heap";
    Some(match heap? {
        Some(mb) if mb >= 1024 => check(Id::ShaderHeap, NAME, Level::Good, tf("launcher.checks.heap.ok", &[&mb]), None),
        _ => check(Id::ShaderHeap, NAME, Level::Recommended, t("launcher.checks.heap.low").to_owned(), Some(Fix::ShaderHeap)),
    })
}

/// "N GB in use now.", after a space, where the cache's size was read.
fn in_use(bytes: Option<u64>) -> String {
    bytes.map(|b| format!(" {}", tf("launcher.checks.cache.in_use", &[&gb_tenths(b)]))).unwrap_or_default()
}

/// NVIDIA's shader cache on disk: its size setting (off, the driver's 4 GB,
/// or under 10 GB keeps too little of this game's shaders) and what it
/// holds now. Only told: the setting is the driver's, changed in its own
/// control panel.
fn nvidia_cache(limit: Option<NvCache>, bytes: Option<u64>) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.cache_nvidia";
    let (level, found) = match limit {
        Some(NvCache::Off) => (Level::Problem, t("launcher.checks.cache.nvidia_off").to_owned()),
        Some(NvCache::Default) => (Level::Recommended, t("launcher.checks.cache.nvidia_default").to_owned()),
        Some(NvCache::Mb(mb)) if mb < 10 * 1024 => {
            (Level::Recommended, tf("launcher.checks.cache.nvidia_small", &[&format!("{:.0}", f64::from(mb) / 1024.0)]))
        }
        Some(NvCache::Mb(mb)) => (Level::Good, tf("launcher.checks.cache.nvidia_ok", &[&(mb / 1024)]) + &in_use(bytes)),
        Some(NvCache::Unlimited) => (Level::Good, t("launcher.checks.cache.nvidia_unlimited").to_owned() + &in_use(bytes)),
        None => (Level::Good, in_use(Some(bytes?)).trim_start().to_owned()),
    };
    Some(check(Id::ShaderCache, NAME, level, found, None))
}

/// NVIDIA's DXR in the driver's global profile (2026-12-19, after vodka
/// 0.8.0's DXR health check, launcher/src-tauri/src/pcsetup/dxr.rs,
/// skuza-oss/vodka, GPL-3.0-or-later): set to 0 (NVIDIA Profile
/// Inspector's "DXR" Off, a tweak some tools apply), the driver hides
/// ray tracing from every game and ray tracing cannot start. Only told,
/// read only: the setting is the driver's. Nothing said where it is on or
/// could not be read.
fn dxr(on: Option<bool>) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.dxr";
    match on? {
        false => Some(check(Id::Dxr, NAME, Level::Problem, t("launcher.checks.dxr.off").to_owned(), None)),
        true => Some(check(Id::Dxr, NAME, Level::Good, t("launcher.checks.dxr.on").to_owned(), None)),
    }
}

/// AMD's shader cache: switched off in the driver's settings, or what it
/// holds on disk (the driver has no size setting to read).
fn amd_cache(off: bool, bytes: Option<u64>) -> Check {
    const NAME: &str = "launcher.checks.name.cache_amd";
    if off {
        return check(Id::ShaderCache, NAME, Level::Recommended, t("launcher.checks.cache.amd_off").to_owned(), None);
    }
    match bytes.filter(|&b| b >= 1 << 20) {
        Some(b) => check(Id::ShaderCache, NAME, Level::Good, tf("launcher.checks.cache.amd_ok", &[&gb_tenths(b)]), None),
        None => check(Id::ShaderCache, NAME, Level::Good, t("launcher.checks.cache.amd_empty").to_owned(), None),
    }
}

/// `value` asking for the high-performance chip, its other settings kept.
fn with_high_performance(value: &str) -> String {
    let mut parts: Vec<&str> =
        value.split(';').map(str::trim).filter(|p| !p.is_empty() && !p.to_ascii_lowercase().starts_with("gpupreference=")).collect();
    parts.push("GpuPreference=2");
    parts.iter().map(|p| format!("{p};")).collect()
}

/// Hardware-accelerated GPU scheduling, as the display kernel says it is
/// (`live`: offered, on) or, without that, as the registry asks (`setting`
/// 2). DLSS frame generation needs it (`dlss_g`: this NVIDIA card runs it);
/// FSR's does not, so an AMD card is only told.
fn scheduling(live: Option<(bool, bool)>, setting: Option<u32>, nvidia: bool, dlss_g: bool) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.hags";
    if live.is_none() && setting.is_none() {
        return None;
    }
    let on = live.map_or(setting == Some(2), |(_, on)| on);
    let offered = live.is_none_or(|(offered, _)| offered);
    let (level, key, fix) = match (nvidia, dlss_g, on) {
        (true, true, true) => (Level::Good, "launcher.checks.hags.nvidia_on", None),
        // Asked for, and not on until Windows is started again.
        (true, true, false) if setting == Some(2) && offered => (Level::Recommended, "launcher.checks.hags.pending", None),
        (true, true, false) if offered => (Level::Recommended, "launcher.checks.hags.nvidia_off", Some(Fix::Scheduling)),
        (true, true, false) => (Level::Recommended, "launcher.checks.hags.nvidia_unsupported", None),
        (true, false, true) => (Level::Good, "launcher.checks.hags.on", None),
        (true, false, false) => (Level::Good, "launcher.checks.hags.nvidia_older", None),
        (false, _, true) => (Level::Good, "launcher.checks.hags.fsr_on", None),
        (false, _, false) => (Level::Good, "launcher.checks.hags.fsr_off", None),
    };
    Some(check(Id::Scheduling, NAME, level, t(key).to_owned(), fix))
}

/// What Windows keeps back of a card's memory, 2026-12-24. Windows' own
/// graphics kernel takes two parts off a card's memory before it tells a
/// program how much it may use: one against fragments, one below the cap of a
/// process, each a share of the memory with a most in MB. Its values, in the
/// order of [`KEPT_BACK`]: 10 % and 5 %, at most 512 and 256 MB, never under 32
/// MB each. A card of 6 GB loses 768 MB so, as much as one of 16.
///
/// Found by GetJinxedSis (Jinx, `4b1b305`), who read it in `dxgmms2.sys` of
/// Windows build 26300 and measured it on an RTX 4050 of 6 GB (5,152 MB for the
/// game before, 5,564 after). Written here from that description, no code of
/// it. Microsoft does not document the values, and no card was measured here:
/// so it is offered on small cards only, by a button of its own, with Undo.
const MEMORY_MANAGER: &str = "SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers\\MemoryManager";
const KEPT_BACK: [(&str, u32); 4] = [
    ("VideoMemoryFragmentationBuffer", 4),
    ("ProcessBudgetCapBuffer", 2),
    ("MaxVideoMemoryFragmentationBuffer", 256),
    ("MaxProcessBudgetCapBuffer", 128),
];
/// The values of [`KEPT_BACK`] as they are set; `None`: Windows' own.
type KeptBack = [Option<u32>; 4];
/// Cards of up to this much memory are offered it.
const SMALL_CARD: u64 = 10 * GB + GB / 2;

/// The MB Windows keeps back of a card of `mb` with these values set.
fn kept_back_mb(mb: u64, [fragments, cap, most_fragments, most_cap]: KeptBack) -> u64 {
    let part = |share: Option<u32>, own: u32, most: Option<u32>, own_most: u32| {
        (mb * u64::from(share.unwrap_or(own).min(50)) / 100).min(u64::from(most.unwrap_or(own_most).max(32)))
    };
    part(fragments, 10, most_fragments, 512) + part(cap, 5, most_cap, 256)
}

/// The graphics memory Windows keeps back, on a small card: an offer, never a
/// fault, and good once less is asked for.
fn card_memory(bytes: u64, set: KeptBack) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.card_memory";
    // (Under 2 GB it is a chip that uses the PC's memory.)
    if !(2 * GB..=SMALL_CARD).contains(&bytes) {
        return None;
    }
    let mb = bytes >> 20;
    let (now, less) = (kept_back_mb(mb, set), kept_back_mb(mb, KEPT_BACK.map(|(_, value)| Some(value))));
    Some(if now <= less {
        check(Id::CardMemory, NAME, Level::Good, tf("launcher.checks.card_memory.on", &[&now]), None)
    } else {
        let found = tf("launcher.checks.card_memory.offer", &[&now, &((bytes + GB / 2) / GB), &(now - less)]);
        check(Id::CardMemory, NAME, Level::Info, found, Some(Fix::CardMemory))
    })
}

/// The chosen game's folder (vodka's game files check, with no file named:
/// `super::whole`), and whether it is on a hard disk: the roads and cars of a
/// fast drive are read from it as they come, and one with moving heads is too
/// slow for that (2026-12-26).
fn game(whole: Option<bool>, hard_disk: Option<char>) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.game";
    Some(match (whole?, hard_disk) {
        (true, None) => check(Id::Game, NAME, Level::Good, t("launcher.checks.game.ok").to_owned(), None),
        (true, Some(drive)) => check(Id::Game, NAME, Level::Recommended, tf("launcher.checks.game.hard_disk", &[&drive]), None),
        (false, _) => check(Id::Game, NAME, Level::Problem, t("launcher.checks.game.lone").to_owned(), None),
    })
}

/// The letter of the drive a path is on.
fn drive_of(path: &str) -> Option<char> {
    let mut start = path.chars();
    let letter = start.next().filter(char::is_ascii_alphabetic)?;
    (start.next() == Some(':')).then(|| letter.to_ascii_uppercase())
}

/// Whether a drive has moving heads, which take time to go from place to
/// place. `None` where Windows does not say.
fn seeks(drive: char) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceSeekPenaltyProperty,
    };
    let volume: Vec<u16> = format!(r"\\.\{drive}:").encode_utf16().chain([0]).collect();
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let (mut answer, mut size) = (DEVICE_SEEK_PENALTY_DESCRIPTOR::default(), 0u32);
    // SAFETY: a NUL-terminated name, opened without access, for queries alone, and closed here;
    // both buffers are of the sizes passed, and the call waits.
    unsafe {
        let handle = CreateFileW(volume.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut size,
            std::ptr::null_mut(),
        );
        CloseHandle(handle);
        (ok != 0 && size as usize >= size_of_val(&answer)).then_some(answer.IncursSeekPenalty)
    }
}

/// Programs that remap pads (and can swap or double buttons), by their
/// program's name and what they are called (vodka's list).
const REMAPPERS: [(&str, &str); 7] = [
    ("ds4windows.exe", "DS4Windows"),
    ("dsx.exe", "DSX"),
    ("rewasd.exe", "reWASD"),
    ("rewasdengine.exe", "reWASD"),
    ("x360ce.exe", "x360ce"),
    ("joytokey.exe", "JoyToKey"),
    ("antimicrox.exe", "AntiMicroX"),
];
// (Vodka's list of overlays went with the overlays check, 2026-12-11.)

/// The names of `list`'s programs that are running, each once.
fn found_in(list: &[(&str, &'static str)], running: &[String]) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = list.iter().filter(|(exe, _)| running.iter().any(|p| p == exe)).map(|(_, name)| *name).collect();
    found.dedup();
    found
}

fn remappers(running: &[String]) -> Check {
    const NAME: &str = "launcher.checks.name.remappers";
    let found = found_in(&REMAPPERS, running);
    if found.is_empty() {
        check(Id::Remappers, NAME, Level::Good, t("launcher.checks.remappers.none").to_owned(), None)
    } else {
        check(Id::Remappers, NAME, Level::Recommended, tf("launcher.checks.remappers.found", &[&found.join(", ")]), None)
    }
}

/// The free space where the caches are (vodka and `doctor`: 20 GB; a
/// problem under 5 GB).
fn disk(drive: Option<(char, u64)>) -> Option<Check> {
    const NAME: &str = "launcher.checks.name.disk";
    let (drive, free) = drive?;
    let level = if free < 5 * GB {
        Level::Problem
    } else if free < 20 * GB {
        Level::Recommended
    } else {
        return Some(check(Id::Disk, NAME, Level::Good, tf("launcher.checks.disk.ok", &[&(free / GB), &drive]), None));
    };
    Some(check(Id::Disk, NAME, level, tf("launcher.checks.disk.low", &[&drive, &(free / GB)]), None))
}

const GPU_PREFERENCES: &str = "Software\\Microsoft\\DirectX\\UserGpuPreferences";
const GRAPHICS_DRIVERS: &str = "SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers";
const MEMORY_MANAGEMENT: &str = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management";
const DISPLAY_CLASS: &str = "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";
/// Game Mode's switch, this user's (Settings > Gaming > Game Mode).
const GAME_BAR: &str = "Software\\Microsoft\\GameBar";

/// Cmac's program where it is already there, found without unpacking it (a
/// look must not unpack beside the launcher's own start, which does):
/// `MUD_CMAC_EXE`, the newest unpacked one, or the one beside this program.
fn cmac_program() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("MUD_CMAC_EXE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(named);
    }
    let unpacked = super::home().ok().and_then(|home| {
        std::fs::read_dir(home.join("cmac-engine"))
            .ok()?
            .filter_map(Result::ok)
            .filter(|e| e.path().join("unpacked.txt").is_file() && e.path().join("cmac.exe").is_file())
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
            .map(|e| e.path().join("cmac.exe"))
    });
    unpacked.or_else(|| Some(super::here().join("cmac").join("cmac.exe")).filter(|p| p.is_file()))
}

/// The programs the engine runs in: cmac's where it plays, else this one
/// (Mudskipper's engine plays in it).
fn engine_programs() -> Vec<PathBuf> {
    cmac_program().into_iter().collect()
}

/// What the checks look at, on this PC now. The first look (`wait`) gives
/// the launcher's start up to 15 seconds to unpack cmac where it plays.
fn facts(c: &Choices, wait: bool) -> Facts {
    let pc = crate::launcher::pc::pc();
    let cmac = true;
    let nvidia = c.maker == Maker::NvidiaRtx;
    let adapters = adapters();
    let card = pc.card.as_ref().map(|(vendor, name, memory)| (*vendor, name.as_str(), *memory));
    // (Whether the card can run the game is no longer read here: it was
    // the card check's alone, taken out 2026-12-11; Play still asks it.)
    let system_drive = system_drive();
    let cache_drive = super::home().ok().and_then(|h| h.to_string_lossy().chars().next()).map(|d| d.to_ascii_uppercase());
    let paging_setting = super::cmac::paging_files();
    let mut drives = vec![system_drive];
    drives.extend(cache_drive);
    if let Some(Paging::Managed(on)) = paging_setting.as_deref().map(paging) {
        drives.extend(on.into_iter().filter(|d| *d != '?'));
    }
    // The drive the page file fix would use, for its room (2026-12-13).
    drives.extend(paging_setting.as_deref().map(|s| page_drive(s, system_drive)));
    drives.sort_unstable();
    drives.dedup();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let folder_bytes = |sub: &str| -> Option<u64> {
        let dir = local.as_ref()?.join(sub);
        dir.is_dir().then(|| walkdir::WalkDir::new(&dir).into_iter().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
    };
    // The AMD chip the game runs on: by the card's name where a PC has two
    // of AMD's (a Ryzen's own beside a Radeon card), else the one there is.
    let amd = (c.maker == Maker::Amd)
        .then(|| {
            let chips = || adapters.iter().filter(|a| a.vendor == AMD);
            let named = chips().find(|a| card.is_some_and(|(_, name, _)| a.name.eq_ignore_ascii_case(name)));
            named.or_else(|| chips().next()).and_then(|a| amd_software(a.driver))
        })
        .flatten();
    let nvidia_setting = nvidia.then(nvidia_cache_setting).flatten();
    let mut programs = engine_programs();
    for _ in 0..50 {
        if !(wait && cmac && programs.is_empty()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        programs = engine_programs();
    }
    Facts {
        maker: c.maker,
        cmac,
        card: pc.card.clone(),
        amd_software: amd.as_ref().map(|(version, _)| version.clone()),
        ram: pc.ram,
        ram_fitted: fitted_memory_kb(),
        paging: paging_setting,
        page_now: memory_now().map(|(_, page)| page),
        system_drive,
        free: drives.into_iter().filter_map(|d| Some((d, free_bytes(d)?))).collect(),
        cache_drive,
        running: running(),
        hags_setting: reg_dword(HKEY_LOCAL_MACHINE, GRAPHICS_DRIVERS, "HwSchMode"),
        kept_back: kept_back_now(),
        heap: (nvidia && cmac).then(|| programs.first().and_then(|exe| super::cmac::heap_now(exe, super::cmac::CMAC))).flatten(),
        nv_cache: nvidia_setting.map(|(cache, _)| cache),
        nv_dxr: nvidia_setting.and_then(|(_, dxr)| dxr),
        amd_cache_off: amd.is_some_and(|(_, off)| off),
        cache_bytes: match c.maker {
            Maker::NvidiaRtx => folder_bytes("NVIDIA\\DXCache"),
            Maker::Amd => folder_bytes("AMD\\DxcCache"),
            Maker::Other => None,
        },
        game: Some(Path::new(c.exe.trim())).filter(|p| p.is_file()).map(super::whole),
        hard_disk: drive_of(c.exe.trim()).filter(|&d| seeks(d) == Some(true)),
        game_mode_off: game_mode_is_off(
            reg_dword(HKEY_CURRENT_USER, GAME_BAR, "AutoGameModeEnabled"),
            reg_dword(HKEY_CURRENT_USER, GAME_BAR, "AllowAutoGameMode"),
        ),
        power: power_now(),
        ram_speed: crate::advisor::ram_below_rated(),
        shaders: shader_audit(),
        adapters,
    }
}

/// [`Facts::kept_back`] read now.
fn kept_back_now() -> KeptBack {
    KEPT_BACK.map(|(name, _)| reg_dword(HKEY_LOCAL_MACHINE, MEMORY_MANAGER, name))
}

/// [`Facts::shaders`] read now (2026-12-18).
fn shader_audit() -> Option<Option<(usize, usize, usize, usize)>> {
    let home = super::home().ok()?;
    let carried = super::cmac::pack::carried(&home)[0].0;
    if !carried {
        return None;
    }
    match super::cmac::pack::audit_shaders(&home) {
        Ok(Some(a)) => Some(Some((a.files, a.changed.len(), a.missing.len(), a.foreign.len()))),
        Ok(None) => Some(None),
        Err(e) => {
            tracing::warn!("shader audit: {e:#}");
            None
        }
    }
}

/// The free bytes of drive `drive`.
fn free_bytes(drive: char) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root = super::wide(&format!("{drive}:\\"));
    let mut available = 0u64;
    // SAFETY: a NUL-terminated root; Windows fills the one count asked for.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(available)
}

/// A value of the registry as its bytes, whatever its kind.
fn reg_bytes(root: HKEY, key: &str, name: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Registry::{RRF_RT_ANY, RegGetValueW};
    let (key, name) = (super::wide(key), super::wide(name));
    let mut buffer = vec![0u8; 4096];
    let mut size = buffer.len() as u32;
    // SAFETY: names NUL-ended; the buffer and its size in bytes are ours.
    let read = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
    if read != 0 {
        return None;
    }
    buffer.truncate(size as usize);
    Some(buffer)
}

/// A text value of the registry.
pub(super) fn reg_text(root: HKEY, key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let (key, name) = (super::wide(key), super::wide(name));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: names NUL-ended; the buffer and its size in bytes are ours.
    let read = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
    if read != 0 {
        return None;
    }
    buffer.truncate(size as usize / 2);
    Some(String::from_utf16_lossy(&buffer).trim_end_matches('\0').to_owned())
}

/// A number value of the registry.
pub(super) fn reg_dword(root: HKEY, key: &str, name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_DWORD, RegGetValueW};
    let (key, name) = (super::wide(key), super::wide(name));
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: names NUL-ended; the value and its size are ours.
    let read = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut size) };
    (read == 0).then_some(value)
}

/// Writes a text value of the registry (this user's: nothing asked by Windows).
fn set_text(root: HKEY, key: &str, name: &str, value: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{REG_SZ, RegSetKeyValueW};
    let (key, name, data) = (super::wide(key), super::wide(name), super::wide(value));
    // SAFETY: names and the value NUL-ended; its size in bytes with the NUL.
    let done = unsafe { RegSetKeyValueW(root, key.as_ptr(), name.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) };
    if done == 0 { Ok(()) } else { Err(format!("Windows error {done}")) }
}

/// Writes a number value of the registry (this user's).
fn set_dword(root: HKEY, key: &str, name: &str, value: u32) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{REG_DWORD, RegSetKeyValueW};
    let (key, name) = (super::wide(key), super::wide(name));
    // SAFETY: names NUL-ended; the value and its size are ours.
    let done = unsafe { RegSetKeyValueW(root, key.as_ptr(), name.as_ptr(), REG_DWORD, (&raw const value).cast(), size_of::<u32>() as u32) };
    if done == 0 { Ok(()) } else { Err(format!("Windows error {done}")) }
}

/// A function of one of Windows' own libraries in System32, by its name;
/// `None` where this Windows has no such library or function. For the few
/// calls `windows-sys` is not asked for here, and one it does not have.
fn system_fn(library: &str, name: &std::ffi::CStr) -> Option<unsafe extern "system" fn() -> isize> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    // SAFETY: a library of Windows' own folder, by a NUL-ended name.
    let module = unsafe { LoadLibraryExW(super::wide(library).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    // SAFETY: a module we loaded and a NUL-ended name.
    unsafe { GetProcAddress(module, name.as_ptr().cast()) }
}

type Guid = windows_sys::core::GUID;
/// Windows' own power plans, and Windows 11's power mode "Best power
/// efficiency" (an overlay on the plan).
const POWER_SAVER: Guid = Guid::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const BALANCED: Guid = Guid::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const BEST_EFFICIENCY: Guid = Guid::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);

fn same(a: &Guid, b: &Guid) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// Windows' `SYSTEM_POWER_STATUS`.
#[repr(C)]
#[derive(Default)]
struct PowerStatus {
    /// 0: on battery, 1: plugged in, 255: not known.
    ac_line: u8,
    battery_flag: u8,
    battery_percent: u8,
    saver: u8,
    battery_seconds: u32,
    battery_full_seconds: u32,
}

unsafe extern "system" {
    fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
}

type ActiveScheme = unsafe extern "system" fn(HKEY, *mut *mut Guid) -> u32;
type FriendlyName = unsafe extern "system" fn(HKEY, *const Guid, *const Guid, *const Guid, *mut u8, *mut u32) -> u32;
type OverlayScheme = unsafe extern "system" fn(*mut Guid) -> u32;
type SetScheme = unsafe extern "system" fn(HKEY, *const Guid) -> u32;
type Loaded = unsafe extern "system" fn() -> isize;

/// What holds the PC back to save power, now: its battery, the plan in use
/// (powrprof's calls) and Windows 11's power mode. `None` where Windows
/// says neither the plan nor the power source.
fn power_now() -> Option<Power> {
    let mut status = PowerStatus::default();
    // SAFETY: a structure of Windows' own layout, filled by the call.
    let known = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    let mut power = Power { battery: known && status.ac_line == 0, ..Power::default() };
    let mut scheme: *mut Guid = std::ptr::null_mut();
    let active = system_fn("powrprof.dll", c"PowerGetActiveScheme");
    // SAFETY: powrprof's own signature; the plan's id is given back below.
    let read = active.is_some_and(|f| unsafe { std::mem::transmute::<Loaded, ActiveScheme>(f)(std::ptr::null_mut(), &mut scheme) } == 0);
    if read && !scheme.is_null() {
        // SAFETY: Windows gave us the id of the plan in use.
        let plan = unsafe { *scheme };
        power.saver = same(&plan, &POWER_SAVER);
        if let Some(f) = system_fn("powrprof.dll", c"PowerReadFriendlyName") {
            let mut name = vec![0u16; 512];
            let mut size = (name.len() * 2) as u32;
            // SAFETY: powrprof's own signature; the buffer and its size in bytes are ours.
            let named = unsafe {
                std::mem::transmute::<Loaded, FriendlyName>(f)(std::ptr::null_mut(), &plan, std::ptr::null(), std::ptr::null(), name.as_mut_ptr().cast(), &mut size)
            };
            if named == 0 {
                name.truncate(size as usize / 2);
                let text = String::from_utf16_lossy(&name).trim_end_matches('\0').trim().to_owned();
                power.plan = Some(text).filter(|n| !n.is_empty());
            }
        }
        // SAFETY: the id Windows allocated for us, freed once.
        unsafe { windows_sys::Win32::Foundation::LocalFree(scheme.cast()) };
    }
    // (Not in Windows' documents, in every Windows 10 since 1709 and 11.)
    if let Some(f) = system_fn("powrprof.dll", c"PowerGetEffectiveOverlayScheme") {
        let mut overlay = Guid::from_u128(0);
        // SAFETY: the call fills the one id.
        if unsafe { std::mem::transmute::<Loaded, OverlayScheme>(f)(&mut overlay) } == 0 {
            power.efficiency = same(&overlay, &BEST_EFFICIENCY);
        }
    }
    (known || read).then_some(power)
}

/// Puts the Balanced power plan in use (every Windows has it).
fn use_balanced_plan() -> Result<(), String> {
    let set = system_fn("powrprof.dll", c"PowerSetActiveScheme").ok_or_else(|| "powrprof.dll".to_owned())?;
    // SAFETY: powrprof's own signature, with one of Windows' own plans.
    let done = unsafe { std::mem::transmute::<Loaded, SetScheme>(set)(std::ptr::null_mut(), &BALANCED) };
    if done == 0 { Ok(()) } else { Err(format!("Windows error {done}")) }
}

/// A driver's version as Windows writes it (`32.0.15.7216`).
fn dotted(driver: u64) -> String {
    format!("{}.{}.{}.{}", driver >> 48, (driver >> 32) & 0xffff, (driver >> 16) & 0xffff, driver & 0xffff)
}

/// AMD Software's version for the AMD driver of version `driver`, and
/// whether its shader cache is switched off: from the driver's own entry in
/// the registry (`RadeonSoftwareVersion`; `UMD\ShaderCache` is the text `0`
/// when off, and absent until the player changes it).
fn amd_software(driver: u64) -> Option<(String, bool)> {
    let wanted = dotted(driver);
    (0..16).find_map(|n| {
        let key = format!("{DISPLAY_CLASS}\\{n:04}");
        if reg_text(HKEY_LOCAL_MACHINE, &key, "DriverVersion")? != wanted {
            return None;
        }
        let version = reg_text(HKEY_LOCAL_MACHINE, &key, "RadeonSoftwareVersion")?;
        let off = reg_bytes(HKEY_LOCAL_MACHINE, &format!("{key}\\UMD"), "ShaderCache").is_some_and(|b| b.first() == Some(&b'0'));
        Some((version, off))
    })
}

// The display kernel's own list of adapters (gdi32's `D3DKMT` calls): the
// launcher has no DXGI of its own, and these say what DXGI does not (whether
// GPU scheduling is on). The structures are Windows' (`d3dkmthk.h`).
#[repr(C)]
struct KmtAdapterInfo {
    adapter: u32,
    luid: [u32; 2],
    sources: u32,
    precise: i32,
}
#[repr(C)]
struct KmtEnumAdapters {
    count: u32,
    adapters: *mut KmtAdapterInfo,
}
#[repr(C)]
struct KmtQuery {
    adapter: u32,
    kind: i32,
    data: *mut core::ffi::c_void,
    size: u32,
}
#[repr(C)]
struct KmtClose {
    adapter: u32,
}
const _: () = assert!(size_of::<KmtAdapterInfo>() == 20 && size_of::<KmtEnumAdapters>() == 16 && size_of::<KmtQuery>() == 24);

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTEnumAdapters2(list: *mut KmtEnumAdapters) -> i32;
    fn D3DKMTQueryAdapterInfo(query: *mut KmtQuery) -> i32;
    fn D3DKMTCloseAdapter(close: *const KmtClose) -> i32;
}

/// What is asked of an adapter (`KMTQAITYPE_ADAPTERREGISTRYINFO`,
/// `_ADAPTERTYPE`, `_UMD_DRIVER_VERSION`, `_PHYSICALADAPTERDEVICEIDS`,
/// `_WDDM_2_7_CAPS`).
const KMT_NAME: i32 = 8;
const KMT_KIND: i32 = 15;
const KMT_DRIVER: i32 = 18;
const KMT_IDS: i32 = 31;
const KMT_CAPS: i32 = 70;

/// The graphics chips Windows has running: those that render, not software
/// ones nor virtual displays (a remote desktop's, a streaming program's).
fn adapters() -> Vec<Adapter> {
    let mut list = KmtEnumAdapters { count: 0, adapters: std::ptr::null_mut() };
    // SAFETY: without a buffer the call only counts.
    if unsafe { D3DKMTEnumAdapters2(&mut list) } != 0 || list.count == 0 {
        return Vec::new();
    }
    let mut infos: Vec<KmtAdapterInfo> =
        (0..list.count.min(64)).map(|_| KmtAdapterInfo { adapter: 0, luid: [0; 2], sources: 0, precise: 0 }).collect();
    list = KmtEnumAdapters { count: infos.len() as u32, adapters: infos.as_mut_ptr() };
    // SAFETY: a buffer of `count` entries of our own.
    if unsafe { D3DKMTEnumAdapters2(&mut list) } != 0 {
        return Vec::new();
    }
    let word = |data: &[u8], at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    let mut out = Vec::new();
    for info in infos.iter().take(list.count as usize) {
        let query = |kind: i32, data: &mut [u8]| {
            let mut q = KmtQuery { adapter: info.adapter, kind, data: data.as_mut_ptr().cast(), size: data.len() as u32 };
            // SAFETY: an adapter the list opened, and a buffer of the stated size.
            unsafe { D3DKMTQueryAdapterInfo(&mut q) == 0 }
        };
        let (mut kind, mut ids, mut name, mut caps, mut driver) = ([0u8; 4], [0u8; 28], vec![0u8; 2080], [0u8; 4], [0u8; 8]);
        // Renders (bit 0), not software (bit 2) nor an indirect display (bit 6).
        let real = query(KMT_KIND, &mut kind) && (word(&kind, 0) & 0x45) == 1;
        if real && query(KMT_IDS, &mut ids) {
            let said = if query(KMT_NAME, &mut name) {
                let units: Vec<u16> = name.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).take_while(|&u| u != 0).take(260).collect();
                String::from_utf16_lossy(&units)
            } else {
                String::new()
            };
            let hags = query(KMT_CAPS, &mut caps).then(|| ((word(&caps, 0) & 1) != 0, (word(&caps, 0) & 2) != 0));
            let version = if query(KMT_DRIVER, &mut driver) { u64::from_le_bytes(driver) } else { 0 };
            out.push(Adapter { vendor: word(&ids, 4), name: said, driver: version, hags });
        }
        // SAFETY: the handle the list opened, closed once.
        unsafe { D3DKMTCloseAdapter(&KmtClose { adapter: info.adapter }) };
    }
    out
}

/// NVIDIA's shader cache size setting, from the driver's settings (NvAPI's
/// DRS, read only; the calls and the setting's layout as cmac's
/// `nvprofile.rs`, from Darner, GPL-3.0-or-later). `None` without an NVIDIA
/// driver or where it does not answer.
fn nvidia_cache_setting() -> Option<(NvCache, Option<bool>)> {
    use core::ffi::c_void;
    use std::mem::transmute;
    /// "Shader disk cache maximum size", in MB, and the cache's own switch.
    const MAX_SIZE: u32 = 0x00AC_8497;
    const SWITCH: u32 = 0x0019_8FFF;
    /// DXR (NVIDIA Profile Inspector's name; 0 hides it from games).
    const DXR: u32 = 0x00DE_429A;
    const OK: i32 = 0;
    const NOT_FOUND: i32 = -160;
    /// The setting's structure: 12,320 bytes, its value at byte 8,220.
    const WORDS: usize = 12_320 / 4;
    const VALUE: usize = 8_220 / 4;
    type Raw = *mut c_void;
    type OfSession = unsafe extern "C" fn(Raw) -> i32;
    type Get = unsafe extern "C" fn(Raw, Raw, u32, *mut u32) -> i32;
    // (The driver's own library, from System32 only.)
    let query = system_fn("nvapi64.dll", c"nvapi_QueryInterface")?;
    // SAFETY: NvAPI's one export: an interface's function by its number.
    let query = unsafe { transmute::<Loaded, unsafe extern "C" fn(u32) -> Raw>(query) };
    // SAFETY: as above; null where this driver has no such function.
    let get = |id: u32| Some(unsafe { query(id) }).filter(|f| !f.is_null());
    // SAFETY (the six below): NvAPI's own signatures for these numbers.
    let initialize = unsafe { transmute::<Raw, unsafe extern "C" fn() -> i32>(get(0x0150_E828)?) };
    let create = unsafe { transmute::<Raw, unsafe extern "C" fn(*mut Raw) -> i32>(get(0x0694_D52E)?) };
    let destroy = unsafe { transmute::<Raw, OfSession>(get(0xDAD9_CFF8)?) };
    let load = unsafe { transmute::<Raw, OfSession>(get(0x375D_BD6B)?) };
    let base = unsafe { transmute::<Raw, unsafe extern "C" fn(Raw, *mut Raw) -> i32>(get(0xDA84_66A0)?) };
    let setting = unsafe { transmute::<Raw, Get>(get(0x73BF_8338)?) };
    let mut session: Raw = std::ptr::null_mut();
    // SAFETY: the calls in NvAPI's own order; the session is given back below.
    if unsafe { initialize() } != OK || unsafe { create(&mut session) } != OK {
        return None;
    }
    let read = |id: u32, profile: Raw| -> Option<Option<u32>> {
        let mut data = vec![0u32; WORDS];
        data[0] = (WORDS * 4) as u32 | (1 << 16);
        // SAFETY: a session and profile of this driver, and a structure of the stated size and version.
        match unsafe { setting(session, profile, id, data.as_mut_ptr()) } {
            OK => Some(Some(data[VALUE])),
            NOT_FOUND => Some(None),
            _ => None,
        }
    };
    let mut profile: Raw = std::ptr::null_mut();
    // SAFETY: our session; the base profile holds the control panel's global settings.
    let found = if unsafe { load(session) } == OK && unsafe { base(session, &mut profile) } == OK {
        let dxr = read(DXR, profile).map(|v| v != Some(0));
        match (read(SWITCH, profile), read(MAX_SIZE, profile)) {
            (Some(Some(0)), _) => Some(NvCache::Off),
            (_, Some(Some(u32::MAX))) => Some(NvCache::Unlimited),
            (_, Some(Some(mb))) => Some(NvCache::Mb(mb)),
            (_, Some(None)) => Some(NvCache::Default),
            _ => None,
        }
        .map(|cache| (cache, dxr))
    } else {
        None
    };
    // SAFETY: the session made above, given back once.
    unsafe { destroy(session) };
    found
}

// The running programs (kernel32's tool help; the structure is Windows').
#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    process: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}
const _: () = assert!(size_of::<ProcessEntry>() == 568);

unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut core::ffi::c_void;
    fn Process32FirstW(snapshot: *mut core::ffi::c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: *mut core::ffi::c_void, entry: *mut ProcessEntry) -> i32;
}

/// The running programs' names, lower-case (vodka read `tasklist`'s).
pub(super) fn running() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    // SAFETY: a snapshot of the processes (TH32CS_SNAPPROCESS), closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(2, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return Vec::new();
    }
    // SAFETY: plain data, zero is each field's empty value.
    let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<ProcessEntry>() as u32;
    let mut out = Vec::new();
    // SAFETY: our snapshot and an entry of the stated size.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let n = entry.exe.iter().position(|&c| c == 0).unwrap_or(entry.exe.len());
        out.push(String::from_utf16_lossy(&entry.exe[..n]).to_ascii_lowercase());
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: the snapshot made above, closed once.
    unsafe { CloseHandle(snapshot) };
    out
}

// 2026-12-17, page file "Fix all" persistence (the user's request of that
// day). What: the administrator's part of the fixes is one run of Windows'
// own PowerShell (built in, `-NoProfile`, its script on the command line so
// Windows' prompt shows it whole) in place of the `reg.exe add` chain of
// 2026-12-13 (`reg_adds`, taken out). Why, the case: on a PC whose
// `PagingFiles` named a page file on C: and one on D:, the old add wrote C:'s
// entry alone and D:'s was lost; where Windows sized the page file
// (`AutomaticManagedPagefile` on) nothing turned that off; a failed write
// was not undone; and the page said "done" from the look afterwards, never
// from the setting read back. The shader heap's `cmac nv-profile` (its own
// prompt before) runs in the same run, so the chosen fixes ask once.
// Kept: the fixed size the launcher owns (`X:\pagefile.sys N N`, first and
// largest alike, [`page_target_mb`], 2026-12-13), the question before
// ([`question`]), and nothing run without the player's Yes ([`apply`]).
// Sources: vodka (GPL-3.0-or-later) set these settings
// with PowerShell, credited above; no code of it is copied here (its
// reference copy was not in this tree). Microsoft's documentation of
// `Win32_ComputerSystem.AutomaticManagedPagefile` (CIM) and of the
// `PagingFiles` / `ExistingPageFiles` values of Memory Management.

/// The page file fix's plan (2026-12-17, see above): `PagingFiles` as read
/// before it, and as asked for: the launcher's fixed entry on `drive` in
/// place of every entry on that drive and of Windows' own `?:` one, each
/// other drive's entry kept as it was, in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PagePlan {
    before: Vec<String>,
    wanted: Vec<String>,
}

/// `PagingFiles`' entries, NUL between them as the registry gives them
/// (2026-12-17). `None` where one holds a `"` or a control character: such a
/// setting is not rewritten (it could not be passed on whole), so no other
/// drive's entry is lost to a misreading.
fn page_entries(setting: &str) -> Option<Vec<String>> {
    let entries: Vec<String> = setting.split('\0').map(str::trim).filter(|e| !e.is_empty()).map(str::to_owned).collect();
    entries.iter().all(|e| !e.chars().any(|c| c == '"' || c.is_control())).then_some(entries)
}

/// The plan for the page file at `mb` MB, fixed, on `drive` (2026-12-17);
/// `None` where the setting cannot be rewritten safely ([`page_entries`]).
fn page_plan(setting: &str, drive: char, mb: u64) -> Option<PagePlan> {
    if !drive.is_ascii_alphabetic() || mb == 0 {
        return None;
    }
    let drive = drive.to_ascii_uppercase();
    let before = page_entries(setting)?;
    let owned = format!("{drive}:\\pagefile.sys {mb} {mb}");
    let (mut wanted, mut placed) = (Vec::new(), false);
    for entry in &before {
        match entry.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some(d) if d == '?' || d == drive => {
                if !placed {
                    wanted.push(owned.clone());
                    placed = true;
                }
            }
            _ => wanted.push(entry.clone()),
        }
    }
    if !placed {
        wanted.insert(0, owned);
    }
    Some(PagePlan { before, wanted })
}

/// `text` as a PowerShell single-quoted string (2026-12-17): each of the
/// quotes PowerShell takes for `'` doubled. `None` where it holds a `"` or a
/// control character, which the command line could not carry whole.
fn ps_quoted(text: &str) -> Option<String> {
    if text.chars().any(|c| c == '"' || c.is_control()) {
        return None;
    }
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    Some(out)
}

/// The run's exit code, a bit for each part that failed (2026-12-17). 1
/// alone is PowerShell's own failure (the script did not run).
const RUN_PAGE_FAILED: u32 = 2;
const RUN_PAGE_ROLLBACK_FAILED: u32 = 4;
const RUN_SCHEDULING_FAILED: u32 = 8;
const RUN_HEAP_FAILED: u32 = 16;
const RUN_CARD_MEMORY_FAILED: u32 = 32;

/// The part of an administrator's run that sets [`KEPT_BACK`]'s values, each
/// taken out again where it is `None`. (The key is made only where it is not
/// there: made again, it would lose what else is in it.)
fn kept_back_script(set: KeptBack) -> Option<String> {
    let key = ps_quoted(&format!("HKLM:\\{MEMORY_MANAGER}"))?;
    let values: String = KEPT_BACK
        .iter()
        .zip(set)
        .map(|((name, _), value)| match value {
            Some(v) => format!(";New-ItemProperty -LiteralPath {key} -Name {name} -PropertyType DWord -Value {v} -Force|Out-Null"),
            None => format!(";Remove-ItemProperty -LiteralPath {key} -Name {name} -ErrorAction SilentlyContinue"),
        })
        .collect();
    Some(format!(
        "try{{if(-not(Test-Path -LiteralPath {key})){{New-Item -Path {key}|Out-Null}}{values}}}catch{{$r=$r -bor {RUN_CARD_MEMORY_FAILED}}}"
    ))
}

/// The page file's part of the run (2026-12-17; `$k` the key, `$want` the
/// entries asked for). The setting before is read first and nothing is
/// changed where that fails. Windows' sizing is turned off through CIM only
/// where it is on. Both are read back; on any failure both are put back as
/// they were (Windows' sizing first, as turning it on rewrites
/// `PagingFiles`) and that too is read back.
const PAGE_SCRIPT: &str = concat!(
    "$touched=$false;$auto=$false;$had=$false;$old=$null;",
    "try{$key=Get-Item -LiteralPath $k;",
    "$had=$key.GetValueNames() -contains 'PagingFiles';",
    "if($had){$old=[string[]]$key.GetValue('PagingFiles')};",
    "$cs=Get-CimInstance -ClassName Win32_ComputerSystem;",
    "$auto=[bool]$cs.AutomaticManagedPagefile;",
    "$touched=$true;",
    // (`$keep`: Undo putting back Windows' own sizing, 2026-12-18.)
    "if($auto -and -not $keep){Set-CimInstance -InputObject $cs -Property @{AutomaticManagedPagefile=$false}};",
    "New-ItemProperty -LiteralPath $k -Name PagingFiles -PropertyType MultiString -Value $want -Force|Out-Null;",
    "$got=[string[]](Get-Item -LiteralPath $k).GetValue('PagingFiles');",
    "if(($got -join '|') -cne ($want -join '|')){throw 'PagingFiles read back'};",
    "if(-not $keep -and (Get-CimInstance -ClassName Win32_ComputerSystem).AutomaticManagedPagefile){throw 'AutomaticManagedPagefile read back'}",
    "}catch{$r=$r -bor 2;",
    "if($touched){try{",
    "if($auto){Set-CimInstance -InputObject (Get-CimInstance -ClassName Win32_ComputerSystem) -Property @{AutomaticManagedPagefile=$true}};",
    "if($had){New-ItemProperty -LiteralPath $k -Name PagingFiles -PropertyType MultiString -Value $old -Force|Out-Null}",
    "else{Remove-ItemProperty -LiteralPath $k -Name PagingFiles -ErrorAction SilentlyContinue};",
    "$back=[string[]](Get-Item -LiteralPath $k).GetValue('PagingFiles');",
    "if(($back -join '|') -cne ($old -join '|')){throw 'rollback read back'}",
    "}catch{$r=$r -bor 4}}}",
);

/// The script of the one administrator's run (2026-12-17): the page file's
/// part where `page` is planned, GPU scheduling asked for (`HwSchMode` 2, as
/// the `reg.exe add` before), cmac's shader heap (`heap`: its program and
/// MB). `None` where there is nothing to run, or where a text could not be
/// passed whole (then nothing runs at all).
fn elevated_script(page: Option<&PagePlan>, scheduling: bool, heap: Option<(&Path, u32)>, card_memory: bool) -> Option<String> {
    let mut parts = vec!["$ErrorActionPreference='Stop'".to_owned(), "$r=0".to_owned()];
    if let Some(plan) = page {
        let wanted = plan.wanted.iter().map(|e| ps_quoted(e)).collect::<Option<Vec<_>>>()?;
        parts.push(format!("$k={}", ps_quoted(&format!("HKLM:\\{MEMORY_MANAGEMENT}"))?));
        parts.push(format!("$want=[string[]]@({})", wanted.join(",")));
        parts.push(PAGE_SCRIPT.to_owned());
    }
    if scheduling {
        let key = ps_quoted(&format!("HKLM:\\{GRAPHICS_DRIVERS}"))?;
        parts.push(format!(
            "try{{New-ItemProperty -LiteralPath {key} -Name HwSchMode -PropertyType DWord -Value 2 -Force|Out-Null}}catch{{$r=$r -bor {RUN_SCHEDULING_FAILED}}}"
        ));
    }
    if card_memory {
        parts.push(kept_back_script(KEPT_BACK.map(|(_, value)| Some(value)))?);
    }
    if let Some((exe, mb)) = heap {
        let exe = ps_quoted(&exe.to_string_lossy())?;
        parts.push(format!(
            "try{{& {exe} 'nv-profile' '--mb' '{mb}';if($LASTEXITCODE -ne 0){{$r=$r -bor {RUN_HEAP_FAILED}}}}}catch{{$r=$r -bor {RUN_HEAP_FAILED}}}"
        ));
    }
    if parts.len() == 2 {
        return None;
    }
    parts.push("exit $r".to_owned());
    Some(parts.join(";"))
}

/// The parts of the run that failed, by its exit code, for the log
/// (2026-12-17).
fn run_failures(code: u32) -> Vec<&'static str> {
    if code == 1 {
        return vec!["PowerShell did not run the script"];
    }
    let parts = [
        (RUN_PAGE_FAILED, "page file not written (put back)"),
        (RUN_PAGE_ROLLBACK_FAILED, "page file not put back"),
        (RUN_SCHEDULING_FAILED, "GPU scheduling"),
        (RUN_HEAP_FAILED, "shader heap"),
        (RUN_CARD_MEMORY_FAILED, "graphics memory kept back"),
    ];
    let known = parts.iter().fold(0, |all, (bit, _)| all | bit);
    let mut out: Vec<&'static str> = parts.iter().filter(|(bit, _)| code & bit != 0).map(|&(_, name)| name).collect();
    if code & !known != 0 {
        out.push("other");
    }
    out
}

/// What the page file fix came to, its setting read back after it
/// (2026-12-17): what Windows is set to make (requested) against what it
/// has in use now (current).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageOutcome {
    /// Read back as asked, and what is in use now is already that.
    Holds,
    /// Read back as asked; Windows makes it at the next restart.
    Pending,
    /// Not read back as asked (not written, put back, or not readable).
    NotHeld,
}

/// A REG_MULTI_SZ's bytes as text, NUL between the entries (2026-12-17).
fn multi_text(bytes: &[u8]) -> String {
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    String::from_utf16_lossy(&wide)
}

/// The drives of the page files in use now, from `ExistingPageFiles`
/// (entries `\??\C:\pagefile.sys`; 2026-12-17).
fn drives_in_use(existing: &str) -> Vec<char> {
    let mut out: Vec<char> = existing
        .split('\0')
        .filter_map(|e| e[..e.find(":\\")?].chars().last())
        .filter(char::is_ascii_alphabetic)
        .map(|d| d.to_ascii_uppercase())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// [`PageOutcome`] from the setting read back (`read_back`) and what is in
/// use now (`in_use`: `ExistingPageFiles` and the page files' size in MB),
/// for a plan of `before` and `wanted` (2026-12-17). A changed setting is
/// Windows' to make at the next restart, so it is pending; only a setting
/// that was already as asked, each entry fixed and all of them in use at
/// their size, holds now.
fn page_outcome(before: &[String], wanted: &[String], read_back: Option<&str>, in_use: Option<(&str, u64)>) -> PageOutcome {
    let same = |a: &[String], b: &[String]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y));
    let Some(read) = read_back.and_then(page_entries) else { return PageOutcome::NotHeld };
    if !same(&read, wanted) {
        return PageOutcome::NotHeld;
    }
    // Each entry fixed (first size the largest, not 0): their drives and MB together.
    let fixed = wanted.iter().try_fold((Vec::new(), 0u64), |(mut drives, total), entry| {
        let sizes: Vec<u64> = entry.split_whitespace().skip(1).map(|s| s.parse().ok()).collect::<Option<_>>()?;
        let drive = entry.chars().next().filter(char::is_ascii_alphabetic)?.to_ascii_uppercase();
        match sizes.as_slice() {
            [first, most] if first == most && *most > 0 => {
                drives.push(drive);
                Some((drives, total + most))
            }
            _ => None,
        }
    });
    let holds = same(before, wanted)
        && fixed.zip(in_use).is_some_and(|((mut drives, total), (existing, now_mb))| {
            drives.sort_unstable();
            drives.dedup();
            drives == drives_in_use(existing) && now_mb.abs_diff(total) <= 256
        });
    if holds { PageOutcome::Holds } else { PageOutcome::Pending }
}

/// Makes `fixes` (off the window's thread: Windows' administrator prompt
/// waits): why one was not made, where Windows said (`None`: all asked for
/// were tried; the look afterwards says what holds), and, where the page
/// file was asked for, its setting read back ([`PageOutcome`], 2026-12-17).
fn make(fixes: &[Fix], _c: &Choices, window: HWND) -> (Option<String>, Option<PageOutcome>, Option<String>) {
    let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32");
    // (`cmac::elevated`'s words for Windows' prompt answered No.)
    let declined = |why: String| if why.contains("No was said") { t("launcher.checks.why.declined").to_owned() } else { why };
    let mut why = None;
    // 2026-12-18: each Windows setting as it is before it is changed, kept
    // for Undo (the first value kept wins: Undo puts back the PC's own).
    remember(fixes);
    if fixes.contains(&Fix::Shaders) {
        let restored = super::home().map_err(|e| format!("{e:#}")).and_then(|home| {
            let name = "cmac";
            super::cmac::pack::restore(&home, name).map_err(|e| format!("{e:#}"))
        });
        if let Err(e) = restored {
            tracing::warn!("restoring the replacement shaders: {e}");
            why = Some(e);
        }
    }
    if fixes.contains(&Fix::GpuChoice) {
        for exe in engine_programs() {
            let name = exe.to_string_lossy();
            let value = with_high_performance(&reg_text(HKEY_CURRENT_USER, GPU_PREFERENCES, &name).unwrap_or_default());
            if let Err(e) = set_text(HKEY_CURRENT_USER, GPU_PREFERENCES, &name, &value) {
                why = Some(e);
            }
        }
    }
    if fixes.contains(&Fix::GameMode) {
        // (The older value too where it is what says off.)
        let allowed = reg_dword(HKEY_CURRENT_USER, GAME_BAR, "AllowAutoGameMode") != Some(0) || set_dword(HKEY_CURRENT_USER, GAME_BAR, "AllowAutoGameMode", 1).is_ok();
        if let Err(e) = set_dword(HKEY_CURRENT_USER, GAME_BAR, "AutoGameModeEnabled", 1) {
            why = Some(e);
        } else if !allowed {
            why = Some("AllowAutoGameMode".to_owned());
        }
    }
    if fixes.contains(&Fix::PowerPlan)
        && let Err(e) = use_balanced_plan()
    {
        why = Some(e);
    }
    // 2026-12-17 (see `PagePlan`): one administrator prompt for all the
    // chosen fixes that need one, Windows' own PowerShell running the page
    // file's part (other drives kept, Windows' sizing off only where on, put
    // back on failure), GPU scheduling and the shader heap. Before: reg.exe
    // or cmd.exe for the first two, and a second prompt for the heap. The
    // page file is planned from its setting read now; where that cannot be
    // read or rewritten safely, it is left as it is.
    let planned = fixes
        .contains(&Fix::PageFile)
        .then(|| {
            let (drive, mb) = page_wanted_now();
            super::cmac::paging_files().and_then(|setting| page_plan(&setting, drive, mb))
        })
        .flatten();
    if fixes.contains(&Fix::PageFile) && planned.is_none() {
        tracing::warn!("page file fix: its setting was not read, or cannot be rewritten whole; left as it is");
    }
    let heap = fixes.contains(&Fix::ShaderHeap).then(cmac_program).flatten();
    let script = elevated_script(planned.as_ref(), fixes.contains(&Fix::Scheduling), heap.as_deref().map(|exe| (exe, heap_wanted())), fixes.contains(&Fix::CardMemory));
    let powershell = system.join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let ran = match &script {
        None => Ok(0),
        Some(s) => super::cmac::elevated(&powershell, &format!("-NoLogo -NoProfile -NonInteractive -Command \"{s}\""), window),
    };
    match ran {
        Ok(0) => {}
        Ok(code) => {
            tracing::warn!(code, failed = ?run_failures(code), "PC checks fixes: the administrator's run did not do all");
            why = Some(format!("powershell.exe: {code}"));
        }
        Err(e) => why = Some(declined(e)),
    }
    // The page file's setting read back here too, before anything is
    // reported (2026-12-17): requested against what is in use now.
    let mut read_back = None;
    let page = fixes.contains(&Fix::PageFile).then(|| {
        let Some(plan) = &planned else { return PageOutcome::NotHeld };
        let read = super::cmac::paging_files();
        read_back.clone_from(&read);
        let existing = reg_bytes(HKEY_LOCAL_MACHINE, MEMORY_MANAGEMENT, "ExistingPageFiles").map(|b| multi_text(&b));
        let now_mb = memory_now().map(|(_, page)| page >> 20);
        let outcome = page_outcome(&plan.before, &plan.wanted, read.as_deref(), existing.as_deref().zip(now_mb));
        tracing::info!(
            before = ?plan.before, requested = ?plan.wanted, read_back = ?read, in_use = ?existing, in_use_mb = ?now_mb, ?outcome,
            "page file fix read back"
        );
        outcome
    });
    (why, page, read_back)
}

// ---- Undo (2026-12-18, the launcher revamp) ------------------------------
//
// Before a fix changes a Windows setting, the setting as it is is kept in
// `pc-undo.txt` in the launcher's home: a line `what<TAB>value` each. Undo
// puts back each one kept (the page file and GPU scheduling in one
// administrator's run, as their fix), reads the checks again and forgets
// them. The shader heap (cmac's driver profile) and the shaders' restore
// keep nothing: the first has no earlier value to put back but the driver's
// own, the second puts back this program's own files.

/// Where the values for Undo are kept.
fn undo_file() -> Option<PathBuf> {
    super::home().ok().map(|h| h.join("pc-undo.txt"))
}

/// The values kept for Undo, in their order.
fn kept_in(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| l.split_once('\t')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

/// `kept` with `key` set to `value` unless it is kept already.
fn keep_first(kept: &mut Vec<(String, String)>, key: String, value: String) {
    if !kept.iter().any(|(k, _)| *k == key) {
        kept.push((key, value));
    }
}

/// The values `fixes` will change, as they are now, added to the Undo file.
fn remember(fixes: &[Fix]) {
    let Some(file) = undo_file() else { return };
    let mut kept = kept_in(&std::fs::read_to_string(&file).unwrap_or_default());
    let dword = |v: Option<u32>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
    for fix in fixes {
        match fix {
            Fix::GpuChoice => {
                for exe in engine_programs() {
                    let name = exe.to_string_lossy().into_owned();
                    let now = reg_text(HKEY_CURRENT_USER, GPU_PREFERENCES, &name).unwrap_or_else(|| "-".to_owned());
                    keep_first(&mut kept, format!("gpu:{name}"), now);
                }
            }
            Fix::GameMode => {
                let (auto, allow) = (reg_dword(HKEY_CURRENT_USER, GAME_BAR, "AutoGameModeEnabled"), reg_dword(HKEY_CURRENT_USER, GAME_BAR, "AllowAutoGameMode"));
                keep_first(&mut kept, "game_mode".into(), format!("{}|{}", dword(auto), dword(allow)));
            }
            Fix::PowerPlan => {
                if let Some(plan) = active_plan() {
                    keep_first(&mut kept, "power".into(), format!("{:032x}", guid_u128(&plan)));
                }
            }
            Fix::PageFile => {
                if let Some(entries) = super::cmac::paging_files().as_deref().and_then(page_entries) {
                    keep_first(&mut kept, "page_file".into(), entries.join("|"));
                }
            }
            Fix::Scheduling => keep_first(&mut kept, "hags".into(), dword(reg_dword(HKEY_LOCAL_MACHINE, GRAPHICS_DRIVERS, "HwSchMode"))),
            Fix::CardMemory => keep_first(&mut kept, "card_memory".into(), kept_back_now().map(dword).join("|")),
            Fix::ShaderHeap | Fix::Shaders | Fix::Open(_) => {}
        }
    }
    let text: String = kept.iter().map(|(k, v)| format!("{k}\t{v}\r\n")).collect();
    if let Err(e) = std::fs::write(&file, text) {
        tracing::warn!("keeping the settings for Undo: {e}");
    }
}

/// What Undo would put back, a line each for the box that asks first;
/// empty where nothing is kept.
pub(super) fn undoable() -> Vec<String> {
    let kept = undo_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| kept_in(&t)).unwrap_or_default();
    undo_lines(&kept)
}

fn undo_lines(kept: &[(String, String)]) -> Vec<String> {
    kept.iter()
        .filter_map(|(k, v)| {
            Some(match k.as_str() {
                "page_file" => tf("launcher.checks.undo.page_file", &[&v.replace('|', ", ")]),
                "hags" => t("launcher.checks.undo.hags").to_owned(),
                "card_memory" => t("launcher.checks.undo.card_memory").to_owned(),
                "game_mode" => t("launcher.checks.undo.game_mode").to_owned(),
                "power" => t("launcher.checks.undo.power").to_owned(),
                k if k.starts_with("gpu:") => tf("launcher.checks.undo.gpu", &[&Path::new(&k[4..]).file_name()?.to_string_lossy()]),
                _ => return None,
            })
        })
        .collect()
}

/// The administrator's run of Undo: the page file put back as `plan` asks
/// (Windows' own sizing kept where it asks for it), and GPU scheduling set
/// back (`Some(None)`: its value taken out, as before the fix), and so what
/// Windows keeps back of the card's memory.
fn undo_script(plan: Option<&PagePlan>, hags: Option<Option<u32>>, card_memory: Option<KeptBack>) -> Option<String> {
    let mut parts = vec!["$ErrorActionPreference='Stop'".to_owned(), "$r=0".to_owned()];
    if let Some(plan) = plan {
        let wanted = plan.wanted.iter().map(|e| ps_quoted(e)).collect::<Option<Vec<_>>>()?;
        parts.push(format!("$k={}", ps_quoted(&format!("HKLM:\\{MEMORY_MANAGEMENT}"))?));
        parts.push(format!("$want=[string[]]@({})", wanted.join(",")));
        if plan.wanted.iter().any(|e| e.starts_with('?')) {
            parts.push("$keep=$true".to_owned());
        }
        parts.push(PAGE_SCRIPT.to_owned());
    }
    if let Some(hags) = hags {
        let key = ps_quoted(&format!("HKLM:\\{GRAPHICS_DRIVERS}"))?;
        let set = match hags {
            Some(v) => format!("New-ItemProperty -LiteralPath {key} -Name HwSchMode -PropertyType DWord -Value {v} -Force|Out-Null"),
            None => format!("Remove-ItemProperty -LiteralPath {key} -Name HwSchMode -ErrorAction SilentlyContinue"),
        };
        parts.push(format!("try{{{set}}}catch{{$r=$r -bor {RUN_SCHEDULING_FAILED}}}"));
    }
    if let Some(set) = card_memory {
        parts.push(kept_back_script(set)?);
    }
    if parts.len() == 2 {
        return None;
    }
    parts.push("exit $r".to_owned());
    Some(parts.join(";"))
}

/// Puts back every value kept for Undo on a worker thread, then looks again
/// and says what came of it. False where a look or a fix runs.
pub(super) fn undo(window: HWND, c: &Choices) -> bool {
    {
        let mut r = cache();
        if r.looking || r.fixing {
            return false;
        }
        r.fixing = true;
        r.said = None;
    }
    let (target, c) = (window as usize, c.clone());
    let started = std::thread::Builder::new().name("pc-checks-undo".to_owned()).spawn(move || {
        let file = undo_file();
        let kept = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| kept_in(&t)).unwrap_or_default();
        let mut left: Vec<(String, String)> = Vec::new();
        let parse = |v: &str| v.parse::<u32>().ok();
        let mut plan = None;
        let mut hags = None;
        let mut card_memory = None;
        for (k, v) in &kept {
            let done = match k.as_str() {
                k if k.starts_with("gpu:") => {
                    if v == "-" { delete_value(HKEY_CURRENT_USER, GPU_PREFERENCES, &k[4..]) } else { set_text(HKEY_CURRENT_USER, GPU_PREFERENCES, &k[4..], v) }
                }
                "game_mode" => {
                    let (auto, allow) = v.split_once('|').unwrap_or((v, "-"));
                    let put = |name: &str, value: Option<u32>| match value {
                        Some(n) => set_dword(HKEY_CURRENT_USER, GAME_BAR, name, n),
                        None => delete_value(HKEY_CURRENT_USER, GAME_BAR, name),
                    };
                    put("AutoGameModeEnabled", parse(auto)).and(put("AllowAutoGameMode", parse(allow)))
                }
                "power" => u128::from_str_radix(v, 16).map_err(|e| e.to_string()).and_then(|n| set_plan(&Guid::from_u128(n))),
                "page_file" => {
                    plan = super::cmac::paging_files()
                        .as_deref()
                        .and_then(page_entries)
                        .map(|before| PagePlan { before, wanted: v.split('|').map(str::to_owned).collect() });
                    continue;
                }
                "hags" => {
                    hags = Some(parse(v));
                    continue;
                }
                "card_memory" => {
                    let mut values = v.split('|').map(parse);
                    card_memory = Some(std::array::from_fn(|_| values.next().flatten()));
                    continue;
                }
                _ => continue,
            };
            if done.is_err() {
                left.push((k.clone(), v.clone()));
            }
        }
        let mut why = None;
        if let Some(script) = undo_script(plan.as_ref(), hags, card_memory) {
            let powershell = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
            let ran = super::cmac::elevated(&powershell, &format!("-NoLogo -NoProfile -NonInteractive -Command \"{script}\""), target as HWND);
            let code = match ran {
                Ok(code) => code,
                Err(e) => {
                    why = Some(if e.contains("No was said") { t("launcher.checks.why.declined").to_owned() } else { e });
                    u32::MAX
                }
            };
            if code == u32::MAX || code & (1 | RUN_PAGE_FAILED) != 0 {
                left.extend(kept.iter().filter(|(k, _)| k == "page_file").cloned());
            }
            if code == u32::MAX || code & (1 | RUN_SCHEDULING_FAILED) != 0 {
                left.extend(kept.iter().filter(|(k, _)| k == "hags").cloned());
            }
            if code == u32::MAX || code & (1 | RUN_CARD_MEMORY_FAILED) != 0 {
                left.extend(kept.iter().filter(|(k, _)| k == "card_memory").cloned());
            }
        }
        if let Some(file) = &file {
            let _ = if left.is_empty() { std::fs::remove_file(file) } else { std::fs::write(file, left.iter().map(|(k, v)| format!("{k}\t{v}\r\n")).collect::<String>()) };
        }
        let restart = kept.iter().any(|(k, _)| ["page_file", "hags", "card_memory"].contains(&k.as_str()) && !left.iter().any(|(l, _)| l == k));
        let mut told = said(kept.len(), left.len(), restart, why);
        if left.is_empty() {
            told.text = if restart { t("launcher.checks.undo.done_restart") } else { t("launcher.checks.undo.done") }.to_owned();
        }
        let found = all(&facts(&c, false));
        {
            let mut r = cache();
            r.checks = found;
            r.looked = true;
            r.fixing = false;
            r.said = Some(told);
        }
        refresh(target);
    });
    if started.is_err() {
        cache().fixing = false;
    }
    started.is_ok()
}

/// Takes a value out of the registry (this user's); gone already is fine.
fn delete_value(root: HKEY, key: &str, name: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::RegDeleteKeyValueW;
    let (key, name) = (super::wide(key), super::wide(name));
    // SAFETY: NUL-ended names.
    let done = unsafe { RegDeleteKeyValueW(root, key.as_ptr(), name.as_ptr()) };
    if done == 0 || done == 2 { Ok(()) } else { Err(format!("Windows error {done}")) }
}

/// The power plan in use now.
fn active_plan() -> Option<Guid> {
    let active = system_fn("powrprof.dll", c"PowerGetActiveScheme")?;
    let mut scheme: *mut Guid = std::ptr::null_mut();
    // SAFETY: powrprof's own signature; the id is given back below.
    let read = unsafe { std::mem::transmute::<Loaded, ActiveScheme>(active)(std::ptr::null_mut(), &mut scheme) } == 0;
    if !read || scheme.is_null() {
        return None;
    }
    // SAFETY: Windows gave us the id of the plan in use, freed once.
    let plan = unsafe { *scheme };
    unsafe { windows_sys::Win32::Foundation::LocalFree(scheme.cast()) };
    Some(plan)
}

fn guid_u128(g: &Guid) -> u128 {
    (u128::from(g.data1) << 96) | (u128::from(g.data2) << 80) | (u128::from(g.data3) << 64) | u128::from(u64::from_be_bytes(g.data4))
}

/// Puts the power plan `plan` in use.
fn set_plan(plan: &Guid) -> Result<(), String> {
    let set = system_fn("powrprof.dll", c"PowerSetActiveScheme").ok_or_else(|| "powrprof.dll".to_owned())?;
    // SAFETY: powrprof's own signature, with a plan id Windows gave before.
    let done = unsafe { std::mem::transmute::<Loaded, SetScheme>(set)(std::ptr::null_mut(), plan) };
    if done == 0 { Ok(()) } else { Err(format!("Windows error {done}")) }
}

/// Sample PCs (tests only): for this file's tests and for the pictures of
/// the PC Checks page ([`sample`]), which is drawn from them and never from
/// the PC the tests run on.
#[cfg(test)]
mod samples {
    use super::*;

    /// NVIDIA's PCI vendor id.
    pub(super) const NVIDIA: u32 = 0x10de;

    pub(super) fn version(a: u64, b: u64, c: u64, d: u64) -> u64 {
        (a << 48) | (b << 32) | (c << 16) | d
    }

    /// An NVIDIA RTX PC with all in order: an RTX 4070 beside a processor's
    /// own chip, cmac playing.
    pub(super) fn nvidia_pc() -> Facts {
        Facts {
            maker: Maker::NvidiaRtx,
            cmac: true,
            card: Some((NVIDIA, "NVIDIA GeForce RTX 4070".into(), 12 * GB)),
            adapters: vec![
                Adapter { vendor: 0x8086, name: "Intel(R) UHD Graphics 770".into(), driver: 0, hags: Some((false, false)) },
                Adapter { vendor: NVIDIA, name: "NVIDIA GeForce RTX 4070".into(), driver: version(32, 0, 15, 7216), hags: Some((true, true)) },
            ],
            amd_software: None,
            ram: Some(32 * GB),
            ram_fitted: None,
            // The page file the check asks for since 2026-12-13: a fixed
            // 32 GB (Windows sizing it before).
            paging: Some("C:\\pagefile.sys 32768 32768".into()),
            page_now: Some(32 * GB),
            system_drive: 'C',
            free: vec![('C', 200 * GB)],
            cache_drive: Some('C'),
            running: vec!["explorer.exe".into()],
            hags_setting: None,
            kept_back: [None; 4],
            heap: Some(Some(2048)),
            nv_cache: Some(NvCache::Mb(102_400)),
            nv_dxr: None,
            amd_cache_off: false,
            cache_bytes: Some(26 * GB),
            game: Some(true),
            hard_disk: None,
            game_mode_off: false,
            power: Some(Power { plan: Some("Balanced".into()), ..Power::default() }),
            ram_speed: None,
            shaders: Some(Some((1460, 0, 0, 0))),
        }
    }

    /// An AMD PC with all in order: an RX 9070 XT alone, Mudskipper playing.
    pub(super) fn amd_pc() -> Facts {
        Facts {
            maker: Maker::Amd,
            cmac: false,
            card: Some((AMD, "AMD Radeon RX 9070 XT".into(), 16 * GB)),
            adapters: vec![Adapter { vendor: AMD, name: "AMD Radeon RX 9070 XT".into(), driver: version(32, 0, 23033, 1002), hags: Some((true, false)) }],
            amd_software: Some("26.3.1".into()),
            heap: None,
            nv_cache: None,
            cache_bytes: Some(3 * GB),
            ..nvidia_pc()
        }
    }

    /// The NVIDIA PC with things to look at: an old driver, a small page
    /// file, the shader heap and cache as the driver leaves them, GPU
    /// scheduling off and no card chosen. (Its overlays went with the
    /// overlays check, 2026-12-11.)
    fn nvidia_pc_to_fix() -> Facts {
        let mut f = nvidia_pc();
        // (2026-12-24: 8 GB, as the RTX 4070 of a laptop: offered what Windows keeps back.)
        f.card = Some((NVIDIA, "NVIDIA GeForce RTX 4070".into(), 8 * GB));
        f.adapters[1] = Adapter { driver: version(31, 0, 15, 6636), hags: Some((true, false)), ..f.adapters[1].clone() };
        Facts {
            ram: Some(16 * GB),
            paging: Some("C:\\pagefile.sys 4096 8192".into()),
            heap: Some(None),
            nv_cache: Some(NvCache::Default),
            nv_dxr: None,
            // (2026-12-18: an overlay running and shader files changed.)
            running: vec!["explorer.exe".into(), "rtss.exe".into()],
            shaders: Some(Some((1460, 3, 1, 2))),
            ..f
        }
    }

    /// That PC after "Fix all": what a restart finishes is still told, and
    /// what has no button is still there.
    fn nvidia_pc_fixed() -> Facts {
        Facts {
            // (The fix's fixed size for 16 GB of memory since 2026-12-13.)
            paging: Some("C:\\pagefile.sys 40960 40960".into()),
            heap: Some(Some(2048)),
            hags_setting: Some(2),
            kept_back: [None; 4],
            shaders: Some(Some((1460, 0, 0, 0))),
            ..nvidia_pc_to_fix()
        }
    }

    /// The AMD PC with things to look at: a driver older than FSR 4's, the
    /// shader cache off, Game Mode off, the Power saver plan, slow memory, a
    /// nearly full drive, a remapper running and a lone game executable.
    fn amd_pc_to_fix() -> Facts {
        Facts {
            amd_software: Some("25.2.1".into()),
            amd_cache_off: true,
            game_mode_off: true,
            power: Some(Power { saver: true, plan: Some("Power saver".into()), ..Power::default() }),
            ram_speed: Some((4800, 6000)),
            // Windows sizing the page file with no room to grow it.
            paging: Some("?:\\pagefile.sys".into()),
            free: vec![('C', 12 * GB)],
            running: vec!["ds4windows.exe".into(), "msiafterburner.exe".into()],
            ram: Some(12 * GB),
            game: Some(false),
            hard_disk: None,
            ..amd_pc()
        }
    }

    /// That PC after "Fix all".
    fn amd_pc_fixed() -> Facts {
        Facts { game_mode_off: false, power: Some(Power { plan: Some("Balanced".into()), ..Power::default() }), ..amd_pc_to_fix() }
    }

    /// [`super::sample`]'s report.
    pub(super) fn report(maker: Maker, n: u32) -> Report {
        let amd = maker != Maker::NvidiaRtx;
        // (Any other maker's card: the AMD PC's checks less its driver's.)
        let of = |f: Facts| Report { checks: all(&Facts { maker, ..f }), looked: true, ..Report::default() };
        match n {
            0 => of(if amd { amd_pc() } else { nvidia_pc() }),
            1 => of(if amd { amd_pc_to_fix() } else { nvidia_pc_to_fix() }),
            2 => Report { looking: true, ..Report::default() },
            3 => Report {
                said: Some(said(if amd { 2 } else { 4 }, 0, !amd, None)),
                ..of(if amd { amd_pc_fixed() } else { nvidia_pc_fixed() })
            },
            _ => Report { fixing: true, ..of(if amd { amd_pc_to_fix() } else { nvidia_pc_to_fix() }) },
        }
    }
}

/// What the PC Checks page shows in its pictures (tests only), for a card of
/// `maker`: 0 all in order, 1 with things to look at, 2 the first look still
/// running, 3 after "Fix all", 4 while a fix is made.
#[cfg(test)]
pub(super) fn sample(maker: Maker, n: u32) -> Report {
    samples::report(maker, n)
}

#[cfg(test)]
mod tests {
    use super::samples::{NVIDIA, amd_pc, nvidia_pc, version};
    use super::*;

    fn of(checks: &[Check], id: Id) -> Option<&Check> {
        checks.iter().find(|c| c.id == id)
    }

    /// Vodka's driver version from the driver's own (`nvidia_version`).
    #[test]
    fn nvidias_version_is_read_from_the_drivers() {
        assert_eq!(nvidia_version(version(32, 0, 15, 7216)), (572, 16));
        assert_eq!(nvidia_version(version(31, 0, 15, 6636)), (566, 36));
        assert_eq!(nvidia_version(version(32, 0, 16, 1692)), (616, 92));
        assert_eq!(dotted(version(32, 0, 16, 1692)), "32.0.16.1692");
        assert_eq!(nvidia_driver(version(32, 0, 15, 7216)).unwrap().level, Level::Good);
        let old = nvidia_driver(version(31, 0, 15, 6636)).unwrap();
        assert_eq!((old.level, old.fix), (Level::Recommended, Some(Fix::Open(Page::NvidiaDrivers))));
        assert!(old.found.contains("566.36") && old.found.contains("572.16"), "{}", old.found);
        assert!(nvidia_driver(0).is_none());
    }

    /// An AMD card's driver against what FSR 4 (RX 9000) and Anti-Lag 2 need.
    #[test]
    fn amds_driver_is_checked_for_fsr_4_and_anti_lag_2() {
        assert_eq!(amd_version("25.3.1"), Some(vec![25, 3, 1]));
        assert_eq!(amd_version("25.10.30.02"), Some(vec![25, 10, 30, 2]));
        assert_eq!(amd_version("not a version"), None);
        let series = [rx_series("AMD Radeon RX 9070 XT"), rx_series("AMD Radeon RX 7900 XTX"), rx_series("AMD Radeon(TM) Graphics")];
        assert_eq!(series, [Some(9), Some(7), None]);
        // An RX 9000 card: FSR 4 from 25.3.1.
        let new = amd_driver("AMD Radeon RX 9070 XT", "26.3.1").unwrap();
        assert!(new.level == Level::Good && new.found.contains("FSR 4"), "{new:?}");
        let old = amd_driver("AMD Radeon RX 9070 XT", "25.2.1").unwrap();
        assert_eq!((old.level, old.fix), (Level::Recommended, Some(Fix::Open(Page::AmdDrivers))));
        assert!(old.found.contains("25.3.1"), "{}", old.found);
        // An RX 7000 card: Anti-Lag 2 from 24.6.1, and nothing said of FSR 4.
        let seven = amd_driver("AMD Radeon RX 7900 XTX", "24.12.1").unwrap();
        assert!(seven.level == Level::Good && !seven.found.contains("FSR 4"), "{seven:?}");
        assert_eq!(amd_driver("AMD Radeon RX 7900 XTX", "24.3.1").unwrap().level, Level::Recommended);
        // A package's version: told by its year, or only said.
        assert_eq!(amd_at_least(&[25, 10, 30, 2], FSR4_MIN), Some(true));
        assert_eq!(amd_at_least(&[23, 40, 2, 1], ANTILAG2_MIN), Some(false));
        assert_eq!(amd_at_least(&[24, 30, 31, 8], FSR4_MIN), None);
        let plain = amd_driver("AMD Radeon RX 9070 XT", "24.30.31.08").unwrap();
        assert!(plain.level == Level::Good && plain.fix.is_none() && !plain.found.contains("FSR"), "{plain:?}");
        assert!(amd_driver("AMD Radeon RX 9070 XT", "?").is_none());
    }

    /// Vodka's page file reading (`parse_pagefile`), from the registry's
    /// list; and what is said of it.
    #[test]
    fn the_page_file_is_read_and_told() {
        assert_eq!(paging(""), Paging::None);
        assert_eq!(paging("?:\\pagefile.sys"), Paging::Managed(vec!['?']));
        assert_eq!(paging("d:\\pagefile.sys 0 0"), Paging::Managed(vec!['D']));
        assert_eq!(paging("C:\\pagefile.sys"), Paging::Managed(vec!['C']));
        assert_eq!(paging("C:\\pagefile.sys 4096 8192\0D:\\pagefile.sys 16384 32768\0"), Paging::Custom(20480, 40960));
        let ram = 32 * GB;
        // (Its size now: 4 GB, as Windows starts one it sizes on such a PC.)
        // (In use: its initial size, or Windows' 4 GB where it sizes it; one
        // set larger than in use waits for a restart, 2026-12-18.)
        let told = |s: &str, free: u64| {
            let first = s.split_whitespace().find_map(|n| n.parse::<u64>().ok()).unwrap_or(4096);
            page_file(Some(s), ram, Some((first << 20).max(4 * GB)), 'C', &[('C', free * GB)]).unwrap()
        };
        // The size the fix sets (2026-12-13): 32 GB, so the two make 56 GB on
        // a PC of under 24 GB.
        assert_eq!([8, 16, 24, 32, 64].map(|gb| page_target_mb(gb * GB)), [49152, 40960, 32768, 32768, 32768]);
        assert_eq!(page_target_mb(31_900 << 20), 32768, "the memory Windows reports of 32 GB");
        // Its drive: the one drive it is on, else the system drive.
        assert_eq!([page_drive("d:\\pagefile.sys 0 0", 'C'), page_drive("?:\\pagefile.sys", 'C'), page_drive("", 'C')], ['D', 'C', 'C']);
        assert_eq!(page_drive("C:\\pagefile.sys 1 2\0D:\\pagefile.sys 1 2\0", 'C'), 'C');
        // Windows sizing it (since 2026-12-13): good only once it has grown
        // to the user's 28000 MB; smaller, the fix and the how-to.
        let grown = page_file(Some("?:\\pagefile.sys"), ram, Some(30 * GB), 'C', &[('C', 100 * GB)]).unwrap();
        assert_eq!((grown.level, grown.fix), (Level::Good, None));
        assert!(grown.found.contains("30720 MB"), "{}", grown.found);
        let managed = told("?:\\pagefile.sys", 100);
        assert_eq!((managed.level, managed.fix), (Level::Recommended, Some(Fix::PageFile)));
        assert!(managed.found.contains("4096 MB") && managed.found.contains("sysdm.cpl") && managed.found.contains("32768"), "{}", managed.found);
        let low = told("?:\\pagefile.sys", 10);
        assert_eq!((low.level, low.fix), (Level::Recommended, None), "too little room to grow it (vodka 570d8d6)");
        // Windows sizing it on another drive with room: the fix sets it there.
        let on_d = page_file(Some("D:\\pagefile.sys 0 0"), ram, Some(4 * GB), 'C', &[('C', 5 * GB), ('D', 300 * GB)]).unwrap();
        assert_eq!((on_d.level, on_d.fix), (Level::Recommended, Some(Fix::PageFile)));
        assert!(on_d.found.contains("D:"), "{}", on_d.found);
        // Set by hand: good from 28000 MB from the start; one that starts
        // smaller grows while the game plays; under it, tight from 36 GB
        // with the memory and a problem below.
        let set = told("C:\\pagefile.sys 28000 28000", 100);
        assert_eq!((set.level, set.fix), (Level::Good, None));
        assert!(set.found.contains("28000 MB") && !set.found.contains("sysdm.cpl"), "{}", set.found);
        assert_eq!(told("C:\\pagefile.sys 32768 32768", 100).level, Level::Good);
        let grows = told("C:\\pagefile.sys 4096 32768", 100);
        assert_eq!((grows.level, grows.fix), (Level::Recommended, Some(Fix::PageFile)));
        assert!(grows.found.contains("4096 MB") && grows.found.contains("32768 MB"), "{}", grows.found);
        let tight = told("C:\\pagefile.sys 4096 8192", 100);
        assert_eq!((tight.level, tight.fix), (Level::Recommended, Some(Fix::PageFile)));
        let small = page_file(Some("C:\\pagefile.sys 4096 8192"), 16 * GB, Some(4 * GB), 'C', &[('C', 100 * GB)]).unwrap();
        assert_eq!((small.level, small.fix), (Level::Problem, Some(Fix::PageFile)));
        assert!(small.found.contains("8192 MB") && small.found.contains("24 GB") && small.found.contains("40960"), "{}", small.found);
        // No room on its drive for the fixed size and the caches: no fix,
        // only how to set it by hand.
        let cramped = told("C:\\pagefile.sys 4096 8192", 40);
        assert_eq!((cramped.level, cramped.fix), (Level::Recommended, None));
        assert!(cramped.found.contains("sysdm.cpl"), "{}", cramped.found);
        assert_eq!(told("", 100).level, Level::Problem);
        assert_eq!(told("", 10).fix, None, "no room to make one");
        assert!(page_file(None, ram, None, 'C', &[]).is_none(), "not readable: left out");
    }

    #[test]
    fn gpu_scheduling_is_told_by_what_each_makers_frame_generation_needs() {
        let level = |live, setting, nvidia, dlss_g| scheduling(live, setting, nvidia, dlss_g).map(|c| (c.level, c.fix));
        // On by itself, with nothing in the registry (seen on an RTX 5070 Ti PC).
        assert_eq!(level(Some((true, true)), None, true, true), Some((Level::Good, None)));
        assert_eq!(level(Some((true, false)), None, true, true), Some((Level::Recommended, Some(Fix::Scheduling))));
        assert_eq!(level(Some((true, false)), Some(2), true, true), Some((Level::Recommended, None)), "asked for: a restart");
        assert_eq!(level(Some((false, false)), None, true, true), Some((Level::Recommended, None)), "not offered: no fix");
        // Without the kernel's word the registry's is taken.
        assert_eq!(level(None, Some(2), true, true), Some((Level::Good, None)));
        assert_eq!(level(None, Some(1), true, true), Some((Level::Recommended, Some(Fix::Scheduling))));
        assert_eq!(level(None, None, true, true), None);
        // An RTX 30 card has no DLSS frame generation, GDFG needs none: only told.
        assert_eq!(level(Some((true, false)), None, true, false), Some((Level::Good, None)));
        assert_eq!(level(Some((true, false)), None, false, false), Some((Level::Good, None)));
        assert!(scheduling(Some((true, false)), None, false, false).unwrap().found.contains("GDFG"));
        assert!(scheduling(Some((true, true)), None, true, true).unwrap().found.contains("DLSS"));
    }

    #[test]
    fn the_other_checks_say_what_they_found() {
        assert_eq!(shader_heap(Some(Some(2048))).unwrap().level, Level::Good);
        assert_eq!(shader_heap(Some(None)).unwrap().fix, Some(Fix::ShaderHeap));
        assert!(shader_heap(None).is_none());
        assert_eq!(nvidia_cache(Some(NvCache::Off), None).unwrap().level, Level::Problem);
        assert_eq!(nvidia_cache(Some(NvCache::Default), None).unwrap().level, Level::Recommended);
        assert_eq!(nvidia_cache(Some(NvCache::Mb(5120)), None).unwrap().level, Level::Recommended);
        let kept = nvidia_cache(Some(NvCache::Mb(102_400)), Some(26 * GB)).unwrap();
        assert!(kept.level == Level::Good && kept.found.contains("100") && kept.found.contains("26.0"), "{kept:?}");
        assert_eq!(nvidia_cache(Some(NvCache::Unlimited), None).unwrap().level, Level::Good);
        assert!(nvidia_cache(None, Some(GB)).unwrap().found.starts_with("1.0"));
        assert!(nvidia_cache(None, None).is_none());
        // DXR hidden in the driver's global profile (2026-12-19).
        assert_eq!(dxr(Some(false)).unwrap().level, Level::Problem);
        assert_eq!(dxr(Some(true)).unwrap().level, Level::Good);
        assert!(dxr(None).is_none());
        assert_eq!(of(&all(&Facts { nv_dxr: Some(false), ..nvidia_pc() }), Id::Dxr).unwrap().level, Level::Problem);
        assert!(of(&all(&Facts { nv_dxr: Some(false), ..amd_pc() }), Id::Dxr).is_none());
        assert_eq!(amd_cache(true, Some(GB)).level, Level::Recommended);
        assert!(amd_cache(false, Some(3 * GB)).found.contains("3.0"));
        assert_eq!(amd_cache(false, None).level, Level::Good);
        // (The memory and overlays checks' asserts went with them, 2026-12-11.)
        assert_eq!(disk(Some(('D', 10 * GB))).unwrap().level, Level::Recommended);
        assert_eq!(disk(Some(('D', 2 * GB))).unwrap().level, Level::Problem);
        assert_eq!(disk(Some(('C', 100 * GB))).unwrap().level, Level::Good);
        assert_eq!((game(Some(true), None).unwrap().level, game(Some(false), None).unwrap().level, game(None, None)), (Level::Good, Level::Problem, None));
        // On a hard disk: said, with its drive; a folder that is not whole comes first.
        let slow = game(Some(true), Some('E')).unwrap();
        assert!(slow.level == Level::Recommended && slow.found.contains("E:"), "{}", slow.found);
        assert_eq!(game(Some(false), Some('E')).unwrap().level, Level::Problem);
        assert_eq!((drive_of(r"d:\Games\x.exe"), drive_of(r"\\nas\Games\x.exe"), drive_of("")), (Some('D'), None, None));
        let running = vec!["explorer.exe".to_owned(), "rewasd.exe".to_owned(), "rewasdengine.exe".to_owned(), "rtss.exe".to_owned()];
        let pads = remappers(&running);
        assert_eq!(pads.level, Level::Recommended);
        assert_eq!(pads.found.matches("reWASD").count(), 1, "named once: {}", pads.found);
        assert_eq!(remappers(&[]).level, Level::Good);
        // An overlay running is no remapper (and no check of its own since
        // 2026-12-11).
        assert!(!pads.found.contains("RivaTuner"), "{}", pads.found);
    }

    /// Game Mode, what saves power, and the memory's speed. (Windows' own
    /// version is no longer checked, 2026-12-11.)
    #[test]
    fn windows_own_settings_are_told() {
        // Game Mode is on until one of its values says 0; the newer one goes first.
        assert!(!game_mode_is_off(None, None) && !game_mode_is_off(Some(1), Some(0)));
        assert!(game_mode_is_off(Some(0), None) && game_mode_is_off(None, Some(0)) && game_mode_is_off(Some(0), Some(1)));
        assert_eq!((game_mode(true).level, game_mode(true).fix), (Level::Recommended, Some(Fix::GameMode)));
        assert_eq!(game_mode(false).level, Level::Good);
        // The battery first, then the plan, then Windows 11's power mode.
        let plan = |name: &str| Some(name.to_owned());
        let told = |p: Power| (power(&p).level, power(&p).fix);
        assert_eq!(told(Power { battery: true, saver: true, ..Power::default() }), (Level::Recommended, None));
        assert_eq!(told(Power { saver: true, ..Power::default() }), (Level::Recommended, Some(Fix::PowerPlan)));
        assert_eq!(told(Power { efficiency: true, ..Power::default() }), (Level::Recommended, None));
        assert_eq!(told(Power::default()), (Level::Good, None));
        assert!(power(&Power { plan: plan("High performance"), ..Power::default() }).found.contains("High performance"));
        // The memory's speed is a check only where it runs below its rated one.
        assert!(memory_speed(None).is_none());
        let slow = memory_speed(Some((4800, 6000))).unwrap();
        assert!(slow.level == Level::Recommended && slow.found.contains("4800") && slow.found.contains("6000"), "{slow:?}");
        assert!(!Fix::GameMode.admin() && !Fix::PowerPlan.restart() && Fix::PowerPlan.changes() && Fix::GameMode.notes().is_empty());
    }

    /// Each maker's PC gets its own checks, and none of the other's.
    #[test]
    fn an_nvidia_and_an_amd_pc_each_get_their_own_checks() {
        let nvidia = all(&nvidia_pc());
        assert!(nvidia.iter().all(|c| matches!(c.level, Level::Good | Level::Info) && !c.name.is_empty() && !c.found.is_empty()), "{nvidia:#?}");
        // Thirteen since the card and shader replacement checks came back
        // with vodka's System page (2026-12-18; memory joined the disk's);
        // the overlays are a line of information only while one runs, and
        // the Windows check stays gone, and the GPU choice went (2026-12-18).
        assert_eq!(nvidia.len(), 12, "{nvidia:#?}");
        assert!(nvidia.iter().all(|c| c.name != "Windows"), "{nvidia:#?}");
        assert!(of(&nvidia, Id::Overlays).is_none(), "{nvidia:#?}");
        assert!([Id::Card, Id::Shaders].iter().all(|&id| of(&nvidia, id).is_some()), "{nvidia:#?}");
        assert!(of(&nvidia, Id::Driver).unwrap().name.contains("NVIDIA") && of(&nvidia, Id::ShaderCache).unwrap().name.contains("NVIDIA"));
        let amd = all(&amd_pc());
        assert!(amd.iter().all(|c| matches!(c.level, Level::Good | Level::Info)), "{amd:#?}");
        // No shader heap (NVIDIA's) and no card choice (one chip) on this one.
        assert!(of(&amd, Id::ShaderHeap).is_none(), "{amd:#?}");
        assert!(of(&amd, Id::Driver).unwrap().name.contains("AMD") && of(&amd, Id::ShaderCache).unwrap().name.contains("AMD"));
        assert!(amd.iter().all(|c| !c.found.contains("DLSS") && !c.found.contains("NVIDIA")), "{amd:#?}");
        // Another maker's card has no driver or cache check.
        let other = all(&Facts { maker: Maker::Other, card: Some((0x8086, "Intel(R) Arc(TM) A770 Graphics".into(), 16 * GB)), ..amd_pc() });
        assert!(of(&other, Id::Driver).is_none() && of(&other, Id::ShaderCache).is_none(), "{other:#?}");
        // What is wrong is counted, and only what changes the PC is fixed by
        // "Fix all". (The problem counted is the game's folder now: the card
        // check that gave it went, 2026-12-11.)
        let bad = Facts {
            game: Some(false),
            hard_disk: None,
            adapters: vec![Adapter { vendor: NVIDIA, name: "NVIDIA GeForce RTX 4070".into(), driver: version(31, 0, 15, 6636), hags: Some((true, false)) }],
            paging: Some("C:\\pagefile.sys 4096 8192".into()),
            heap: Some(None),
            ..nvidia_pc()
        };
        let found = all(&bad);
        assert_eq!(counts(&found), (1, 4), "{found:#?}");
        assert_eq!(fixable(&found), [Fix::PageFile, Fix::ShaderHeap, Fix::Scheduling]);
        // No card found: no driver check, and nothing in its place.
        assert!(of(&all(&Facts { card: None, ..nvidia_pc() }), Id::Driver).is_none());
    }

    /// Windows' per-program setting asks for the fast chip, its other
    /// settings kept.
    #[test]
    fn the_gpu_preference_keeps_the_other_settings() {
        assert_eq!(with_high_performance(""), "GpuPreference=2;");
        assert_eq!(with_high_performance("SwapEffectUpgradeEnable=1;GpuPreference=1;"), "SwapEffectUpgradeEnable=1;GpuPreference=2;");
    }

    /// A fix says what it asks of the player, and is asked about first.
    #[test]
    fn a_fix_is_asked_about_before_it_is_made() {
        assert!(Fix::PageFile.admin() && Fix::PageFile.restart() && Fix::PageFile.notes().len() == 2);
        assert!(Fix::ShaderHeap.admin() && !Fix::ShaderHeap.restart() && Fix::ShaderHeap.notes().len() == 1);
        assert!(!Fix::GpuChoice.admin() && Fix::GpuChoice.notes().is_empty() && Fix::GpuChoice.changes());
        assert!(!Fix::Open(Page::AmdDrivers).changes());
        assert_eq!(question(&[Fix::Open(Page::NvidiaDrivers)]), None, "a page opened changes nothing");
        let asked = question(&[Fix::PageFile, Fix::GpuChoice]).unwrap();
        let notes = asked.notes.join(" ");
        assert!(notes.contains("administrator") && notes.contains("restart") && asked.lines.len() == 2, "{asked:?}");
        let plain = question(&[Fix::GpuChoice]).unwrap();
        let notes = plain.notes.join(" ");
        assert!(!notes.contains("administrator") && !notes.contains("restart") && plain.lines.len() == 1, "{plain:?}");
        // One administrator prompt's work: each setting of the PC once. The
        // page file at a fixed size, its first and largest alike (2026-12-13;
        // one PowerShell run with the heap too since 2026-12-17, `reg_adds`
        // taken out).
        let plan = page_plan("?:\\pagefile.sys\0\0", 'C', 32768).unwrap();
        let run = elevated_script(Some(&plan), true, Some((Path::new("C:\\cmac\\cmac.exe"), 2048)), false).unwrap();
        assert!(run.contains("PagingFiles") && run.contains("@('C:\\pagefile.sys 32768 32768')") && run.contains("HwSchMode"), "{run}");
        assert!(run.contains("'C:\\cmac\\cmac.exe' 'nv-profile' '--mb' '2048'") && run.ends_with("exit $r"), "{run}");
        assert!(matches!(paging("C:\\pagefile.sys 32768 32768"), Paging::Custom(first, _) if first >= PAGE_FLOOR_MB), "what it writes is good");
        assert!(said(2, 0, true, None).ok && !said(2, 1, true, None).ok && !said(1, 1, false, Some("x".into())).ok);
    }

    /// 2026-12-17, page file "Fix all" persistence: the launcher's fixed
    /// entry takes its drive's place (and Windows' `?:` one), every other
    /// drive's entry is kept as it was, and a setting that cannot be carried
    /// whole is not rewritten. (The case: C: and D: both set, D: was lost.)
    #[test]
    fn the_page_file_fix_keeps_the_other_drives() {
        let owned = "C:\\pagefile.sys 32768 32768";
        let plan = |s: &str| page_plan(s, 'C', 32768).map(|p| p.wanted);
        assert_eq!(plan("?:\\pagefile.sys\0\0").unwrap(), [owned]);
        assert_eq!(plan("").unwrap(), [owned], "none set: the fixed one alone");
        assert_eq!(plan("C:\\pagefile.sys 4096 8192\0D:\\pagefile.sys 16384 32768\0").unwrap(), [owned, "D:\\pagefile.sys 16384 32768"]);
        assert_eq!(plan("D:\\pagefile.sys 0 0\0c:\\pagefile.sys 1 2\0C:\\pf.sys 0 0\0").unwrap(), ["D:\\pagefile.sys 0 0", owned], "C:'s once, D:'s in its place");
        assert_eq!(plan("D:\\pagefile.sys 1024 2048\0").unwrap(), [owned, "D:\\pagefile.sys 1024 2048"]);
        assert_eq!(page_plan("d:\\pagefile.sys 0 0", 'd', 40960).unwrap().wanted, ["D:\\pagefile.sys 40960 40960"]);
        let before = page_plan("C:\\pagefile.sys 1 2\0D:\\pagefile.sys 3 4\0\0", 'C', 32768).unwrap().before;
        assert_eq!(before, ["C:\\pagefile.sys 1 2", "D:\\pagefile.sys 3 4"], "read as the registry gives it");
        // Not rewritten: a text the command line could not carry, a line
        // break inside an entry, no drive, no size.
        assert!(plan("D:\\page\"file.sys 0 0").is_none() && plan("C:\\pagefile.sys 1 2\nD:\\x 0 0").is_none());
        assert!(page_plan("", '1', 32768).is_none() && page_plan("", 'C', 0).is_none());
    }

    /// 2026-12-17: the administrator's run turns Windows' sizing off only
    /// where it is on, writes and reads back, and puts back both on failure
    /// (Windows' sizing first, as that rewrites `PagingFiles`); its texts are
    /// quoted for PowerShell and it carries no `"` (the command line's).
    #[test]
    fn the_administrators_run_reads_back_and_puts_back() {
        assert_eq!(elevated_script(None, false, None, false), None, "nothing to run: no prompt");
        let plan = page_plan("?:\\pagefile.sys\0D:\\pagefile.sys 0 0\0", 'C', 32768).unwrap();
        let page_only = elevated_script(Some(&plan), false, None, false).unwrap();
        assert!(page_only.contains("$want=[string[]]@('C:\\pagefile.sys 32768 32768','D:\\pagefile.sys 0 0')"), "{page_only}");
        assert!(!page_only.contains("HwSchMode") && !page_only.contains("nv-profile"));
        let run = elevated_script(Some(&plan), true, Some((Path::new("C:\\it's\\cmac.exe"), 1024)), false).unwrap();
        assert!(!run.contains('"') && run.starts_with("$ErrorActionPreference='Stop';$r=0;") && run.ends_with(";exit $r"), "{run}");
        assert!(run.contains("$k='HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management'"), "{run}");
        assert!(run.contains("'C:\\it''s\\cmac.exe'"), "{run}");
        let at = |s: &str| run.find(s).unwrap_or_else(|| panic!("{s} not in {run}"));
        assert!(at("$old=[string[]]$key.GetValue") < at("$touched=$true;") && at("$touched=$true;") < at("New-ItemProperty -LiteralPath $k"), "read before written");
        assert!(at("if($auto -and -not $keep){Set-CimInstance -InputObject $cs -Property @{AutomaticManagedPagefile=$false}}") < at("-Value $want"));
        assert!(at("throw 'PagingFiles read back'") < at("}catch{$r=$r -bor 2;"));
        assert!(at("AutomaticManagedPagefile=$true") < at("-Value $old") && at("-Value $old") < at("throw 'rollback read back'"));
        assert!(PAGE_SCRIPT.contains(&format!("-bor {RUN_PAGE_FAILED};")) && PAGE_SCRIPT.contains(&format!("-bor {RUN_PAGE_ROLLBACK_FAILED}}}")));
        for (open, close) in [('{', '}'), ('(', ')')] {
            assert_eq!(run.matches(open).count(), run.matches(close).count(), "{open}{close} in {run}");
        }
        assert_eq!(run.matches('\'').count() % 2, 0, "{run}");
        // A text that could not be passed whole: nothing runs at all.
        assert_eq!(elevated_script(Some(&plan), true, Some((Path::new("C:\\a\"b\\cmac.exe"), 1024)), false), None);
        assert_eq!(ps_quoted("it\u{2019}s"), Some("'it\u{2019}\u{2019}s'".to_owned()));
        assert_eq!(ps_quoted("a\nb"), None);
        assert_eq!(run_failures(0), Vec::<&str>::new());
        assert_eq!(run_failures(1), ["PowerShell did not run the script"]);
        assert_eq!(run_failures(RUN_PAGE_FAILED | RUN_HEAP_FAILED | 64), ["page file not written (put back)", "shader heap", "other"]);
    }

    /// 2026-12-17: the page file fix is reported from its setting read back,
    /// requested (the setting) told from current (in use now): a changed
    /// setting waits for a restart; one not read back as asked is not made.
    #[test]
    fn the_page_file_fix_is_read_back_before_it_is_told() {
        let owned = || vec!["C:\\pagefile.sys 32768 32768".to_owned()];
        let managed = vec!["?:\\pagefile.sys".to_owned()];
        let in_use = Some(("\\??\\C:\\pagefile.sys\0\0", 32_700));
        assert_eq!(page_outcome(&managed, &owned(), None, in_use), PageOutcome::NotHeld, "not readable");
        assert_eq!(page_outcome(&managed, &owned(), Some("?:\\pagefile.sys\0\0"), in_use), PageOutcome::NotHeld, "put back");
        let extra = "C:\\pagefile.sys 32768 32768\0D:\\pagefile.sys 0 0\0";
        assert_eq!(page_outcome(&managed, &owned(), Some(extra), in_use), PageOutcome::NotHeld);
        assert_eq!(page_outcome(&managed, &owned(), Some("c:\\pagefile.sys 32768 32768\0\0"), in_use), PageOutcome::Pending, "changed: at the restart");
        assert_eq!(page_outcome(&owned(), &owned(), Some("C:\\pagefile.sys 32768 32768\0"), in_use), PageOutcome::Holds);
        assert_eq!(page_outcome(&owned(), &owned(), Some("C:\\pagefile.sys 32768 32768\0"), Some(("\\??\\C:\\pagefile.sys\0", 4096))), PageOutcome::Pending);
        assert_eq!(page_outcome(&owned(), &owned(), Some("C:\\pagefile.sys 32768 32768\0"), Some(("\\??\\D:\\pagefile.sys\0", 32768))), PageOutcome::Pending);
        assert_eq!(page_outcome(&owned(), &owned(), Some("C:\\pagefile.sys 32768 32768\0"), None), PageOutcome::Pending, "in use unknown");
        let with_d = vec!["C:\\pagefile.sys 32768 32768".to_owned(), "D:\\pagefile.sys 0 0".to_owned()];
        let both = Some(("\\??\\C:\\pagefile.sys\0\\??\\D:\\pagefile.sys\0", 40_000));
        assert_eq!(page_outcome(&with_d, &with_d, Some(extra), both), PageOutcome::Pending, "D: Windows' to size: not known to hold");
        assert_eq!(drives_in_use("\\??\\C:\\pagefile.sys\0\\??\\d:\\pagefile.sys\0\\??\\C:\\x.sys\0\0"), ['C', 'D']);
        assert_eq!(multi_text(&[b'C', 0, b':', 0, 0, 0]), "C:\0");
    }

    /// 2026-12-18, "says it changed but does not": a page file set larger
    /// than the one in use is not passed until Windows uses it (a restart),
    /// and what the page says after the fix names the setting read back.
    #[test]
    fn a_page_file_set_but_not_in_use_is_said_so() {
        let set = "C:\\pagefile.sys 40960 40960";
        let pending = page_file(Some(set), 16 * GB, Some(16 * GB), 'C', &[('C', 200 * GB)]).unwrap();
        assert_eq!((pending.level, pending.fix), (Level::Recommended, None));
        assert!(pending.found.contains("40960") && pending.found.contains("16384"), "{}", pending.found);
        let used = page_file(Some(set), 16 * GB, Some(40 * GB), 'C', &[('C', 200 * GB)]).unwrap();
        assert_eq!(used.level, Level::Good);
        let told = page_told(PageOutcome::Pending, Some("C:\\pagefile.sys 40960 40960\0D:\\pagefile.sys 0 0\0"));
        assert!(told.contains("C:\\pagefile.sys 40960 40960, D:\\pagefile.sys 0 0") && !told.contains("launcher."), "{told}");
        assert!(!page_told(PageOutcome::NotHeld, None).contains("launcher."));
    }

    /// Undo (2026-12-18): the first value kept wins, each line says what is
    /// put back, and its run puts Windows' own sizing back where it was.
    #[test]
    fn undo_keeps_the_first_values_and_puts_them_back() {
        let mut kept = kept_in("page_file\t?:\\pagefile.sys\r\nhags\t-\r\n");
        keep_first(&mut kept, "page_file".into(), "C:\\pagefile.sys 1 1".into());
        keep_first(&mut kept, "gpu:C:\\x\\cmac.exe".into(), "-".into());
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].1, "?:\\pagefile.sys");
        let lines = undo_lines(&kept);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| !l.contains("launcher.")) && lines[2].contains("cmac.exe"), "{lines:?}");
        let plan = PagePlan { before: vec!["C:\\pagefile.sys 40960 40960".into()], wanted: vec!["?:\\pagefile.sys".into()] };
        let script = undo_script(Some(&plan), Some(None), None).unwrap();
        assert!(script.contains("$keep=$true") && script.contains("Remove-ItemProperty") && script.ends_with("exit $r"), "{script}");
        assert!(undo_script(None, None, None).is_none());
        let fixed = PagePlan { before: vec![], wanted: vec!["C:\\pagefile.sys 1 1".into()] };
        assert!(!undo_script(Some(&fixed), Some(Some(1)), None).unwrap().contains("$keep=$true"));
    }

    /// 2026-12-24. What Windows keeps back, by the rule and the figures its
    /// finder published, and who is offered less of it.
    #[test]
    fn a_small_card_is_offered_the_memory_windows_keeps_back() {
        const OWN: KeptBack = [None; 4];
        let less = KEPT_BACK.map(|(_, value)| Some(value));
        // (RTX 4050 of 6 GB, RTX 3050 of 4, and a card of 16.)
        for (mb, own, set) in [(5_920, 768, 354), (3_962, 594, 237), (16_048, 768, 384)] {
            assert_eq!((kept_back_mb(mb, OWN), kept_back_mb(mb, less)), (own, set), "{mb}");
        }
        assert_eq!(kept_back_mb(8_192, [Some(0), Some(99), None, Some(1)]), 32, "never more than half, and Windows' own least");
        let offer = card_memory(8 * GB, OWN).unwrap();
        assert_eq!((offer.level, offer.fix), (Level::Info, Some(Fix::CardMemory)));
        assert!(offer.found.contains("768") && offer.found.contains("384") && offer.found.contains('8'), "{}", offer.found);
        let on = card_memory(8 * GB, less).unwrap();
        assert_eq!((on.level, on.fix), (Level::Good, None));
        assert!(card_memory(16 * GB, OWN).is_none() && card_memory(GB / 2, OWN).is_none(), "no need, and no memory of its own");
        // An offer: "Fix all" leaves it, its own button asks first and it can be undone.
        assert!(fixable(&[offer]).is_empty());
        let asked = question(&[Fix::CardMemory]).unwrap();
        assert!(asked.lines.len() == 1 && asked.notes.len() == 3, "{asked:?}");
    }

    #[test]
    fn the_memory_kept_back_is_set_and_put_back_value_by_value() {
        let run = elevated_script(None, false, None, true).unwrap();
        assert!(!run.contains('"') && run.contains("MemoryManager") && run.ends_with("exit $r"), "{run}");
        for (name, value) in KEPT_BACK {
            assert!(run.contains(&format!("-Name {name} -PropertyType DWord -Value {value} -Force")), "{name}: {run}");
        }
        // Its key made again would lose what else is in it.
        assert!(run.contains("if(-not(Test-Path") && !run.contains("New-Item -Path 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers\\MemoryManager' -Force"), "{run}");
        let back = undo_script(None, None, Some([None, Some(7), None, None])).unwrap();
        assert_eq!((back.matches("Remove-ItemProperty").count(), back.matches("-Value 7 ").count()), (3, 1), "{back}");
        assert_eq!(run_failures(RUN_CARD_MEMORY_FAILED), ["graphics memory kept back"]);
        assert_eq!(undo_lines(&[("card_memory".into(), "-|-|-|-".into())]).len(), 1);
    }

    /// The checks vodka 0.7.7's System page has (2026-12-18): the card, the
    /// overlays, the shaders, memory with the disk.
    #[test]
    fn the_card_overlays_shaders_and_memory_are_checked() {
        assert_eq!(card(Maker::Other, "Intel Arc A770", 16 * GB).level, Level::Recommended);
        assert_eq!(overlays(&["rtss.exe".into()]).map(|k| k.level), Some(Level::Info));
        assert!(overlays(&[]).is_none());
        assert_eq!((shaders(Some((10, 1, 0, 0))).level, shaders(Some((10, 1, 0, 0))).fix), (Level::Problem, Some(Fix::Shaders)));
        assert_eq!(shaders(None).level, Level::Info);
        let low = with_memory(disk(Some(('C', 100 * GB))).unwrap(), Some(8 * GB), None);
        assert_eq!(low.level, Level::Recommended);
        assert!(!Fix::Shaders.admin() && !Fix::Shaders.restart());
    }

    /// 2026-12-22. The memory shown is what is fitted: a PC's 32 GB stood
    /// on Home, in "Your PC" and in this check as 31, the part Windows can
    /// use to the nearest.
    #[test]
    fn the_memory_shown_is_what_is_fitted() {
        // The PC it was seen on: 33,346,146,304 bytes usable of 32 GB fitted.
        const USABLE: u64 = 33_346_146_304;
        assert_eq!((USABLE + GB / 2) / GB, 31, "what was shown");
        assert_eq!(memory_gb(USABLE, Some(32 << 20)), 32);
        // A 16 GB laptop whose own graphics keep 2 GB.
        assert_eq!(memory_gb(14 * GB, Some(16 << 20)), 16);
        // The firmware does not say, or says less than Windows uses: as before.
        assert_eq!(memory_gb(USABLE, None), 31);
        assert_eq!(memory_gb(64 * GB, Some(32 << 20)), 64);
        // The check's own words: what is fitted where there is enough, and
        // what Windows can use where it asks for more.
        let row = |ram: u64, fitted_kb: Option<u64>| with_memory(disk(Some(('C', 100 * GB))).unwrap(), Some(ram), fitted_kb);
        assert!(row(USABLE, Some(32 << 20)).found.starts_with(&tf("launcher.checks.memory.ok", &[&32])), "{}", row(USABLE, Some(32 << 20)).found);
        assert!(row(USABLE, None).found.starts_with(&tf("launcher.checks.memory.ok", &[&31])));
        let low = row(14 * GB, Some(16 << 20));
        assert!(low.found.starts_with(&tf("launcher.checks.memory.low", &[&14])), "{}", low.found);
        assert_eq!(low.level, Level::Recommended);
    }

    /// Every text of the checks is in the English catalog (a missing one
    /// would show its key).
    #[test]
    fn every_text_is_in_the_catalog() {
        let mut shown: Vec<String> = [nvidia_pc(), amd_pc()].iter().flat_map(all).flat_map(|c| [c.name, c.found]).collect();
        shown.extend([Level::Good, Level::Info, Level::Recommended, Level::Problem].map(|l| l.word().to_owned()));
        let fixes = [Fix::PageFile, Fix::Scheduling, Fix::ShaderHeap, Fix::GpuChoice, Fix::GameMode, Fix::PowerPlan, Fix::Shaders, Fix::CardMemory];
        // (Windows Update's page went with the Windows check, 2026-12-11.)
        for fix in fixes.into_iter().chain([Fix::Open(Page::AmdDrivers)]) {
            shown.push(fix.label().to_owned());
            shown.extend(fix.notes().into_iter().map(str::to_owned));
        }
        let asked = question(&[Fix::PageFile, Fix::Scheduling, Fix::GpuChoice, Fix::GameMode, Fix::PowerPlan]).unwrap();
        shown.extend(asked.lines.into_iter().chain(asked.notes.into_iter().map(str::to_owned)));
        shown.extend([said(1, 0, true, None), said(1, 0, false, None), said(2, 1, false, None), said(1, 1, false, None)].map(|s| s.text));
        assert!(shown.iter().all(|s| !s.contains("launcher.checks.")), "{shown:#?}");
    }

    /// The page numbers its buttons by a fix's place in `Fix::ALL`, and its
    /// pictures are drawn from the samples.
    #[test]
    fn every_fix_has_its_place_and_the_samples_show_each_state() {
        for (n, fix) in Fix::ALL.into_iter().enumerate() {
            assert_eq!(fix.index(), n, "{fix:?}");
        }
        for maker in [Maker::NvidiaRtx, Maker::Amd] {
            let good = sample(maker, 0);
            assert!(good.looked && counts(&good.checks) == (0, 0) && fixable(&good.checks).is_empty(), "{maker:?}");
            let bad = sample(maker, 1);
            let (problems, recommended) = counts(&bad.checks);
            assert!(problems >= 1 && recommended >= 4 && fixable(&bad.checks).len() >= 2, "{maker:?}: {:#?}", bad.checks);
            assert!(sample(maker, 2).looking && !sample(maker, 2).looked);
            let fixed = sample(maker, 3);
            assert!(fixed.said.is_some_and(|s| s.ok) && fixable(&fixed.checks).is_empty(), "{maker:?}: {:#?}", fixed.checks);
            assert!(sample(maker, 4).fixing);
        }
    }

    /// Every text key written in this file and in the page's is in each of
    /// the nine catalogs.
    #[test]
    fn every_key_is_in_every_catalog() {
        use mudskipper_core::i18n;
        let plain = |s: &str| s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_');
        // (Since 2026-12-18 also the components' and the lower-end card's.)
        let keys: std::collections::BTreeSet<&str> = [include_str!("pcchecks.rs"), include_str!("window/page_checks.rs"), include_str!("addons.rs"), include_str!("recommend.rs")]
            .into_iter()
            .flat_map(|source| source.split('"'))
            .filter(|s| ["launcher.checks.", "launcher.parts.", "launcher.lowend.", "launcher.recommend."].iter().any(|p| s.starts_with(p)) && !s.ends_with('.') && plain(s))
            .collect();
        // (Over 100: the four checks taken out on 2026-12-11 took 17 keys.)
        assert!(keys.len() > 100 && keys.contains("launcher.checks.page.sub"), "{}", keys.len());
        for (tag, _) in i18n::languages() {
            let messages = i18n::messages(tag).unwrap();
            for key in &keys {
                assert!(messages.iter().any(|(k, _)| k == key), "{tag} has no {key}");
            }
        }
    }

    /// A look runs on its own thread, fills the summary and is not made
    /// twice; "again" and another engine make one more. (This PC's own
    /// checks: they only read.)
    #[test]
    fn a_look_fills_the_summary_once() {
        let wait = || {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while report().looking && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            report()
        };
        // An AMD card on Mudskipper's engine: the engine's program is this one.
        let c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(!summary().known && !report().looked, "nothing before the first look");
        look(std::ptr::null_mut(), &c, false);
        let first = wait();
        assert!(first.looked && !first.looking && !first.checks.is_empty(), "{first:#?}");
        let s = summary();
        assert!(s.known && (s.problems, s.recommended) == counts(&first.checks));
        // Asked again without "again": nothing runs.
        look(std::ptr::null_mut(), &c, false);
        assert!(!report().looking);
        look(std::ptr::null_mut(), &c, true);
        assert!(report().looking || report().looked);
        wait();
        // Another card's maker (another engine): one more look, unasked.
        look(std::ptr::null_mut(), &Choices { maker: Maker::Other, extra: "MUD_ENGINE=mudskipper".into(), ..c.clone() }, false);
        assert!(wait().looked);
        // Switched off: known, with nothing to fix and nothing looked at.
        look(std::ptr::null_mut(), &Choices { extra: "MUD_PC_CHECKS=0".into(), ..c }, false);
        let off = report();
        assert!(off.off && off.checks.is_empty() && summary().known && summary().attention() == 0);
    }

    /// This PC's checks in words, for a look by eye: `cargo test -p mudskipper
    /// this_pcs_checks_in_words -- --ignored --nocapture`, without
    /// `MUD_D3D12_ADAPTER` set so the card is found. Only reads.
    #[test]
    #[ignore = "prints this PC's own checks; run by hand"]
    fn this_pcs_checks_in_words() {
        let c = Choices { maker: Maker::of_this_pc(), ..Choices::default() };
        let f = facts(&c, false);
        println!("{f:#?}");
        for k in all(&f) {
            println!("{:?} [{}] {}: {} {:?}", k.id, k.level.word(), k.name, k.found, k.fix);
        }
    }

    /// This PC's own readings hold together (they only read).
    #[test]
    fn this_pcs_readings_hold_together() {
        let found = adapters();
        assert!(found.iter().all(|a| a.vendor != 0 && a.vendor != 0x1414), "{found:?}");
        if let Some(nv) = found.iter().find(|a| a.vendor == NVIDIA) {
            assert!(nvidia_version(nv.driver).0 >= 300, "{found:?}");
        }
        assert!(running().iter().any(|p| p.ends_with(".exe")));
        assert!(free_bytes('C').is_none_or(|b| b > 0));
        // (Read for their own sake: they must come back, whatever they say.)
        let _ = nvidia_cache_setting();
        assert!(power_now().is_some(), "Windows says whether the PC is plugged in");
    }
}
