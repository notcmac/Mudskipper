//! The launcher: what `mudskipper.exe` shows when it is started without
//! arguments (from Explorer, next to the game). It chooses what a run gets
//! ([`choices`]), has the CMAC Engine prepare its shaders and pipelines, and
//! starts the game with it (`cmac.exe`, on every card since 2026-12-22).

/// The saves, backed up before every Play (2026-12-10).
mod backup;
mod choices;
mod comfort;
/// The compile-before-play question (the master plan's S2.2, 2026-12-06).
mod compile;
/// One countdown for everything Play does before the game (2026-12-19). Its
/// time left is no longer shown (the owner: (words left out)
///); it still learns each kind of work's cost for the log.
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
/// This PC as the launcher sees it: card, processor, RAM, card users, DLSS folder
/// (ported from Mudskipper's AMD engine, 2026-12-22).
pub(crate) mod pc;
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
/// Sending a problem report by itself, and what may not be in one
/// (2026-12-26).
mod reportsend;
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

#[cfg(test)]
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::{Context, Result};
use choices::Choices;
use windows_sys::Win32::Foundation::HWND;

/// The game's executable as the launcher's texts say it. Its file name is
/// read from the package's manifest ([`manifest_executable`]), never
/// written here: the repository names no game file (the user, 2026-12-06).
const TITLE: &str = "the game's executable";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CANCELLED_CODE: u32 = 0xC000_013A;
static BUSY: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);

static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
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

/// Terminates the active headless build/warm job tree (if any). A game that
/// runs already is asked to close instead, never ended at once ([`stop`],
/// 2026-12-22): a Cancel in the moment it was being started reaches it so.
fn cancel() {
    CANCELLED.store(true, Ordering::Release);
    stop::request();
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
    true
}

/// The compile-before-play question for a start with `c` (`compile`), or
/// `None` where there are too few pipelines to ask about: cmac's list
/// against its blobs on disk (`cmac::to_compile`).
fn compile_question(c: &Choices) -> Option<compile::Question> {
    // (The second engine makes its own, with its own bar, 2026-12-26.)
    if cmac::native::chosen(c) {
        return None;
    }
    let home = home().ok()?;
    let engine = cmac::find(&here()).ok()?;
    let missing = cmac::to_compile(&engine, c, &home);
    let no_play_now = cmac::no_play_now(&engine, missing);
    compile::Question::new(compile::Engine::Cmac, missing, &home, no_play_now)
}

/// Checks the engine's pipeline cache asynchronously for `c`'s settings.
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

/// The CMAC Engine's own cache (`cmac::cache_health`).
fn probe_cache_sync(c: &Choices) -> Result<CacheHealth> {
    if cmac::native::chosen(c) {
        return Ok(cmac::native::health(&home()?));
    }
    let engine = cmac::find(&here()).map_err(|why| anyhow::anyhow!(why))?;
    Ok(cmac::cache_health(&engine, c, &home()?))
}

/// What a start does. (The AMD engine's shader translation job went with
/// that engine, 2026-12-22.)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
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
            Job::Warm => "warm",
            Job::WarmAll => "warm-all",
            Job::PackSave => "pack-save",
            Job::PackUse => "pack-use",
            Job::Play => "play",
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
/// beside this program (`crate::launcher::pc::dlss::folder`): the four
/// DLSS Super Resolution needs, the frame generation and pacing ones where
/// they are there too, and NVIDIA's licence texts. Nothing is downloaded.
/// How many files were copied, and where to (none where `to` is the folder
/// picked).
pub(super) fn copy_dlss_files(interposer: &Path, to: &Path) -> Result<(usize, PathBuf)> {
    use crate::launcher::pc::dlss;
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

/// Does `jobs` one after the other, up to the first that fails.
fn start(window: HWND, jobs: Vec<Job>, c: Choices) {
    // (`SeqCst`: a library reset sets its flag, then looks here; `cmac::learning::wait_for_reset`.)
    if BUSY.swap(true, Ordering::SeqCst) {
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
    let target = window as usize;
    std::thread::spawn(move || {
        // A library reset started before this start: done first (review waves 0-2).
        cmac::learning::wait_for_reset();
        // VISE's kit in place before either engine starts it (2026-12-18).
        if jobs.contains(&Job::Play) {
            window::library::vise_ready();
        }
        let (mut code, mut last) = (0u32, Job::Play);
        for job in jobs {
            if CANCELLED.load(Ordering::Acquire) {
                code = CANCELLED_CODE;
                break;
            }
            // Play now (2026-12-06, `compile`): what was still to come
            // before the game is left out. (Cmac's passes are in its Play
            // job; they read the flag there.)
            if job != Job::Play && PLAY_NOW.load(Ordering::Acquire) {
                continue;
            }
            last = job;
            if job == Job::Play {
                window::progress(target as HWND, None);
            }
            let mut said = mudskipper_core::i18n::format("launcher.status.running", &[&job.title()]);
            // The game waits at its start screen for a press (2026-12-07: no
            // longer skipped, `choices::skip_intro`); said, so that it is not
            // taken for a hang as on a friend's PC on 6 Dec.
            if job == Job::Play && !choices::skip_intro(&c) {
                said = format!("{said} {}", mudskipper_core::i18n::format("launcher.status.press_start", &[]));
            }
            window::status(target as HWND, &said);
            // The Console page's own two lines around a job's output: which
            // job this is, and how it ended (2026-12-10; in the console
            // only, the log files are as they were).
            console::note(console::Level::Plain, &format!("=== {} ===", job.name()));
            let began = std::time::Instant::now();
            let how = one(job, &c, target as HWND);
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

fn one(job: Job, c: &Choices, window: HWND) -> Result<u32> {
    // (What the game before it ended with is no longer told, 2026-12-22.)
    stop::forget();
    let game = Path::new(&c.exe);
    let dir = game.parent().filter(|p| p.is_dir()).context("The game's executable was not found.")?;
    // A PC game's folder is refused with words that say so (2026-12-13: a
    // Windows game the Xbox app installed, started in the game's place, was
    // told as an antivirus stopping it; the user: (words left out)
    //). The launcher no longer finds one by itself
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
    let here = here();
    // Each job's output in a file of its own from its start (2026-12-12,
    // `start_output`); `launcher-output.txt` is a second name of it.
    let log_path = start_output(&home.join("logs"), job);
    // 2026-12-17. End presence on every Play exit, including a failed start.
    let _presence = if job == Job::Play {
        presence::set_enabled(presence::wanted(c));
        presence::playing()
    } else {
        None
    };
    // One engine for both makers (2026-12-22): the CMAC Engine plays on every
    // card. An AMD card it cannot run on, or a launcher without its files,
    // stops here with why.
    if let Some(why) = cmac::amd_cannot_play(c) {
        anyhow::bail!(why);
    }
    let engine = cmac::find(&here).map_err(|why| anyhow::anyhow!("The CMAC engine's files were not found: {why}"))?;
    // The engine chosen in Settings (2026-12-26, `cmac::native`).
    let native = cmac::native::chosen(c);
    match job {
        Job::Play => {
            // (Saves the other engine still has, after a start that was cut short.)
            if let Some(line) = cmac::native::before_any_play(&home)? {
                console::note(console::Level::Plain, &format!("saves: {line}"));
            }
            back_up_saves(c, &home);
            // The saves choice after the backup (2026-12-12, `saves`).
            choose_saves(c, &home)?;
            let instead = if native {
                match cmac::native::play(&engine, c, game, &home, &log_path, window)? {
                    cmac::native::Played::Ended(code) => return Ok(code),
                    cmac::native::Played::CouldNotStart(why) => {
                        tracing::warn!("{} did not start: {why}", cmac::native::NAME);
                        window::toast(window, &mudskipper_core::i18n::format("launcher.engine.fell_back", &[&cmac::native::NAME, &why]));
                        Some(why)
                    }
                }
            } else {
                None
            };
            cmac::play(&engine, c, game, &home, &log_path, window, instead.as_deref())
        }
        Job::Warm | Job::WarmAll if native => cmac::native::ready(&engine, c, game, &home, &log_path, window),
        // Warm Used and Warm All make cmac's own pipelines ahead (its
        // preload passes, without the game) since 2026-12-08.
        Job::Warm | Job::WarmAll => cmac::warm(&engine, c, game, &home, &log_path, window),
        Job::PackSave | Job::PackUse => cmac::cachepack::run(&engine, c, game, &home, &log_path, window, job == Job::PackSave),
    }
}

/// Backs up the saves of the engine about to play ([`backup`]; `cmac_plays`:
/// cmac's own, else Mudskipper's, where `MUD_DATA_DIR` puts them). What was
/// done, for the run's output; `None` when switched off or there were none.
fn back_up_saves(c: &Choices, home: &Path) -> Option<String> {
    let settings = c.settings(false);
    if !backup::enabled(&settings) {
        return None;
    }
    let (engine, data) = saves_place(home);
    let done = backup::before_play(engine, &data, home, &local_stamp(std::time::SystemTime::now()));
    if let Some(line) = &done {
        tracing::info!("saves backup: {line}");
    }
    done
}

/// The engine's name for its saves and its data folder, where its titles'
/// `saves` are: the CMAC Engine's own. (Out of `back_up_saves` on
/// 2026-12-12, for the saves choice too.)
fn saves_place(home: &Path) -> (&'static str, PathBuf) {
    ("cmac", home.join("cmac").join("data"))
}

/// Where Mudskipper's AMD engine kept its saves (`MUD_DATA_DIR`, else
/// `home\data`): kept after that engine went (2026-12-22) as a place to
/// import saves from (`window::library`) and for `cmac::seed_saves`.
fn amd_engine_saves(c: &Choices, home: &Path) -> PathBuf {
    let named = c.settings(false).get("MUD_DATA_DIR").cloned().or_else(|| std::env::var("MUD_DATA_DIR").ok());
    named.filter(|v| !v.trim().is_empty()).map_or_else(|| home.join("data"), PathBuf::from)
}

/// The saves choice for this Play (2026-12-12, the to-do list: "have an
/// option to pick your save in settings before you play"; `saves`): a fresh
/// game or an imported save, after the backup. What was done, for the run's
/// output and the Console page; `None` with neither chosen. Where the saves
/// could not be changed the game is not started: a fresh game asked for and
/// played over the old saves could write over them.
fn choose_saves(c: &Choices, home: &Path) -> Result<Option<String>> {
    if !c.fresh_game && !c.import_save {
        return Ok(None);
    }
    let (engine, data) = saves_place(home);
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
/// logs (the user: (words left out)). About 0.1-2 MB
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
/// logs ((words left out)). On the NVIDIA engine a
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
        let first = start_output(dir.path(), Job::Warm);
        std::fs::write(&first, "warm's output").unwrap();
        assert_eq!(std::fs::read_to_string(&latest).unwrap(), "warm's output");
        let second = start_output(dir.path(), Job::Play);
        assert_ne!(first, second);
        assert!(second.file_name().unwrap().to_string_lossy().ends_with("-play.txt"), "{second:?}");
        // The game writes through the run's file as `cmac::play` does.
        std::fs::File::create(&second).unwrap().write_all(b"the game's output").unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "warm's output", "the earlier run's file is as it was");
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
    // launcher's own, and kept (2026-12-11, the user: (words left out)
    //, then "the fps cap in the f1 menu doesnt work needs to be same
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
/// (words left out)). A console package names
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
/// another drive (the user: (words left out));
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
    let pc = crate::launcher::pc::pc();
    println!("{}", window::found().line);
    let carried = provide_dlss();
    let saved = Choices::read(&read("launcher.txt"), &read("overlay.txt"));
    let c = Choices { maker: choices::Maker::of_this_pc(), ..saved.clone() };
    let card = pc.card.as_ref().map_or_else(|| "none found".to_owned(), |(_, name, _)| name.clone());
    println!("graphics card  {card}: cmac (one engine for every card since 2026-12-22)");
    if let Some(why) = cmac::amd_cannot_play(&c) {
        println!("cmac           CANNOT PLAY: {why}");
    }
    match cmac::find(&here) {
        Ok(engine) => println!("cmac           {}", engine.describe()),
        Err(why) => println!("cmac           NOT FOUND: {why}"),
    }
    // Where DLSS's files come from (2026-12-06: carried in this program).
    if c.maker == choices::Maker::NvidiaRtx {
        match (carried, crate::launcher::pc::dlss::folder().filter(|d| d.join("nvngx_dlss.dll").is_file())) {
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
    // (words left out)).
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

/// The track `track` of the scene tool, and the choices as they are, for flights begun from the
/// command line.
fn flown_here(track: &str) -> Result<(usize, Choices)> {
    use benchmark::tool;
    choose_language();
    let at = tool::track_at(track).with_context(|| format!("no such track: {track} (there are {})", tool::TRACKS.join(", ")))?;
    anyhow::ensure!(tool::place().is_some(), "the scene tool is not installed: download it on the launcher's Benchmark page");
    provide_dlss();
    let saved = Choices::read(&read("launcher.txt"), &read("overlay.txt"));
    let exe = game_to_play(&saved.exe, &here()).filter(|g| whole(g)).context("the game was not found: choose its folder in the launcher")?;
    Ok((at, Choices { maker: choices::Maker::of_this_pc(), exe: exe.to_string_lossy().into_owned(), ..saved }))
}

/// `mudskipper tune` (2026-12-24, [`benchmark::tune`]): the shaders this PC's card runs faster in
/// another version, found by flights and used by Play; with `forget` taken away again.
pub(crate) fn tune_here(track: &str, forget: bool) -> Result<()> {
    let own = home()?.join("cmac");
    if forget {
        return benchmark::tune::forget(&own);
    }
    let (at, c) = flown_here(track)?;
    match benchmark::tune::tune(&c, at, &own, &|_| ())? {
        benchmark::tune::Outcome::Better { from, to, shaders } => {
            println!("{from:.1} FPS before, {to:.1} FPS now: {:+.1} FPS with {shaders} shaders changed. Play uses them from now on.", to - from);
            println!("To take it back: mudskipper tune --forget");
        }
        benchmark::tune::Outcome::Same { from, to } => println!("{from:.1} FPS now, {to:.1} FPS with the best list: not better, so nothing was changed."),
        benchmark::tune::Outcome::Nothing => println!("No shader is faster the other way on this card: nothing was changed."),
    }
    Ok(())
}

/// `mudskipper benchmark` (2026-12-23): the Benchmark page's scene flight with
/// the choices as they are, from the command line; its figures printed.
pub(crate) fn benchmark_here(track: &str, repeats: u32, warm: bool, uncapped: bool, extra: &str, engine: Option<&str>) -> Result<()> {
    use benchmark::{How, Plan, tool};
    let (at, mut c) = flown_here(track)?;
    match engine {
        None => {}
        Some("cmac") => c.native_engine = false,
        Some("native") => {
            c.native_engine = true;
            anyhow::ensure!(cmac::native::chosen(&c), "{} cannot play here: it needs an NVIDIA RTX card and a launcher that has it", cmac::native::NAME);
        }
        Some(other) => anyhow::bail!("no such engine: {other} (there are cmac and native)"),
    }
    c.extra = benchmark::with_switches(&c.extra, extra);
    let plan = Plan { how: How::Track(at), repeats: repeats.clamp(1, 5), seconds: 0, warm, uncapped, variants: Vec::new() };
    println!("{}: about {} min a run", tool::track_name(tool::TRACKS[at]), tool::minutes(at));
    let made = benchmark::run_here(&c, &plan)?;
    println!("{}", benchmark::as_text(&made));
    for e in &made {
        println!("{}  {}  {}", e.status.text(), e.note, benchmark::folder()?.join(&e.id).display());
    }
    anyhow::ensure!(!made.is_empty() && made.iter().all(benchmark::Entry::whole), "the benchmark did not finish");
    Ok(())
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
    // Which packs ride in this exe (2026-12-14): cmac, dlss, fsr, vise.
    let inside = cmac::pack::inside();
    if inside.contains(&"cmac") {
        tracing::info!(packs = %inside.join(", "), "files packed in mudskipper.exe");
    } else {
        tracing::warn!(packs = %inside.join(", "), "files packed in mudskipper.exe: not the CMAC Engine (a cmac folder beside the exe is needed)");
    }
    provide_dlss();
    window::run()
}

/// `mudskipper.exe packs` (2026-12-14): each pack this program carries, its
/// files and their size, one line each; an error where a pack named in
/// `require` (`cmac`, `dlss`, `fsr`, `vise`) holds nothing, so a release
/// check can refuse an exe built without, say, the CMAC Engine.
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
            None => anyhow::bail!("no pack is called {name} (cmac, dlss, fsr, vise)"),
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
    use crate::launcher::pc::dlss;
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
        use crate::launcher::pc::dlss;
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

    /// (2026-12-10) The Console page's line for how a job ended.
    #[test]
    fn the_consoles_line_says_how_a_job_ended() {
        use console::Level::{Error, Plain};
        assert_eq!(ended(Job::Play, &Ok(0), false), (Plain, "=== The game: finished ===".to_owned()));
        assert_eq!(ended(Job::Warm, &Ok(CANCELLED_CODE), true), (Plain, "=== Warming the pipelines you have used: ended by PLAY NOW ===".to_owned()));
        assert_eq!(ended(Job::WarmAll, &Ok(CANCELLED_CODE), false), (Plain, "=== Warming every known pipeline: stopped ===".to_owned()));
        assert_eq!(ended(Job::Play, &Ok(0xC000_0005), false), (Error, "=== The game: ended with exit code 0xC0000005 ===".to_owned()));
        let (level, said) = ended(Job::Play, &Err(anyhow::anyhow!("no such file").context("CMAC could not be started")), false);
        assert_eq!((level, said.as_str()), (Error, "=== The game: not started: CMAC could not be started: no such file ==="));
    }
}
