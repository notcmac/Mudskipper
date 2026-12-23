//! The Console page's lines: what the game and the launcher's jobs print,
//! kept for the page to show live (2026-12-10, the launcher rework). The
//! page is modelled on the Console page of vodka's launcher (skuza-oss/vodka,
//! GPL-3.0-or-later, f779d93: `launcher/src/main.ts`, and
//! `launcher/src-tauri/src/process.rs` for how it takes the output in); the
//! code here is ours, for a window we draw ourselves.
//!
//! Where the lines come from (`super::start`, `super::run_with_progress`,
//! `super::one`, `super::cmac`):
//! - a translate or warm job's two pipes, line by line as they are read
//!   ([`line`]);
//! - the game's run on either engine, whose output goes straight to the
//!   run's own `logs\run-<date>_<time>-play.txt` (since 2026-12-12; also
//!   named `launcher-output.txt`, `super::start_output`) and through no pipe:
//!   the file is followed as it grows ([`follow`]) until the run ends;
//! - cmac's preload passes, whose output goes to its `preload.log`: followed
//!   the same way;
//! - the launcher's own line at each job's start and end ([`note`]).
//!
//! Nothing here writes to a log file: those are as they were.
//!
//! What the page (`window\page_console.rs`) uses: [`lines`] at every paint,
//! [`clear`], and [`text`] for Copy (the clipboard itself is the kit's
//! `copy_text`); `super::window::REFRESH` is posted to the window when lines
//! come in ([`attach`], [`Pace`]).

use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;

/// How many lines are kept, the newest: a long session prints tens of
/// thousands, and all of them are in the log files (vodka's page keeps
/// 8,000 rows of a web view; ours are drawn by hand).
const KEPT: usize = 5_000;
/// The longest line kept, in bytes: the engines' longest are about 1,000.
const LONGEST: usize = 4_096;
/// The least time between two `REFRESH` messages to the window: four a
/// second at most, however fast the lines come.
const GAP_MS: u64 = 250;
/// How often a followed file is looked at.
const LOOK: Duration = Duration::from_millis(200);
/// The most read from a followed file in one look; the rest at the next.
const MOST: u64 = 1 << 20;

/// How a line is shown: red, amber or as plain text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Plain,
    Warning,
    Error,
}

/// The time of day a line came in, on this PC's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Time {
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) second: u8,
}

impl Time {
    fn now() -> Self {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: plain numbers, zero is a value of each; the call fills them.
        let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: the out pointer is ours.
        unsafe { GetLocalTime(&mut t) };
        Self { hour: t.wHour as u8, minute: t.wMinute as u8, second: t.wSecond as u8 }
    }
}

/// `HH:MM:SS`, as the page and Copy write it.
impl std::fmt::Display for Time {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }
}

/// One line of the console.
#[derive(Clone, Debug)]
pub(super) struct Line {
    /// Its number: 1 for the first line since the launcher started, counted
    /// on through Clear and through the oldest lines going. A page that is
    /// not following the newest line keeps its place by it.
    pub(super) seq: u64,
    pub(super) time: Time,
    pub(super) level: Level,
    /// The launcher's own line (a job's start or end, [`note`]), not output.
    pub(super) note: bool,
    /// The text without colour codes or control characters ([`clean`]).
    pub(super) text: Arc<str>,
}

/// A line as it is shown: its line end, the terminal's colour codes (the
/// engines' log lines carry them, also into a file) and other control
/// characters taken out, a tab as spaces to the next eighth column, and cut
/// at [`LONGEST`] bytes. Borrowed where nothing had to change.
fn clean(raw: &str) -> Cow<'_, str> {
    let raw = raw.trim_end_matches(['\r', '\n']);
    if raw.len() <= LONGEST && !raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len().min(LONGEST) + 4);
    let mut column = 0usize;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            // `ESC [ ... letter` (colours, cursor moves); `ESC ] ... BEL`
            // (a window title); any other `ESC x`.
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => {
                let spaces = 8 - column % 8;
                out.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            c if c.is_control() => {}
            c => {
                if out.len() + c.len_utf8() > LONGEST {
                    out.push('\u{2026}');
                    break;
                }
                out.push(c);
                column += 1;
            }
        }
    }
    Cow::Owned(out)
}

/// Words that make a printed line an error, and ones that make it a warning
/// ([`said_level`]). Short on purpose: a count such as "3 missing" or
/// "lost 0" is ordinary in the engines' output and must stay plain (looked
/// at this PC's runs, 2026-12-10: none of 1,600 printed lines is marked).
const ERRORS: [&str; 5] = ["error", "panicked at", "unhandled exception", "fatal", "access violation"];
const WARNINGS: [&str; 13] = [
    "warning",
    "warn:",
    "failed",
    "failure",
    "could not",
    "cannot",
    "can't",
    "unable to",
    "refused",
    "denied",
    "did not load",
    "not found",
    "timed out",
];

/// Whether `lower` (lower case) says `word` as a word of its own (or its
/// plural), and not as a count of none: "0 errors", "no warnings",
/// "failed=0" and "errors: 0" say that all is well.
fn says(lower: &str, word: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(at) = lower[from..].find(word).map(|i| i + from) {
        from = at + word.len();
        if at > 0 && bytes[at - 1].is_ascii_alphanumeric() {
            continue;
        }
        let mut after = &lower[from..];
        if word.ends_with(|c: char| c.is_ascii_alphabetic()) {
            after = after.strip_prefix('s').unwrap_or(after);
            if after.starts_with(|c: char| c.is_ascii_alphabetic()) {
                continue;
            }
        }
        let before = lower[..at].split_ascii_whitespace().next_back();
        let none_after = ["=0", ": 0", " 0"].iter().any(|none| {
            after.strip_prefix(none).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '.'))
        });
        if matches!(before, Some("0" | "no")) || none_after {
            continue;
        }
        return true;
    }
    false
}

/// The level a line's own words give it, `None` where they give none.
///
/// The engines' log lines name theirs (`<time>  WARN <where>: ...`, the
/// time first where there is one): that is taken as it stands, so an INFO
/// line that speaks of an error stays plain. A printed line is read for a
/// few plain words ([`ERRORS`], [`WARNINGS`]).
fn said_level(text: &str) -> Option<Level> {
    let named = |word: &str| match word {
        "ERROR" => Some(Level::Error),
        "WARN" => Some(Level::Warning),
        "INFO" | "DEBUG" | "TRACE" => Some(Level::Plain),
        _ => None,
    };
    let mut words = text.split_ascii_whitespace();
    let first = words.next()?;
    if let Some(level) = named(first) {
        return Some(level);
    }
    if first.starts_with(|c: char| c.is_ascii_digit())
        && let Some(level) = words.next().and_then(named)
    {
        return Some(level);
    }
    let lower = text.to_ascii_lowercase();
    if ERRORS.iter().any(|word| says(&lower, word)) {
        Some(Level::Error)
    } else if WARNINGS.iter().any(|word| says(&lower, word)) {
        Some(Level::Warning)
    } else {
        None
    }
}

/// What a `PROGRESS <what> <numbers>` line counts (the jobs' and cmac's
/// preload passes' lines for the launcher's bar), else `None`.
fn progress_of(text: &str) -> Option<&str> {
    text.strip_prefix("PROGRESS ")?.split_ascii_whitespace().next()
}

/// The lines kept, the newest [`Buffer::kept`] of them.
struct Buffer {
    lines: VecDeque<Line>,
    kept: usize,
    /// The number of the last line taken in ([`Line::seq`]).
    seq: u64,
    /// Counts up whenever the lines change (one more, one replaced, Clear).
    version: u64,
    /// The last line was a panic's first (`... panicked at <place>:`): its
    /// message is the next line, which says nothing of its level itself.
    after_panic: bool,
}

impl Buffer {
    const fn new(kept: usize) -> Self {
        Self { lines: VecDeque::new(), kept, seq: 0, version: 0, after_panic: false }
    }

    /// Takes in one line, come at `time`. Output (`note`: `None`) gets its
    /// level from its words, or where it is a continuation (it begins with a
    /// space) from the line before; the launcher's own line is given its.
    ///
    /// A `PROGRESS` line straight after one of the same kind takes its
    /// place: the jobs print eight a second for the launcher's bar, which
    /// would push everything else out; the page shows the count moving in
    /// one row instead.
    fn push(&mut self, raw: &str, time: Time, note: Option<Level>) {
        let text = clean(raw);
        self.version += 1;
        if note.is_none()
            && let Some(what) = progress_of(&text)
            && let Some(last) = self.lines.back_mut()
            && !last.note
            && progress_of(&last.text) == Some(what)
        {
            last.time = time;
            last.text = Arc::from(&*text);
            return;
        }
        let level = match note.or_else(|| said_level(&text)) {
            Some(level) => level,
            None if self.after_panic => Level::Error,
            None if text.starts_with([' ', '\t']) => self.lines.back().filter(|last| !last.note).map_or(Level::Plain, |last| last.level),
            None => Level::Plain,
        };
        self.after_panic = note.is_none() && text.contains("panicked at");
        self.seq += 1;
        self.lines.push_back(Line { seq: self.seq, time, level, note: note.is_some(), text: Arc::from(&*text) });
        while self.lines.len() > self.kept {
            self.lines.pop_front();
        }
    }

    fn clear(&mut self) {
        self.lines.clear();
        self.after_panic = false;
        self.version += 1;
    }

    /// Every line kept as one text, `[HH:MM:SS] <line>` each, with Windows'
    /// line ends (the clipboard's and Notepad's).
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(self.lines.iter().map(|l| l.text.len() + 13).sum());
        for line in &self.lines {
            let _ = write!(out, "[{}] {}\r\n", line.time, line.text);
        }
        out
    }
}

/// When the window is told of new lines (`REFRESH`): at once for the first
/// after a quiet spell, then [`GAP_MS`] apart at most, and the last lines of
/// a burst always (so the page never stays behind). One message is
/// outstanding at a time: until the page has painted and asked for the
/// lines ([`Pace::seen`]) no other is sent, so while another page is open, or
/// the window is minimised, a game that prints all the time costs a single
/// repaint and not four a second.
#[derive(Debug, Default, PartialEq, Eq)]
struct Pace {
    /// When the window was last told, in milliseconds on any steady clock.
    told_at: Option<u64>,
    /// Lines came in that the page has not been given.
    news: bool,
    /// The window was told and the page has not asked since.
    outstanding: bool,
}

/// What the thread that tells the window does next ([`Pace::next`]).
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Post `REFRESH` now.
    Tell,
    /// Ask again after this many milliseconds.
    Wait(u64),
    /// Nothing to tell: sleep until lines come in or the page asks.
    Idle,
}

impl Pace {
    const fn new() -> Self {
        Self { told_at: None, news: false, outstanding: false }
    }

    /// Lines came in.
    fn mark(&mut self) {
        self.news = true;
    }

    /// The page asked for the lines: it has all of them now.
    fn seen(&mut self) {
        self.news = false;
        self.outstanding = false;
    }

    fn next(&mut self, now_ms: u64) -> Step {
        if !self.news || self.outstanding {
            return Step::Idle;
        }
        match self.told_at {
            Some(told) if now_ms < told + GAP_MS => Step::Wait(told + GAP_MS - now_ms),
            _ => {
                self.news = false;
                self.outstanding = true;
                self.told_at = Some(now_ms);
                Step::Tell
            }
        }
    }
}

struct State {
    buffer: Buffer,
    pace: Pace,
}

static STATE: Mutex<State> = Mutex::new(State { buffer: Buffer::new(KEPT), pace: Pace::new() });
/// Wakes the thread that tells the window ([`teller`]).
static NEWS: Condvar = Condvar::new();
/// The launcher's window (0: none yet), for `REFRESH`.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The lines and the pace; a thread that panicked while it held them does
/// not take the console down with it.
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Takes in `lines` (each may hold several, by line ends) at this moment,
/// and has the window told.
fn feed<'a>(lines: impl IntoIterator<Item = &'a str>, note: Option<Level>) {
    let time = Time::now();
    let mut state = state();
    let before = state.buffer.version;
    for text in lines {
        for one in text.strip_suffix('\n').unwrap_or(text).split('\n') {
            state.buffer.push(one, time, note);
        }
    }
    if state.buffer.version != before {
        state.pace.mark();
        drop(state);
        NEWS.notify_one();
    }
}

/// A line of output, from any thread (the tests'; the AMD engine's piped jobs fed it).
#[cfg(test)]
pub(super) fn line(text: &str) {
    feed([text], None);
}

/// A line of the launcher's own (a job's start, how it ended), shown at
/// `level`. This user's own folder in it is written `%USERPROFILE%`
/// ([`without_profile`]): what the launcher adds to the console names no
/// Windows user. (Output is shown as it comes.)
pub(super) fn note(level: Level, text: &str) {
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    feed([without_profile(text, &profile).as_ref()], Some(level));
}

/// `text` with the folder `profile` (this user's own, `%USERPROFILE%`: its
/// last part is the Windows user name) written as `%USERPROFILE%`, in any
/// case of its ASCII letters. Only where the folder's name ends there: a
/// longer name that begins with it is another folder.
fn without_profile<'a>(text: &'a str, profile: &str) -> Cow<'a, str> {
    let profile = profile.trim_end_matches(['\\', '/']);
    // (Not a drive's root or nothing at all: that would be no name.)
    if profile.len() < 4 || text.len() < profile.len() {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    let mut kept = 0;
    let mut at = 0;
    while at + profile.len() <= text.len() {
        let end = at + profile.len();
        if text.is_char_boundary(at)
            && text.is_char_boundary(end)
            && text[at..end].eq_ignore_ascii_case(profile)
            && !text[end..].starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            out.push_str(&text[kept..at]);
            out.push_str("%USERPROFILE%");
            at += profile.len();
            kept = at;
        } else {
            at += 1;
        }
    }
    if kept == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[kept..]);
    Cow::Owned(out)
}

/// The window to tell of new lines (`super::window::REFRESH`); the first
/// call starts the thread that tells it ([`teller`]).
pub(super) fn attach(window: HWND) {
    static TELLER: Once = Once::new();
    WINDOW.store(window as usize, Ordering::Release);
    TELLER.call_once(|| {
        let _ = std::thread::Builder::new().name("console refresh".to_owned()).spawn(teller);
    });
    NEWS.notify_one();
}

/// Milliseconds on a steady clock, from the first call.
fn now_ms() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Tells the window of new lines at [`Pace`]'s pace, for as long as the
/// launcher runs; asleep while there is nothing to tell.
fn teller() {
    use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
    loop {
        let wait = {
            let mut state = state();
            loop {
                match state.pace.next(now_ms()) {
                    Step::Tell => break None,
                    Step::Wait(ms) => break Some(ms),
                    Step::Idle => state = NEWS.wait(state).unwrap_or_else(std::sync::PoisonError::into_inner),
                }
            }
        };
        match wait {
            Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
            None => {
                let window = WINDOW.load(Ordering::Acquire) as HWND;
                // SAFETY: a message to our window (gone: not delivered).
                unsafe { PostMessageW(window, super::window::REFRESH, 0, 0) };
            }
        }
    }
}

/// The lines to show, the oldest first. The page asks at every paint: that
/// is cheap (a line's text is shared, not copied), and asking is also how
/// the console knows the page has the newest lines, after which the window
/// is told of the next ([`Pace`]).
pub(super) fn lines() -> Vec<Line> {
    let mut state = state();
    state.pace.seen();
    state.buffer.lines.iter().cloned().collect()
}

/// Empties the console. The log files are not touched.
pub(super) fn clear() {
    state().buffer.clear();
}

/// The whole console as one text, `[HH:MM:SS] <line>` each with Windows'
/// line ends, for Copy. (The page puts it on the clipboard with the kit's
/// `copy_text`: the clipboard code this file had at first went when the kit
/// brought its own, 2026-12-10.)
///
/// Without names, folders, mail and network addresses ([`super::redact`],
/// 2026-12-22, after vodka v0.9.0): it is copied to be shown to others. The
/// page itself shows the lines as they came.
pub(super) fn text() -> String {
    let text = state().buffer.text();
    if text.is_empty() { text } else { super::redact::this_pc().text(&text) }
}

/// A file read as it grows: a run's output, which the game writes straight
/// into a file and through no pipe.
struct Tail {
    path: PathBuf,
    /// How far the file has been read.
    at: u64,
    /// The bytes of a line whose end has not been written yet.
    part: Vec<u8>,
}

impl Tail {
    fn new(path: &Path) -> Self {
        Self { path: path.to_path_buf(), at: 0, part: Vec::new() }
    }

    /// The whole lines written since the last look (bad bytes replaced);
    /// none while the file is not there. A file that is shorter than what
    /// was read is a new one in its place and is read from its start.
    fn look(&mut self) -> Vec<String> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let Ok(mut file) = std::fs::File::open(&self.path) else { return Vec::new() };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < self.at {
            self.at = 0;
            self.part.clear();
        }
        if len == self.at || file.seek(SeekFrom::Start(self.at)).is_err() {
            return Vec::new();
        }
        let mut new = Vec::new();
        let _ = file.take(MOST).read_to_end(&mut new);
        self.at += new.len() as u64;
        self.part.extend_from_slice(&new);
        let mut lines = Vec::new();
        let mut from = 0;
        while let Some(end) = memchr::memchr(b'\n', &self.part[from..]) {
            lines.push(String::from_utf8_lossy(&self.part[from..from + end]).into_owned());
            from += end + 1;
        }
        self.part.drain(..from);
        // A line with no end in sight is shown as far as it has come.
        if self.part.len() > 16 * LONGEST {
            lines.extend(self.rest());
        }
        lines
    }

    /// The last line where the file does not end with a line end.
    fn rest(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.part);
        (!rest.is_empty()).then(|| String::from_utf8_lossy(&rest).into_owned())
    }
}

/// A file being followed ([`follow`]) for as long as this is held: letting
/// go of it reads what is left and stops.
pub(super) struct Follow {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Follow {
    fn drop(&mut self) {
        // The thread wakes at once (its channel is closed), reads the rest
        // and ends: every line of the run is in before the caller goes on.
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Follows the file at `path` from its start as it grows, each new line
/// into the console, until what is returned is let go of (the run is over).
/// For output that goes straight to a file: call it once the file has been
/// made anew, so that an earlier run's lines are not taken for this one's.
/// Reading does not disturb the writer (the file is opened for reading,
/// shared with everything), and the file itself is left as it is.
pub(super) fn follow(path: &Path) -> Follow {
    follow_to(path, |lines| feed(lines.iter().map(String::as_str), None))
}

/// [`follow`] with the lines given to `sink`, some at a time.
fn follow_to(path: &Path, sink: impl Fn(Vec<String>) + Send + 'static) -> Follow {
    let (stop, stopped) = mpsc::channel::<()>();
    let mut tail = Tail::new(path);
    let thread = std::thread::Builder::new()
        .name("console follow".to_owned())
        .spawn(move || {
            loop {
                // (Nothing is ever sent: the wait ends early only when the
                // sender is let go of.)
                let over = matches!(stopped.recv_timeout(LOOK), Err(mpsc::RecvTimeoutError::Disconnected));
                let mut lines = tail.look();
                if over {
                    // What a large last burst left for further looks, and a
                    // last line without its end.
                    for _ in 0..64 {
                        let more = tail.look();
                        if more.is_empty() {
                            break;
                        }
                        lines.extend(more);
                    }
                    lines.extend(tail.rest());
                }
                if !lines.is_empty() {
                    sink(lines);
                }
                if over {
                    break;
                }
            }
        })
        .ok();
    Follow { stop: Some(stop), thread }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: Time = Time { hour: 12, minute: 0, second: 5 };

    fn levels(buffer: &Buffer) -> Vec<Level> {
        buffer.lines.iter().map(|l| l.level).collect()
    }

    /// The cap: the newest lines stay, numbered on.
    #[test]
    fn the_newest_lines_are_kept_up_to_the_cap() {
        let mut buffer = Buffer::new(3);
        for n in 1..=5 {
            buffer.push(&format!("line {n}"), NOON, None);
        }
        let kept: Vec<(u64, &str)> = buffer.lines.iter().map(|l| (l.seq, &*l.text)).collect();
        assert_eq!(kept, [(3, "line 3"), (4, "line 4"), (5, "line 5")]);
        assert_eq!(buffer.version, 5);
        // Clear empties it; the numbers go on, and the version says it changed.
        buffer.clear();
        assert!(buffer.lines.is_empty());
        assert_eq!(buffer.version, 6);
        buffer.push("after", NOON, None);
        assert_eq!(buffer.lines[0].seq, 6);
        // The page's own cap is a few thousand.
        const { assert!(KEPT >= 2_000) };
        const { assert!(KEPT <= 10_000) };
    }

    /// The levels, from the engines' log lines as a run's file has them
    /// (with the terminal's colour codes) and from printed lines.
    #[test]
    fn a_lines_level_comes_from_its_own_words() {
        let level = |text: &str| said_level(&clean(text));
        // The engines' log lines name their level.
        assert_eq!(level("2026-12-10T18:51:17.105300Z  WARN cmac_gpu::queue: queues: a wait was not met"), Some(Level::Warning));
        assert_eq!(level("2026-12-10T18:51:17.105300Z ERROR cmac_gpu::regions: memory the GPU owns: read outside"), Some(Level::Error));
        assert_eq!(level("2026-12-10T18:51:17.105300Z  INFO cmac::run: no error, nothing failed"), Some(Level::Plain));
        assert_eq!(level(" WARN mudskipper_hle::kernel: host DLL refused"), Some(Level::Warning));
        assert_eq!(
            level("\u{1b}[2m2026-12-10T18:51:17.105300Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \u{1b}[2mcmac::hooks\u{1b}[0m\u{1b}[2m:\u{1b}[0m audio: no output"),
            Some(Level::Warning)
        );
        // Printed lines: a few plain words.
        assert_eq!(level("Error: the game's executable was not found"), Some(Level::Error));
        assert_eq!(level("thread 'main' panicked at src\\run.rs:10:5:"), Some(Level::Error));
        assert_eq!(level("cmac: unhandled exception 0xc0000005 at 0x7ff600001234"), Some(Level::Error));
        assert_eq!(level("it did not load (Windows error 126): running without it."), Some(Level::Error));
        assert_eq!(level("warning: the page file is small"), Some(Level::Warning));
        assert_eq!(level("nvidia         shader heap: the driver's profiles cannot be read; left as it is"), Some(Level::Warning));
        assert_eq!(level("  decode failed        3: bad header"), Some(Level::Warning));
        // Ordinary lines, counts of none among them, say nothing.
        assert_eq!(level("preload        pass 2: 1200 pipelines made in 95 s; every listed pipeline made"), None);
        assert_eq!(level("bound          a.dll: 12 hle, 3 host, 40 title, 2 missing"), None);
        assert_eq!(level("translated 15000 shaders, 0 failed, 0 errors"), None);
        assert_eq!(level("checked: no errors, failed=0, warnings: 0"), None);
        assert_eq!(level("a terror of a line, errorless and unwarned"), None);
        assert_eq!(level("PROGRESS warm 10 20 5 5 3"), None);
        assert_eq!(level(""), None);
        // A count of some is not a count of none.
        assert_eq!(level("translated 15000 shaders, 2 failed"), Some(Level::Warning));
        assert_eq!(level("errors: 3"), Some(Level::Error));
        assert_eq!(level("failed 0.5 s in"), Some(Level::Warning));
    }

    #[test]
    fn a_continuation_and_a_panics_message_take_the_level_before() {
        let mut buffer = Buffer::new(100);
        buffer.push("2026-12-10T18:51:17.1Z ERROR cmac_gpu::host: the device was removed", NOON, None);
        buffer.push("  reason 0x887A0006, 3 lists in flight", NOON, None);
        buffer.push("engine         CMAC", NOON, None);
        buffer.push("               a second line of it", NOON, None);
        buffer.push("thread 'main' panicked at src\\run.rs:10:5:", NOON, None);
        buffer.push("called `Option::unwrap()` on a `None` value", NOON, None);
        buffer.push("note: run with `RUST_BACKTRACE=1`", NOON, None);
        // The launcher's own line has the level it is given, and nothing
        // continues it.
        buffer.push("=== The game: ended with exit code 0xC0000005 ===", NOON, Some(Level::Error));
        buffer.push("  indented output after it", NOON, None);
        use Level::{Error, Plain};
        assert_eq!(levels(&buffer), [Error, Error, Plain, Plain, Error, Error, Plain, Error, Plain]);
        assert!(buffer.lines[7].note && !buffer.lines[8].note);
    }

    #[test]
    fn colour_codes_and_control_characters_are_taken_out() {
        assert!(matches!(clean("plain text\r\n"), Cow::Borrowed("plain text")));
        assert_eq!(clean("\u{1b}[2m12:00\u{1b}[0m \u{1b}[1;31mERROR\u{1b}[0m x"), "12:00 ERROR x");
        assert_eq!(clean("\u{1b}]0;a title\u{7}text\u{1b}]8;;\u{1b}\\!"), "text!");
        assert_eq!(clean("a\tb\u{8}\u{0}c"), "a       bc");
        // Cut at the longest line, on a whole character, with an ellipsis.
        let long = "é".repeat(LONGEST);
        let cut = clean(&long);
        assert!(cut.len() <= LONGEST + '\u{2026}'.len_utf8() && cut.ends_with('\u{2026}'));
        assert!(cut.trim_end_matches('\u{2026}').chars().all(|c| c == 'é'));
    }

    /// The jobs' `PROGRESS` lines, eight a second: one row that moves.
    #[test]
    fn a_run_of_progress_lines_is_one_line() {
        let mut buffer = Buffer::new(100);
        buffer.push("PROGRESS warm 0 2000 0 0 0", NOON, None);
        let later = Time { second: 9, ..NOON };
        buffer.push("PROGRESS warm 1280 2000 420 860 75", later, None);
        assert_eq!(buffer.lines.len(), 1);
        assert_eq!((&*buffer.lines[0].text, buffer.lines[0].seq, buffer.lines[0].time), ("PROGRESS warm 1280 2000 420 860 75", 1, later));
        assert_eq!(buffer.version, 2, "the page is told the row changed");
        // Another kind, or a line between, starts a new row.
        buffer.push("PROGRESS shaders 1 42 100 1", NOON, None);
        buffer.push("a line between", NOON, None);
        buffer.push("PROGRESS shaders 2 42 200 2", NOON, None);
        assert_eq!(buffer.lines.len(), 4);
    }

    /// The rate limit: lines every 10 ms for two seconds, the page painting
    /// when told.
    #[test]
    fn the_window_is_told_at_most_four_times_a_second() {
        let mut pace = Pace::new();
        assert_eq!(pace.next(0), Step::Idle, "nothing came in");
        let mut told = Vec::new();
        for now in (1_000..3_000).step_by(10) {
            pace.mark();
            if pace.next(now) == Step::Tell {
                told.push(now);
                // The page paints and asks for the lines.
                pace.seen();
            }
        }
        assert_eq!(told[0], 1_000, "the first line is told at once");
        assert!(told.windows(2).all(|w| w[1] - w[0] >= GAP_MS), "{told:?}");
        assert_eq!(told.len(), 8, "two seconds, four a second: {told:?}");
        // (A few times a second at most.)
        const { assert!(GAP_MS >= 200) };
        // The last lines of a burst are owed, and told when the gap is over.
        assert_eq!(told[7], 2_750);
        pace.mark();
        assert_eq!(pace.next(2_995), Step::Wait(5));
        assert_eq!(pace.next(3_000), Step::Tell);
        assert_eq!(pace.next(3_001), Step::Idle);
    }

    /// While the page does not paint (another page is open, the window is
    /// minimised) the window is told once, and again only after the page
    /// has asked for the lines.
    #[test]
    fn one_refresh_is_outstanding_at_a_time() {
        let mut pace = Pace::new();
        pace.mark();
        assert_eq!(pace.next(0), Step::Tell);
        for now in (10..5_000).step_by(10) {
            pace.mark();
            assert_eq!(pace.next(now), Step::Idle);
        }
        // The page is opened: it has every line, nothing is owed.
        pace.seen();
        assert_eq!(pace.next(5_000), Step::Idle);
        pace.mark();
        assert_eq!(pace.next(5_010), Step::Tell);
    }

    #[test]
    fn a_file_is_read_as_it_grows() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.txt");
        let mut tail = Tail::new(&path);
        assert!(tail.look().is_empty(), "not there yet");
        let mut file = std::fs::File::create(&path).unwrap();
        write!(file, "one\r\ntw").unwrap();
        assert_eq!(tail.look(), ["one\r"]);
        assert!(tail.look().is_empty());
        write!(file, "o\nthree \u{e9}").unwrap();
        assert_eq!(tail.look(), ["two"]);
        // The run is over: the last line has no end.
        assert_eq!(tail.rest().as_deref(), Some("three \u{e9}"));
        assert_eq!(tail.rest(), None);
        // A new, shorter file in its place is read from its start.
        drop(file);
        std::fs::write(&path, "new\n").unwrap();
        assert_eq!(tail.look(), ["new"]);
    }

    #[test]
    fn following_takes_every_line_and_stops_when_let_go() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.txt");
        let mut file = std::fs::File::create(&path).unwrap();
        let got = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&got);
        let following = follow_to(&path, move |lines| sink.lock().unwrap().extend(lines));
        writeln!(file, "first").unwrap();
        // Shown while the run goes on (looked at five times a second).
        let began = Instant::now();
        while got.lock().unwrap().is_empty() && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*got.lock().unwrap(), ["first"]);
        // Written just before the run ends, the last without a line end:
        // letting go reads them before it returns.
        write!(file, "second\nthird").unwrap();
        drop(following);
        assert_eq!(*got.lock().unwrap(), ["first", "second", "third"]);
        // Nothing follows any more.
        writeln!(file, "\nfourth").unwrap();
        std::thread::sleep(LOOK * 2);
        assert_eq!(got.lock().unwrap().len(), 3);
    }

    #[test]
    fn copy_gives_every_line_with_its_time() {
        let mut buffer = Buffer::new(10);
        assert_eq!(buffer.text(), "");
        buffer.push("=== The game ===", NOON, Some(Level::Plain));
        buffer.push("\u{1b}[2mhello\u{1b}[0m", Time { hour: 9, minute: 3, second: 0 }, None);
        assert_eq!(buffer.text(), "[12:00:05] === The game ===\r\n[09:03:00] hello\r\n");
    }

    /// What the launcher adds itself names no Windows user.
    #[test]
    fn the_launchers_own_lines_do_not_name_the_user() {
        let profile = r"C:\Users\someone";
        assert_eq!(
            without_profile(r"CMAC could not be started (c:\users\SOMEONE\AppData\Local\mudskipper\cmac.exe)", profile),
            r"CMAC could not be started (%USERPROFILE%\AppData\Local\mudskipper\cmac.exe)"
        );
        assert_eq!(without_profile(r"C:\Users\someone and C:\Users\someone\x", r"C:\Users\someone\"), r"%USERPROFILE% and %USERPROFILE%\x");
        assert!(matches!(without_profile(r"D:\Games\the game has no manifest", profile), Cow::Borrowed(_)));
        assert!(matches!(without_profile("any text", ""), Cow::Borrowed(_)));
        assert!(matches!(without_profile(r"C:\ is a drive", r"C:\"), Cow::Borrowed(_)));
        assert_eq!(without_profile(r"é C:\Users\someone é", profile), "é %USERPROFILE% é");
        // Another folder whose name begins the same way is left as it is.
        assert!(matches!(without_profile(r"C:\Users\someone-else\x", profile), Cow::Borrowed(_)));
    }
}
