//! CMAC Windows (Native), the second engine (2026-12-26): the game as a Windows program, its draw calls made by a renderer of its own, nothing of it
//! translated while it runs (`engines/cmac-windows`). Chosen in Settings on an NVIDIA RTX card; CMAC stays the engine otherwise, and plays wherever
//! this one cannot start ([`play`] says why).
//!
//! Its starter (`cmacw.exe`) makes what the engine needs from the player's own copy of the game, once, and starts it; what it prints is the
//! launcher's bar. All of it lies in `home\cmac-windows`: `program` (made from the game), `cache` (what the driver made) and `data` (its saves and
//! its two files of settings).
//!
//! The saves are CMAC's: they are lent before a start and brought back after it ([`saves`]). The settings are the launcher's, said in this engine's
//! words ([`words`]), and what the player changes in F1 stays until the launcher's own choice changes, as with CMAC.

mod awards;
mod known;
mod saves;
mod words;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead as _, Read as _, Seek as _, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result};
use mudskipper_core::i18n::text;
use windows_sys::Win32::Foundation::HWND;

use super::{Cmac, cmac_env, pack};
use crate::launcher::choices::{Choices, Maker};
use crate::launcher::{CANCELLED, CANCELLED_CODE, CREATE_NO_WINDOW, CacheCounts, CacheHealth, PLAY_NOW, PLAY_NOW_FITS, Progress, console, stop, window};

/// The engine's name, the same everywhere.
pub(in crate::launcher) const NAME: &str = "CMAC Windows (Native)";
/// The program that prepares and starts it, and what lies beside it.
const STARTER: &str = "cmacw.exe";
const BESIDE: [&str; 3] = ["cmacw_native.dll", "cmacw-maker.exe", "D3D12/D3D12Core.dll"];
/// The game's program as the starter makes it.
pub(in crate::launcher) const PROGRAM: &str = "cmac-windows.exe";
/// The game's folder in an engine's data, by its number.
const TITLE: &str = "7952987A";
/// Names the folder with the engine's files, for a build that carries none.
const FOLDER: &str = "MUD_CMAC_WINDOWS_DIR";

/// Whether the setting is there: on an NVIDIA RTX card, with a launcher that has the engine's files.
pub(in crate::launcher) fn offered(c: &Choices) -> bool {
    c.maker == Maker::NvidiaRtx && (cfg!(test) || pack::carries_native() || std::env::var_os(FOLDER).is_some())
}

/// Whether this engine is to play.
pub(in crate::launcher) fn chosen(c: &Choices) -> bool {
    c.native_engine && offered(c)
}

/// What was made for this engine's files, `pack = how many pipelines`: written when everything is.
const PREPARED: &str = "prepared.txt";

/// The engine's cache for the launcher's page: everything made with this launcher's engine, or nothing told (its starter looks for itself).
pub(in crate::launcher) fn health(home: &Path) -> CacheHealth {
    let made = std::fs::read_to_string(own(home).join(PREPARED)).unwrap_or_default();
    match made.trim().rsplit_once(" = ").and_then(|(of, n)| Some((of, n.parse::<usize>().ok()?))) {
        Some((of, all)) if of == pack::native_name() && all > 0 && own(home).join("program").join(PROGRAM).is_file() => {
            CacheHealth::Warm(CacheCounts { shaders_fresh: true, shaders_any: true, used_total: all, known_total: all, ..CacheCounts::default() })
        }
        _ => CacheHealth::Cold,
    }
}

/// The engine's own folder.
fn own(home: &Path) -> PathBuf {
    home.join("cmac-windows")
}

/// The starter, with everything beside it that it needs.
fn starter(home: &Path) -> Result<PathBuf, String> {
    let whole = |folder: PathBuf| {
        let missing = [STARTER].iter().chain(&BESIDE).find(|name| !folder.join(name).is_file());
        missing.map_or_else(|| Ok(folder.join(STARTER)), |name| Err(format!("{} is not in {}", name, folder.display())))
    };
    if let Some(named) = std::env::var_os(FOLDER).filter(|v| !v.is_empty()) {
        return whole(PathBuf::from(named));
    }
    match pack::native_unpacked(home) {
        Ok(Some(folder)) => whole(folder),
        Ok(None) => Err("its files are not in this launcher".to_owned()),
        Err(why) => Err(format!("its files could not be unpacked: {why:#}")),
    }
}

/// How a start came out.
enum Came {
    /// The game plays: its process.
    Playing(u32),
    /// Everything is made (without a start).
    Ready,
    Cancelled,
    /// PLAY NOW: what is not made yet is made later.
    Now,
    Failed(String),
}

/// What Play came to.
pub(in crate::launcher) enum Played {
    /// The game's exit code.
    Ended(u32),
    /// Nothing was played, and why: CMAC is to play.
    CouldNotStart(String),
}

/// Saves another engine's start left with this one (the PC went off while it played), before anything else plays. What was done.
pub(in crate::launcher) fn before_any_play(home: &Path) -> Result<Option<String>> {
    // (What it saw of the achievements, too. That it cannot be read is no reason not to play.)
    if own(home).join("Achievements").is_dir() {
        let _ = awards::share(&home.join("cmac").join("data").join(TITLE), &own(home));
    }
    saves::bring_back(&own(home), &home.join("cmac").join("data")).map_err(|why| anyhow::anyhow!("The saves are still with {NAME}, and could not be brought back: {why}"))
}

/// Plays the game, its output in `log_path`.
pub(in crate::launcher) fn play(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<Played> {
    let mut out = std::fs::File::create(log_path)?;
    let _console = console::follow(log_path);
    writeln!(out, "{}", window::found().line)?;
    writeln!(out, "{}", window::picture_line(c))?;
    let starter = match starter(home) {
        Ok(starter) => starter,
        Err(why) => return Ok(Played::CouldNotStart(why)),
    };
    writeln!(out, "engine         {NAME}: {}", starter.display())?;
    let own = own(home);
    let data = own.join("data");
    let theirs = home.join("cmac").join("data");
    // (Never two games over the same saves.)
    if saves::plays(&own) {
        return Ok(Played::CouldNotStart("it is running already".to_owned()));
    }
    let mut env = match settings(cmac, c, home, &own, &mut out) {
        Ok(env) => env,
        Err(why) => return Ok(Played::CouldNotStart(format!("its settings could not be written: {why:#}"))),
    };
    mods(home, &mut env);
    match saves::lend(&theirs, &own) {
        Ok(said) => writeln!(out, "saves          {said}")?,
        Err(why) => return Ok(Played::CouldNotStart(format!("the saves could not be handed to it: {why}"))),
    }
    let back = |out: &mut std::fs::File| match saves::bring_back(&own, &theirs) {
        Ok(Some(said)) => writeln!(out, "saves          {said}"),
        Ok(None) => Ok(()),
        // (They stay where they are, with their mark, and the next start brings them.)
        Err(why) => writeln!(out, "saves          not brought back to CMAC yet: {why}"),
    };
    let share = |out: &mut std::fs::File| match awards::share(&theirs.join(TITLE), &own) {
        Ok(Some(n)) => writeln!(out, "achievements   {n} complete, the same for both engines"),
        Ok(None) => Ok(()),
        Err(why) => writeln!(out, "achievements   each engine has its own for now: {why}"),
    };
    share(&mut out)?;
    // (Before its first pipeline, as with CMAC.)
    super::shader_heap(cmac, PROGRAM, &mut out, window);
    let mut now = PLAY_NOW.swap(false, Ordering::AcqRel);
    let its_log = own.join("play.log");
    let came = loop {
        match run(&starter, "start", c, game, &own, &its_log, &env, now, &mut out, window)? {
            Came::Now => now = true,
            other => break other,
        }
    };
    window::progress(window, None);
    let process = match came {
        Came::Playing(process) => process,
        Came::Cancelled => {
            back(&mut out)?;
            return Ok(Played::Ended(CANCELLED_CODE));
        }
        Came::Failed(why) => {
            writeln!(out, "engine         {NAME} did not start: {why}")?;
            back(&mut out)?;
            return Ok(Played::CouldNotStart(why));
        }
        Came::Ready | Came::Now => {
            back(&mut out)?;
            return Ok(Played::CouldNotStart("its starter ended without a word".to_owned()));
        }
    };
    let tail = Tail::begin(&its_log, out.try_clone()?);
    let mut process = process;
    let ended = loop {
        window::playing(window, process);
        let ended = match stop::Process::open(process) {
            Ok(mut game) => stop::wait(&mut game, &mut out, window, &data),
            // (It ended in the moment between.)
            Err(why) => Err(anyhow::Error::from(why).context("the game ended at once")),
        };
        // (F1's benchmark and its Restart begin the game again before this one is gone.)
        match running(&own.join("program").join(PROGRAM)) {
            Some(next) if ended.is_ok() => {
                writeln!(out, "engine         the game began itself again")?;
                process = next;
            }
            _ => break ended,
        }
    };
    drop(tail);
    words::back(&data.join(TITLE), &theirs.join(TITLE), &own, &mut out)?;
    share(&mut out)?;
    back(&mut out)?;
    ended.map(Played::Ended)
}

/// The process that runs `program`, if one does.
fn running(program: &Path) -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let is = |process: u32| {
        let (mut path, mut length) = ([0u16; 1024], 1024);
        // SAFETY: a handle that is closed here, and a buffer of the length it is said to have.
        let told = unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if handle.is_null() {
                return false;
            }
            let told = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) != 0;
            CloseHandle(handle);
            told
        };
        told && Path::new(&String::from_utf16_lossy(&path[..length as usize])) == program
    };
    // SAFETY: a list of our own, its entries of the size they are said to have, closed at the end.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let (mut found, mut more) = (None, Process32FirstW(list, &mut entry) != 0);
        while more && found.is_none() {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            found = (name.trim_end_matches('\0').split('\0').next() == Some(PROGRAM) && is(entry.th32ProcessID)).then_some(entry.th32ProcessID);
            more = Process32NextW(list, &mut entry) != 0;
        }
        CloseHandle(list);
        found
    }
}

/// The same mods as with CMAC: the mod menu's folder, and the player's own folder of mods (the Mods page's two files), which is read first here.
fn mods(home: &Path, env: &mut BTreeMap<String, String>) {
    if let Some(menu) = crate::mods::vise_dir().filter(|dir| dir.is_dir()) {
        env.entry("CMACW_VISE_DIR".to_owned()).or_insert_with(|| menu.to_string_lossy().into_owned());
    }
    if home.join("native-mods.disabled").is_file() {
        env.entry("CMACW_NO_OWN_MODS".to_owned()).or_insert_with(|| "1".to_owned());
        return;
    }
    let named = std::fs::read_to_string(home.join("native-mods.txt")).unwrap_or_default();
    let folder = PathBuf::from(named.trim());
    if folder.is_absolute() && folder.is_dir() {
        env.entry("CMACW_MODS_DIR".to_owned()).or_insert_with(|| folder.to_string_lossy().into_owned());
    }
}

/// Makes everything the engine needs, without a game (Warm).
pub(in crate::launcher) fn ready(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    let mut out = std::fs::File::create(log_path)?;
    let _console = console::follow(log_path);
    let starter = starter(home).map_err(|why| anyhow::anyhow!("{NAME}: {why}"))?;
    writeln!(out, "engine         {NAME}: {}", starter.display())?;
    let own = own(home);
    let env = settings(cmac, c, home, &own, &mut out)?;
    let came = run(&starter, "ready", c, game, &own, &own.join("ready.log"), &env, false, &mut out, window)?;
    window::progress(window, None);
    match came {
        Came::Cancelled | Came::Now => Ok(CANCELLED_CODE),
        Came::Failed(why) => anyhow::bail!("{NAME}: {why}"),
        Came::Ready | Came::Playing(_) => Ok(0),
    }
}

/// What the benchmark's scene tool needs, which begins the game's program itself.
pub(in crate::launcher) struct ForTheTool {
    pub(in crate::launcher) program: PathBuf,
    /// The folder of the settings it plays with, called by the game's number: the tool takes a copy.
    pub(in crate::launcher) title: PathBuf,
    pub(in crate::launcher) cache: PathBuf,
    /// Everything it is told, Windows' own variables too.
    pub(in crate::launcher) env: Vec<(OsString, OsString)>,
}

/// What a measurement sets, or lets a variant set: the launcher's choice of it counts then, whatever F1 has.
const MEASURED: [&str; 7] = ["frame_rate", "sync_interval", "frame_generation", "resolution", "upscaler", "upscaler_mode", "texture_detail"];

/// Has everything made that the engine needs, as Play does, and says how the tool begins it with the choices `c`. The settings are written in `dir`,
/// the measurement's own folder: the player's files are only read, and no save is lent. (NVIDIA's heap is Play's to ask for: a question of Windows'
/// would stand over the flight.)
pub(in crate::launcher) fn for_the_tool(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, dir: &Path, window: HWND) -> Result<ForTheTool> {
    let mut out = std::fs::File::create(dir.join("engine.log"))?;
    let starter = starter(home).map_err(|why| anyhow::anyhow!("{NAME}: {why}"))?;
    let own = own(home);
    anyhow::ensure!(!saves::plays(&own), "{NAME} runs already");
    let beside = dir.join("settings");
    let title = beside.join(TITLE);
    std::fs::create_dir_all(&title)?;
    words::copied((&own.join("data").join(TITLE), &own), (&title, &beside), &MEASURED)?;
    let mut env = written(cmac, c, home, (&title, &beside), &own, &mut out)?;
    let came = run(&starter, "ready", c, game, &own, &own.join("ready.log"), &env, false, &mut out, window)?;
    window::progress(window, None);
    match came {
        Came::Ready | Came::Playing(_) => {}
        Came::Cancelled | Came::Now => anyhow::bail!("stopped"),
        Came::Failed(why) => anyhow::bail!("{NAME}: {why}"),
    }
    // (Nobody plays: nothing is earned, no film is waited for, and nothing is asked.)
    for (name, value) in [("CMACW_ACHIEVEMENTS", "0"), ("CMACW_SKIP_INTRO", "1"), ("CMACW_SKIP_START", "1"), ("CMACW_SKIP_BINK", "all"), ("CMACW_NO_ADVISOR", "1")] {
        env.insert(name.to_owned(), value.to_owned());
    }
    let env = others().chain(env.into_iter().map(|(name, value)| (name.into(), value.into()))).collect();
    Ok(ForTheTool { program: own.join("program").join(PROGRAM), title, cache: own.join("cache"), env })
}

/// The player's settings in this engine's files, and what it is told by variables.
fn settings(cmac: &Cmac, c: &Choices, home: &Path, own: &Path, out: &mut std::fs::File) -> Result<BTreeMap<String, String>> {
    written(cmac, c, home, (&own.join("data").join(TITLE), own), own, out)
}

/// [`settings`] in the folder `title`, with what the launcher wrote last beside them in `beside`.
fn written(cmac: &Cmac, c: &Choices, home: &Path, (title, beside): (&Path, &Path), own: &Path, out: &mut std::fs::File) -> Result<BTreeMap<String, String>> {
    let fsr = crate::launcher::fidelityfx(home)?;
    let (theirs, _, menu) = cmac_env(c, cmac, home, &fsr);
    let said = words::said(c, &theirs, &menu);
    std::fs::create_dir_all(title)?;
    std::fs::create_dir_all(own.join("cache"))?;
    for line in words::write(&said.rows, title, &home.join("cmac").join("data").join(TITLE), beside)? {
        writeln!(out, "settings       {line}")?;
    }
    for (name, value) in &said.env {
        writeln!(out, "engine switch  {name}={value}")?;
    }
    if !said.not_here.is_empty() {
        writeln!(out, "settings       not in this engine: {}", said.not_here.join(", "))?;
    }
    // F1's presets are the launcher's, as they are on this PC.
    let presets = window::profiles::presets_of(c).map(|(name, of)| {
        let (theirs, _, menu) = cmac_env(&of, cmac, home, &fsr);
        (name, words::said(&of, &theirs, &menu).rows)
    });
    let at = beside.join("presets.txt");
    std::fs::write(&at, words::presets(presets))?;
    let mut env = said.env;
    env.insert("CMACW_PRESETS_FILE".to_owned(), at.to_string_lossy().into_owned());
    // (Its logs' zip, pictures and lists are to lie here too.)
    env.entry("CMACW_HOME".to_owned()).or_insert_with(|| own.to_string_lossy().into_owned());
    Ok(env)
}

/// One run of the starter, `what` being `start` or `ready`, until the game plays or it cannot.
#[allow(clippy::too_many_arguments)]
fn run(
    starter: &Path,
    what: &str,
    c: &Choices,
    game: &Path,
    own: &Path,
    its_log: &Path,
    env: &BTreeMap<String, String>,
    now: bool,
    out: &mut std::fs::File,
    window: HWND,
) -> Result<Came> {
    // (An older run's words are not this one's.)
    let _ = std::fs::remove_file(its_log);
    (2..1000).map(|n| again(its_log, n)).take_while(|log| log.is_file()).for_each(|log| _ = std::fs::remove_file(log));
    let mut cmd = Command::new(starter);
    cmd.arg(what).arg("--game").arg(game).arg("--folder").arg(own.join("program")).arg("--data").arg(own.join("data")).arg("--cache").arg(own.join("cache")).arg("--log").arg(its_log);
    if c.ray_tracing {
        cmd.arg("--raw");
    }
    if now {
        cmd.arg("--now");
    }
    cmd.env_clear().envs(others());
    cmd.envs(env).current_dir(own).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    window::status(window, text("launcher.pop.status.preparing"));
    let mut child = cmd.spawn().with_context(|| format!("{} could not be started", starter.display()))?;
    let (send, lines) = mpsc::channel();
    let said = child.stdout.take().context("what the starter says")?;
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(said).lines().map_while(std::result::Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    PLAY_NOW_FITS.store(false, Ordering::Release);
    let mut left = Left::default();
    let end = |child: &mut std::process::Child| {
        // (What it started ends with it.)
        let _ = child.kill();
        let _ = child.wait();
    };
    let mut came = None;
    let mut all = 0;
    loop {
        if CANCELLED.load(Ordering::Acquire) || crate::launcher::benchmark::stopped() {
            end(&mut child);
            writeln!(out, "stop           cancelled before the game was started")?;
            return Ok(Came::Cancelled);
        }
        if !now && what == "start" && PLAY_NOW_FITS.load(Ordering::Acquire) && PLAY_NOW.swap(false, Ordering::AcqRel) {
            end(&mut child);
            writeln!(out, "prepare        ended by Play now: the rest is made behind the game")?;
            return Ok(Came::Now);
        }
        match lines.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => match Line::read(&line) {
                Line::Step { step, steps, what: of, done, total, counted } => {
                    // (Without the programs there is no game; without all the pipelines there is one.)
                    PLAY_NOW_FITS.store(of == "pipelines", Ordering::Release);
                    if of == "pipelines" && done == total {
                        all = counted.map_or(0, |(_, all)| all);
                    }
                    window::progress(window, Some(left.bar(step, steps, of, (done, total), counted)));
                }
                Line::Playing(process) => came = Some(Came::Playing(process)),
                Line::Failed(why) => came = Some(Came::Failed(why.to_owned())),
                Line::Other(line) => {
                    writeln!(out, "{line}")?;
                    if line.starts_with("native ") && line.contains(PROGRAM) {
                        window::status(window, text("launcher.pop.status.starting"));
                        window::progress(window, None);
                    }
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait()?;
    if all > 0 && !now && !matches!(came, Some(Came::Failed(_))) {
        let _ = std::fs::write(own.join(PREPARED), format!("{} = {all}\r\n", pack::native_name()));
    }
    Ok(match came {
        Some(came) => came,
        None if status.success() => Came::Ready,
        None => Came::Failed(format!("its starter ended with {status}")),
    })
}

/// The variables of this program that are none of ours.
fn others() -> impl Iterator<Item = (OsString, OsString)> {
    std::env::vars_os().filter(|(name, _)| {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        !["CMAC_", "CMACW_", "MUD_"].iter().any(|ours| upper.starts_with(ours)) && !mudskipper_core::names::is_old(&upper)
    })
}

/// A line of the starter's.
#[derive(Debug, PartialEq)]
enum Line<'a> {
    Step { step: usize, steps: usize, what: &'a str, done: u64, total: u64, counted: Option<(u64, u64)> },
    Playing(u32),
    Failed(&'a str),
    Other(&'a str),
}

impl Line<'_> {
    fn read(line: &str) -> Line<'_> {
        if let Some(why) = line.strip_prefix("failed: ") {
            return Line::Failed(why);
        }
        if let Some(process) = line.strip_prefix("playing ").and_then(|n| n.trim().parse().ok()) {
            return Line::Playing(process);
        }
        let step = || {
            let mut words = line.strip_prefix("step ")?.split_whitespace();
            let (step, steps) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            let what = words.next()?;
            let (done, total) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            let counted = words.next().and_then(|made| Some((made.parse().ok()?, words.next()?.parse().ok()?)));
            Some(Line::Step { step, steps, what, done, total, counted })
        };
        step().unwrap_or(Line::Other(line))
    }
}

/// How long the work under way takes, for the bar.
#[derive(Default)]
struct Left {
    of: String,
    from: Option<(std::time::Instant, u64)>,
}

impl Left {
    fn bar(&mut self, step: usize, steps: usize, of: &str, (done, total): (u64, u64), counted: Option<(u64, u64)>) -> Progress {
        if self.of != of || self.from.is_none_or(|(_, was)| was > done) {
            self.of = of.to_owned();
            self.from = Some((std::time::Instant::now(), done));
        }
        let title = text(if of == "programs" { "launcher.native.step.programs" } else { "launcher.native.step.pipelines" });
        let mut detail = match counted {
            Some((made, all)) => format!("{} / {}", crate::launcher::fmt_num(made as usize), crate::launcher::fmt_num(all as usize)),
            None => format!("{} %", (done * 100).checked_div(total).unwrap_or(0)),
        };
        if let Some((began, was)) = self.from
            && let secs = began.elapsed().as_secs_f64()
            && secs > 8.0
            && done > was
        {
            let left = secs / (done - was) as f64 * total.saturating_sub(done) as f64;
            detail.push_str(&format!("   {}", crate::launcher::fmt_elapsed(left.round() as u64)));
        }
        // (The bar counts to a thousand: what the engine counts is far more than a bar can show.)
        let part = |n: u64| if total == 0 { 0 } else { (n as f64 / total as f64 * 1000.0) as usize };
        Progress { step, steps, title: title.to_owned(), done: part(done), total: part(total), detail }
    }
}

/// The log of a game that was begun again from F1 is a new one: `play-again2.log`, `play-again3.log`.
fn again(log: &Path, n: u32) -> PathBuf {
    log.with_file_name(format!("{}-again{n}.log", log.file_stem().unwrap_or_default().to_string_lossy()))
}

/// The engine's own log, passed on into the launcher's while the game plays.
struct Tail {
    over: Arc<AtomicBool>,
    work: Option<std::thread::JoinHandle<()>>,
}

impl Tail {
    fn begin(from: &Path, mut to: std::fs::File) -> Tail {
        let (first, over) = (from.to_owned(), Arc::new(AtomicBool::new(false)));
        let ends = over.clone();
        let work = std::thread::spawn(move || {
            let (mut from, mut n, mut at) = (first.clone(), 1, 0u64);
            loop {
                // (Asked before the last look, so that nothing written until then is missed.)
                let last = ends.load(Ordering::Acquire);
                let mut new = Vec::new();
                // (Asked before too: the older log is read to its end first.)
                let next = Some(again(&first, n + 1)).filter(|next| next.is_file());
                // (A game that begins itself again begins its log anew.)
                if std::fs::metadata(&from).is_ok_and(|m| m.len() < at) {
                    at = 0;
                }
                if let Ok(mut file) = std::fs::File::open(&from)
                    && file.seek(std::io::SeekFrom::Start(at)).is_ok()
                    && file.read_to_end(&mut new).is_ok()
                {
                    // Whole lines only, until the end.
                    let upto = if last { new.len() } else { new.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1) };
                    if to.write_all(&new[..upto]).is_ok() {
                        at += upto as u64;
                    }
                }
                if let Some(next) = next {
                    (from, n, at) = (next, n + 1, 0);
                    continue;
                }
                if last {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        Tail { over, work: Some(work) }
    }
}

impl Drop for Tail {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
        if let Some(work) = self.work.take() {
            let _ = work.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_begun_again_is_still_followed() {
        let folder = std::env::temp_dir().join(format!("mud-native-log-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (log, to) = (folder.join("play.log"), folder.join("all.log"));
        std::fs::write(&log, "one\n").unwrap();
        let tail = Tail::begin(&log, std::fs::File::create(&to).unwrap());
        std::fs::write(again(&log, 2), "two\n").unwrap();
        std::fs::write(again(&log, 3), "three").unwrap();
        drop(tail);
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "one\ntwo\nthree");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_starters_lines_are_read() {
        assert_eq!(Line::read("step 1 2 programs 3 9"), Line::Step { step: 1, steps: 2, what: "programs", done: 3, total: 9, counted: None });
        assert_eq!(Line::read("step 1 1 pipelines 3 9 12 40"), Line::Step { step: 1, steps: 1, what: "pipelines", done: 3, total: 9, counted: Some((12, 40)) });
        assert_eq!(Line::read("playing 4242"), Line::Playing(4242));
        assert_eq!(Line::read("failed: no card"), Line::Failed("no card"));
        for other in ["native         something", "steps done", "step by step", "playing along"] {
            assert_eq!(Line::read(other), Line::Other(other));
        }
    }

    #[test]
    fn the_bar_counts_to_a_thousand_and_names_what_is_made() {
        let mut left = Left::default();
        let bar = left.bar(1, 1, "pipelines", (5_000_000, 10_000_000), Some((1200, 114_328)));
        assert_eq!((bar.done, bar.total, bar.detail.as_str()), (500, 1000, "1,200 / 114,328"));
        assert_eq!(left.bar(1, 2, "programs", (1, 4), None).detail, "25 %");
        assert_eq!(left.bar(1, 2, "programs", (0, 0), None).total, 0);
    }

    #[test]
    fn it_is_for_rtx_cards_and_off_until_chosen() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert!(offered(&c) && !chosen(&c), "CMAC is the engine until another is chosen");
        c.native_engine = true;
        assert!(chosen(&c));
        for maker in [Maker::Amd, Maker::Other] {
            c.maker = maker;
            assert!(!offered(&c) && !chosen(&c), "{maker:?}");
        }
    }

    /// The way Play goes, with the game itself: `MUD_TEST_GAME` is its executable, `MUD_TEST_HOME` a folder for everything else, `MUD_TEST_PRESET` one of
    /// the five, `MUD_TEST_SWITCHES` what is typed in Settings > Advanced (a scene that ends by itself, say).
    #[test]
    #[ignore = "plays the game"]
    fn a_start_as_the_launcher_makes_it() {
        let said = |name: &str| std::env::var(name).unwrap_or_default();
        let (game, home) = (PathBuf::from(said("MUD_TEST_GAME")), PathBuf::from(said("MUD_TEST_HOME")));
        assert!(game.is_file() && home.is_absolute(), "no game, or no folder");
        let mut c = Choices::for_this_pc();
        let preset = said("MUD_TEST_PRESET");
        let of = window::profiles::presets_of(&c).find(|(name, _)| *name == preset);
        if let Some((_, of)) = of {
            c = of;
        }
        // (Beside the preset's own, which stay.)
        c.extra = format!("{};{}", c.extra, said("MUD_TEST_SWITCHES"));
        (c.native_engine, c.exe) = (true, game.to_string_lossy().into_owned());
        assert!(chosen(&c));
        std::fs::create_dir_all(&home).unwrap();
        let cmac = super::super::find(&home).unwrap();
        println!("saves: {:?}", before_any_play(&home).unwrap());
        match play(&cmac, &c, &game, &home, &home.join("run.txt"), std::ptr::null_mut()).unwrap() {
            Played::Ended(code) => println!("ended with {code}"),
            Played::CouldNotStart(why) => panic!("it could not start: {why}"),
        }
    }

    #[test]
    fn the_engines_log_comes_whole_into_the_launchers() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("play.log"), folder.path().join("run.txt"));
        std::fs::write(&from, "one\ntwo\nhalf").unwrap();
        drop(Tail::begin(&from, std::fs::File::create(&to).unwrap()));
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "one\ntwo\nhalf");
    }
}
