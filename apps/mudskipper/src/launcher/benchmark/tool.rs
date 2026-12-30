//! It is not part of this program. Nothing of it is downloaded until the player presses its button, which says what it is, how large, and from
//! where; the archive is kept only where its SHA-256 is the pinned one. How it is started is another port's, with our engine's switches in
//! place of its own. 2026-12-22.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

use mudskipper_core::i18n::{format as tf, text as t};

use super::super::choices::Choices;
use super::super::update::json;
use super::super::{BUSY, CREATE_NO_WINDOW, addons, cmac};
use super::{Entry, Figures, How, Plan, Status, Step, stopping};

pub(in crate::launcher) const VERSION: &str = "0.7.3";
const PACKAGE: &str = "virage-v0.7.3-win-x64";
pub(in crate::launcher) const URL: &str = "https://github.com/VIrage-bench/VIrage/releases/download/v0.7.3/virage-v0.7.3-win-x64.zip";
/// The archive's SHA-256, taken from its makers' own release on 2026-12-23.
const PIN: &str = "157326c0b9a89ea5d6f0e2a7c1322a75779559e3c521ba218e2f1e714ef6be3d";
/// What the button says the download is.
pub(in crate::launcher) const SIZE_MB: &str = "6.4";
const LIMIT: u64 = 64 << 20;

/// Its tracks: the first three in `tracks`, the others in `tracks\zones`.
pub(in crate::launcher) const TRACKS: [&str; 10] = [
    "virage-reference",
    "atlantic",
    "atlantic-day-night",
    "abismo-key-road",
    "vice-city-downtown-1",
    "atlantic-coast",
    "port-gellhorn-road",
    "jason-house",
    "fast-drive",
    "emerald-spring",
];

/// About how long one run of each track takes (min): the game's start, the
/// way to each part of the track, and the flight.
const MINUTES: [u32; TRACKS.len()] = [11, 6, 12, 3, 3, 3, 3, 2, 2, 3];

pub(in crate::launcher) fn minutes(track: usize) -> u32 {
    MINUTES[track.min(MINUTES.len() - 1)]
}

/// About how much of [`MINUTES`] is the game's start, which a long flight has once (min).
const START: u32 = 2;

fn round(track: usize) -> u32 {
    minutes(track).saturating_sub(START).max(1)
}

/// How often a flight of about `asked` minutes goes over the track in its one game.
pub(in crate::launcher) fn rounds(track: usize, asked: u32) -> u32 {
    asked.div_ceil(round(track)).max(1)
}

/// About how long that flight takes, the game's start with it (min).
pub(in crate::launcher) fn long_minutes(track: usize, asked: u32) -> u32 {
    START + rounds(track, asked) * round(track)
}

/// When a long flight that is still not over is ended: the tool's own limit for the start, and
/// twice the time it should take.
fn longest(track: usize, asked: u32) -> Duration {
    Duration::from_secs(60 * u64::from(15 + 2 * long_minutes(track, asked)))
}

/// A long flight's name in the results: no track's, so that it is compared with its like alone.
pub(in crate::launcher) fn long_name(track: usize, asked: u32) -> String {
    format!("{}-{asked}-min", TRACKS[track.min(TRACKS.len() - 1)])
}

/// The name in a table's head, and whether it is a list's: `pass` and true for `[[pass]]`. (Not
/// for a line of numbers in a longer value.)
fn head(line: &str) -> Option<(&str, bool)> {
    let line = line.split('#').next()?.trim();
    let (name, list) = match line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
        Some(name) => (name.trim(), true),
        None => (line.strip_prefix('[')?.strip_suffix(']')?.trim(), false),
    };
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    plain.then_some((name, list))
}

/// The track file `text` with its list `times` times over: the zones of the tool's own three tracks
/// (`[[include]]`), or the passes of one zone (`[[passes]]`), both flown in order in one game. A
/// track without such a list is refused before the game starts, with the names of the parts it has.
fn repeated(text: &str, times: u32) -> Result<String> {
    let of_a_pass = |name: &str| matches!(name.split('.').next(), Some("include" | "pass" | "passes"));
    let (mut rest, mut passes) = (String::new(), String::new());
    let mut heads: Vec<&str> = Vec::new();
    let mut in_a_pass = false;
    for line in text.lines() {
        if let Some((name, list)) = head(line) {
            // (`[passes.a]` without a list before it: each has a name of its own, and none can be there twice.)
            in_a_pass = of_a_pass(name) && (!passes.is_empty() || (list && !name.contains('.')));
            if !heads.contains(&name) {
                heads.push(name);
            }
        }
        let to = if in_a_pass { &mut passes } else { &mut rest };
        to.push_str(line);
        to.push('\n');
    }
    ensure!(!passes.is_empty(), "this track cannot be flown over and over in one game: it has no list of passes (its parts: {})", heads.join(", "));
    Ok(rest + &passes.repeat(times as usize))
}

/// `text` with each zone it names (`track = "zones/jason-house"`, beside the track file in `folder`)
/// named by its whole path, so that the file can lie in another folder.
fn zones_in_full(text: &str, folder: &Path) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let zone = line.trim().strip_prefix("track = \"").and_then(|l| l.strip_suffix('"'));
        match zone.map(|zone| folder.join(zone)).filter(|zone| zone.with_extension("toml").is_file()) {
            Some(zone) => out.push_str(&format!("track = \"{}\"", zone.display().to_string().replace('\\', "/"))),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Writes the track file of a long flight into the result's folder `dir`; the tool's own is only read.
fn long_track(track: &Path, at: usize, asked: u32, dir: &Path) -> Result<PathBuf> {
    let text = std::fs::read_to_string(track).with_context(|| format!("reading {}", track.display()))?;
    let text = zones_in_full(&text, track.parent().unwrap_or(Path::new("")));
    let text = repeated(&text, rounds(at, asked)).with_context(|| track.display().to_string())?;
    let to = dir.join(format!("{}.toml", long_name(at, asked)));
    std::fs::write(&to, text).with_context(|| format!("writing {}", to.display()))?;
    Ok(to)
}

/// The place in [`TRACKS`] of the track `name`.
pub(in crate::launcher) fn track_at(name: &str) -> Option<usize> {
    TRACKS.iter().position(|t| t.eq_ignore_ascii_case(name.trim()))
}

/// A track's name as it is shown.
pub(in crate::launcher) fn track_name(track: &str) -> String {
    track
        .split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn tools() -> Result<PathBuf> {
    Ok(super::super::home()?.join("benchmark-tools"))
}

fn complete(dir: &Path) -> bool {
    ["virage.exe", "tools\\virage.dll", "manifest.json"].iter().all(|f| dir.join(f).is_file())
}

/// Where it is, once it is installed.
pub(in crate::launcher) fn place() -> Option<PathBuf> {
    tools().ok().map(|t| t.join(PACKAGE)).filter(|d| complete(d))
}

/// What the page shows of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::launcher) struct View {
    pub(in crate::launcher) installed: bool,
    /// Bytes so far, and of how many where known, while it downloads.
    pub(in crate::launcher) downloading: Option<(u64, Option<u64>)>,
    pub(in crate::launcher) failed: Option<String>,
}

static VIEW: Mutex<View> = Mutex::new(View { installed: false, downloading: None, failed: None });

fn with_view<R>(f: impl FnOnce(&mut View) -> R) -> R {
    f(&mut VIEW.lock().unwrap_or_else(|e| e.into_inner()))
}

pub(in crate::launcher) fn view() -> View {
    with_view(|v| v.clone())
}

pub(super) fn look() {
    let there = place().is_some();
    with_view(|v| v.installed = there);
}

/// Downloads and unpacks it: only ever at the player's press on its button.
pub(in crate::launcher) fn install(window: HWND) {
    static BUSY_HERE: AtomicBool = AtomicBool::new(false);
    if BUSY_HERE.swap(true, Ordering::AcqRel) {
        return;
    }
    with_view(|v| (v.downloading, v.failed) = (Some((0, None)), None));
    let target = window as usize;
    std::thread::spawn(move || {
        let went = fetch(target);
        with_view(|v| {
            v.downloading = None;
            v.failed = went.as_ref().err().map(|e| format!("{e:#}"));
        });
        look();
        BUSY_HERE.store(false, Ordering::Release);
        super::refresh(target);
    });
}

fn fetch(window: usize) -> Result<()> {
    let tools = tools()?;
    let to = tools.join(PACKAGE);
    if complete(&to) {
        return Ok(());
    }
    ensure!(!to.exists(), "{} is there but not whole: remove it and try again", to.display());
    let staging = tools.join(format!(".{PACKAGE}.new"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).with_context(|| format!("making {}", staging.display()))?;
    let went = (|| {
        addons::fetch_zip(URL, PIN, LIMIT, &staging, &mut |done, total| {
            with_view(|v| v.downloading = Some((done, total)));
            super::refresh(window);
        })?;
        let unpacked = staging.join(PACKAGE);
        ensure!(complete(&unpacked), "the archive is not whole");
        std::fs::rename(&unpacked, &to).with_context(|| format!("moving into {}", to.display()))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    went
}

/// A job object that ends its processes with it: the tool, and the game the
/// tool started.
pub(in crate::launcher) struct Tree(HANDLE);

impl Tree {
    pub(in crate::launcher) fn of(child: &std::process::Child) -> Option<Tree> {
        // SAFETY: a job of ours with the size it is given; the child's own handle.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size);
            AssignProcessToJobObject(job, child.as_raw_handle());
            Some(Tree(job))
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        // SAFETY: our own job, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// The launcher's one job at a time: Play waits while the tool plays.
struct Taken;

impl Taken {
    fn take() -> Result<Taken> {
        // (`SeqCst`, then a library reset on its way done first: `cmac::learning::wait_for_reset`.)
        ensure!(!BUSY.swap(true, Ordering::SeqCst), "the game or another job runs");
        cmac::learning::wait_for_reset();
        Ok(Taken)
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

/// Flies the track `at` with the choices `c`: the warm-up, then the runs,
/// each a start of the game by the tool. The figures go to `entry`.
pub(super) fn fly(window: usize, c: &Choices, at: usize, plan: &Plan, dir: &Path, entry: &mut Entry, say: &dyn Fn(Step)) -> Result<()> {
    let package = place().context("the scene tool is not installed")?;
    let name = TRACKS[at.min(TRACKS.len() - 1)];
    let track = package.join(if at < 3 { "tracks" } else { "tracks\\zones" }).join(format!("{name}.toml"));
    ensure!(track.is_file(), "the track is not there: {}", track.display());
    // (Its warm-up is over the track once.)
    let long = match plan.how {
        How::Long(_, asked) => Some((long_track(&track, at, asked, dir)?, longest(at, asked))),
        _ => None,
    };
    let _taken = Taken::take()?;
    // (Another launcher's game, or one started by hand: both would be measured.)
    ensure!(!super::super::pcchecks::running().iter().any(|p| p == "cmac.exe"), "{}", t("launcher.bench.busy"));
    let home = super::super::home()?;
    let engine = cmac::find(&super::super::here()).map_err(|why| anyhow::anyhow!("{why}"))?;
    let game = PathBuf::from(&c.exe);
    // sc-barriers-19 (the AMD speed plan): on an AMD card with CMAC_AMD_BENCH_DRAIN typed, Play's
    // passes first, so that no flight ends with blobs still queued; nothing otherwise.
    let vendor = super::super::pc::pc().card.as_ref().map(|(vendor, ..)| *vendor);
    if let Some(drained) = cmac::bench_drain::before_flights(&engine, c, &game, &home, dir, window as HWND, vendor) {
        drained?;
        if stopping() {
            return Ok(());
        }
    }
    let play = cmac::play_command(&engine, c, &game, &home)?;
    let own = home.join("cmac");
    // 2026-12-27 (the cold-cache flights): the cache folder Play's env holds, a typed
    // `CMAC_CACHE_DIR` included. The tool hands its `--cache` to the engine as `CMAC_CACHE_DIR`
    // (`--env-prefix CMAC_`), so `own\cache` here made every typed folder lose.
    let (cache, cache_from) = cmac::learning::cache_folder(c, &home);
    // The run's own copy of the engine's settings: the player's are only read.
    // (In a folder named as the game's own is: the tool copies it under that
    // name into the run's data, and the engine reads no other. It was named
    // `settings` until 2026-12-23, so a flight played with none of the
    // player's settings. The newest, where there are more: the data folder has
    // one for the screenshots' settings too.)
    let own_settings = game_settings(cmac::title_settings(&own));
    let title = dir.join("settings").join(own_settings.as_deref().and_then(title_name).unwrap_or_else(|| "title".to_owned()));
    std::fs::create_dir_all(&title)?;
    if let Some(ini) = &own_settings {
        copy_settings(ini, &title)?;
    }
    // (One folder for all: the tool puts its own mod there for a run.)
    let mods = home.join("benchmark-mods");
    for run in u32::from(!plan.warm)..=plan.repeats {
        if stopping() {
            return Ok(());
        }
        say(Step::Flying(run));
        std::fs::create_dir_all(&mods)?;
        clear_leftover(&mods.join("virage.dll"))?;
        let runs = dir.join(if run == 0 { "warm-up".to_owned() } else { format!("run {run}") });
        std::fs::create_dir_all(&runs)?;
        let (track, most) = match &long {
            Some((long, most)) if run > 0 => (long, Some(*most)),
            _ => (&track, None),
        };
        let mut tool = Command::new(package.join("virage.exe"));
        // Play's environment, the player's mods left out unless they were asked for.
        tool.env_clear().envs(play.get_envs().filter_map(|(k, v)| Some((k, v?))));
        for name in ["CMAC_NO_MODS", "CMAC_VISE_DIR", "BENCHMARK_BOOT_FALLBACK", "VIRAGE_SCOUT"] {
            tool.env_remove(name);
        }
        tell_mods(&mut tool, &mods, plan.mods.is_some(), crate::mods::vise_dir());
        // sc-streaming-25 (the AMD speed plan): the previous flight's report (the tool ended its
        // game, so it wrote none) written now, not 60 s into this one; AMD and asked only.
        if let Some(done) = cmac::bb_report::before_start(&c.extra, vendor) {
            tool.env(cmac::bb_report::DONE, done.mark());
        }
        // 2026-12-28 (AMD only): a scene-tool flight has no title menu and no load gap, so the loading
        // picture's watch ran through the whole flight (a 4K copy on the card 5 times a second). Told
        // so, the engine ends that watch 20 s after the world shows (`overlay::loading`).
        if vendor == Some(0x1002) {
            tool.env("CMAC_AMD_SCENE_FLIGHT", "1");
        }
        tool.arg("--track").arg(track).arg("--executable").arg(&engine.exe).arg("--game").arg(&game);
        // (A folder with no settings in it is refused by the tool.)
        if own_settings.is_some() {
            tool.arg("--title-settings").arg(&title);
        }
        tool.arg("--runs").arg(&runs).arg("--cache").arg(&cache).arg("--mods-dir").arg(&mods);
        tool.args(["--env-prefix", "CMAC_", "--startup-timeout", "900"]);
        tool.args(engine_args(play.get_args().map(|a| a.to_string_lossy().into_owned())));
        tool.current_dir(&package).stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        // (Its first line ours: the folder the flight's engine is told, for a chain's reader.)
        let mut runner = std::fs::File::create(runs.join("runner.log"))?;
        std::io::Write::write_all(&mut runner, format!("{}\n", cache_said(&cache, cache_from)).as_bytes())?;
        tracing::info!("{}", cache_said(&cache, cache_from));
        tool.stdout(runner).stderr(std::fs::File::create(runs.join("runner-errors.log"))?);
        let code = supervise(tool, most)?;
        if stopping() {
            return Ok(());
        }
        let Some(report) = report(&runs) else {
            bail!("the scene tool ended with code {code} and left no report ({})", runs.join("runner-errors.log").display());
        };
        entry.track = report.track;
        let disturbed = report.status == Status::Disturbed;
        match report.figures {
            // One that another program disturbed was flown to its end: it counts, and is said
            // to be so with the program's name (the warm-up's tells nothing).
            Some(f) if disturbed || (report.status == Status::Complete && code == 0) => {
                entry.runs.push(Figures { run, ..f });
                // 2026-12-28 (to-do item 8, AMD only): the note where the engine writes it, in the
                // flight's own cache folder's `tuning` folder (the old call looked in `own\cache`
                // and found none, so every flight was a bad end); its end said in the runner's log.
                if vendor == Some(0x1002) {
                    let said = match cmac::learning::flight_end_note(&cache) {
                        Ok(end) => end.words(),
                        Err(e) => format!("not changed: {e:#}"),
                    };
                    let line = format!("tuner's end note: {said}");
                    tracing::info!("{line}");
                    if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(runs.join("runner.log")) {
                        let _ = std::io::Write::write_all(&mut log, format!("{line}\n").as_bytes());
                    }
                } else if let Err(e) = cmac::learning::ended_by_tool(&own.join("cache")) {
                    tracing::warn!("the tuner's note of the flight was not changed: {e:#}");
                }
                if disturbed && run > 0 {
                    entry.status = Status::Disturbed;
                    entry.note = tf("launcher.bench.disturbed_by", &[&busy_programs(&runs)]);
                } else if entry.status != Status::Disturbed {
                    entry.status = Status::Complete;
                }
            }
            // A failed one is said, and ends the series.
            _ => {
                entry.note = report.reason;
                entry.status = if report.status == Status::Complete { Status::Failed } else { report.status };
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Which mods the flight's game loads: the scene tool's own in `own` alone, or, `with` the
/// player's (2026-12-30), those too: the engine loads `own` first, then the folders it loads at
/// every Play, and VISE from `vise`, which Play names the same way.
fn tell_mods(tool: &mut Command, own: &Path, with: bool, vise: Option<PathBuf>) {
    tool.env("CMAC_MODS_DIR", own);
    if !with {
        tool.env("CMAC_MODS_DIR_ONLY", "1");
    } else if let Some(vise) = vise {
        tool.env("CMAC_VISE_DIR", vise);
    }
}

/// The runner's line naming the cache folder the flight's engine is told (`--cache`) and what
/// named it (`typed` in Extra, or `default`). Pure.
fn cache_said(cache: &Path, from: cmac::learning::CacheFrom) -> String {
    format!("scene tool cache: {} ({})", cache.display(), from.word())
}

/// The programs that kept the PC busy while the scene of `runs` was flown, by
/// the tool's own samples (`load.jsonl`), the busiest first; two at most.
fn busy_programs(runs: &Path) -> String {
    let folders = std::fs::read_dir(runs).into_iter().flatten().flatten().map(|e| e.path().join("load.jsonl"));
    let text = folders.filter_map(|p| std::fs::read_to_string(p).ok()).last().unwrap_or_default();
    let names = busiest(&text);
    if names.is_empty() { t("launcher.bench.other_programs").to_owned() } else { names.join(", ") }
}

/// The names in the samples taken over the limits during the flight, each with
/// half a processor thread or more of its own on average. (Windows' own
/// `System`, `dwm` and `Memory Compression` work for the game too: not named.)
fn busiest(samples: &str) -> Vec<String> {
    let mut found: Vec<(String, f64)> = Vec::new();
    let mut taken = 0.0;
    for line in samples.lines() {
        let Ok(sample) = json::parse(line) else { continue };
        let word = |key: &str| sample.get(key).and_then(json::Json::text).unwrap_or("");
        if word("phase") != "capture" {
            continue;
        }
        taken += 1.0;
        for p in sample.get("top_cpu").map(json::Json::items).unwrap_or_default() {
            let name = p.get("Name").and_then(json::Json::text).unwrap_or("").split('#').next().unwrap_or("");
            let used = p.get("PercentProcessorTime").and_then(json::Json::number).unwrap_or(0.0);
            if name.is_empty() || matches!(name, "System" | "dwm" | "csrss" | "Idle" | "Memory Compression") {
                continue;
            }
            match found.iter_mut().find(|(n, _)| n == name) {
                Some((_, sum)) => *sum += used,
                None => found.push((name.to_owned(), used)),
            }
        }
    }
    found.retain(|(_, sum)| *sum >= 50.0 * taken);
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.into_iter().take(2).map(|(name, _)| name).collect()
}

/// The game's own settings file among those of the data folder: in a folder
/// named by a title's number (eight hex digits), the one written last.
fn game_settings(all: Vec<PathBuf>) -> Option<PathBuf> {
    all.into_iter()
        .filter(|p| p.is_file() && title_name(p).is_some_and(|n| n.len() == 8 && n.chars().all(|c| c.is_ascii_hexdigit())))
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// The engine's two settings files into `to`: `settings.ini` at `ini`, and the menu's own choices
/// beside it (`menu_style.ini`, where there is one), which the engine takes at its start. Without
/// the second, ray tracing off, raw reflections off and every other choice kept there were not in
/// a flight, and it measured another picture than Play's (2026-12-30).
fn copy_settings(ini: &Path, to: &Path) -> Result<()> {
    std::fs::copy(ini, to.join("settings.ini")).with_context(|| format!("copying {}", ini.display()))?;
    let menu = ini.with_file_name("menu_style.ini");
    if menu.is_file() {
        std::fs::copy(&menu, to.join("menu_style.ini")).with_context(|| format!("copying {}", menu.display()))?;
    }
    Ok(())
}

/// The name of the folder `settings.ini` is in.
fn title_name(ini: &Path) -> Option<String> {
    Some(ini.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// Play's arguments for the engine between `--execute` and the game's own,
/// each as the tool takes them.
fn engine_args(all: impl Iterator<Item = String>) -> Vec<String> {
    all.skip_while(|a| a != "--execute").skip(1).take_while(|a| a != "--").map(|a| format!("--arg={a}")).collect()
}

/// Runs `tool` to its end, or ends it with the game where the series is
/// stopped, or not over after `most` (an error); its exit code.
fn supervise(mut tool: Command, most: Option<Duration>) -> Result<i32> {
    let mut child = tool.spawn().context("the scene tool could not be started")?;
    let tree = Tree::of(&child);
    let began = Instant::now();
    loop {
        if let Some(code) = child.try_wait()? {
            return Ok(code.code().unwrap_or(-1));
        }
        let late = most.is_some_and(|most| began.elapsed() >= most);
        if stopping() || late {
            drop(tree);
            let _ = child.kill();
            let _ = child.wait();
            ensure!(stopping(), "the flight was not over after {} min and was ended", began.elapsed().as_secs() / 60);
            return Ok(-1);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The tool refuses a mods folder that still holds its own mod, which the
/// game of the run before may keep open for a moment.
fn clear_leftover(dll: &Path) -> Result<()> {
    for _ in 0..60 {
        match std::fs::remove_file(dll) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(500)),
            _ => return Ok(()),
        }
    }
    bail!("{} is still in use", dll.display())
}

struct Report {
    status: Status,
    reason: String,
    track: String,
    figures: Option<Figures>,
}

/// The `run.json` in the one folder the tool made under `runs`.
fn report(runs: &Path) -> Option<Report> {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(runs).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    let (folder, text) = folders.iter().rev().find_map(|d| Some((d, std::fs::read_to_string(d.join("run.json")).ok()?)))?;
    let mut report = read(&text)?;
    if let Some(f) = &mut report.figures {
        f.low = std::fs::read_to_string(folder.join("frames.csv")).ok().and_then(|frames| one_percent_low(&frames)).unwrap_or(0.0);
    }
    Some(report)
}

/// The 1% low of a flight from the tool's list of its frames (`frames.csv`: a
/// line a frame, its time in the fifth column): the mean of the slowest
/// hundredth as a rate, as F3 and the timed test have it. The tool's own
/// report has none. (2026-12-23.)
fn one_percent_low(frames: &str) -> Option<f64> {
    let mut chains: Vec<(&str, Vec<f64>)> = Vec::new();
    for line in frames.lines().skip(1) {
        let mut parts = line.split(',').skip(3);
        let (Some(chain), Some(Ok(ms))) = (parts.next(), parts.next().map(str::parse::<f64>)) else { continue };
        if !ms.is_finite() || ms <= 0.0 {
            continue;
        }
        match chains.iter_mut().find(|(c, _)| *c == chain) {
            Some((_, all)) => all.push(ms),
            None => chains.push((chain, vec![ms])),
        }
    }
    // (The picture's own chain, as the tool takes it: the one with the most frames.)
    let (_, mut all) = chains.into_iter().max_by_key(|(_, all)| all.len())?;
    all.sort_by(|a, b| b.total_cmp(a));
    let slowest = &all[..all.len().div_ceil(100)];
    Some(1000.0 * slowest.len() as f64 / slowest.iter().sum::<f64>())
}

fn read(text: &str) -> Option<Report> {
    let all = json::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let status = match all.get("status")?.text()? {
        "complete" => Status::Complete,
        "contaminated" => Status::Disturbed,
        "cancelled" => Status::Stopped,
        _ => Status::Failed,
    };
    let figures = all.get("summary").and_then(|s| {
        let of = |name: &str| s.get(name).and_then(json::Json::number).filter(|v| v.is_finite() && *v >= 0.0);
        // (It says neither a 1% low, which [`report`] works out, nor what frame generation
        // showed: 0.)
        Some(Figures { run: 0, fps: of("fps_mean")?, low: 0.0, p95: of("frametime_p95_ms")?, p99: of("frametime_p99_ms")?, shown: 0.0 })
    });
    Some(Report {
        status,
        reason: all.get("reason").and_then(json::Json::text).unwrap_or("").trim().to_owned(),
        track: all.get("track").and_then(|t| t.get("sha256")).and_then(json::Json::text).unwrap_or("").to_owned(),
        figures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scene_tool_is_told_the_cache_play_holds() {
        use cmac::learning::{CacheFrom, cache_folder};
        let home = Path::new("C:\\home");
        let typed = Choices { extra: "CMAC_CACHE_DIR=D:\\stagec\\cc-off-1".to_owned(), ..Choices::default() };
        let (dir, from) = cache_folder(&typed, home);
        assert_eq!((dir.as_path(), from), (Path::new("D:\\stagec\\cc-off-1"), CacheFrom::Typed));
        let (dir, from) = cache_folder(&Choices::default(), home);
        assert_eq!((dir, from), (home.join("cmac").join("cache"), CacheFrom::Default), "nothing typed: today's own\\cache");
    }

    /// 2026-12-30: without `--with-mods` the two switches there always were, and no VISE.
    #[test]
    fn the_players_mods_are_loaded_only_when_asked_for() {
        let told = |with, vise: Option<&str>| {
            let mut tool = Command::new("tool");
            tell_mods(&mut tool, Path::new("own"), with, vise.map(PathBuf::from));
            assert_eq!(tool.get_args().count(), 0);
            tool.get_envs().map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.unwrap_or_default().to_string_lossy())).collect::<Vec<_>>()
        };
        assert_eq!(told(false, Some("vise")), ["CMAC_MODS_DIR=own", "CMAC_MODS_DIR_ONLY=1"]);
        assert_eq!(told(true, Some("vise")), ["CMAC_MODS_DIR=own", "CMAC_VISE_DIR=vise"]);
        assert_eq!(told(true, None), ["CMAC_MODS_DIR=own"]);
    }

    #[test]
    fn a_report_of_the_tool_is_read() {
        let r = read(r#"{"status":"complete","reason":null,"track":{"sha256":"ab"},"summary":{"fps_mean":71.5,"frametime_p95_ms":16.1,"frametime_p99_ms":18.9},"passes":[]}"#).unwrap();
        assert_eq!((r.status, r.track.as_str(), r.reason.as_str()), (Status::Complete, "ab", ""));
        assert_eq!(r.figures.unwrap().fps, 71.5);
        let r = read(r#"{"status":"contaminated","reason":"another program","summary":null}"#).unwrap();
        assert_eq!((r.status, r.reason.as_str()), (Status::Disturbed, "another program"));
        assert!(r.figures.is_none() && read("not json").is_none());
    }

    #[test]
    fn a_flights_one_percent_low_is_that_of_its_slowest_frames() {
        let mut frames = String::from("elapsed_seconds,qpc_ticks,qpc_hz,swap_chain,frametime_ms,pass,phase\n0.01,1,10000000,A,,1,flight\n");
        for n in 0..200 {
            let ms = if n < 2 { 50.0 } else { 10.0 };
            frames.push_str(&format!("0.02,{n},10000000,A,{ms},1,flight\n"));
        }
        // (Another window's few frames are not the picture's.)
        frames.push_str("0.03,9,10000000,B,900,1,flight\n");
        assert_eq!(one_percent_low(&frames), Some(20.0));
        assert_eq!(one_percent_low("a,b\n"), None);
    }

    /// Samples as the tool wrote them on 2026-12-23: before the flight and in it.
    #[test]
    fn the_program_that_disturbed_a_flight_is_named() {
        let line = |phase: &str, name: &str, used: f64| {
            format!(r#"{{"phase": "{phase}", "overloaded": true, "top_cpu": [{{"PercentProcessorTime": {used}, "Name": "{name}", "IDProcess": 7}}, {{"PercentProcessorTime": 90.0, "Name": "System", "IDProcess": 4}}]}}"#)
        };
        let all = [line("startup", "MsMpEng", 400.0), line("capture", "editor64", 250.0), line("capture", "browser#1", 15.0), line("capture", "editor64#2", 120.0)].join("\n");
        assert_eq!(busiest(&all), ["editor64"]);
        assert!(busiest("").is_empty() && busiest(&line("capture", "browser", 20.0)).is_empty());
    }

    #[test]
    fn the_engines_arguments_reach_the_tool_without_the_games() {
        let play = ["run", "game.exe", "--execute", "--console", "series-s", "--", "-skipToIIS"].map(str::to_owned);
        assert_eq!(engine_args(play.into_iter()), ["--arg=--console", "--arg=series-s"]);
    }

    #[test]
    fn a_flight_takes_the_games_settings_under_the_games_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
            let ini = dir.path().join(name).join("settings.ini");
            std::fs::write(&ini, "a=1").unwrap();
            ini
        };
        let (game, shots) = (file("7952987A"), file("screenshots"));
        let none = dir.path().join("00000000").join("settings.ini");
        assert_eq!(game_settings(vec![shots.clone(), none.clone(), game.clone()]), Some(game.clone()));
        assert_eq!(title_name(&game).as_deref(), Some("7952987A"));
        assert_eq!(game_settings(vec![shots, none]), None);
    }

    /// Ray tracing off is kept in the menu's own file: a flight without that file traced on.
    #[test]
    fn a_flight_takes_the_menus_choices_too() {
        let dir = tempfile::tempdir().unwrap();
        let (own, run) = (dir.path().join("own"), dir.path().join("run"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let ini = own.join("settings.ini");
        std::fs::write(&ini, "a = 1").unwrap();
        copy_settings(&ini, &run).unwrap();
        assert!(run.join("settings.ini").is_file() && !run.join("menu_style.ini").exists(), "none there, none made");
        std::fs::write(own.join("menu_style.ini"), "ray_tracing = 0").unwrap();
        copy_settings(&ini, &run).unwrap();
        assert_eq!(std::fs::read_to_string(run.join("menu_style.ini")).unwrap(), "ray_tracing = 0");
    }

    /// 2026-12-29: `--minutes`, at its limits and on every track.
    #[test]
    fn a_long_flight_lasts_as_asked_and_has_an_end() {
        assert_eq!((rounds(0, 1), rounds(0, 9), rounds(0, 10), rounds(0, 40)), (1, 1, 2, 5));
        for (track, name) in TRACKS.iter().enumerate() {
            for asked in [1, 40, 240] {
                let long = long_minutes(track, asked);
                assert!(long >= asked + START && long <= asked + minutes(track) + START, "{name} for {asked}: {long}");
                assert!(longest(track, asked) >= Duration::from_secs(60 * 2 * u64::from(long)));
            }
        }
    }

    #[test]
    fn a_long_flights_track_has_its_passes_over_and_over() {
        let track = "\u{feff}name = \"a\"\r\n[scene]\r\nhour = 12\r\n\r\n[[pass]] # one\r\npath = [\r\n  [1.0, 2.0]\r\n]\r\n[pass.from]\r\nx = 1\r\n[[pass]]\r\npath = []\r\n[limits]\r\nms = 5\r\n";
        let rest = "\u{feff}name = \"a\"\n[scene]\nhour = 12\n\n[limits]\nms = 5\n";
        let passes = "[[pass]] # one\npath = [\n  [1.0, 2.0]\n]\n[pass.from]\nx = 1\n[[pass]]\npath = []\n";
        assert_eq!(repeated(track, 1).unwrap(), format!("{rest}{passes}"));
        assert_eq!(repeated(track, 3).unwrap(), format!("{rest}{passes}{passes}{passes}"));
        // One without such a list is refused, and what it has is said.
        for other in ["[scene]\nhour = 1\n[[points]]\nx = 1\n", "[scene]\n[passes.a]\nx = 1\n[[points]]\n"] {
            let why = repeated(other, 3).unwrap_err().to_string();
            assert!(why.contains("scene") && why.contains("points"), "{why}");
        }
        assert!(repeated("", 3).is_err());
    }

    #[test]
    fn a_long_flights_track_is_a_file_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("virage-reference.toml");
        std::fs::write(&own, "[[passes]]\nx = 1\n").unwrap();
        let long = long_track(&own, 0, 40, dir.path()).unwrap();
        assert_eq!(long, dir.path().join("virage-reference-40-min.toml"));
        assert_eq!(std::fs::read_to_string(&long).unwrap().matches("[[passes]]").count(), 5);
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "[[passes]]\nx = 1\n");
    }

    #[test]
    fn a_long_flight_names_its_zones_by_their_whole_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("zones")).unwrap();
        std::fs::write(dir.path().join("zones").join("a-1.toml"), "").unwrap();
        let own = dir.path().join("virage-reference.toml");
        std::fs::write(&own, "[override]\nmotion = \"camera\"\n\n[[include]]\ntrack = \"zones/a-1\"\n\n[[include]]\ntrack = \"zones/gone\"\n").unwrap();
        let text = std::fs::read_to_string(long_track(&own, 0, 40, dir.path()).unwrap()).unwrap();
        let whole = dir.path().join("zones/a-1").display().to_string().replace('\\', "/");
        assert_eq!(text.matches("[override]").count(), 1);
        assert_eq!(text.matches("[[include]]").count(), 2 * 5);
        assert_eq!(text.matches(&format!("track = \"{whole}\"")).count(), 5);
        assert_eq!(text.matches("track = \"zones/gone\"").count(), 5, "a zone that is not there stays as written");
    }

    #[test]
    fn a_tracks_name_reads_as_words() {
        assert_eq!(track_at("Jason-House"), Some(7));
        assert!(track_at("nowhere").is_none() && minutes(0) > minutes(7));
        assert_eq!(track_name("port-gellhorn-road"), "Port Gellhorn Road");
        assert_eq!(PIN.len(), 64);
    }
}
