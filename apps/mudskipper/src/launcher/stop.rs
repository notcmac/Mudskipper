//! Stop while the game runs: the game is asked to close, the way its window's
//! close button asks it, and is ended by force only where it does not close in
//! time (2026-12-22).
//!
//! The behaviour is vodka's (skuza-oss/vodka, v0.9.0, commit cc6777b, a port
//! of its #4409 by @DeerL1o, `launcher/src-tauri/src/platform/windows/
//! launch.rs`, GPL-3.0-or-later): one WM_CLOSE to the game's window, a
//! deadline that nothing extends, and the process ended at once where there is
//! no window to ask. Ours besides: the wait costs nothing while the game runs
//! (the process and an event are waited for, nothing is polled), the window is
//! told how many seconds are left, and the run's output says how the stop went.
//!
//! Before this the launcher had no Stop for a running game: its button said
//! "Playing" and did nothing, and a Cancel in the moment the game was being
//! started was lost. A player whose game did not answer had Windows' Task
//! Manager, which ends it at once.
//!
//! What a close does in the CMAC Engine (cmac-hle `modules\lifecycle.rs`,
//! `end_title`): the title is suspended as the console suspends it (a second
//! at most, in which it saves), a save still being written is waited for,
//! the settings and the play time are written, the pipelines made in the run
//! are kept, and the process ends with code 0. Forty of the owner's runs took
//! 10 to 90 ms for it. A process ended by force does none of that; the save
//! before the one being written stays whole (cmac-hle `xgamesave.rs`: a new
//! version is written beside it and takes its place in one rename).
//!
//! Since the review of 2026-12-22 a game that is to be ended by force is first
//! looked at from outside: where it writes a save at that very moment
//! ([`saving_now`]: the engine's `v<number>.new` folder, changed in the last
//! seconds), it is left alone until that save is whole, [`SAVE_HOLD`] at most.
//! Only a game that does not answer comes this far, and one that hangs in the
//! middle of a save is still ended.
//!
//! The NVIDIA engine alone. Mudskipper's engine (AMD cards) is left as it was:
//! [`shown`] says [`Shown::Nothing`] while it plays, and [`request`] does
//! nothing.

use std::io::Write;
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use mudskipper_core::i18n;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND};

/// How long the game has to close by itself. The engine's own steps are
/// bounded: a second for the title's suspend, three for a save still being
/// written; the rest took under a tenth of a second in the owner's runs. Twice
/// vodka's five seconds: a PC short of memory writes slowly, and what is lost
/// by ending it early is a save.
const GRACE: Duration = Duration::from_secs(10);
/// How long a game that is to be ended by force is left alone while it writes
/// a save ([`saving_now`]), and how often that is looked at meanwhile.
const SAVE_HOLD: Duration = Duration::from_secs(5);
const SAVE_LOOK: Duration = Duration::from_millis(100);
/// A save's folder that changed this short a time ago is being written; an
/// older one was left by a run that ended in the middle of it.
const SAVE_FRESH: Duration = Duration::from_secs(10);

/// What the window shows of it ([`shown`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// No game runs that Stop can close: none, or Mudskipper's engine's.
    Nothing,
    /// The game runs: Stop can be pressed.
    Running,
    /// The game was asked to close, and is ended by force in this many seconds
    /// (1 or more) if it has not closed by then.
    Closing(u32),
    /// It did not close, or had no window to ask, and is being ended.
    Ending,
}

/// Why a game was ended by force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Forced {
    /// It had no window yet, or the window could not be asked: it was still
    /// starting, with nothing of the player's to save.
    NoWindow,
    /// It was asked, and still ran after [`GRACE`].
    Late,
}

/// How a run of the game ended, as Stop has to do with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// Nobody pressed Stop.
    ByItself,
    /// Stop was pressed and the game closed by itself, this long after.
    Closed(Duration),
    /// Stop was pressed and the game had to be ended.
    Forced(Forced),
}

/// Where a stop is: decided by [`Stop::next`], from the time and what is known.
struct Stop {
    grace: Duration,
    /// How long a save being written is waited for before force ([`SAVE_HOLD`]).
    hold: Duration,
    /// When the game was asked, and until when it has.
    asked: Option<(Instant, Instant)>,
    forced: Option<Forced>,
}

/// What the waiting thread does next.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// Wait for the game to end, or for this long at most (`None`: until Stop
    /// is pressed).
    Wait(Option<Duration>),
    /// End the game by force. Said once.
    Force(Forced),
}

impl Stop {
    const fn new(grace: Duration) -> Self {
        Self { grace, hold: SAVE_HOLD, asked: None, forced: None }
    }

    /// `wanted`: Stop was pressed. `close` asks the game to close, true where
    /// it was asked: called once, on the first look after the press. Nothing
    /// asks again or moves the deadline afterwards.
    fn next(&mut self, now: Instant, wanted: bool, close: impl FnOnce() -> bool) -> Next {
        if !wanted || self.forced.is_some() {
            return Next::Wait(None);
        }
        let (_, until) = match self.asked {
            Some(asked) => asked,
            None => {
                if !close() {
                    self.forced = Some(Forced::NoWindow);
                    return Next::Force(Forced::NoWindow);
                }
                *self.asked.insert((now, now + self.grace))
            }
        };
        let left = until.saturating_duration_since(now);
        if left.is_zero() {
            self.forced = Some(Forced::Late);
            return Next::Force(Forced::Late);
        }
        // To the next whole second: the seconds left are shown.
        let part = Duration::from_nanos(u64::from(left.subsec_nanos()));
        Next::Wait(Some(if part.is_zero() { Duration::from_secs(1) } else { part }))
    }

    /// What the window shows at `now`.
    fn shown(&self, now: Instant) -> Shown {
        match (self.forced, self.asked) {
            (Some(_), _) => Shown::Ending,
            (None, Some((_, until))) => {
                let left = until.saturating_duration_since(now);
                Shown::Closing((left.as_secs() as u32 + u32::from(left.subsec_nanos() > 0)).max(1))
            }
            (None, None) => Shown::Running,
        }
    }

    /// How the run ended, the game having gone at `now`.
    fn ended(&self, now: Instant) -> Ended {
        match (self.forced, self.asked) {
            (Some(why), _) => Ended::Forced(why),
            (None, Some((asked, _))) => Ended::Closed(now.saturating_duration_since(asked)),
            (None, None) => Ended::ByItself,
        }
    }
}

/// The running game's Stop: pressed from the window's thread, waited for on
/// the thread that waits for the game.
struct Control {
    wanted: std::sync::atomic::AtomicBool,
    /// An automatic event, set by a press.
    event: usize,
    shown: Mutex<Shown>,
}

impl Control {
    fn new() -> Result<Self> {
        use windows_sys::Win32::System::Threading::CreateEventW;
        // SAFETY: a new event without a name; no pointers are given.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        anyhow::ensure!(!event.is_null(), "no event for Stop: {}", std::io::Error::last_os_error());
        Ok(Self { wanted: false.into(), event: event as usize, shown: Mutex::new(Shown::Running) })
    }

    fn press(&self) {
        use windows_sys::Win32::System::Threading::SetEvent;
        self.wanted.store(true, std::sync::atomic::Ordering::Release);
        // SAFETY: our event, open for as long as this lives.
        unsafe { SetEvent(self.event as HANDLE) };
    }

    fn wanted(&self) -> bool {
        self.wanted.load(std::sync::atomic::Ordering::Acquire)
    }

    fn show(&self, now: Shown) {
        *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = now;
    }

    /// Waits until the process `process` has ended or Stop is pressed, `most`
    /// at most.
    fn wait(&self, process: HANDLE, most: Option<Duration>) {
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
        // (A millisecond more than asked: the clock then reads past it.)
        let ms = most.map_or(INFINITE, |d| (d.as_millis() as u32).saturating_add(1));
        let on = [process, self.event as HANDLE];
        // SAFETY: two handles that are open for as long as this call.
        let woke = unsafe { WaitForMultipleObjects(2, on.as_ptr(), 0, ms) };
        // (Should Windows ever refuse the wait, the caller's loop is not let
        // turn without a pause for as long as the game plays: it looks again
        // twenty times a second. The review of 2026-12-22.)
        if woke == windows_sys::Win32::Foundation::WAIT_FAILED {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: made by `new`, closed once.
        unsafe { CloseHandle(self.event as HANDLE) };
    }
}

/// The game that runs, where Stop can close it.
static GAME: Mutex<Option<Arc<Control>>> = Mutex::new(None);
/// How the last game ended ([`last`]).
static LAST: Mutex<Option<Ended>> = Mutex::new(None);

fn game_now() -> Option<Arc<Control>> {
    GAME.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the window's button and line show now.
pub(super) fn shown() -> Shown {
    game_now().map_or(Shown::Nothing, |game| *game.shown.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Asks the running game to close (see the top of this file). False, nothing
/// done, where none runs that can be.
pub(super) fn request() -> bool {
    game_now().inspect(|game| game.press()).is_some()
}

/// How the last game ended, kept until the next job starts ([`forget`]): what
/// the console and the window say when the run is over ([`said`]). `None` where
/// none was played on the CMAC Engine.
pub(super) fn last() -> Option<Ended> {
    *LAST.lock().unwrap_or_else(|e| e.into_inner())
}

/// A job starts: [`last`] says nothing until a game has ended again.
pub(super) fn forget() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What the player is told of a stop, in the display language (the
/// catalogs' `launcher.status.game_*`, since the window's Stop button of the
/// same day); `None` where nobody pressed Stop (the window then says that the
/// game has ended, as before).
pub(super) fn said(how: Ended) -> Option<String> {
    said_by(how, &i18n::format)
}

/// [`said`] in English, whatever the display language: the Console page's
/// line, which is copied for others to read as the log's lines are.
pub(super) fn said_in_english(how: Ended) -> Option<String> {
    said_by(how, &english)
}

/// The English text of `key` with its `{0}`, `{1}` ... put in from `args`
/// (the catalogs' own `i18n::format` takes the display language's text).
fn english(key: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let text = i18n::english(key).unwrap_or(key);
    args.iter().enumerate().fold(text.to_owned(), |text, (n, arg)| text.replace(&format!("{{{n}}}"), &arg.to_string()))
}

fn said_by(how: Ended, tf: &dyn Fn(&'static str, &[&dyn std::fmt::Display]) -> String) -> Option<String> {
    match how {
        Ended::ByItself => None,
        Ended::Closed(_) => Some(tf("launcher.status.game_closed", &[])),
        Ended::Forced(Forced::NoWindow) => Some(tf("launcher.status.game_stopped_starting", &[])),
        Ended::Forced(Forced::Late) => Some(tf("launcher.status.game_forced", &[&GRACE.as_secs()])),
    }
}

/// [`Shown`] for the launcher's bottom line.
fn line(shown: Shown) -> Option<String> {
    match shown {
        Shown::Nothing | Shown::Running => None,
        Shown::Closing(left) => Some(i18n::format("launcher.status.closing_game", &[&left])),
        Shown::Ending => Some(i18n::text("launcher.status.ending_game").to_owned()),
    }
}

/// A game that plays: one started here, or a process CMAC Windows' starter started ([`Process`], 2026-12-26).
pub(super) trait Runs {
    fn id(&self) -> u32;
    fn handle(&self) -> HANDLE;
    /// How it ended, once it has.
    fn ended(&mut self) -> std::io::Result<Option<ExitStatus>>;
    /// Ends it by force.
    fn end(&mut self) -> std::io::Result<()>;
}

impl Runs for Child {
    fn id(&self) -> u32 {
        Child::id(self)
    }
    fn handle(&self) -> HANDLE {
        use std::os::windows::io::AsRawHandle as _;
        self.as_raw_handle() as HANDLE
    }
    fn ended(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.try_wait()
    }
    fn end(&mut self) -> std::io::Result<()> {
        self.kill()
    }
}

/// A process another program started, by its number.
pub(super) struct Process {
    id: u32,
    handle: usize,
}

impl Process {
    pub(super) fn open(id: u32) -> std::io::Result<Process> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
        // SAFETY: a plain call; the handle is ours until this is dropped.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, id) };
        if handle.is_null() { Err(std::io::Error::last_os_error()) } else { Ok(Process { id, handle: handle as usize }) }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: ours, open until now.
        unsafe { CloseHandle(self.handle as HANDLE) };
    }
}

impl Runs for Process {
    fn id(&self) -> u32 {
        self.id
    }
    fn handle(&self) -> HANDLE {
        self.handle as HANDLE
    }
    fn ended(&mut self) -> std::io::Result<Option<ExitStatus>> {
        use std::os::windows::process::ExitStatusExt as _;
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        // SAFETY: the handle is open, and may be waited for and asked.
        unsafe {
            if WaitForSingleObject(self.handle(), 0) != 0 {
                return Ok(None);
            }
            let mut code = 0;
            if GetExitCodeProcess(self.handle(), &mut code) == 0 { Err(std::io::Error::last_os_error()) } else { Ok(Some(ExitStatus::from_raw(code))) }
        }
    }
    fn end(&mut self) -> std::io::Result<()> {
        // SAFETY: the handle may end it. (Ended already is as good.)
        let done = unsafe { windows_sys::Win32::System::Threading::TerminateProcess(self.handle(), 1) } != 0;
        if done || matches!(self.ended(), Ok(Some(_))) { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}

/// Waits for the game `child` (the CMAC Engine's process) to end, for as long
/// as it plays, and closes it when Stop is pressed: its exit code, or
/// [`super::CANCELLED_CODE`] where it was ended by force (no crash: nothing is
/// to be explained). What a stop did goes to the run's output `out`. `data`:
/// the folder the engine keeps the saves in (`CMAC_DATA_DIR`), looked at
/// before the game is ended by force ([`saving_now`]).
pub(super) fn wait(child: &mut impl Runs, out: &mut impl Write, window: HWND, data: &Path) -> Result<u32> {
    let control = match Control::new() {
        Ok(control) => Arc::new(control),
        // No Stop for this run, which plays all the same.
        Err(why) => {
            tracing::warn!("{why:#}");
            return loop {
                if let Some(status) = child.ended()? {
                    break Ok(status.code().unwrap_or(-1) as u32);
                }
                std::thread::sleep(Duration::from_millis(500));
            };
        }
    };
    struct Known;
    impl Drop for Known {
        fn drop(&mut self) {
            *GAME.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    *GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(control.clone());
    let _known = Known;
    // A Cancel from the moment the game was being started ([`super::cancel`]
    // sets it first and then asks [`request`]: one of the two is seen).
    if super::CANCELLED.load(std::sync::atomic::Ordering::Acquire) {
        control.press();
    }
    let pid = child.id();
    let tell = |shown: Shown| {
        if let Some(line) = line(shown) {
            super::window::status(window, &line);
        }
    };
    let (status, how) = until_it_ends(child, &control, Stop::new(GRACE), || request_close(pid), || saving_now(data, SAVE_FRESH), tell, out)?;
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(how);
    Ok(match how {
        Ended::Forced(_) => super::CANCELLED_CODE,
        Ended::ByItself | Ended::Closed(_) => status.code().unwrap_or(-1) as u32,
    })
}

/// Whether the game writes a save at this moment, as far as it shows from
/// outside: the CMAC Engine writes each save into a folder `v<number>.new`
/// beside the slot's saves and gives it its name when it is whole (cmac-hle
/// `xgamesave.rs`, `commit`). One that changed less than `fresh` ago, or has a
/// file that did, is being written; an older one is what a run that ended in
/// the middle left, which the engine removes when it next saves there. `data`
/// is the engine's data folder: `<title>\saves\<user>\<configuration>\<slot>`
/// under it. Only names and times are read.
fn saving_now(data: &Path, fresh: Duration) -> bool {
    fn changed(path: &Path, fresh: Duration) -> bool {
        // (A time ahead of the clock was written just now.)
        std::fs::metadata(path).and_then(|meta| meta.modified()).is_ok_and(|at| at.elapsed().map_or(true, |age| age < fresh))
    }
    fn folders(dir: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    }
    // `deeper`: how many folders down from `dir` the slots are.
    fn look(dir: &Path, deeper: u32, fresh: Duration) -> bool {
        folders(dir).any(|entry| {
            let path = entry.path();
            if deeper > 0 {
                return look(&path, deeper - 1, fresh);
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with('v')
                && name.ends_with(".new")
                && (changed(&path, fresh) || std::fs::read_dir(&path).into_iter().flatten().flatten().any(|file| changed(&file.path(), fresh)))
        })
    }
    folders(data).any(|title| look(&title.path().join("saves"), 3, fresh))
}

/// [`wait`] with everything it reaches for given. `saving`: whether the game
/// writes a save now ([`saving_now`]).
fn until_it_ends(
    child: &mut impl Runs,
    control: &Control,
    mut stop: Stop,
    mut close: impl FnMut() -> bool,
    mut saving: impl FnMut() -> bool,
    mut tell: impl FnMut(Shown),
    out: &mut impl Write,
) -> Result<(ExitStatus, Ended)> {
    let process = child.handle();
    loop {
        if let Some(status) = child.ended()? {
            let how = stop.ended(Instant::now());
            if let Ended::Closed(after) = how {
                let _ = writeln!(out, "stop           the game closed by itself {:.1} s after it was asked", after.as_secs_f64());
            }
            return Ok((status, how));
        }
        let asked_before = stop.asked.is_some();
        let next = stop.next(Instant::now(), control.wanted(), &mut close);
        if !asked_before && stop.asked.is_some() {
            let _ = writeln!(
                out,
                "stop           Stop was pressed: the game was asked to close as its window's close button asks it, {} s at most",
                stop.grace.as_secs_f32()
            );
        }
        let shown = stop.shown(Instant::now());
        control.show(shown);
        tell(shown);
        match next {
            Next::Wait(most) => control.wait(process, most),
            Next::Force(why) => {
                // A save the game writes at this very moment is let finish
                // first, `stop.hold` at most: ended now, it would be lost (the
                // review of 2026-12-22). Looked at only here, never while the
                // game simply plays.
                let began = Instant::now();
                let mut held = false;
                while began.elapsed() < stop.hold && child.ended()?.is_none() && saving() {
                    held = true;
                    control.wait(process, Some(SAVE_LOOK));
                }
                if held {
                    let _ = writeln!(out, "stop           the game was writing a save: it was left alone for {:.1} s more", began.elapsed().as_secs_f64());
                    if child.ended()?.is_some() {
                        // It ended by itself meanwhile: not by force.
                        stop.forced = None;
                        continue;
                    }
                }
                let _ = match why {
                    Forced::NoWindow => writeln!(out, "stop           Stop was pressed and the game has no window to ask yet: ended"),
                    Forced::Late => writeln!(out, "stop           the game did not close within {} s: ended by force", stop.grace.as_secs_f32()),
                };
                child.end().context("The game could not be ended")?;
            }
        }
    }
}

/// The class of the window the CMAC Engine makes where the title has none
/// (cmac-gpu `host.rs`, `make_window`).
const LAYER_CLASS: &str = "cmac";
/// What the CMAC Engine names every window of the title's (cmac-hle
/// `lifecycle.rs`, `icon`), and the window the picture is shown in, with its
/// figures after a bar (cmac-gpu `host.rs`).
const NAME: &str = "Mudskipper \u{00d7} CMAC";

/// How surely a window of the game's process is the one the game is shown in,
/// the surest last. The engine closes the title for a close of that window
/// alone (cmac-gpu `is_title_window`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// A window as large as a game's, by its look: the title may have written
    /// its own text over the engine's in its first seconds.
    Plausible,
    /// The engine named it: the title's.
    Named,
    /// With figures after the name: the picture is shown in it.
    Shown,
    /// The engine's own, made only to show the picture in.
    Layer,
}

/// The rank of a shown top-level window of `class` with the text `text`, its
/// extended style and the size of its inside; `None`: never asked (a mod's
/// tool window or overlay, a message box).
fn rank(class: &str, text: &str, ex_style: u32, size: (i32, i32)) -> Option<Rank> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT};
    if class == LAYER_CLASS {
        return Some(Rank::Layer);
    }
    if let Some(rest) = text.strip_prefix(NAME) {
        return Some(if rest.starts_with(" |") { Rank::Shown } else { Rank::Named });
    }
    // The engine's own rule for a window that could be a game's (cmac-gpu
    // `window_candidate`, from vodka 0.8.0, #3996).
    let mods = ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) != 0;
    (!mods && class != "#32770" && size.0 >= 320 && size.1 >= 200).then_some(Rank::Plausible)
}

/// Posts one WM_CLOSE to the window the game of process `pid` is shown in, as
/// its close button and Alt+F4 do in the end; true where it was posted. Nothing
/// here waits for that window's thread.
fn request_close(pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let Some(window) = window_of(pid) else { return false };
    // SAFETY: a message without pointers; Windows checks the handle.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) != 0 }
}

/// The window [`request_close`] asks: the highest [`Rank`] of the process'
/// shown top-level windows, the first of two alike (they come from the front
/// to the back).
fn window_of(pid: u32) -> Option<HWND> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetClientRect, GetWindowLongPtrW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    };
    struct Best {
        pid: u32,
        window: Option<(Rank, HWND)>,
    }
    extern "system" fn look(window: HWND, best: LPARAM) -> i32 {
        // SAFETY: the window is the enumeration's; `best` is `window_of`'s,
        // alive for the whole of it. (GetWindowTextW reads another process'
        // window text from Windows and does not ask the window for it, so a
        // game that hangs does not hang this.)
        unsafe {
            let best = &mut *(best as *mut Best);
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            if owner != best.pid || IsWindowVisible(window) == 0 || GetAncestor(window, GA_ROOTOWNER) != window {
                return 1;
            }
            let (mut class, mut text) = ([0u16; 64], [0u16; 128]);
            let class_len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let text_len = GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
            let mut inside = RECT::default();
            GetClientRect(window, &mut inside);
            let found = rank(
                &String::from_utf16_lossy(&class[..class_len]),
                &String::from_utf16_lossy(&text[..text_len]),
                GetWindowLongPtrW(window, GWL_EXSTYLE) as u32,
                (inside.right - inside.left, inside.bottom - inside.top),
            );
            if let Some(found) = found
                && best.window.is_none_or(|(had, _)| found > had)
            {
                best.window = Some((found, window));
            }
        }
        1
    }
    let mut best = Best { pid, window: None };
    // SAFETY: the callback only writes `best`, which outlives the call.
    unsafe { EnumWindows(Some(look), &raw mut best as LPARAM) };
    best.window.map(|(_, window)| window)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// (vodka's `stop_posts_once_and_waits_only_until_the_original_deadline`.)
    #[test]
    fn the_game_is_asked_once_and_the_deadline_stands() {
        let began = Instant::now();
        let mut stop = Stop::new(GRACE);
        let never = || -> bool { unreachable!("asked without a press, or asked again") };
        assert_eq!(stop.next(began, false, never), Next::Wait(None), "nothing is polled while the game runs");
        assert_eq!((stop.shown(began), stop.ended(began)), (Shown::Running, Ended::ByItself));

        let pressed = began + Duration::from_secs(3600);
        assert_eq!(stop.next(pressed, true, || true), Next::Wait(Some(Duration::from_secs(1))));
        assert_eq!(stop.shown(pressed), Shown::Closing(10));
        // Half a second later, half a second to the next number.
        let later = pressed + 500 * MS;
        assert_eq!(stop.next(later, true, never), Next::Wait(Some(500 * MS)));
        assert_eq!((stop.shown(later), stop.ended(later)), (Shown::Closing(10), Ended::Closed(500 * MS)));
        assert_eq!(stop.shown(pressed + 1_001 * MS), Shown::Closing(9));
        let last = pressed + GRACE - MS;
        assert_eq!(stop.next(last, true, never), Next::Wait(Some(MS)));
        assert_eq!(stop.shown(last), Shown::Closing(1));
        // The time is over: by force, once.
        let over = pressed + GRACE;
        assert_eq!(stop.next(over, true, never), Next::Force(Forced::Late));
        assert_eq!(stop.next(over, true, never), Next::Wait(None), "then only its end is waited for");
        assert_eq!((stop.shown(over), stop.ended(over)), (Shown::Ending, Ended::Forced(Forced::Late)));
    }

    /// (vodka's `no_window_or_failed_post_keeps_immediate_stop`.)
    #[test]
    fn without_a_window_to_ask_it_is_ended_at_once() {
        let mut stop = Stop::new(GRACE);
        let now = Instant::now();
        assert_eq!(stop.next(now, true, || false), Next::Force(Forced::NoWindow));
        assert_eq!((stop.shown(now), stop.ended(now)), (Shown::Ending, Ended::Forced(Forced::NoWindow)));
        assert_eq!(stop.next(now, true, || unreachable!()), Next::Wait(None));
    }

    /// (vodka's `only_game_windows_are_closed`, by this engine's names.)
    #[test]
    fn the_window_the_game_is_shown_in_is_asked() {
        let big = (2560, 1440);
        assert_eq!(rank("cmac", "Mudskipper \u{00d7} CMAC", 0, big), Some(Rank::Layer));
        assert_eq!(rank("AnyClass", "Mudskipper \u{00d7} CMAC | 71 fps 14.1 ms/frame 6100 draws/frame", 0, big), Some(Rank::Shown));
        assert_eq!(rank("AnyClass", "Mudskipper \u{00d7} CMAC", 0, big), Some(Rank::Named));
        assert_eq!(rank("AnyClass", "the title's own words", 0, big), Some(Rank::Plausible));
        // A small window of the title's is the title's all the same.
        assert_eq!(rank("AnyClass", "Mudskipper \u{00d7} CMAC", 0, (1, 1)), Some(Rank::Named));
        assert!(Rank::Layer > Rank::Shown && Rank::Shown > Rank::Named && Rank::Named > Rank::Plausible);
        // A mod's overlays and menus, a message box: never.
        for ex_style in [0x80, 0x0800_0000, 0x20] {
            assert_eq!(rank("ModOverlay", "", ex_style, big), None, "{ex_style:#x}");
        }
        assert_eq!(rank("ModMenu", "a menu", 0, (1, 1)), None);
        assert_eq!(rank("#32770", "an error", 0, (400, 300)), None);
    }

    /// The names are the engine's own, in its source beside this one.
    #[test]
    fn the_names_are_the_engines() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("nvidia").join("cmac").join("crates");
        let host = std::fs::read_to_string(source.join("cmac-gpu").join("src").join("host.rs")).unwrap();
        assert!(host.contains(&format!("const CLASS: PCWSTR = w!(\"{LAYER_CLASS}\");")));
        assert!(host.contains("format!(\"Mudskipper \\u{00d7} CMAC | {fps:.0} fps"));
        let lifecycle = std::fs::read_to_string(source.join("cmac-hle").join("src").join("modules").join("lifecycle.rs")).unwrap();
        assert!(lifecycle.contains("\"Mudskipper \\u{00d7} CMAC\\0\""));
    }

    /// A process without a window that runs for a minute.
    fn windowless() -> Child {
        use std::os::windows::process::CommandExt as _;
        std::process::Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stdin(std::process::Stdio::null())
            .creation_flags(super::super::CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
    }

    fn run(child: &mut Child, control: &Control, grace: Duration, close: impl FnMut() -> bool) -> (ExitStatus, Ended, Vec<Shown>, String) {
        run_saving(child, control, Stop::new(grace), close, || false)
    }

    fn run_saving(
        child: &mut Child,
        control: &Control,
        stop: Stop,
        close: impl FnMut() -> bool,
        saving: impl FnMut() -> bool,
    ) -> (ExitStatus, Ended, Vec<Shown>, String) {
        let (mut seen, mut out) = (Vec::new(), Vec::new());
        let (status, how) = until_it_ends(child, control, stop, close, saving, |s| seen.push(s), &mut out).unwrap();
        (status, how, seen, String::from_utf8(out).unwrap())
    }

    /// The review's (2026-12-22): a game that is to be ended by force and
    /// writes a save at that moment is left alone until the save is whole, and
    /// no longer than the hold; one that writes none is ended at once, as
    /// before.
    #[test]
    fn a_save_being_written_is_waited_for_before_force() {
        // The save is whole after a few looks: ended then, not at once.
        let mut child = windowless();
        let control = Control::new().unwrap();
        control.press();
        let (mut looks, began) = (0, Instant::now());
        let stop = Stop { hold: Duration::from_secs(30), ..Stop::new(GRACE) };
        let (status, how, _, out) = run_saving(&mut child, &control, stop, || false, || {
            looks += 1;
            looks <= 3
        });
        assert!(!status.success());
        assert_eq!((how, looks), (Ended::Forced(Forced::NoWindow), 4));
        assert!(began.elapsed() >= SAVE_LOOK && began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        assert!(out.contains("was writing a save") && out.contains("no window to ask"), "{out}");

        // A save that is never whole (the game hangs in it): ended when the hold is over.
        let mut child = windowless();
        let control = Control::new().unwrap();
        control.press();
        let began = Instant::now();
        let stop = Stop { hold: 300 * MS, ..Stop::new(GRACE) };
        let (status, how, _, out) = run_saving(&mut child, &control, stop, || false, || true);
        assert!(!status.success());
        assert_eq!(how, Ended::Forced(Forced::NoWindow));
        assert!(began.elapsed() >= 300 * MS && began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        assert!(out.contains("was writing a save"), "{out}");
    }

    /// A game that ends by itself while its save is waited for was not ended
    /// by force, and keeps its own exit code.
    #[test]
    fn a_game_that_ends_while_its_save_is_waited_for_was_not_forced() {
        use std::os::windows::process::CommandExt as _;
        let mut child = std::process::Command::new("findstr.exe")
            .arg("nothing-of-this-kind")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .creation_flags(super::super::CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take();
        let control = Control::new().unwrap();
        control.press();
        // No window to ask; the "save" is whole once its input is let go of, which ends it.
        let stop = Stop { hold: Duration::from_secs(30), ..Stop::new(GRACE) };
        let (status, how, _, out) = run_saving(&mut child, &control, stop, || false, || {
            drop(input.take());
            true
        });
        assert_eq!(status.code(), Some(1), "findstr's own code for nothing found");
        assert_eq!(how, Ended::ByItself);
        assert!(out.contains("was writing a save") && !out.contains("ended"), "{out}");
    }

    /// What is taken for a save being written: the engine's `v<number>.new`
    /// folder where the slots are, changed a moment ago. Not a save that is
    /// whole, not a folder of that name elsewhere, not one left long ago.
    #[test]
    fn a_save_being_written_is_seen_from_outside() {
        let data = std::env::temp_dir().join(format!("mud-stop-saving-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let slot = data.join("7952987A").join("saves").join("0009000000000001").join("00000000-0000-0000-0000-00007952987a").join("slot~1");
        std::fs::create_dir_all(slot.join("v4")).unwrap();
        std::fs::write(slot.join("v4").join("manifest"), b"whole").unwrap();
        // (Higher up, where no save is written.)
        std::fs::create_dir_all(data.join("7952987A").join("saves").join("v9.new")).unwrap();
        std::fs::create_dir_all(data.join("7952987A").join("storage").join("a").join("b").join("c").join("v9.new")).unwrap();
        assert!(!saving_now(&data, SAVE_FRESH));
        assert!(!saving_now(&data.join("none"), SAVE_FRESH));

        std::fs::create_dir_all(slot.join("v5.new")).unwrap();
        std::fs::write(slot.join("v5.new").join("0"), b"half").unwrap();
        assert!(saving_now(&data, SAVE_FRESH));
        // Left by a run that ended in the middle, as far as its age goes.
        assert!(!saving_now(&data, Duration::ZERO));
        // Whole: the engine gave it its name.
        std::fs::rename(slot.join("v5.new"), slot.join("v5")).unwrap();
        assert!(!saving_now(&data, SAVE_FRESH));
        std::fs::remove_dir_all(&data).unwrap();
    }

    /// (vodka's `a_child_without_a_window_is_killed_at_once`.)
    #[test]
    fn a_real_process_without_a_window_is_ended_at_once() {
        let mut child = windowless();
        let control = Control::new().unwrap();
        control.press();
        let (pid, began) = (child.id(), Instant::now());
        let (status, how, seen, out) = run(&mut child, &control, GRACE, || request_close(pid));
        assert!(!status.success());
        assert_eq!(how, Ended::Forced(Forced::NoWindow));
        assert_eq!(seen.last(), Some(&Shown::Ending));
        assert!(began.elapsed() < GRACE, "no grace for a process that cannot be asked");
        assert!(out.contains("no window to ask"), "{out}");
    }

    /// (vodka's `a_child_that_ignores_the_close_is_killed_after_the_grace`.)
    /// The press comes from another thread while the game is waited for.
    #[test]
    fn a_real_process_that_does_not_close_is_ended_after_the_grace() {
        let mut child = windowless();
        let control = Arc::new(Control::new().unwrap());
        let presser = {
            let control = control.clone();
            std::thread::spawn(move || {
                std::thread::sleep(100 * MS);
                control.press();
                Instant::now()
            })
        };
        let mut asked = 0;
        let (status, how, seen, out) = run(&mut child, &control, 300 * MS, || {
            asked += 1;
            true
        });
        let pressed = presser.join().unwrap();
        assert!(!status.success());
        assert_eq!((how, asked), (Ended::Forced(Forced::Late), 1));
        assert!(pressed.elapsed() >= 250 * MS, "{:?}", pressed.elapsed());
        assert_eq!((seen.first(), seen.last()), (Some(&Shown::Running), Some(&Shown::Ending)));
        assert!(seen.contains(&Shown::Closing(1)), "{seen:?}");
        assert!(out.contains("asked to close") && out.contains("ended by force"), "{out}");
    }

    /// A process that closes when asked is never ended by force, and its own
    /// exit code is kept.
    #[test]
    fn a_real_process_that_closes_when_asked_keeps_its_own_end() {
        use std::os::windows::process::CommandExt as _;
        // It ends by itself as soon as its input does: "asked" is letting go of it.
        let mut child = std::process::Command::new("findstr.exe")
            .arg("nothing-of-this-kind")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .creation_flags(super::super::CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take();
        let control = Control::new().unwrap();
        control.press();
        let (status, how, _, out) = run(&mut child, &control, GRACE, || input.take().is_some());
        assert_eq!(status.code(), Some(1), "findstr's own code for nothing found");
        assert!(matches!(how, Ended::Closed(after) if after < GRACE), "{how:?}");
        assert!(out.contains("closed by itself"), "{out}");
    }

    /// Windows' own answer: a window that looks like the engine's gets the one
    /// WM_CLOSE, not the mod's window beside it. All are far off every screen,
    /// and none takes the focus. In a process of its own, so that no window of
    /// another test is among them.
    #[test]
    fn the_close_reaches_the_games_window_alone() {
        const CHILD: &str = "MUD_STOP_TEST_WINDOWS";
        if std::env::var_os(CHILD).is_none() {
            let name = concat!(module_path!(), "::the_close_reaches_the_games_window_alone").split_once("::").unwrap().1;
            let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name]).env(CHILD, "1").output().unwrap();
            assert!(run.status.success() && String::from_utf8_lossy(&run.stdout).contains("1 passed"), "{run:?}");
            return;
        }
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, WM_CLOSE, WNDCLASSW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        };
        let make = |class: &str, text: &str| -> HWND {
            let (class, text) = (super::super::wide(class), super::super::wide(text));
            // SAFETY: strings that end in 0 and outlive the calls; the default
            // procedure is Windows' own.
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let kind = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
                RegisterClassW(&kind);
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    text.as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    -30_000,
                    -30_000,
                    400,
                    300,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                )
            }
        };
        let a_mods = make("StopTestMod", "a mod's menu");
        let named = make("StopTestTitle", "Mudskipper \u{00d7} CMAC");
        let shown = make("StopTestShown", "Mudskipper \u{00d7} CMAC | 60 fps 16.7 ms/frame 5000 draws/frame");
        assert!(!a_mods.is_null() && !named.is_null() && !shown.is_null());
        assert!(request_close(std::process::id()));
        let mut closed = Vec::new();
        // SAFETY: this thread's own messages; the windows are its own.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, std::ptr::null_mut(), WM_CLOSE, WM_CLOSE, PM_REMOVE) != 0 {
                closed.push(message.hwnd as usize);
            }
            for window in [a_mods, named, shown] {
                DestroyWindow(window);
            }
        }
        assert_eq!(closed, [shown as usize]);
        assert!(!request_close(std::process::id()), "gone, and nothing else is asked");
    }

    /// What the player is told of a stop, and that no words come where none was
    /// asked for.
    #[test]
    fn the_player_is_told_what_became_of_it() {
        assert_eq!((said(Ended::ByItself), said_in_english(Ended::ByItself)), (None, None));
        assert!(said_in_english(Ended::Closed(MS)).is_some_and(|s| s.contains("closed")));
        assert!(said_in_english(Ended::Forced(Forced::NoWindow)).is_some_and(|s| s.contains("while it was starting")));
        assert!(said_in_english(Ended::Forced(Forced::Late)).is_some_and(|s| s.contains("10 seconds") && s.contains("the save before it is whole")));
        assert_eq!((line(Shown::Running), line(Shown::Nothing)), (None, None));
        // (The window's own are in the display language, which another test may have chosen:
        // each has words, the seconds in them, and no key or place left unfilled.)
        for how in [Ended::Closed(MS), Ended::Forced(Forced::NoWindow), Ended::Forced(Forced::Late)] {
            assert!(said(how).is_some_and(|s| s.contains(' ') && !s.contains("launcher.") && !s.contains("{0}")), "{how:?}");
        }
        assert!(said(Ended::Forced(Forced::Late)).is_some_and(|s| s.contains("10")));
        assert!(line(Shown::Closing(7)).is_some_and(|s| s.contains('7') && !s.contains("launcher.") && !s.contains("{0}")));
        assert!(line(Shown::Ending).is_some_and(|s| !s.contains("launcher.")));
    }

    /// Stop's words are in all nine languages, each with the place its
    /// seconds go to.
    #[test]
    fn every_language_has_stops_words() {
        const KEYS: [&str; 11] = [
            "launcher.hub.stop",
            "launcher.hub.closing",
            "launcher.pop.stop_game.title",
            "launcher.pop.stop_game.text",
            "launcher.pop.stop_game.go",
            "launcher.pop.stop_game.back",
            "launcher.status.closing_game",
            "launcher.status.ending_game",
            "launcher.status.game_closed",
            "launcher.status.game_stopped_starting",
            "launcher.status.game_forced",
        ];
        let tags: Vec<&str> = i18n::languages().map(|(tag, _)| tag).collect();
        assert_eq!(tags.len(), 9);
        for tag in tags {
            let messages = i18n::messages(tag).expect("a catalog");
            for key in KEYS {
                let said = messages.iter().find(|(k, _)| *k == key).map(|(_, text)| *text).unwrap_or_else(|| panic!("{tag}: no text for {key}"));
                assert!(!said.trim().is_empty(), "{tag}: {key}");
                assert_eq!(said.contains("{0}"), matches!(key, "launcher.status.closing_game" | "launcher.status.game_forced"), "{tag}: {key}: {said}");
            }
        }
    }
}
