//! The launcher: what `mudskipper.exe` shows when it is started without
//! arguments (from Explorer, next to the game). It chooses what a run gets
//! ([`choices`]), translates shaders and warms pipelines, and starts the game;
//! each of these is this same executable with the arguments
//! `scripts/play.ps1` gives it.

/// The saves, backed up before every Play (2026-12-10).
mod backup;
mod choices;
mod comfort;
/// The compile-before-play question (the master plan's S2.2, 2026-12-06).
mod compile;
/// One countdown for everything Play does before the game (2026-12-19). Its
/// time left is no longer shown (the owner: "if you cannot get the timer to work
/// right, remove it"); it still learns each kind of work's cost for the log.
#[cfg_attr(not(test), allow(dead_code))]
mod countdown;
// 2026-12-17. Ready Check opens the local installer for optional components.
mod addons;
mod components;
/// The Console page's lines (2026-12-10, the launcher rework).
mod console;
/// A failed run's likely cause in plain words, from its exit code and the
/// engine's crash log (2026-12-10, from vodka's launcher).
mod crash;
/// "Copy diagnostics" and the last failure kept (2026-12-22, from vodka
/// v0.9.0).
mod diagnostics;
mod doctor;
/// What a page tells the side bar and the bottom bar (2026-12-10, the
/// launcher rework).
mod health;
mod cmac;
// What this PC kept under the NVIDIA engine's old name, moved to the CMAC Engine's once (2026-12-12).
mod legacy;
/// The card memory plan: what the game should take on this PC (2026-12-06).
mod memory;
/// LARP More Better's graphics presets and its one-click Beer RR (2026-12-22).
mod more_better;
/// The PC Checks page's checks of this PC (2026-12-10, the launcher rework).
mod pcchecks;
// 2026-12-17. Optional local Discord presence only while Play is active.
mod presence;
/// Why a graphics profile was not imported, field by field (2026-12-22, from
/// vodka v0.9.0).
mod profile_check;
/// The PC Checks page's recommended settings for lower-end PCs, cmac's own
/// proposal, applied only on the player's word (2026-12-11).
mod recommend;
/// Names, folders, mail and network addresses taken out of what is copied
/// (2026-12-22, from vodka v0.9.0).
mod redact;
/// The Runtimes page's list of what each engine and card needs (2026-12-10,
/// the launcher rework).
mod runtimes;
/// The game's music for the fish's glow, from Windows' per-app meters
/// (2026-12-12).
mod music;
/// The Benchmark page's runs and results (2026-12-22, after vodka v0.9.0).
mod benchmark;
mod outputs;
/// The saves the next Play starts with: a fresh game or an imported save
/// (2026-12-12, the to-do list).
mod saves;
/// The settings files, read and written so that a damaged or a held one is
/// not lost (2026-12-22, from vodka v0.9.0).
mod settings_file;
/// "Add to Steam": this launcher in the player's Steam library as a
/// non-Steam game (2026-12-22, after LARP More Better v0.8.1).
mod steam;
/// Stop while the game runs: it is asked to close and saves first, ended by
/// force only where it does not (2026-12-22, from vodka v0.9.0).
mod stop;
/// The launcher's own updates from GitHub Releases, asked first (2026-12-10,
/// from vodka's launcher).
mod update;
mod window;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write as _};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::{Context, Result};
use mudskipper_core::names;
use choices::Choices;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
#[cfg(test)]
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess, INFINITE,
    PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};

/// The game's executable as the launcher's texts say it. Its file name is
/// read from the package's manifest ([`manifest_executable`]), never
/// written here: the repository names no game file (the user, 2026-12-06).
const TITLE: &str = "the game's executable";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CANCELLED_CODE: u32 = 0xC000_013A;
static BUSY: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);
/// The last start's click (milliseconds since 1970) and the jobs it has run
/// so far with their seconds, given to each job as `MUD_LAUNCH_AT_MS` and
/// `MUD_LAUNCH_STEPS`: the game says its launch times from the click in one
/// line (`mudskipper_gpu::launch`; the loading review, 2026-12-12).
static LAUNCH: Mutex<(u64, String)> = Mutex::new((0, String::new()));

/// [`LAUNCH`]'s two variables put in a job's `env`.
fn launch_env(env: &mut BTreeMap<String, (String, String)>) {
    let (at, steps) = LAUNCH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if at == 0 {
        return;
    }
    for (name, value) in [("MUD_LAUNCH_AT_MS", at.to_string()), ("MUD_LAUNCH_STEPS", steps)] {
        env.insert(name.to_owned(), (name.to_owned(), value));
    }
}

/// A job's part of `MUD_LAUNCH_STEPS`: its short name and seconds.
fn launch_step(steps: &mut String, job: Job, folded: bool, secs: f64) {
    let name = match job {
        Job::Shaders if folded => "shaders and warm",
        Job::Shaders => "shaders",
        Job::Warm => "warm",
        Job::WarmAll => "warm-all",
        Job::Play | Job::PackSave | Job::PackUse => return,
    };
    if !steps.is_empty() {
        steps.push_str(", ");
    }
    steps.push_str(&format!("{name} {secs:.1} s"));
}

/// `MUD_WARM_FOLD` (on unset, `0`: off; the loading review, 2026-12-12):
/// where a start's Translate is followed by Warm (used), the warm runs in the
/// Translate process after it (`shaders --then-warm-used`): one process
/// start and one host device instead of two (some 0.65 s: 0.19 s to start
/// the program, 0.45 s for the device, in run-2026-12-12_00-37-08), the same
/// steps in the same order with the same settings (`job_env` is the same for
/// both). Not on the CMAC Engine, whose Warm is its own. (Mud's change;
/// `larp::chosen` became `cmac::chosen` with the engine's rename, merged
/// 2026-12-12.)
fn warm_fold(c: &Choices) -> bool {
    let asked = c.settings(false).get("MUD_WARM_FOLD").cloned().or_else(|| std::env::var("MUD_WARM_FOLD").ok());
    asked.is_none_or(|v| v.trim() != "0") && !cmac::chosen(c)
}

/// Whether `jobs` has Translate with Warm (used) right after it, the pair
/// [`warm_fold`] runs as one.
fn foldable(jobs: &[Job]) -> bool {
    jobs.windows(2).any(|w| w == [Job::Shaders, Job::Warm])
}

/// The job and step a `line` of job `job` (step `step`) is shown as: a warm's
/// progress in a Translate process that warms after it (`then_warm`,
/// [`warm_fold`]) is the Warm (used) step's, the next.
fn shown_as(job: Job, step: usize, then_warm: bool, line: &str) -> (Job, usize) {
    if then_warm && job == Job::Shaders && line.starts_with("PROGRESS warm ") {
        (Job::Warm, step + 1)
    } else {
        (job, step)
    }
}
static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
static ACTIVE_JOB: Mutex<Option<usize>> = Mutex::new(None);
/// Play now (the compile-before-play question, `compile`; 2026-12-06): the
/// pipelines are not compiled before this start. Set by the question's Play
/// now (cmac: its preload passes are left out) and by PLAY NOW while they
/// are compiled (the compile is ended and the game starts); cleared when the
/// jobs are over.
static PLAY_NOW: AtomicBool = AtomicBool::new(false);
/// Whether PLAY NOW may end the compile now: always for Mudskipper's; for
/// cmac's passes only while the pipelines left fit in this PC's memory in
/// the game's own process (`cmac::fits_in_play`).
static PLAY_NOW_FITS: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CacheCounts {
    shaders_fresh: bool,
    shaders_any: bool,
    shaders_count: usize,
    used_total: usize,
    used_missing: usize,
    known_total: usize,
    known_missing: usize,
    /// The graphics driver's cache was lost since the last warm, with
    /// `MUD_DRIVER_CACHE_CHECK=1` (the master plan's S1.3b, 2026-12-06):
    /// every pipeline is to make again, which the launcher says.
    driver_cache_lost: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheHealth {
    Checking,
    Cold,
    NeedsWork(CacheCounts),
    Warm(CacheCounts),
}

impl CacheHealth {
    fn from_counts(c: CacheCounts) -> Self {
        if !c.shaders_any && c.used_total == 0 && c.known_total == 0 {
            Self::Cold
        } else if !c.shaders_fresh || c.used_missing > 0 {
            Self::NeedsWork(c)
        } else {
            Self::Warm(c)
        }
    }

    fn needs_shaders(self) -> bool {
        match self {
            Self::Cold => true,
            Self::NeedsWork(c) => !c.shaders_fresh,
            Self::Checking | Self::Warm(_) => false,
        }
    }

    fn needs_warm(self) -> bool {
        match self {
            Self::NeedsWork(c) => c.used_missing > 0,
            Self::Checking | Self::Cold | Self::Warm(_) => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Progress {
    step: usize,
    steps: usize,
    title: String,
    done: usize,
    total: usize,
    detail: String,
}

fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let left = s.len() - i;
        if i > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_elapsed(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn parse_cache_status(line: &str) -> Option<CacheHealth> {
    let rest = line.strip_prefix("CACHE_STATUS ")?;
    let mut c = CacheCounts::default();
    for pair in rest.split_whitespace() {
        let Some((k, v)) = pair.split_once('=') else { continue };
        match k {
            "shaders_fresh" => c.shaders_fresh = v == "1",
            "shaders_any" => c.shaders_any = v == "1",
            "shaders_count" => c.shaders_count = v.parse().unwrap_or(0),
            "used_total" => c.used_total = v.parse().unwrap_or(0),
            "used_missing" => c.used_missing = v.parse().unwrap_or(0),
            "known_total" => c.known_total = v.parse().unwrap_or(0),
            "known_missing" => c.known_missing = v.parse().unwrap_or(0),
            "driver_cache_lost" => c.driver_cache_lost = v == "1",
            _ => {}
        }
    }
    Some(CacheHealth::from_counts(c))
}

fn parse_progress(line: &str, job: Job, step: usize, steps: usize) -> Option<Progress> {
    let parts: Vec<&str> = line.strip_prefix("PROGRESS ")?.split_whitespace().collect();
    match parts.as_slice() {
        ["shaders", files_done, files_total, shaders_done, elapsed] => {
            let files_done: usize = files_done.parse().ok()?;
            let files_total: usize = files_total.parse().ok()?;
            let shaders_done: usize = shaders_done.parse().ok()?;
            let elapsed: u64 = elapsed.parse().ok()?;
            let detail = if files_total == 0 {
                mudskipper_core::i18n::text("launcher.progress.scanning").to_owned()
            } else {
                mudskipper_core::i18n::format(
                    "launcher.progress.shaders",
                    &[&fmt_num(shaders_done), &fmt_num(files_done), &fmt_num(files_total), &fmt_elapsed(elapsed)],
                )
            };
            Some(Progress {
                step,
                steps,
                title: job.title().to_owned(),
                done: files_done,
                total: files_total,
                detail,
            })
        }
        ["warm", done, total, cached, compiled, elapsed] => {
            let done: usize = done.parse().ok()?;
            let total: usize = total.parse().ok()?;
            let cached: usize = cached.parse().ok()?;
            let compiled: usize = compiled.parse().ok()?;
            let elapsed: u64 = elapsed.parse().ok()?;
            let detail = if total == 0 {
                mudskipper_core::i18n::text("launcher.progress.up_to_date").to_owned()
            } else {
                mudskipper_core::i18n::format(
                    "launcher.progress.warm",
                    &[&fmt_num(done), &fmt_num(total), &fmt_num(cached), &fmt_num(compiled), &fmt_elapsed(elapsed)],
                )
            };
            Some(Progress {
                step,
                steps,
                title: job.title().to_owned(),
                done,
                total,
                detail,
            })
        }
        _ => None,
    }
}

/// Terminates the active headless build/warm job tree (if any). A game that
/// runs already is asked to close instead, never ended at once ([`stop`],
/// 2026-12-22): a Cancel in the moment it was being started reaches it so.
fn cancel() {
    CANCELLED.store(true, Ordering::Release);
    stop::request();
    if let Ok(guard) = ACTIVE_JOB.lock()
        && let Some(raw) = *guard
    {
        // SAFETY: valid Job Object handle owned while the child runs.
        unsafe { TerminateJobObject(raw as HANDLE, CANCELLED_CODE) };
    }
}

/// PLAY NOW while the pipelines are compiled before play (2026-12-06, the
/// plan's S2.2): the translation or warm under way is ended (its process
/// tree, as [`cancel`] ends it) and the jobs go on to the game
/// ([`PLAY_NOW`]); cmac's preload passes see the flag themselves. False,
/// nothing done, where the pipelines left would not fit in memory.
fn play_now() -> bool {
    if !PLAY_NOW_FITS.load(Ordering::Acquire) {
        return false;
    }
    PLAY_NOW.store(true, Ordering::Release);
    if let Ok(guard) = ACTIVE_JOB.lock()
        && let Some(raw) = *guard
    {
        // SAFETY: valid Job Object handle owned while the child runs.
        unsafe { TerminateJobObject(raw as HANDLE, CANCELLED_CODE) };
    }
    true
}

/// The compile-before-play question for a start with `c` (`compile`), or
/// `None` where there are too few pipelines to ask about. Cmac's count is
/// its list against its blobs on disk (`cmac::to_compile`); Mudskipper's the
/// known pipelines no warm has made (`cache`, checked now if it is still
/// being checked; none known on a first start).
fn compile_question(c: &Choices, cache: CacheHealth) -> Option<compile::Question> {
    let home = home().ok()?;
    // (`cmac::find` since 2026-12-11: CMAC for AMD's `find_for` went with it.)
    if cmac::chosen(c)
        && let Ok(engine) = cmac::find(&here())
    {
        let missing = cmac::to_compile(&engine, c, &home);
        let no_play_now = cmac::no_play_now(&engine, missing);
        return compile::Question::new(compile::Engine::Cmac, missing, &home, no_play_now);
    }
    let cache = if cache == CacheHealth::Checking { probe_cache_sync(c).unwrap_or(CacheHealth::Cold) } else { cache };
    let missing = match cache {
        CacheHealth::NeedsWork(counts) | CacheHealth::Warm(counts) => counts.known_missing as u64,
        CacheHealth::Checking | CacheHealth::Cold => 0,
    };
    compile::Question::new(compile::Engine::Mudskipper, missing, &home, None)
}

/// The `PROGRESS warm` line's pipelines done and seconds, for the compile
/// rate ([`compile::note`]).
fn warm_done(line: &str) -> Option<(u64, f64)> {
    let parts: Vec<&str> = line.strip_prefix("PROGRESS warm ")?.split_whitespace().collect();
    let [done, _total, _cached, _compiled, elapsed] = parts.as_slice() else { return None };
    Some((done.parse().ok()?, elapsed.parse().ok()?))
}

/// Checks shader & pipeline cache freshness asynchronously for `c`'s settings.
fn probe_cache(window: HWND, c: Choices) {
    let seq = PROBE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let target = window as usize;
    std::thread::spawn(move || {
        let health = probe_cache_sync(&c).unwrap_or(CacheHealth::Cold);
        if PROBE_SEQ.load(Ordering::Acquire) == seq {
            window::cache_updated(target as HWND, health);
        }
    });
}

fn probe_cache_sync(c: &Choices) -> Result<CacheHealth> {
    let here = here();
    // NVIDIA's engine (cmac): its own cache, not Mudskipper's, which it never
    // reads (2026-12-08, the user's "cache is cold" with cmac's full;
    // `cmac::cache_health`).
    if cmac::chosen(c)
        && let Ok(engine) = cmac::find(&here)
    {
        return Ok(cmac::cache_health(&engine, c, &home()?));
    }
    let dir = Path::new(&c.exe).parent().filter(|p| p.is_dir()).unwrap_or(&here);
    let home = home()?;
    let env = job_env(Job::Warm, c, dir, &home, &here, 0)?;
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(&exe);
    cmd.args(["warm", "--check"]);
    cmd.env_clear();
    for (k, v) in env.values() {
        cmd.env(k, v);
    }
    if !here.as_os_str().is_empty() {
        cmd.current_dir(&here);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let output = cmd.output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(parse_cache_status)
        .context("no CACHE_STATUS line")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Shaders,
    Warm,
    WarmAll,
    /// The cache saved into one file, or such a file read into it (2026-12-22,
    /// `cmac::cachepack`).
    PackSave,
    PackUse,
    Play,
}

impl Job {
    /// The job's name in the display language (the window's).
    fn title(self) -> &'static str {
        use mudskipper_core::i18n::text as t;
        match self {
            Job::Shaders => t("launcher.job.shaders"),
            Job::Warm => t("launcher.job.warm"),
            Job::WarmAll => t("launcher.job.warm_all"),
            Job::PackSave => t("launcher.job.pack_save"),
            Job::PackUse => t("launcher.job.pack_use"),
            Job::Play => t("launcher.job.play"),
        }
    }

    /// The job's name in English (the log and `launcher-output.txt`).
    fn name(self) -> &'static str {
        match self {
            Job::Shaders => "Translating shaders",
            Job::Warm => "Warming the pipelines you have used",
            Job::WarmAll => "Warming every known pipeline",
            Job::PackSave => "Saving the cache pack",
            Job::PackUse => "Reading the cache pack",
            Job::Play => "The game",
        }
    }

    /// The job's word in its output file's name, `run-<date>_<time>-<word>.txt`
    /// (2026-12-12, `start_output`).
    fn file_word(self) -> &'static str {
        match self {
            Job::Shaders => "translate",
            Job::Warm => "warm",
            Job::WarmAll => "warm-all",
            Job::PackSave => "pack-save",
            Job::PackUse => "pack-use",
            Job::Play => "play",
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            Job::Shaders => &["shaders"],
            Job::Warm => &["warm", "--used"],
            Job::WarmAll => &["warm"],
            // (cmac's alone, never a job of this program: `one`.)
            Job::PackSave | Job::PackUse => &[],
            Job::Play => &["run"],
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The folder settings and logs are kept in (`%LOCALAPPDATA%\mudskipper`).
fn home() -> Result<PathBuf> {
    mudskipper_core::config::user_dir().context("no LOCALAPPDATA")
}

/// The folder this executable is in.
fn here() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn read(name: &str) -> String {
    if let Some((store, ns)) = stored_as(name) {
        let old: Vec<PathBuf> = home().ok().map(|h| h.join(name)).into_iter().collect();
        return store.read_or_take(ns, &old);
    }
    let Ok(home) = home() else { return String::new() };
    // (Kept as `.bak` where it is damaged, waited for where it is held open:
    // 2026-12-22, [`settings_file`].)
    let found = settings_file::read(&home.join(name));
    if let Some(said) = &found.said {
        say_once(said);
    }
    found.text
}

/// `text` as a warning in the log and on the Console page, once for each
/// start of the launcher: a settings file is read many times.
fn say_once(text: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|t| t == text) {
        said.push(text.to_owned());
        tracing::warn!("{text}");
        console::note(console::Level::Warning, text);
    }
}

/// With `MUD_SETTINGS_STORE=1` (plan UI-2, 2026-12-07; off by default until
/// both engines have run with it) the launcher's two files are parts of the
/// one settings store: `launcher.txt` its `[shared]` part, `overlay.txt` its
/// `[mudskipper]` part, each taken in once and renamed `.old`.
fn stored_as(name: &str) -> Option<(mudskipper_menu::store::Store, &'static str)> {
    use mudskipper_menu::store;
    if !store::asked("MUD_SETTINGS_STORE") {
        return None;
    }
    let ns = match name {
        "launcher.txt" => store::SHARED,
        "overlay.txt" => store::MUDSKIPPER,
        _ => return None,
    };
    Some((store::Store::in_user_dir()?, ns))
}

/// Writes one of the launcher's files, or its part of the store
/// ([`stored_as`]; 2026-12-07, plan UI-2).
fn write_kept(home: &Path, name: &str, text: &str) -> Result<()> {
    match stored_as(name) {
        Some((store, ns)) => store.write(ns, text)?,
        None => settings_file::write(&home.join(name), text).with_context(|| format!("{name} could not be written"))?,
    }
    Ok(())
}

/// The folder of AMD's DLLs: one named in the environment, a `fidelityfx`
/// folder next to us, or our own copies (MIT licence, as in
/// `bin/fidelityfx-2.4.0`), so that the executable alone is enough.
///
/// Our copies ride in a compressed pack since 2026-12-08 (`build.rs`'s
/// `fsr_pack`; the user asked for a much smaller exe), unpacked once into
/// `home\fidelityfx-files\<hash>` like cmac's and DLSS's. They were four
/// uncompressed `include_bytes!` (83 MB) written to `home\fidelityfx-2.4.0`
/// and compared byte by byte on every start; that old folder is cleared.
fn fidelityfx(home: &Path) -> Result<PathBuf> {
    const UPSCALER: &str = "amd_fidelityfx_upscaler_dx12.dll";
    if let Some(named) = std::env::var_os("MUD_FIDELITYFX_DIR").filter(|v| !v.is_empty()) {
        return Ok(named.into());
    }
    let beside = here().join("fidelityfx");
    if beside.join(UPSCALER).is_file() {
        return Ok(beside);
    }
    let own = cmac::pack::fsr_unpacked(home)?.context("this launcher was built without AMD's FidelityFX files")?;
    // An older launcher's copies; left where a running game still holds them.
    let _ = std::fs::remove_dir_all(home.join("fidelityfx-2.4.0"));
    Ok(own)
}

/// Copies NVIDIA's Streamline files from the folder of `interposer`
/// (`sl.interposer.dll`, picked in the launcher) into `to`, the `dlss` folder
/// beside this program (`mudskipper_hle::modules::dlss::folder`): the four
/// DLSS Super Resolution needs, the frame generation and pacing ones where
/// they are there too, and NVIDIA's licence texts. Nothing is downloaded.
/// How many files were copied, and where to (none where `to` is the folder
/// picked).
pub(super) fn copy_dlss_files(interposer: &Path, to: &Path) -> Result<(usize, PathBuf)> {
    use mudskipper_hle::modules::dlss;
    const MORE: [&str; 4] = ["sl.dlss_g.dll", "nvngx_dlssg.dll", "sl.pcl.dll", "sl.reflex.dll"];
    let from = interposer.parent().filter(|p| p.is_dir()).context("the file picked has no folder")?;
    for name in dlss::FILES {
        anyhow::ensure!(from.join(name).is_file(), "{name} is not in {}", from.display());
    }
    if std::path::absolute(from).ok() == std::path::absolute(to).ok() {
        return Ok((0, to.to_path_buf()));
    }
    std::fs::create_dir_all(to).with_context(|| format!("making {}", to.display()))?;
    let licences: Vec<String> = std::fs::read_dir(from)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_ascii_lowercase().ends_with("license.txt"))
        .collect();
    let more = MORE.iter().copied().filter(|n| from.join(n).is_file());
    let mut copied = 0;
    for name in dlss::FILES.iter().copied().chain(more).chain(licences.iter().map(String::as_str)) {
        std::fs::copy(from.join(name), to.join(name)).with_context(|| format!("copying {name} to {}", to.display()))?;
        copied += 1;
    }
    Ok((copied, to.to_path_buf()))
}

/// Whether a `mudskipper.toml` in `dir` (or an old `victory.toml`) names the
/// FidelityFX folder (it is left to it then).
fn toml_names_fidelityfx(dir: &Path) -> bool {
    std::fs::read_to_string(mudskipper_core::config::config_file_in(dir))
        .is_ok_and(|text| text.lines().any(|l| l.trim_start().starts_with("fidelityfx_dir")))
}

/// The game's list of the settings the launcher chose itself, by name, with
/// commas (`mudskipper_gpu`'s F1 menu reads it).
const LAUNCHER_SET: &str = "MUD_LAUNCHER_SET";

/// Environment for a child job: inherits non-`MUD_*` variables plus path
/// variables (old `VICTORY_*` names are left out too: their `MUD_*` copies
/// are what counts), then applies the chosen launch settings.
fn job_env(job: Job, c: &Choices, dir: &Path, home: &Path, here: &Path, stamp: u64) -> Result<BTreeMap<String, (String, String)>> {
    const PATHS: [&str; 5] = ["MUD_CONFIG", "MUD_CACHE_DIR", "MUD_DATA_DIR", "MUD_FIDELITYFX_DIR", "MUD_DLSS_DIR"];
    let mut env = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        let name = k.to_string_lossy().into_owned();
        let upper = name.to_uppercase();
        if (upper.starts_with(names::PREFIX) && !PATHS.contains(&upper.as_str())) || names::is_old(&upper) {
            continue;
        }
        env.insert(upper, (name, v.to_string_lossy().into_owned()));
    }
    let mut put = |k: &str, v: String| {
        env.insert(k.to_uppercase(), (k.to_owned(), v));
    };
    put("MUD_GAME_DIR", dir.to_string_lossy().into_owned());
    let chosen = c.settings(cfg!(feature = "diagnostics"));
    // The settings the launcher chose itself (not typed in Extra), so the
    // F1 menu can still change them in the game: it holds only those given
    // by hand (2026-12-07; the shared menu held all of them).
    let by_hand = choices::extra(&c.extra);
    let launcher_set: Vec<&str> = chosen.keys().map(String::as_str).filter(|k| !by_hand.contains_key(*k)).collect();
    put(LAUNCHER_SET, launcher_set.join(","));
    for (k, v) in chosen {
        put(&k, v);
    }
    if !toml_names_fidelityfx(here) {
        put("MUD_FIDELITYFX_DIR", fidelityfx(home)?.to_string_lossy().into_owned());
    }
    // The Agility SDK's runtime, which `prepare_agility` put next to us.
    if crate::agility::asked() {
        put(crate::agility::SWITCH, "1".to_owned());
    }
    if c.log && job == Job::Play {
        put("MUD_LOG_FILE", home.join("logs").join(format!("play-{stamp}.log")).to_string_lossy().into_owned());
    }
    // "Always compile pipelines before playing" off: the pipelines left are
    // made beside the game (`MUD_PLAY_COMPILE`, S2.3), as cmac's are
    // (`launcher::cmac::play`), the controls answering from the start
    // (2026-12-07, the user's word: Play plays, and AMD and NVIDIA the same).
    // One in Extra still wins.
    // On, since 2026-12-13, the title's input waits until the pipelines of
    // earlier runs are made instead ([`compile_switch`]).
    if job == Job::Play {
        let (name, value) = compile_switch(c.compile_first);
        if !env.contains_key(name) {
            env.insert(name.to_owned(), (name.to_owned(), value.to_owned()));
        }
    }
    Ok(env)
}

/// The switch a play start gets for "Always compile pipelines before
/// playing": off, the pipelines left are made beside the game
/// (`MUD_PLAY_COMPILE=1`, 2026-12-07); on, the title's input waits until the
/// pipelines of earlier runs are made (`MUD_PRELOAD_ALL=1`) and a press of X
/// or A there shows the engine's "compile all" notice (2026-12-13, the user:
/// "the complie all should not allow you to click x for player on ps5 or a on
/// xbox until they are all complied"). The CMAC Engine's are
/// [`cmac::compile_switch`]'s, the same on both engines.
fn compile_switch(compile_first: bool) -> (&'static str, &'static str) {
    if compile_first { ("MUD_PRELOAD_ALL", "1") } else { ("MUD_PLAY_COMPILE", "1") }
}

/// Quotes one Windows command-line argument per `CommandLineToArgvW` rules.
#[cfg(test)]
fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '"')) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut slashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => slashes += 1,
            '"' => {
                for _ in 0..(slashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                slashes = 0;
            }
            _ => {
                for _ in 0..slashes {
                    out.push('\\');
                }
                slashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(slashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Builds a sorted UTF-16 `KEY=VALUE\0...\0\0` block for `CreateProcessW`
/// with `CREATE_UNICODE_ENVIRONMENT`.
#[cfg(test)]
fn env_block(env: &BTreeMap<String, (String, String)>) -> Vec<u16> {
    let mut out = Vec::new();
    for (k, v) in env.values() {
        out.extend(k.encode_utf16());
        out.push(b'=' as u16);
        out.extend(v.encode_utf16());
        out.push(0);
    }
    if out.is_empty() {
        out.push(0);
    }
    out.push(0);
    out
}

/// Spawns `exe` with `args` in a brand-new visible console window without
/// inheriting the parent's (possibly detached or ConPTY) standard handles,
/// which avoids `ERROR_NOT_SUPPORTED (os error 50)` from `CreateProcessW`.
#[cfg(test)]
fn run_in_new_console(
    exe: &Path,
    args: &[&str],
    env: &BTreeMap<String, (String, String)>,
    cwd: &Path,
) -> std::io::Result<u32> {
    let exe_str = exe.to_string_lossy();
    let app = wide(&exe_str);
    let mut cmdline_str = quote_arg(&exe_str);
    for arg in args {
        cmdline_str.push(' ');
        cmdline_str.push_str(&quote_arg(arg));
    }
    let mut cmdline = wide(&cmdline_str);
    let mut env_buf = env_block(env);
    let cwd_buf = (!cwd.as_os_str().is_empty()).then(|| wide(&cwd.to_string_lossy()));
    let cwd_ptr = cwd_buf.as_ref().map_or(null(), |v| v.as_ptr());

    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: valid NUL-terminated UTF-16 buffers, `bInheritHandles = 0`, and
    // `dwFlags = 0` so Windows gives the child fresh console stdio handles.
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            env_buf.as_mut_ptr().cast(),
            cwd_ptr,
            &startup,
            &mut info,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: valid process and thread handles returned by `CreateProcessW`.
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = u32::MAX;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
        Ok(code)
    }
}

/// This executable, to do `Job::Play` with what is chosen.
fn play_command(c: &Choices, game: &Path, env: &BTreeMap<String, (String, String)>, here: &Path) -> Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(Job::Play.arguments()).arg(game).arg("--execute");
    if c.series_s {
        cmd.args(["--console", "series-s"]);
    }
    // Straight to loading by default since 2026-12-10 (the user: "make this
    // default MUD_SKIP_INTRO=1"); `MUD_SKIP_INTRO=0` keeps the start screen
    // and intro video (`choices::skip_intro_mudskipper`). cmac unchanged.
    if choices::skip_intro_mudskipper(c) {
        cmd.args(["--", "-skipToIIS"]);
    }
    cmd.env_clear();
    for (k, v) in env.values() {
        cmd.env(k, v);
    }
    if !here.as_os_str().is_empty() {
        cmd.current_dir(here);
    }
    Ok(cmd)
}

/// Guard that binds a spawned child to a kill-on-close Job Object and exposes
/// it in [`ACTIVE_JOB`] so [`cancel`] kills the entire process tree.
struct JobGuard(HANDLE);

impl JobGuard {
    fn attach(process: HANDLE) -> Option<Self> {
        // SAFETY: standard Win32 Job Object creation and assignment.
        unsafe {
            let h = CreateJobObjectW(null(), null());
            if h.is_null() {
                return None;
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let _ = AssignProcessToJobObject(h, process);
            if let Ok(mut slot) = ACTIVE_JOB.lock() {
                *slot = Some(h as usize);
            }
            Some(Self(h))
        }
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = ACTIVE_JOB.lock()
            && *slot == Some(self.0 as usize)
        {
            *slot = None;
        }
        // SAFETY: owned handle returned by `CreateJobObjectW`.
        unsafe { CloseHandle(self.0) };
    }
}

/// Runs a headless shader-translation or pipeline-warming child process with
/// piped output, streaming live `PROGRESS` lines into the launcher UI while
/// mirroring normal output into the run's own output file `log_path`
/// (`start_output`, 2026-12-12; also named `launcher-output.txt`).
#[allow(clippy::too_many_arguments)]
fn run_with_progress(
    job: Job,
    step: usize,
    steps: usize,
    exe: &Path,
    env: &BTreeMap<String, (String, String)>,
    here: &Path,
    log_path: &Path,
    append_log: bool,
    window: HWND,
    then_warm: bool,
) -> Result<u32> {
    let mut cmd = Command::new(exe);
    cmd.args(job.arguments()).arg("--progress");
    if then_warm {
        cmd.arg("--then-warm-used");
    }
    cmd.env_clear();
    for (k, v) in env.values() {
        cmd.env(k, v);
    }
    if !here.as_os_str().is_empty() {
        cmd.current_dir(here);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().with_context(|| format!("{} could not be started", job.name()))?;
    let _job_guard = JobGuard::attach(child.as_raw_handle() as HANDLE);
    if CANCELLED.load(Ordering::Acquire) {
        cancel();
    }

    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append_log)
        .truncate(!append_log)
        .open(log_path)?;
    let log = std::sync::Arc::new(Mutex::new(log_file));
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(f, "=== {} ===", job.name());
    }

    // Drain stderr on a helper thread so the pipe can never deadlock.
    let stderr_handle = child.stderr.take().map(|err| {
        let log = std::sync::Arc::clone(&log);
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                // The Console page shows each line as it arrives
                // (2026-12-10, the launcher rework; modelled on vodka's
                // launcher, skuza-oss/vodka, GPL-3.0-or-later, f779d93). The
                // log gets what it always got.
                console::line(&line);
                if let Ok(mut f) = log.lock() {
                    let _ = writeln!(f, "{line}");
                }
            }
        })
    });

    window::progress(
        window,
        Some(Progress {
            step,
            steps,
            title: job.title().to_owned(),
            done: 0,
            total: 0,
            detail: mudskipper_core::i18n::text("launcher.progress.starting").to_owned(),
        }),
    );

    // A warm's last count, kept as this PC's compile rate for the
    // compile-before-play question (2026-12-06, `compile::note`).
    let mut warmed = None;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            // The Console page shows each line as it arrives (2026-12-10).
            // The `PROGRESS` lines too, which the log never gets: the
            // console keeps a run of them as one row that counts up
            // (`console::Buffer::push`).
            console::line(&line);
            // (`MUD_WARM_FOLD`: the warm's lines in the Translate process are
            // shown as the Warm (used) step's, the next one.)
            let (shown, shown_step) = shown_as(job, step, then_warm, &line);
            if matches!(shown, Job::Warm | Job::WarmAll) {
                warmed = warm_done(&line).or(warmed);
            }
            if let Some(p) = parse_progress(&line, shown, shown_step, steps) {
                window::progress(window, Some(p));
            } else if let Ok(mut f) = log.lock() {
                let _ = writeln!(f, "{line}");
            }
        }
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }
    let code = child.wait()?.code().unwrap_or(-1) as u32;
    if let (Some((done, secs)), Ok(home)) = (warmed, home()) {
        compile::note(&home, compile::Engine::Mudskipper, done, secs);
    }
    Ok(if CANCELLED.load(Ordering::Acquire) { CANCELLED_CODE } else { code })
}

/// Does `jobs` one after the other, up to the first that fails.
fn start(window: HWND, jobs: Vec<Job>, c: Choices) {
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    // Play without mods, from Play settings: this start alone (2026-12-18).
    let c = if jobs.contains(&Job::Play) { window::for_this_start(c) } else { c };
    // The saves choice is this Play's alone (2026-12-12, `saves`): turned off
    // for the next as this one starts; this one keeps it in `c`.
    if jobs.contains(&Job::Play) && (c.fresh_game || c.import_save) {
        window::saves_used(window);
    }
    // The window the Console page's lines are shown in: it is told when new
    // ones come in (2026-12-10, the launcher rework).
    console::attach(window);
    CANCELLED.store(false, Ordering::Release);
    PLAY_NOW_FITS.store(true, Ordering::Release);
    // (The launch's click, `LAUNCH`.)
    let clicked = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    *LAUNCH.lock().unwrap_or_else(|e| e.into_inner()) = (clicked, String::new());
    let target = window as usize;
    let prep_steps = jobs.iter().filter(|j| **j != Job::Play).count();
    // (`MUD_WARM_FOLD`: Translate and Warm (used) in one process.)
    let fold = foldable(&jobs) && warm_fold(&c);
    std::thread::spawn(move || {
        // VISE's kit in place before either engine starts it (2026-12-18).
        if jobs.contains(&Job::Play) {
            window::library::vise_ready();
        }
        let (mut code, mut last) = (0u32, Job::Play);
        let mut prep_idx = 0usize;
        // Warm (used) ran in the Translate process just before.
        let mut warmed_in_translate = false;
        for job in jobs {
            if CANCELLED.load(Ordering::Acquire) {
                code = CANCELLED_CODE;
                break;
            }
            if job == Job::Warm && std::mem::take(&mut warmed_in_translate) {
                prep_idx += 1;
                continue;
            }
            // Play now (2026-12-06, `compile`): what was still to come
            // before the game is left out. (Cmac's passes are in its Play
            // job; they read the flag there.)
            if job != Job::Play && PLAY_NOW.load(Ordering::Acquire) {
                continue;
            }
            last = job;
            if job != Job::Play {
                prep_idx += 1;
            } else {
                window::progress(target as HWND, None);
            }
            let mut said = mudskipper_core::i18n::format("launcher.status.running", &[&job.title()]);
            // The game waits at its start screen for a press (2026-12-07: no
            // longer skipped, `choices::skip_intro`); said, so that it is not
            // taken for a hang as on a friend's PC on 6 Dec.
            // Mudskipper's engine skips it by default since 2026-12-10
            // (`choices::skip_intro_mudskipper`); cmac as before.
            let skips = if cmac::chosen(&c) { choices::skip_intro(&c) } else { choices::skip_intro_mudskipper(&c) };
            if job == Job::Play && !skips {
                said = format!("{said} {}", mudskipper_core::i18n::format("launcher.status.press_start", &[]));
            }
            window::status(target as HWND, &said);
            // The Console page's own two lines around a job's output: which
            // job this is, and how it ended (2026-12-10; in the console
            // only, the log files are as they were).
            console::note(console::Level::Plain, &format!("=== {} ===", job.name()));
            let began = std::time::Instant::now();
            let folded = fold && job == Job::Shaders;
            let how = one(job, prep_idx, prep_steps, &c, target as HWND, folded);
            warmed_in_translate = folded && matches!(how, Ok(0));
            launch_step(&mut LAUNCH.lock().unwrap_or_else(|e| e.into_inner()).1, job, folded, began.elapsed().as_secs_f64());
            let by_play_now = job != Job::Play && PLAY_NOW.load(Ordering::Acquire) && !CANCELLED.load(Ordering::Acquire);
            let (level, said) = ended(job, &how, by_play_now);
            console::note(level, &said);
            // (What became of a Stop, 2026-12-22.)
            if job == Job::Play && let Some(said) = stop::last().and_then(stop::said_in_english) {
                console::note(console::Level::Plain, &said);
            }
            // (Kept for "Copy diagnostics" where it failed, 2026-12-22.)
            if !by_play_now {
                diagnostics::ended(job, &how, began.elapsed(), &c);
            }
            match how {
                Ok(0) => {}
                // Ended by PLAY NOW (2026-12-06): on to the game.
                Ok(_) if job != Job::Play && PLAY_NOW.load(Ordering::Acquire) && !CANCELLED.load(Ordering::Acquire) => {}
                Ok(failed) => {
                    code = failed;
                    break;
                }
                Err(e) => {
                    code = u32::MAX;
                    let title = match job {
                        Job::Play => "launcher.pop.failed.play",
                        Job::PackSave => "launcher.pack.failed.save",
                        Job::PackUse => "launcher.pack.failed.use",
                        _ => "launcher.pop.failed.job",
                    };
                    window::say_failed(target as HWND, mudskipper_core::i18n::text(title), &e);
                    break;
                }
            }
        }
        window::progress(target as HWND, None);
        PLAY_NOW.store(false, Ordering::Release);
        BUSY.store(false, Ordering::Release);
        window::done(target as HWND, code, last);
    });
}

/// The Console page's line for how `job` ended (2026-12-10, the launcher
/// rework), and how it is shown: red where it failed or could not start.
/// In English, as the log's lines are. `by_play_now`: a translate or warm
/// ended by PLAY NOW, the game following.
fn ended(job: Job, how: &Result<u32>, by_play_now: bool) -> (console::Level, String) {
    use console::Level::{Error, Plain};
    let name = job.name();
    match how {
        Ok(0) => (Plain, format!("=== {name}: finished ===")),
        Ok(_) if by_play_now => (Plain, format!("=== {name}: ended by PLAY NOW ===")),
        Ok(CANCELLED_CODE) => (Plain, format!("=== {name}: stopped ===")),
        Ok(code) => (Error, format!("=== {name}: ended with exit code {code:#010X} ===")),
        Err(why) => (Error, format!("=== {name}: not started: {why:#} ===")),
    }
}

fn one(job: Job, step: usize, steps: usize, c: &Choices, window: HWND, then_warm: bool) -> Result<u32> {
    // (What the game before it ended with is no longer told, 2026-12-22.)
    stop::forget();
    let game = Path::new(&c.exe);
    let dir = game.parent().filter(|p| p.is_dir()).context("The game's executable was not found.")?;
    // A PC game's folder is refused with words that say so (2026-12-13: a
    // Windows game the Xbox app installed, started in the game's place, was
    // told as an antivirus stopping it; the user: "fixed make sure it doesnt
    // happen again"). The launcher no longer finds one by itself
    // ([`executable_in`]); this is for one chosen by hand.
    if manifest_bytes(dir).is_some_and(|bytes| for_pc_only(&manifest_text(&bytes))) {
        // (2026-12-22. Home alone, whose Browse takes the folder: Settings
        // has had no row for the game since its page of 2026-12-18.)
        anyhow::bail!(
            "This is a PC game, not the console game Mudskipper plays: the MicrosoftGame.config in {} names a \
             Windows executable. Choose the folder the whole game was extracted to (on Home), or put \
             mudskipper.exe in that folder and start it from there.",
            dir.display()
        );
    }
    // Refused only when the executable is plainly alone: no manifest and no
    // DLL beside it (2026-12-06: refusing every folder whose manifest did
    // not name it stopped games that would have run; a folder that is the
    // game's but incomplete is told after the run, from what it says).
    if !whole(game) && manifest_file(dir).is_none() && !has_dlls(dir) {
        anyhow::bail!(
            // (Where the game is chosen named as the launcher has it since
            // 2026-12-10, the launcher rework: Home, or Settings > Game & tools.)
            // (2026-12-22. Home alone, and the folder, as above.)
            "This is not the whole game: {} has no MicrosoftGame.config naming this executable. Choose the folder \
             the whole game was extracted to (on Home), or put mudskipper.exe in that folder and start it from there.",
            dir.display()
        );
    }
    let home = home()?;
    std::fs::create_dir_all(home.join("logs"))?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let here = here();
    prepare_agility(&here);
    let mut env = job_env(job, c, dir, &home, &here, stamp)?;
    launch_env(&mut env);
    // Each job's output in a file of its own from its start (2026-12-12,
    // `start_output`); `launcher-output.txt` is a second name of it.
    let log_path = start_output(&home.join("logs"), job);
    // Every card but an AMD one (or any card with MUD_ENGINE=cmac, from
    // Mudskipper(1), merged 2026-12-06): cmac's engine plays (`cmac`), and
    // Mudskipper's shader and pipeline jobs, which cmac does not read, are
    // passed over. Mudskipper where cmac's files are not found.
    // 2026-12-17. End presence on every Play exit, including a failed start.
    let _presence = if job == Job::Play {
        presence::set_enabled(presence::wanted(c));
        presence::playing()
    } else { None };
    if cmac::chosen(c) {
        match cmac::find(&here) {
            Ok(engine) if job == Job::Play => {
                back_up_saves(c, &home, true);
                // The saves choice after the backup (2026-12-12, `saves`).
                choose_saves(c, &home, true)?;
                return cmac::play(&engine, c, game, &home, &log_path, window);
            }
            // Warm Used and Warm All make cmac's own pipelines ahead (its
            // preload passes, without the game) since 2026-12-08: they were
            // passed over, and the user's buttons "did nothing". Translate
            // stays passed over: cmac translates as the game asks (the
            // window says so, `window::cmac_translates`).
            Ok(engine) if matches!(job, Job::Warm | Job::WarmAll) => return cmac::warm(&engine, c, game, &home, &log_path, window),
            Ok(engine) if matches!(job, Job::PackSave | Job::PackUse) => {
                return cmac::cachepack::run(&engine, c, game, &home, &log_path, window, job == Job::PackSave);
            }
            Ok(_) => return Ok(0),
            Err(why) => cmac::not_found(&why),
        }
    }
    anyhow::ensure!(!matches!(job, Job::PackSave | Job::PackUse), "The CMAC engine was not found, and only it has cache packs.");
    if job == Job::Play {
        let backed_up = back_up_saves(c, &home, false);
        // The saves choice after the backup (2026-12-12, `saves`).
        let chosen_saves = choose_saves(c, &home, false)?;
        let mut cmd = play_command(c, game, &env, &here)?;
        let mut out = std::fs::File::create(&log_path)?;
        // The game writes straight into this file, through no pipe: the
        // Console page follows it as it grows, from here (the file is new)
        // until the game has ended, when this is let go of (2026-12-10, the
        // launcher rework; `console::follow`). The file itself is as before.
        let _console = console::follow(&log_path);
        // What the launcher detected, first in the run's output.
        writeln!(out, "{}", window::found().line)?;
        if let Some(line) = backed_up {
            writeln!(out, "saves backup   {line}")?;
        }
        if let Some(line) = chosen_saves {
            writeln!(out, "saves          {line}")?;
        }
        cmd.stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out).creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().with_context(|| format!("{} could not be started", job.name()))?;
        // The launcher stays open while the game runs, and closes when the
        // game does (`window::playing`; 2026-12-07, the user's word: "keep
        // launcher open when game opens", "when you alt f4 the game do not
        // bring up the launcher again"). It was hidden here, then shown again.
        // (With the game's process, for the fish's glow, 2026-12-12.)
        window::playing(window, child.id());
        Ok(child.wait()?.code().unwrap_or(-1) as u32)
    } else {
        let exe = std::env::current_exe()?;
        run_with_progress(job, step, steps, &exe, &env, &here, &log_path, step > 1, window, then_warm)
    }
}

/// Backs up the saves of the engine about to play ([`backup`]; `cmac_plays`:
/// cmac's own, else Mudskipper's, where `MUD_DATA_DIR` puts them). What was
/// done, for the run's output; `None` when switched off or there were none.
fn back_up_saves(c: &Choices, home: &Path, cmac_plays: bool) -> Option<String> {
    let settings = c.settings(false);
    if !backup::enabled(&settings) {
        return None;
    }
    let (engine, data) = saves_place(c, home, cmac_plays);
    let done = backup::before_play(engine, &data, home, &local_stamp(std::time::SystemTime::now()));
    if let Some(line) = &done {
        tracing::info!("saves backup: {line}");
    }
    done
}

/// The engine about to play's name for its saves and its data folder, where
/// its titles' `saves` are (`cmac_plays`: the NVIDIA engine's own, else
/// Mudskipper's, where `MUD_DATA_DIR` puts them). (Out of `back_up_saves` on
/// 2026-12-12, for the saves choice too.)
fn saves_place(c: &Choices, home: &Path, cmac_plays: bool) -> (&'static str, PathBuf) {
    if cmac_plays {
        ("cmac", home.join("cmac").join("data"))
    } else {
        let named = c.settings(false).get("MUD_DATA_DIR").cloned().or_else(|| std::env::var("MUD_DATA_DIR").ok());
        ("mudskipper", named.filter(|v| !v.trim().is_empty()).map_or_else(|| home.join("data"), PathBuf::from))
    }
}

/// The saves choice for this Play (2026-12-12, the to-do list: "have an
/// option to pick your save in settings before you play"; `saves`): a fresh
/// game or an imported save, after the backup. What was done, for the run's
/// output and the Console page; `None` with neither chosen. Where the saves
/// could not be changed the game is not started: a fresh game asked for and
/// played over the old saves could write over them.
fn choose_saves(c: &Choices, home: &Path, cmac_plays: bool) -> Result<Option<String>> {
    if !c.fresh_game && !c.import_save {
        return Ok(None);
    }
    let (engine, data) = saves_place(c, home, cmac_plays);
    let stamp = local_stamp(std::time::SystemTime::now());
    let done = if c.fresh_game {
        saves::set_aside(engine, &data, home, &stamp)
    } else {
        saves::import(engine, Path::new(c.import_from.trim()), &data, home, &stamp)
    };
    match done {
        Ok(line) => {
            tracing::info!("saves: {line}");
            console::note(console::Level::Plain, &format!("saves: {line}"));
            Ok(Some(line))
        }
        Err(why) => anyhow::bail!("The saves were left as they were, so the game was not started: {why}"),
    }
}

/// How many runs' outputs the logs folder keeps (`run-*.txt`). It was 20
/// until 2026-12-12: with Translate, Warm and Play each a file of their own
/// that was six or seven clicks of Play, and a day's tests lost the morning's
/// logs (the user: "launcher output keeps overridings logs"). About 0.1-2 MB
/// each.
const KEPT_OUTPUTS: usize = 100;

/// The output file of a run of `job` that starts now, in the logs folder
/// `logs`: `run-<date>_<time>-<job>.txt`, new and empty, never one an earlier
/// run wrote. `launcher-output.txt` is made a second name of it (an NTFS hard
/// link), so whatever reads that name (the bug report, the doctor, the docs'
/// and the launcher's own "send launcher-output.txt") reads this run's.
///
/// Added 2026-12-12, from the to-do list: "launcher output keeps overridings
/// logs not making new standalone logs". Until then every run wrote into
/// `launcher-output.txt` itself, and the last one was renamed to `run-*.txt`
/// (named by the time it was last written) as the next one started: where
/// that rename failed (the file held open by another program) the next run
/// emptied it, and the 20 kept ([`KEPT_OUTPUTS`]) went in a few clicks. Now a
/// run's file is its own from the start and nothing writes over it.
fn start_output(logs: &Path, job: Job) -> PathBuf {
    start_log(logs, job.file_word(), &logs.join("launcher-output.txt"))
}

/// [`start_output`] for any output: `run-<date>_<time>-<word>.txt` in `logs`,
/// new, with `latest` made a second name of it (cmac's preload passes:
/// `prepare` and `cmac\preload.log`, which every Play wrote over until
/// 2026-12-12).
pub(super) fn start_log(logs: &Path, word: &str, latest: &Path) -> PathBuf {
    let _ = std::fs::create_dir_all(logs);
    keep_earlier_output(latest, logs);
    let stamp = local_stamp(std::time::SystemTime::now());
    let mut path = logs.join(format!("run-{stamp}-{word}.txt"));
    let mut made = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).is_ok();
    // Two jobs in the same second: `-2`, `-3`, ...
    for n in 2..100 {
        if made {
            break;
        }
        path = logs.join(format!("run-{stamp}-{word}-{n}.txt"));
        made = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).is_ok();
    }
    if made {
        // Where the link cannot be made (the old name still held open), the
        // run's own file is still there: readers take the newest
        // ([`latest_output`]).
        let _ = std::fs::hard_link(&path, latest);
    }
    prune_outputs(logs);
    path
}

/// The newest run's output in the logs folder `logs`: of `launcher-output.txt`
/// and the `run-*.txt` files, the one last written (2026-12-12, with
/// [`start_output`]: where `launcher-output.txt` could not be made a second
/// name of the run's own file, it is an earlier run's). `launcher-output.txt`
/// where there is none.
pub(crate) fn latest_output(logs: &Path) -> PathBuf {
    let named = logs.join("launcher-output.txt");
    let written = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut best = (written(&named), named);
    for run in run_outputs(logs) {
        let at = written(&run);
        if at > best.0 {
            best = (at, run);
        }
    }
    best.1
}

/// The `run-*.txt` files in the logs folder `logs`, by name: by the date and
/// time in it.
fn run_outputs(logs: &Path) -> Vec<PathBuf> {
    let mut runs: Vec<PathBuf> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).is_some_and(|n| n.starts_with("run-") && n.ends_with(".txt")))
        .collect();
    runs.sort();
    runs
}

/// Only the newest [`KEPT_OUTPUTS`] runs' outputs are kept.
fn prune_outputs(logs: &Path) {
    let runs = run_outputs(logs);
    for old in &runs[..runs.len().saturating_sub(KEPT_OUTPUTS)] {
        let _ = std::fs::remove_file(old);
    }
}

/// Before a new run: `launcher-output.txt` (or another such name, `log_path`)
/// let go of. Where it is a second name of a run's own file (since
/// 2026-12-12, [`start_log`]) only the name goes and the run's file stays as
/// it is; where it is a file of its own (written by a launcher before that)
/// it is kept as `run-<date>_<time>.txt` in the logs folder `logs`, its local
/// time when last written.
///
/// Added 2026-12-06: the user asked whether the logs folder holds the latest
/// logs ("i havent seen any of my ones in their"). On the NVIDIA engine a
/// run's whole log is its output (cmac writes no `play-*.log`), and every
/// start replaced the one before, so only the last run was ever there.
fn keep_earlier_output(log_path: &Path, logs: &Path) {
    let Ok(meta) = std::fs::metadata(log_path) else { return };
    if names_of(log_path) > 1 {
        let _ = std::fs::remove_file(log_path);
        return;
    }
    let Ok(written) = meta.modified() else { return };
    if meta.len() == 0 {
        let _ = std::fs::remove_file(log_path);
        return;
    }
    let _ = std::fs::rename(log_path, logs.join(format!("run-{}.txt", local_stamp(written))));
}

/// How many names (NTFS hard links) the file at `path` has; 1 where Windows
/// cannot say (2026-12-12, [`keep_earlier_output`]).
fn names_of(path: &Path) -> u32 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let Ok(file) = std::fs::File::open(path) else { return 1 };
    // SAFETY: a plain out value; the handle is the open file's, alive here.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return 1;
    }
    info.nNumberOfLinks
}

/// `at` as this PC's local date and time, `YYYY-MM-DD_HH-MM-SS` (seconds
/// since 1970 where Windows cannot convert it).
fn local_stamp(at: std::time::SystemTime) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows_sys::Win32::System::Time::FileTimeToSystemTime;
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    // FILETIME: 100 ns steps since 1601.
    let ticks = (since.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    let utc = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut local = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: plain values; the out pointers are ours.
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let ok = unsafe { FileTimeToLocalFileTime(&utc, &mut local) != 0 && FileTimeToSystemTime(&local, &mut t) != 0 };
    if !ok {
        return since.as_secs().to_string();
    }
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod output_tests {
    use super::*;

    /// (2026-12-06) Each run's output stays as `run-<date>_<time>.txt`, the
    /// newest [`KEPT_OUTPUTS`] of them. (2026-12-12: a `launcher-output.txt`
    /// of its own, from a launcher before `start_output`, is still kept so.)
    #[test]
    fn earlier_outputs_are_kept_by_date_the_newest_only() {
        let dir = tempfile::tempdir().unwrap();
        for day in 0..KEPT_OUTPUTS + 5 {
            std::fs::write(dir.path().join(format!("run-2026-11-01_10-{:02}-{:02}.txt", day / 60, day % 60)), "old").unwrap();
        }
        let out = dir.path().join("launcher-output.txt");
        std::fs::write(&out, "the last run").unwrap();
        let mine = start_output(dir.path(), Job::Play);
        assert_eq!(names_of(&mine), 2, "launcher-output.txt names the new run's file");
        let mut runs: Vec<String> = run_outputs(dir.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        runs.sort();
        assert_eq!(runs.len(), KEPT_OUTPUTS);
        let kept = runs.iter().find(|n| std::fs::read_to_string(dir.path().join(n)).unwrap() == "the last run").expect("the last run kept");
        assert!(kept.starts_with("run-20") && kept.len() == "run-2026-12-06_06-03-35.txt".len(), "{kept}");
        assert!(!runs.contains(&"run-2026-11-01_10-00-00.txt".to_owned()), "the oldest went");
    }

    /// (2026-12-12, the to-do list: "launcher output keeps overridings logs
    /// not making new standalone logs") Every run writes a file of its own
    /// from its start, and `launcher-output.txt` is always the newest run's:
    /// what a run wrote stays as it was when the next one starts.
    #[test]
    fn every_run_has_a_file_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let latest = dir.path().join("launcher-output.txt");
        let first = start_output(dir.path(), Job::Shaders);
        std::fs::write(&first, "translate's output").unwrap();
        assert_eq!(std::fs::read_to_string(&latest).unwrap(), "translate's output");
        let second = start_output(dir.path(), Job::Play);
        assert_ne!(first, second);
        assert!(second.file_name().unwrap().to_string_lossy().ends_with("-play.txt"), "{second:?}");
        // The game writes through the run's file as `cmac::play` does.
        std::fs::File::create(&second).unwrap().write_all(b"the game's output").unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "translate's output", "the earlier run's file is as it was");
        assert_eq!(std::fs::read_to_string(&latest).unwrap(), "the game's output");
        assert_eq!(names_of(&first), 1);
        assert_eq!(latest_output(dir.path()), latest);
        // Another in the same second gets a name of its own.
        let third = start_output(dir.path(), Job::Play);
        assert!(third != second && third.exists());
        assert_eq!(run_outputs(dir.path()).len(), 3);
    }

    /// (2026-12-12) Where `launcher-output.txt` is an earlier run's (its
    /// second name could not be made), the newest run's own file is read.
    #[test]
    fn the_newest_output_is_the_one_last_written() {
        let dir = tempfile::tempdir().unwrap();
        let latest = dir.path().join("launcher-output.txt");
        std::fs::write(&latest, "an earlier run").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&latest).unwrap().set_modified(old).unwrap();
        let run = dir.path().join("run-2026-12-12_18-00-00-play.txt");
        std::fs::write(&run, "this run").unwrap();
        assert_eq!(latest_output(dir.path()), run);
    }
}

/// Whether `dir` holds any DLL (a game's folder holds its own).
fn has_dlls(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).any(|e| {
        e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) && e.file_type().is_ok_and(|t| t.is_file())
    })
}

/// `MUD_AGILITY=1`: the Agility SDK's `D3D12Core.dll` from `agility\` next to
/// us into `D3D12\`; unset, what the launcher put there taken away
/// (`crate::agility`). A failure is said in the log and the run goes on.
fn prepare_agility(here: &Path) {
    use crate::agility::{Prepared, SWITCH, SDK_VERSION, asked, prepare};
    match prepare(here, asked()) {
        Ok(Prepared::Nothing) => {}
        Ok(Prepared::Copied) => tracing::info!("{SWITCH} on: the Agility SDK 1.{SDK_VERSION} runtime is in the D3D12 folder"),
        Ok(Prepared::UsersOwn) => tracing::info!("{SWITCH} on: the D3D12 folder's D3D12Core.dll was not put there by the launcher and is used as it is"),
        Ok(Prepared::NoSource) => tracing::warn!("{SWITCH} on, but the agility folder next to mudskipper.exe has no D3D12Core.dll: Windows' own Direct3D 12"),
        Ok(Prepared::Removed) => tracing::info!("{SWITCH} is off: the Agility SDK runtime the launcher put in the D3D12 folder is taken away"),
        Err(e) => tracing::warn!("the Agility SDK runtime in the D3D12 folder ({SWITCH}): {e}"),
    }
}

/// Keeps what the window shows. (What the game's menu saved meanwhile is read
/// again when a run is over, before the window can be used.)
fn keep(c: &Choices) -> Result<()> {
    let home = home()?;
    std::fs::create_dir_all(&home)?;
    // Through the settings store with MUD_SETTINGS_STORE=1 (2026-12-07, UI-2).
    write_kept(&home, "launcher.txt", &c.own())?;
    write_kept(&home, "overlay.txt", &c.menu(&read("overlay.txt")))?;
    Ok(())
}

/// What was kept; the game next to us where none was chosen or it is gone.
/// The one next to us does not replace a whole game chosen elsewhere when it
/// is a lone executable itself (a launcher started from a Downloads folder
/// holding a stray copy: an RX 9070 XT's run, 2026-12-06).
fn kept() -> Choices {
    let mut c = Choices::read(&read("launcher.txt"), &read("overlay.txt"));
    c.exe = game_to_play(&c.exe, &here()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // The choices the game's F1 menu changed where cmac plays (the frame cap,
    // frame generation, the upscaler and the rest it shares), as the
    // launcher's own, and kept (2026-12-11, the user: "needs to be on same
    // switch", then "the fps cap in the f1 menu doesnt work needs to be same
    // switch as launcher"; [`cmac::follow_menu`]).
    if let Ok(home) = home()
        && cmac::follow_menu(&mut c, &home)
        && let Err(e) = keep(&c)
    {
        tracing::warn!("the choices from the game's menu not kept: {e:#}");
    }
    c
}

/// The game to play, for the one `chosen` and this program in `here`: a
/// whole game ([`whole`]) beside this program, else the one chosen if it is
/// whole, else a whole one found near this program ([`find_game`]), else a
/// lone executable beside it or chosen (the run then says what is missing).
fn game_to_play(chosen: &str, here: &Path) -> Option<PathBuf> {
    let chosen = PathBuf::from(chosen.trim().trim_matches('"'));
    if let Some(beside) = game_in(here) {
        return Some(beside);
    }
    if whole(&chosen) {
        return Some(chosen);
    }
    if let Some(found) = find_game(here) {
        return Some(found);
    }
    Some(chosen).filter(|p| p.is_file())
}

/// The whole game in `dir`: the executable its manifest names, when there.
fn game_in(dir: &Path) -> Option<PathBuf> {
    manifest_executable(dir).map(|name| dir.join(name)).filter(|exe| whole(exe))
}

/// The executable a package's manifest in `dir` names (`MicrosoftGame.config`:
/// `<ExecutableList><Executable Name="Ã¢â‚¬Â¦"`): how the launcher knows the game
/// without naming any of its files (the user, 2026-12-06).
fn manifest_executable(dir: &Path) -> Option<String> {
    executable_in(&manifest_text(&manifest_bytes(dir)?))
}

/// A package's manifest in `dir`: `MicrosoftGame.config`, else in any case of
/// its letters, else with the `.txt` ending an editor or a download gives it
/// and Windows does not show (2026-12-22; vodka v0.9.0, 14ba971, the same as
/// the NVIDIA engine finds it by, `cmac_hle::runtime::manifest`).
fn manifest_file(dir: &Path) -> Option<PathBuf> {
    ["MicrosoftGame.config", "MicrosoftGame.config.txt"].iter().find_map(|name| {
        let named = dir.join(name);
        if named.is_file() {
            return Some(named);
        }
        let mut there = std::fs::read_dir(dir).ok()?.flatten();
        there.find(|e| e.file_name().eq_ignore_ascii_case(name) && e.path().is_file()).map(|e| e.path())
    })
}

fn manifest_bytes(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(manifest_file(dir)?).ok()
}

/// A manifest's bytes as text: UTF-16 (with its byte order mark, or
/// without one when every other byte is 0) or UTF-8, bad bytes replaced.
/// Before 2026-12-06 it was read as UTF-8 only: a manifest saved as UTF-16
/// read as none, the whole game as a lone executable, and the launcher
/// refused to start it ("many can't launch", 2026-12-06).
fn manifest_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words: Vec<u16> = rest.chunks_exact(2).map(|p| word([p[0], p[1]])).collect();
        String::from_utf16_lossy(&words)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [b, 0, ..] if *b != 0 => utf16(bytes, u16::from_le_bytes),
        [0, b, ..] if *b != 0 => utf16(bytes, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The `Name` of the first `<Executable Ã¢â‚¬Â¦>` element in a manifest's text that
/// is not a PC game's ([`for_pc`]), as a file name.
///
/// Since 2026-12-13 an element whose `TargetDeviceFamily` is `PC` is passed
/// over: an RTX 5070 Ti's fresh launcher, started outside the game's folder,
/// took a PC game the Xbox app installed (`C:\XboxGames\<title>\Content`,
/// whose manifest names a `TargetDeviceFamily="PC"` placeholder) for the
/// game, since drive C: is looked at before the game's drive; the run then
/// stopped with "Access is denied" and was told as an antivirus (the user:
/// "fixed make sure it doesnt happen again"). A console package names
/// `Scarlett` or `XboxOne`; an element without the attribute is taken, as
/// before.
fn executable_in(manifest: &str) -> Option<String> {
    let tag = executable_tags(manifest).find(|tag| !attribute(tag, "TargetDeviceFamily").is_some_and(for_pc))?;
    let value = attribute(tag, "Name")?;
    let name = value.rsplit(['\\', '/']).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The attributes of each `<Executable Ã¢â‚¬Â¦>` element in a manifest's text, in
/// order. (Split out of [`executable_in`] on 2026-12-13, so that
/// [`for_pc_only`] reads the same elements.)
fn executable_tags(manifest: &str) -> impl Iterator<Item = &str> {
    let mut rest = manifest;
    std::iter::from_fn(move || {
        loop {
            let at = rest.find("<Executable")?;
            let after = &rest[at + "<Executable".len()..];
            rest = after;
            // `<ExecutableList>` is the list around it, not the element.
            if after.starts_with(|ch: char| ch.is_whitespace()) {
                return Some(&after[..after.find('>')?]);
            }
        }
    })
}

/// The value of the attribute `key` in an element's attributes, single or
/// double quoted; a longer name ending in it (`OverrideDisplayName` for
/// `Name`) is not it. (Split out of [`executable_in`] on 2026-12-13, for
/// `TargetDeviceFamily` as well as `Name`.)
fn attribute<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let mut attrs = tag;
    loop {
        let at = attrs.find(key)?;
        let before = attrs[..at].chars().next_back();
        let after = attrs[at + key.len()..].trim_start();
        if before.is_some_and(char::is_whitespace) && after.starts_with('=') {
            let after = after[1..].trim_start();
            let quote = after.chars().next().filter(|q| *q == '"' || *q == '\'')?;
            let inner = &after[1..];
            return Some(&inner[..inner.find(quote)?]);
        }
        attrs = &attrs[at + key.len()..];
    }
}

/// Whether a `TargetDeviceFamily` is a PC's (`PC` in a GDK package,
/// `Windows.Desktop` in an older one): a Windows game, never one Mudskipper
/// plays (2026-12-13, [`executable_in`]).
fn for_pc(family: &str) -> bool {
    let family = family.trim();
    family.eq_ignore_ascii_case("PC") || family.eq_ignore_ascii_case("Windows.Desktop")
}

/// Whether a manifest is a PC game's: it names executables, every one of them
/// for a PC. Such a folder is refused before a run with words that say so
/// (2026-12-13: a PC game chosen by hand was started and told as an
/// antivirus).
fn for_pc_only(manifest: &str) -> bool {
    let mut tags = executable_tags(manifest).peekable();
    tags.peek().is_some() && tags.all(|tag| attribute(tag, "TargetDeviceFamily").is_some_and(for_pc))
}

/// A whole game near `here` (where this program is): in a folder under it,
/// two levels down at most, or in a folder beside it. A friend's launcher
/// in Downloads, the game in `Downloads\dev software` (2026-12-06), is found
/// so without choosing it.
fn find_game(here: &Path) -> Option<PathBuf> {
    fn folders(dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    }
    fn look(dir: &Path) -> Option<PathBuf> {
        game_in(dir)
    }
    let under = folders(here);
    if let Some(found) = under.iter().find_map(|d| look(d)) {
        return Some(found);
    }
    // Two levels down, a few thousand folders at most (a Downloads folder).
    if let Some(found) = under.iter().flat_map(|d| folders(d)).take(4000).find_map(|d| look(&d)) {
        return Some(found);
    }
    let Some(parent) = here.parent() else {
        return anywhere();
    };
    if let Some(found) = look(parent) {
        return Some(found);
    }
    // Beside this program's folder, and two levels under those (from
    // Downloads: `Desktop\<folder>\<game>`, `Documents\Games\<game>`).
    let beside: Vec<PathBuf> = folders(parent).into_iter().filter(|d| d.as_path() != here).collect();
    if let Some(found) = beside.iter().find_map(|d| look(d)) {
        return Some(found);
    }
    let under: Vec<PathBuf> = beside.iter().flat_map(|d| folders(d)).take(4000).collect();
    if let Some(found) = under.iter().find_map(|d| look(d)) {
        return Some(found);
    }
    if let Some(found) = under.iter().flat_map(|d| folders(d)).take(4000).find_map(|d| look(&d)) {
        return Some(found);
    }
    anywhere()
}

/// A whole game at the top three levels of a local drive (`D:\<game>`,
/// `D:\Games\<game>`, `D:\Games\<title>\game`), Windows' own folders left
/// out; 20,000 folders a drive and 4 seconds in all at most. Added
/// 2026-12-06 so that the launcher can stay in Downloads with the game on
/// another drive (the user: "preferably can it be left in downloads");
/// three levels since an RX 9070 XT's game was at `D:\Games\<title>\game`.
/// Network and removable drives are not looked at. Not in tests (they would
/// find this PC's game).
fn anywhere() -> Option<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    const SKIP: [&str; 9] = [
        "windows",
        "program files",
        "program files (x86)",
        "programdata",
        "system volume information",
        "windowsapps",
        "recovery",
        "perflogs",
        "$recycle.bin",
    ];
    if cfg!(test) {
        return None;
    }
    // SAFETY: a plain query of the drive letters in use.
    let drives = unsafe { GetLogicalDrives() };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    let folders = |dir: &Path| -> Vec<PathBuf> {
        if std::time::Instant::now() > deadline {
            return Vec::new();
        }
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !SKIP.contains(&e.file_name().to_string_lossy().to_ascii_lowercase().as_str()))
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    };
    (0..26u8).filter(|i| drives & (1 << i) != 0).find_map(|i| {
        let root = format!("{}:\\", char::from(b'A' + i));
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated root path.
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
            return None;
        }
        // Level by level, so the shallowest game is found first.
        let mut level = folders(Path::new(&root));
        let mut seen = level.len();
        for depth in 1..=3 {
            if let Some(found) = level.iter().find_map(|d| game_in(d)) {
                return Some(found);
            }
            if depth == 3 || seen >= 20_000 {
                break;
            }
            level = level.iter().flat_map(|d| folders(d)).take(20_000 - seen).collect();
            seen += level.len();
        }
        None
    })
}

/// Whether `exe` is the game's executable in a whole game's folder: the
/// package's manifest beside it (`MicrosoftGame.config`, which names the
/// title, its saves' folder and its executable) names it. A lone
/// executable, copied out of the package, starts with title 00000000 and
/// stops at its missing DLLs (an RX 9070 XT's run from a Downloads folder,
/// 2026-12-06). DLLs missing from a folder with the manifest are named by
/// the run itself from the executable's imports, and the launcher says what
/// to do ([`doctor::explain`]). (Since 2026-12-06 read from the manifest:
/// no game file is named here.)
fn whole(exe: &Path) -> bool {
    let (Some(dir), Some(name)) = (exe.parent().filter(|_| exe.is_file()), exe.file_name()) else {
        return false;
    };
    manifest_executable(dir).is_some_and(|m| name.eq_ignore_ascii_case(m))
}

/// `mudskipper doctor`: what the launcher makes of this PC, printed (the
/// same as the launcher acts on), from this program's folder or `from`.
pub(crate) fn doctor(from: Option<PathBuf>) -> Result<()> {
    let here = from.unwrap_or_else(here);
    let pc = mudskipper_hle::maker::pc();
    println!("{}", window::found().line);
    let carried = provide_dlss();
    let saved = Choices::read(&read("launcher.txt"), &read("overlay.txt"));
    let c = Choices { maker: choices::Maker::of_this_pc(), ..saved.clone() };
    let card = pc.card.as_ref().map_or_else(|| "none found".to_owned(), |(_, name, _)| name.clone());
    // (An AMD card's Engine choice, 2026-12-10, went with CMAC for AMD on
    // 2026-12-11: an AMD card plays Mudskipper's engine alone.)
    let engine = if cmac::chosen(&c) {
        "cmac (every card but AMD's)"
    } else if c.plays_mudskipper() {
        "Mudskipper (an AMD card)"
    } else {
        "Mudskipper (MUD_NV_ENGINE=mudskipper)"
    };
    println!("graphics card  {card}: {engine}");
    if cmac::chosen(&c) {
        match cmac::find(&here) {
            Ok(engine) => println!("cmac           {}", engine.describe()),
            Err(why) => println!("cmac           NOT FOUND, Mudskipper plays instead: {why}"),
        }
    }
    // Where DLSS's files come from (2026-12-06: carried in this program).
    if c.maker == choices::Maker::NvidiaRtx {
        match (carried, mudskipper_hle::modules::dlss::folder().filter(|d| d.join("nvngx_dlss.dll").is_file())) {
            (Some(dir), _) => println!("dlss           {} (carried in mudskipper.exe, unpacked)", dir.display()),
            (None, Some(dir)) => println!("dlss           {}", dir.display()),
            (None, None) => println!("dlss           NOT FOUND: FSR upscales and generates frames instead"),
        }
    }
    match game_to_play(&saved.exe, &here) {
        Some(game) if whole(&game) => {
            let how = if Path::new(&saved.exe) == game { "as chosen" } else { "found by itself" };
            println!("game           {} ({how})", game.display());
        }
        Some(game) => println!(
            "game           NOT WHOLE: {} has no MicrosoftGame.config naming it beside it. Fix: put mudskipper.exe in \
             the folder with the whole game and start it from there.",
            game.display()
        ),
        None => println!("game           NOT FOUND. Fix: put mudskipper.exe in the folder with the whole game and start it from there."),
    }
    let card = pc.card.as_ref().map(|(vendor, name, memory)| (*vendor, name.as_str(), *memory));
    let c = Choices { exe: game_to_play(&saved.exe, &here).map(|g| g.to_string_lossy().into_owned()).unwrap_or_default(), ..c };
    // Other programs holding the card's memory (2026-12-06), as at Play.
    // (Readings larger than the card left out, 2026-12-08: memory::card_users.)
    let users = memory::card_users();
    match &users {
        Some(users) => {
            let top: Vec<String> = users.iter().take(4).map(|(who, b)| format!("{who} {} MB", b >> 20)).collect();
            println!("card memory    held by other programs: {}", if top.is_empty() { "none".to_owned() } else { top.join(", ") });
        }
        None => println!("card memory    the system's counters cannot be read"),
    }
    // What this PC gives the game and what to set (2026-12-06, the user:
    // "a way to let users know how much they should allocate").
    if let Some(p) = memory::this_pc(&c, users.as_deref().unwrap_or_default()) {
        println!("card memory    {}", memory::advice(&c, &p));
    }
    let (mut found, _) = doctor::before_play(&c, card);
    found.extend(doctor::sharing(&c, card, users.as_deref().unwrap_or_default()));
    // The page file and the disk (S3.6, 2026-12-06): always told here; Play
    // asks about them only with MUD_PREPLAY_SYSTEM=1.
    let system = doctor::system_now();
    if system.is_empty() {
        println!("page file/disk nothing to tell");
    } else {
        println!("page file/disk {}", doctor::message(&system).replace('\n', "\n               "));
    }
    if found.is_empty() {
        println!("choices        nothing to fix");
    } else {
        println!("choices        will not work well here (the launcher offers the fixes at Play):\n{}", doctor::message(&found));
    }
    // The newest run's own output (2026-12-12, `latest_output`).
    let last = home().map(|h| doctor::tail(&latest_output(&h.join("logs")), 256 << 10)).unwrap_or_default();
    match doctor::explain(&last, None) {
        Some(f) => println!("last run       {}\n               Fix: {}", f.issue, f.fix),
        None if last.is_empty() => println!("last run       none yet"),
        None => println!("last run       nothing known went wrong"),
    }
    Ok(())
}

/// Chooses the display language as the F1 menu does (`MUD_LANGUAGE`, else
/// what the menu kept in `overlay.txt`, else Windows' own).
fn choose_language() {
    use mudskipper_core::i18n;
    let value = std::env::var(i18n::LANGUAGE)
        .ok()
        .or_else(|| choices::lines(&read("overlay.txt")).remove(i18n::LANGUAGE))
        .unwrap_or_default();
    i18n::set_language(&value);
}

/// Shows the launcher until it is closed.
pub(crate) fn run() -> Result<()> {
    // 2026-12-17. This local kit must never replace itself with a public build.
    update::set_trial_override(option_env!("MUD_COMPONENTS_HASH").is_some() || std::env::var_os("MUD_NV_TRIAL").is_some());
    // The CMAC Engine's files and saved names under its own name, once, before anything reads them
    // (2026-12-12: the user asked for the engine's old name gone everywhere, its local data too).
    if let Ok(home) = home() {
        legacy::migrate(&home);
    }
    choose_language();
    tracing::info!(found = %window::found().line, "the launcher's PC");
    // Which packs ride in this exe (2026-12-14: release 1.5.4 lacked the ray
    // tracing shaders and nothing said so): cmac, dlss, fsr, rt.
    let inside = cmac::pack::inside();
    if inside.contains(&"rt") {
        tracing::info!(packs = %inside.join(", "), "files packed in mudskipper.exe");
    } else {
        tracing::warn!(
            packs = %inside.join(", "),
            "files packed in mudskipper.exe: not the AMD ray tracing shaders (host ray tracing stays off without a \
             shader-replace folder beside the exe)"
        );
    }
    provide_dlss();
    window::run()
}

/// The folder of host ray tracing's replacement shaders carried in this
/// program, unpacked under `%LOCALAPPDATA%\mudskipper\shader-replace\<hash>`
/// the first time (2026-12-14); `None` where it carries none or they could
/// not be unpacked (said in the log). `mudskipper_gpu::rt::replace` asks
/// for it only when it reads the shaders, after the folder beside the exe
/// (`main` hands it this).
pub(crate) fn rt_replacements() -> Option<PathBuf> {
    match home().and_then(|h| cmac::pack::rt_unpacked(&h)) {
        Ok(dir) => dir,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "host ray tracing: the shaders packed in mudskipper.exe could not be unpacked");
            None
        }
    }
}

/// `mudskipper.exe packs` (2026-12-14): each pack this program carries, its
/// files and their size, one line each; an error where a pack named in
/// `require` (`cmac`, `dlss`, `fsr`, `rt`) holds nothing, so a release
/// check can refuse an exe built without, say, the ray tracing shaders.
pub(crate) fn packs(require: &[String]) -> Result<()> {
    let listed = cmac::pack::listing()?;
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    for l in &listed {
        if l.files == 0 {
            println!("{:<5} not carried", l.name);
        } else {
            println!("{:<5} {:>4} files {:>8.1} MB ({:.1} MB packed)", l.name, l.files, mb(l.bytes), mb(l.packed));
        }
    }
    let mut missing = Vec::new();
    for name in require.iter().flat_map(|r| r.split(',')).map(str::trim).filter(|n| !n.is_empty()) {
        match listed.iter().find(|l| l.name.eq_ignore_ascii_case(name)) {
            Some(l) if l.files > 0 => {}
            Some(_) => missing.push(name.to_owned()),
            None => anyhow::bail!("no pack is called {name} (cmac, dlss, fsr, rt)"),
        }
    }
    anyhow::ensure!(missing.is_empty(), "mudskipper.exe was built without these packs: {}", missing.join(", "));
    Ok(())
}

/// NVIDIA's DLSS files where an NVIDIA RTX PC has none: the ones carried in
/// this program, unpacked under `%LOCALAPPDATA%\mudskipper\dlss-files` the
/// first time, and `MUD_DLSS_DIR` pointed at them for this program and every
/// run it starts (cmac's DLSS models, the AMD engine's Streamline files, the
/// window's DLSS label all read it). Added 2026-12-06: a launcher sent on
/// its own had no `dlss` folder beside it, so the friends' NVIDIA cards got
/// FSR in DLSS's place. A complete `dlss` folder beside the program (or one
/// `MUD_DLSS_DIR` names) is used as before; AMD and other cards are left
/// alone (no DLSS there). The folder used, where the pack's was.
fn provide_dlss() -> Option<PathBuf> {
    use mudskipper_hle::modules::dlss;
    if choices::Maker::of_this_pc() != choices::Maker::NvidiaRtx {
        return None;
    }
    if dlss::folder().is_some_and(|d| dlss::missing(&d).is_empty() && d.join("nvngx_dlss.dll").is_file()) {
        return None;
    }
    match home().and_then(|h| cmac::packed_dlss(&h)) {
        Ok(Some(dir)) => {
            tracing::info!(dir = %dir.display(), "DLSS: the files carried in mudskipper.exe (none beside it)");
            // SAFETY: at the launcher's start, before any thread of ours reads
            // the environment (the window's starts after this).
            unsafe { std::env::set_var("MUD_DLSS_DIR", &dir) };
            Some(dir)
        }
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "DLSS: the files carried in mudskipper.exe could not be unpacked; FSR instead");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dlss_files_are_copied_beside_the_program() {
        use mudskipper_hle::modules::dlss;
        let from = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let to = home.path().join("dlss");
        for name in dlss::FILES.iter().chain(["sl.pcl.dll", "nvngx_dlss.license.txt", "other.dll"].iter()) {
            std::fs::write(from.path().join(name), name).unwrap();
        }
        let interposer = from.path().join("sl.interposer.dll");
        let (copied, dir) = copy_dlss_files(&interposer, &to).unwrap();
        assert_eq!((copied, dir.as_path()), (6, to.as_path()));
        assert!(dlss::missing(&to).is_empty());
        assert!(to.join("sl.pcl.dll").is_file() && to.join("nvngx_dlss.license.txt").is_file());
        assert!(!to.join("other.dll").exists(), "only Streamline's files");
        // The folder itself picked: nothing to do.
        assert_eq!(copy_dlss_files(&to.join("sl.interposer.dll"), &to).unwrap().0, 0);
        // One of the four missing: nothing is copied.
        std::fs::remove_file(from.path().join("sl.dlss.dll")).unwrap();
        let again = home.path().join("again");
        assert!(copy_dlss_files(&interposer, &again).is_err());
        assert!(!again.exists());
    }

    /// A package's manifest naming `exe`, as a GDK package writes it.
    fn manifest(exe: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<Game configVersion=\"1\">\n  <ExecutableList>\n    \
             <Executable Name=\"{exe}\" Id=\"Game\" OverrideDisplayName=\"x\" />\n  </ExecutableList>\n</Game>\n"
        )
    }

    #[test]
    fn a_manifest_in_utf16_or_with_a_byte_order_mark_is_read() {
        let text = manifest("game.exe");
        let mut le = vec![0xFF, 0xFE];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(executable_in(&manifest_text(&le)).as_deref(), Some("game.exe"));
        let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(executable_in(&manifest_text(&be)).as_deref(), Some("game.exe"));
        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(text.as_bytes());
        assert_eq!(executable_in(&manifest_text(&utf8)).as_deref(), Some("game.exe"));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.exe"), b"MZ").unwrap();
        std::fs::write(dir.path().join("MicrosoftGame.config"), &le).unwrap();
        assert!(whole(&dir.path().join("game.exe")), "a whole game with a UTF-16 manifest");
        assert!(!has_dlls(dir.path()));
        std::fs::write(dir.path().join("a.dll"), b"MZ").unwrap();
        assert!(has_dlls(dir.path()));
    }

    #[test]
    fn the_manifest_names_the_games_executable() {
        assert_eq!(executable_in(&manifest("game.exe")).as_deref(), Some("game.exe"));
        // `OverrideDisplayName` before `Name`, single quotes, a path in it.
        let text = "<ExecutableList><Executable OverrideDisplayName='y' Name='bin\\Play.exe'/></ExecutableList>";
        assert_eq!(executable_in(text).as_deref(), Some("Play.exe"));
        assert_eq!(executable_in("<Game><ExecutableList/></Game>"), None);
        assert_eq!(executable_in(""), None);
    }

    /// 2026-12-13: a PC game the Xbox app installed (`TargetDeviceFamily="PC"`)
    /// is never the game; a console package's executable is, and one listed
    /// after a PC one too.
    #[test]
    fn a_pc_games_package_is_never_the_game() {
        let pc = "<Game configVersion=\"0\"><ExecutableList><Executable Name=\"Stub.exe\" Id=\"Game\" \
                  TargetDeviceFamily=\"PC\" IsDevOnly=\"false\" /></ExecutableList></Game>";
        assert_eq!(executable_in(pc), None);
        assert!(for_pc_only(pc));
        let desktop = "<ExecutableList><Executable Name='a.exe' TargetDeviceFamily='Windows.Desktop'/></ExecutableList>";
        assert_eq!(executable_in(desktop), None);
        let console = "<ExecutableList><Executable Name=\"game.exe\" Id=\"G\" TargetDeviceFamily=\"Scarlett\" \
                       OverrideDisplayName=\"x\" /></ExecutableList>";
        assert_eq!(executable_in(console).as_deref(), Some("game.exe"));
        assert!(!for_pc_only(console));
        let both = "<ExecutableList><Executable Name=\"pc.exe\" TargetDeviceFamily=\"PC\"/>\
                    <Executable Name=\"one.exe\" TargetDeviceFamily=\"XboxOne\"/></ExecutableList>";
        assert_eq!(executable_in(both).as_deref(), Some("one.exe"));
        assert!(!for_pc_only(both));
        // No family named: taken, as before; and no manifest at all is not a PC game's.
        assert!(!for_pc_only(&manifest("game.exe")));
        assert!(!for_pc_only(""));
        // A PC game chosen before (the launcher's own pick until 2026-12-13) gives way to the whole game.
        let pc_dir = tempfile::tempdir().unwrap();
        std::fs::write(pc_dir.path().join("Stub.exe"), b"MZ").unwrap();
        std::fs::write(pc_dir.path().join("MicrosoftGame.config"), pc).unwrap();
        let stub = pc_dir.path().join("Stub.exe");
        assert!(!whole(&stub));
        let root = tempfile::tempdir().unwrap();
        let here = root.path().join("launcher");
        let game = here.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("game.exe"), b"MZ").unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), console).unwrap();
        assert_eq!(game_to_play(&stub.to_string_lossy(), &here), Some(game.join("game.exe")));
        assert_eq!(game_in(pc_dir.path()), None);
    }

    #[test]
    fn a_whole_game_near_the_launcher_is_found_without_choosing_it() {
        const EXE: &str = "game.exe";
        let make = |dir: &Path, whole_game: bool| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(EXE), b"MZ").unwrap();
            if whole_game {
                std::fs::write(dir.join("MicrosoftGame.config"), manifest(EXE)).unwrap();
            }
        };
        // The RX 9070 XT's Downloads: the launcher beside a lone copy, the whole game in a folder under it.
        let downloads = tempfile::tempdir().unwrap();
        let here = &downloads.path().join("Downloads");
        make(here, false);
        let game = here.join("dev software").join("game");
        make(&game, true);
        assert_eq!(game_to_play("", here), Some(game.join(EXE)));
        // A whole game chosen elsewhere wins over the lone copy beside it.
        let elsewhere = tempfile::tempdir().unwrap();
        make(elsewhere.path(), true);
        let chosen = elsewhere.path().join(EXE);
        assert_eq!(game_to_play(&chosen.to_string_lossy(), here), Some(chosen.clone()));
        // A whole game beside the launcher wins over everything.
        let beside = tempfile::tempdir().unwrap();
        make(beside.path(), true);
        assert_eq!(game_to_play(&chosen.to_string_lossy(), beside.path()), Some(beside.path().join(EXE)));
        // Nothing whole anywhere: the lone copy chosen, so that the run says what is missing.
        // (Two levels down in a folder of its own: the temporary folder's others are not looked at.)
        let root = tempfile::tempdir().unwrap();
        let lone = root.path().join("a").join("lone");
        make(&lone, false);
        assert_eq!(game_to_play(&lone.join(EXE).to_string_lossy(), &lone), Some(lone.join(EXE)));
        let empty = root.path().join("b").join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(game_to_play("", &empty), None);
        // A whole game in a folder beside the launcher's.
        let side = root.path().join("b").join("game");
        make(&side, true);
        assert_eq!(game_to_play("", &empty), Some(side.join(EXE)));
    }

    #[test]
    fn a_lone_game_executable_is_not_the_whole_game() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("game.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(!whole(&exe), "the executable alone");
        std::fs::write(dir.path().join("MicrosoftGame.Config"), b"<Game/>").unwrap();
        assert!(!whole(&exe), "a manifest that names no executable");
        std::fs::write(dir.path().join("MicrosoftGame.Config"), manifest("GAME.EXE")).unwrap();
        assert!(whole(&exe), "named by the manifest (in any case)");
        assert!(!whole(&dir.path().join("gone.exe")));
        // Another executable in the same folder is not the game.
        let other = dir.path().join("other.exe");
        std::fs::write(&other, b"MZ").unwrap();
        assert!(!whole(&other));
        // (vodka v0.9.0: the ending Windows hides. Its own name goes first.)
        let txt = dir.path().join("microsoftgame.Config.TXT");
        std::fs::write(&txt, manifest("other.exe")).unwrap();
        assert!(whole(&exe) && !whole(&other));
        std::fs::remove_file(dir.path().join("MicrosoftGame.Config")).unwrap();
        assert!(whole(&other) && !whole(&exe));
    }

    #[test]
    fn quotes_windows_arguments_and_builds_env_block() {
        assert_eq!(quote_arg("warm"), "warm");
        assert_eq!(quote_arg("--used"), "--used");
        assert_eq!(quote_arg(r"C:\My Games\mudskipper.exe"), r#""C:\My Games\mudskipper.exe""#);
        assert_eq!(quote_arg(r#"a "b" c\"#), r#""a \"b\" c\\""#);

        let mut env = BTreeMap::new();
        env.insert("B".into(), ("B".into(), "2".into()));
        env.insert("A".into(), ("a".into(), "1".into()));
        let block = env_block(&env);
        let decoded = String::from_utf16(&block).unwrap();
        assert_eq!(decoded, "a=1\0B=2\0\0");
    }

    #[test]
    fn spawns_child_in_new_console_without_os_error_50() {
        let mut env = BTreeMap::new();
        for (k, v) in std::env::vars_os() {
            let name = k.to_string_lossy().into_owned();
            env.insert(name.to_uppercase(), (name, v.to_string_lossy().into_owned()));
        }
        let comspec = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
        let code = run_in_new_console(Path::new(&comspec), &["/c", "exit", "0"], &env, Path::new(""))
            .expect("CreateProcessW with CREATE_NEW_CONSOLE should not fail with os error 50");
        assert_eq!(code, 0);
    }

    /// The loading review (2026-12-12): the jobs before the game, as the
    /// game's line of launch times names them.
    #[test]
    fn the_jobs_before_the_game_are_named_with_their_seconds() {
        let mut folded = String::new();
        launch_step(&mut folded, Job::Shaders, true, 2.04);
        assert_eq!(folded, "shaders and warm 2.0 s");
        let mut steps = String::new();
        launch_step(&mut steps, Job::Shaders, false, 1.24);
        launch_step(&mut steps, Job::Warm, false, 0.96);
        launch_step(&mut steps, Job::Play, false, 40.0);
        assert_eq!(steps, "shaders 1.2 s, warm 1.0 s");
        let mut env = BTreeMap::new();
        *LAUNCH.lock().unwrap() = (1_797_035_781_000, steps);
        launch_env(&mut env);
        assert_eq!(env["MUD_LAUNCH_AT_MS"].1, "1797035781000");
        assert_eq!(env["MUD_LAUNCH_STEPS"].1, "shaders 1.2 s, warm 1.0 s");
    }

    /// "Always compile pipelines before playing" (2026-12-13): off, both
    /// engines make what is left beside the game, the controls answering; on,
    /// both hold the start screen's input until the pipelines are made (the
    /// "compile all" notice answers a press). The same on AMD and NVIDIA.
    #[test]
    fn always_compile_holds_the_start_screen_on_both_engines() {
        assert_eq!(compile_switch(false), ("MUD_PLAY_COMPILE", "1"));
        assert_eq!(cmac::compile_switch(false), ("CMAC_PLAY_COMPILE", "1"));
        assert_eq!(compile_switch(true), ("MUD_PRELOAD_ALL", "1"));
        assert_eq!(cmac::compile_switch(true), ("CMAC_STARTUP_INPUT", "0"));
    }

    /// `MUD_WARM_FOLD`: Translate followed by Warm (used) is one process,
    /// the warm's progress shown as the next step's.
    #[test]
    fn translate_and_warm_used_fold_into_one_process() {
        assert!(foldable(&[Job::Shaders, Job::Warm, Job::Play]));
        assert!(!foldable(&[Job::Shaders, Job::WarmAll, Job::Play]), "warm all stays its own job");
        assert!(!foldable(&[Job::Shaders]) && !foldable(&[Job::Warm, Job::Shaders]));
        let warm = "PROGRESS warm 3 10 2 1 0";
        assert!(shown_as(Job::Shaders, 1, true, warm) == (Job::Warm, 2));
        assert!(shown_as(Job::Shaders, 1, true, "PROGRESS shaders 1 2 3 0") == (Job::Shaders, 1));
        assert!(shown_as(Job::Shaders, 1, false, warm) == (Job::Shaders, 1));
        let p = parse_progress(warm, Job::Warm, 2, 2).unwrap();
        assert_eq!((p.step, p.done, p.total), (2, 3, 10));
    }

    #[test]
    fn parses_cache_status_and_progress_lines() {
        assert_eq!(
            parse_cache_status("CACHE_STATUS shaders_fresh=0 shaders_any=0 shaders_count=0 used_total=0 used_missing=0 known_total=0 known_missing=0 fp=abc"),
            Some(CacheHealth::Cold)
        );
        let stale = parse_cache_status(
            "CACHE_STATUS shaders_fresh=0 shaders_any=1 shaders_count=0 used_total=2100 used_missing=1842 known_total=84000 known_missing=84000 fp=abc",
        )
        .unwrap();
        assert!(matches!(stale, CacheHealth::NeedsWork(_)));
        assert!(stale.needs_shaders() && stale.needs_warm());

        let warm = parse_cache_status(
            "CACHE_STATUS shaders_fresh=1 shaders_any=1 shaders_count=15000 used_total=2100 used_missing=0 known_total=84000 known_missing=81900 fp=abc",
        )
        .unwrap();
        assert!(matches!(warm, CacheHealth::Warm(_)));
        assert!(!warm.needs_shaders() && !warm.needs_warm());

        // S1.3b (2026-12-06): the driver's cache lost, every pipeline to make.
        let lost = parse_cache_status(
            "CACHE_STATUS shaders_fresh=1 shaders_any=1 shaders_count=15000 used_total=2100 used_missing=2100 known_total=84000 known_missing=84000 fp=abc driver_cache_lost=1",
        )
        .unwrap();
        assert!(matches!(lost, CacheHealth::NeedsWork(c) if c.driver_cache_lost && c.known_missing == 84_000));
        assert!(lost.needs_warm());

        let p = parse_progress("PROGRESS shaders 18 42 14200 12", Job::Shaders, 1, 2).unwrap();
        assert_eq!((p.step, p.steps, p.done, p.total), (1, 2, 18, 42));
        assert!(p.detail.contains("14,200") && p.detail.contains("18 / 42") && p.detail.contains("12s"));

        let w = parse_progress("PROGRESS warm 1280 2000 420 860 75", Job::Warm, 2, 2).unwrap();
        assert_eq!((w.done, w.total), (1280, 2000));
        assert!(w.detail.contains("1,280 / 2,000") && w.detail.contains("420 cached") && w.detail.contains("1m 15s"));
    }

    /// (2026-12-10) The Console page's line for how a job ended.
    #[test]
    fn the_consoles_line_says_how_a_job_ended() {
        use console::Level::{Error, Plain};
        assert_eq!(ended(Job::Play, &Ok(0), false), (Plain, "=== The game: finished ===".to_owned()));
        assert_eq!(ended(Job::Warm, &Ok(CANCELLED_CODE), true), (Plain, "=== Warming the pipelines you have used: ended by PLAY NOW ===".to_owned()));
        assert_eq!(ended(Job::Shaders, &Ok(CANCELLED_CODE), false), (Plain, "=== Translating shaders: stopped ===".to_owned()));
        assert_eq!(ended(Job::Play, &Ok(0xC000_0005), false), (Error, "=== The game: ended with exit code 0xC0000005 ===".to_owned()));
        let (level, said) = ended(Job::Play, &Err(anyhow::anyhow!("no such file").context("CMAC could not be started")), false);
        assert_eq!((level, said.as_str()), (Error, "=== The game: not started: CMAC could not be started: no such file ==="));
    }
}
