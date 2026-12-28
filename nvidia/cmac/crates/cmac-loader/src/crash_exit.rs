//! The end of a crash: the process ends, whatever else is stuck
//! (`CMAC_CRASH_EXIT_S`, 15 s unless set; `0`: no limit, as before).
//!
//! After our report the title's own unhandled-exception filter runs. It waits
//! for things that may never come on a PC (its upload, a lock of a stuck
//! thread), and with no limit the game stayed on screen, "not responding",
//! until the player ended it.
//!
//! The report and the dump are written first, then the time starts and the
//! title's filter runs, then Windows' own handling; a thread of ours ends the
//! process if that is not over in time. The report can hang too (on the
//! standard error, say), so an end is due before it already, later by the time
//! a dump may take ([`report_limit`]). The thread starts with the handlers: one
//! made in a crash could wait for good for the loader's lock. It allocates
//! nothing at the end, for the heap's lock may be held by whoever is stuck.
//!
//! Not covered: the dump stops every other thread while it is written, this one
//! too, so a dump that hangs is not ended by it. Nor is heap corruption, which
//! no filter runs for, and the first-chance line of `crash::handler`, printed
//! when nobody knows yet whether the exception ends the process.
//!
//! A filter that returns is answered as before and not cut off, so Windows still writes its own error report. Crashes on
//! several threads share one end, which only comes earlier, never while one of them still writes its report in time.

use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use crate::crash::{EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH};

/// Seconds a crash gets after its report when `CMAC_CRASH_EXIT_S` does not say.
const DEFAULT_S: u32 = 15;
/// The most it can say.
const MOST_S: u32 = 600;

/// An unhandled-exception filter, as the title registers its own.
pub type TitleFilter = unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32;

/// The end that is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Due {
    at: Instant,
    /// The time that was given, and whether it began after the report.
    given: Duration,
    reported: bool,
    /// What the process ends with.
    code: u32,
}

/// The crashes under way, on whichever threads.
struct Crashes {
    /// Those whose exception nobody has taken back.
    open: u32,
    /// Those of them still in their report.
    reporting: u32,
    due: Option<Due>,
}

impl Crashes {
    const NONE: Self = Self { open: 0, reporting: 0, due: None };

    /// A crash begins with its report. The first one sets the end.
    fn begins(&mut self, now: Instant, grace: Duration, report: Duration, code: u32) {
        self.open += 1;
        self.reporting += 1;
        self.due.get_or_insert_with(|| Due { at: now + report + grace, given: report + grace, reported: false, code });
    }

    /// A report is over. After the last one the time of the title's filter
    /// starts, unless the end is due sooner.
    fn reported(&mut self, now: Instant, grace: Duration) {
        self.reporting = self.reporting.saturating_sub(1);
        if self.reporting == 0
            && let Some(due) = &mut self.due
            && now + grace < due.at
        {
            *due = Due { at: now + grace, given: grace, reported: true, ..*due };
        }
    }

    /// The title's filter took an exception back: its thread goes on. The
    /// others, if any, get the whole of their time again.
    fn taken_back(&mut self, now: Instant, grace: Duration, report: Duration) {
        self.open = self.open.saturating_sub(1);
        let code = self.due.map_or(1, |due| due.code);
        let reported = self.reporting == 0;
        let given = if reported { grace } else { report + grace };
        self.due = (self.open != 0).then_some(Due { at: now + given, given, reported, code });
    }
}

static CRASHES: Mutex<Crashes> = Mutex::new(Crashes::NONE);
static CHANGED: Condvar = Condvar::new();
/// Set by [`start`]. `None`: the switch is off, or the thread did not start.
static GRACE: OnceLock<Option<Duration>> = OnceLock::new();

/// `CMAC_CRASH_EXIT_S`: whole seconds, at most [`MOST_S`]; 0 is off.
fn seconds_from(value: Option<&str>) -> u32 {
    let value = value.map(str::trim).unwrap_or_default();
    if ["off", "false", "no"].iter().any(|off| value.eq_ignore_ascii_case(off)) {
        return 0;
    }
    value.parse().unwrap_or(DEFAULT_S).min(MOST_S)
}

/// What the report gets beyond the title's time: the longest it waits for the
/// dump, and for other threads' reports before each of its two records.
fn report_limit() -> Duration {
    crate::crash_dump::longest_wait() + 2 * crate::crash::TURN_WAIT
}

/// Starts the thread that ends the process; before any title code runs.
pub(crate) fn start() {
    GRACE.get_or_init(|| {
        let seconds = seconds_from(std::env::var("CMAC_CRASH_EXIT_S").ok().as_deref());
        if seconds == 0 {
            tracing::info!("crash exit: off, a crash gets all the time it takes (CMAC_CRASH_EXIT_S=0)");
            return None;
        }
        match std::thread::Builder::new().name("cmac-crash-exit".into()).stack_size(128 << 10).spawn(watch) {
            Ok(_) => {
                tracing::info!(seconds, "crash exit: the process ends that long after a crash's report at the latest (CMAC_CRASH_EXIT_S)");
                Some(Duration::from_secs(seconds.into()))
            }
            Err(error) => {
                tracing::warn!(%error, "crash exit: no thread for it, a crash gets all the time it takes");
                None
            }
        }
    });
}

/// (Held for a few instructions at a time, and at the end for good.)
fn crashes() -> MutexGuard<'static, Crashes> {
    CRASHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The thread: waits for an end that is due, and brings it.
fn watch() {
    let mut held = crashes();
    let end = loop {
        let due = held.due;
        let now = Instant::now();
        held = match due {
            None => CHANGED.wait(held).unwrap_or_else(|e| e.into_inner()),
            Some(due) if due.at <= now => break due,
            Some(due) => CHANGED.wait_timeout(held, due.at - now).unwrap_or_else(|e| e.into_inner()).0,
        };
    };
    // Not to the standard error: a write to a console can block.
    crate::crash::say_ended(end.reported, end.given.as_secs(), end.code);
    // No exit functions and no detach code, which could wait for a lock of a
    // stuck thread. The crashes stay locked: none is taken back from here on.
    // SAFETY: our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), end.code) };
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The exception's code, which the process ends with; never 0, a good end.
///
/// # Safety
/// `info`, if not null, points at the exception being dispatched.
unsafe fn code_of(info: *const EXCEPTION_POINTERS) -> u32 {
    // SAFETY: as the caller says; a null record has no code.
    unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) }
        .map_or(1, |record| record.ExceptionCode as u32)
        .max(1)
}

/// What an unhandled-exception filter does: reports the crash
/// ([`crate::report_unhandled`]) and lets the title's own filter answer, if it
/// has one. From [`start`] on the process ends if that, or what Windows does
/// after it, is not over in time.
///
/// # Safety
/// `info` comes from the system, for an exception being dispatched on this
/// thread; `title` is the filter the title registered.
pub unsafe fn end_unhandled(info: *const EXCEPTION_POINTERS, title: Option<TitleFilter>) -> i32 {
    let grace = GRACE.get().copied().flatten();
    if let Some(grace) = grace {
        // SAFETY: forwarded from the caller.
        let code = unsafe { code_of(info) };
        crashes().begins(Instant::now(), grace, report_limit(), code);
        CHANGED.notify_all();
    }
    // SAFETY: forwarded from the caller.
    unsafe { crate::report_unhandled(info) };
    if let Some(grace) = grace {
        crashes().reported(Instant::now(), grace);
        CHANGED.notify_all();
    }
    // SAFETY: the title registered it for exceptions such as this one.
    let answer = title.map_or(EXCEPTION_CONTINUE_SEARCH, |title| unsafe { title(info) });
    if let Some(grace) = grace.filter(|_| answer == EXCEPTION_CONTINUE_EXECUTION) {
        crashes().taken_back(Instant::now(), grace, report_limit());
        CHANGED.notify_all();
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_RECORD, RaiseException, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
        SetUnhandledExceptionFilter,
    };

    const GRACE: Duration = Duration::from_secs(15);
    const REPORT: Duration = Duration::from_secs(124);

    fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn the_time_is_whole_seconds_and_fifteen_unless_it_says() {
        for (value, seconds) in [
            (None, 15),
            (Some(""), 15),
            (Some("soon"), 15),
            (Some("-1"), 15),
            (Some("0"), 0),
            (Some(" off "), 0),
            (Some("No"), 0),
            (Some(" 4 "), 4),
            (Some("9999"), 600),
        ] {
            assert_eq!(seconds_from(value), seconds, "{value:?}");
        }
    }

    #[test]
    fn the_code_is_the_exceptions_and_never_that_of_a_good_end() {
        let mut record = EXCEPTION_RECORD::default();
        let mut pointers = EXCEPTION_POINTERS { ExceptionRecord: std::ptr::null_mut(), ContextRecord: std::ptr::null_mut() };
        // SAFETY: null, or a record that lives here.
        unsafe {
            assert_eq!((code_of(std::ptr::null()), code_of(&pointers)), (1, 1));
            pointers.ExceptionRecord = &mut record;
            assert_eq!(code_of(&pointers), 1);
            (*pointers.ExceptionRecord).ExceptionCode = ACCESS_VIOLATION;
            assert_eq!(code_of(&pointers), 0xC000_0005);
        }
    }

    #[test]
    fn the_titles_time_starts_when_the_report_is_over() {
        let start = Instant::now();
        let mut crashes = Crashes::NONE;
        crashes.begins(start, GRACE, REPORT, 5);
        assert_eq!(crashes.due, Some(Due { at: start + s(139), given: s(139), reported: false, code: 5 }));
        crashes.reported(start + s(10), GRACE);
        assert_eq!(crashes.due, Some(Due { at: start + s(25), given: GRACE, reported: true, code: 5 }));
        // Another thread's crash in the meantime does not put the end off, nor change its code.
        crashes.begins(start + s(20), GRACE, REPORT, 6);
        crashes.reported(start + s(21), GRACE);
        assert_eq!(crashes.due, Some(Due { at: start + s(25), given: GRACE, reported: true, code: 5 }));
    }

    #[test]
    fn a_report_under_way_is_not_cut_by_another_threads_crash() {
        let start = Instant::now();
        let mut crashes = Crashes::NONE;
        crashes.begins(start, GRACE, REPORT, 5);
        crashes.begins(start + s(1), GRACE, REPORT, 6);
        // The second writes no dump and is done at once; the first still writes its own.
        crashes.reported(start + s(2), GRACE);
        assert_eq!(crashes.due.map(|due| due.at), Some(start + s(139)));
        crashes.reported(start + s(60), GRACE);
        assert_eq!(crashes.due.map(|due| due.at), Some(start + s(75)));
    }

    #[test]
    fn an_exception_taken_back_takes_its_end_along() {
        let start = Instant::now();
        let mut crashes = Crashes::NONE;
        crashes.begins(start, GRACE, REPORT, 5);
        crashes.reported(start + s(1), GRACE);
        crashes.taken_back(start + s(2), GRACE, REPORT);
        assert_eq!((crashes.due, crashes.open, crashes.reporting), (None, 0, 0));
        // With another crash still open an end stays due, a whole time from then.
        crashes.begins(start + s(10), GRACE, REPORT, 5);
        crashes.begins(start + s(11), GRACE, REPORT, 6);
        crashes.reported(start + s(12), GRACE);
        crashes.taken_back(start + s(13), GRACE, REPORT);
        assert_eq!(crashes.due.map(|due| (due.at, due.reported)), Some((start + s(13 + 139), false)));
        crashes.reported(start + s(14), GRACE);
        assert_eq!(crashes.due.map(|due| (due.at, due.reported)), Some((start + s(14 + 15), true)));
        crashes.taken_back(start + s(15), GRACE, REPORT);
        assert_eq!((crashes.due, crashes.open, crashes.reporting), (None, 0, 0));
    }

    /// Which title the child process below plays, and its crash log.
    const TITLE: &str = "CMAC_TEST_CRASH_EXIT_TITLE";
    const LOG: &str = "CMAC_TEST_CRASH_EXIT_LOG";
    const ACCESS_VIOLATION: i32 = 0xC000_0005_u32 as i32;
    const WENT_ON: i32 = 7;
    const LATE: &str = "the process was ended here";
    /// Not one the vectored handler reports: it goes straight to the filter.
    const RAISED: u32 = 0xE000_0001;

    unsafe extern "system" fn hangs(_: *const EXCEPTION_POINTERS) -> i32 {
        loop {
            std::thread::sleep(s(3600));
        }
    }

    unsafe extern "system" fn returns(_: *const EXCEPTION_POINTERS) -> i32 {
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe extern "system" fn takes_it_back(_: *const EXCEPTION_POINTERS) -> i32 {
        EXCEPTION_CONTINUE_EXECUTION
    }

    /// The child process of the tests below; nothing to do without its words.
    #[test]
    fn a_title_that_crashes() {
        let (Ok(title), Some(log)) = (std::env::var(TITLE), std::env::var_os(LOG)) else { return };
        // As the runtime's filter does with the title's.
        unsafe extern "system" fn hanging(info: *const EXCEPTION_POINTERS) -> i32 {
            // SAFETY: the system's exception.
            unsafe { end_unhandled(info, Some(hangs)) }
        }
        unsafe extern "system" fn returning(info: *const EXCEPTION_POINTERS) -> i32 {
            // SAFETY: as above.
            unsafe { end_unhandled(info, Some(returns)) }
        }
        unsafe extern "system" fn resuming(info: *const EXCEPTION_POINTERS) -> i32 {
            // SAFETY: as above.
            unsafe { end_unhandled(info, Some(takes_it_back)) }
        }
        // SAFETY: this process's own error mode: no window about the crash.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
        crate::crash::report_crashes();
        crate::crash::log_crashes_to(log.into());
        let filter: TitleFilter = match title.as_str() {
            "hangs" | "hangs, no limit" => hanging,
            "takes it back" => resuming,
            _ => returning,
        };
        // SAFETY: a filter of the right type; then exceptions, on purpose.
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
            if title == "report hangs" {
                let (held, holds) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _stderr = std::io::stderr().lock();
                    held.send(()).unwrap();
                    std::thread::sleep(s(3600));
                });
                holds.recv().unwrap();
                RaiseException(RAISED, 0, 0, std::ptr::null());
            }
            if title == "takes it back" {
                RaiseException(RAISED, 0, 0, std::ptr::null());
                // Past the time that had started.
                std::thread::sleep(Duration::from_millis(2500));
                std::process::exit(WENT_ON);
            }
            (0x10 as *const u32).read_volatile();
        }
        unreachable!("the read went through");
    }

    /// Runs that child for at most `most`; its exit code (`None`: it had to be
    /// killed) and its log. Without a dump, which would take its time here.
    fn crashed(title: &str, seconds: &str, most: Duration) -> (Option<i32>, String) {
        let name: String = title.chars().filter(char::is_ascii_alphabetic).collect();
        let log = std::env::temp_dir().join(format!("cmac-crash-exit-{}-{name}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_exit::tests::a_title_that_crashes", "--nocapture", "--test-threads=1"])
            .env(TITLE, title)
            .env(LOG, &log)
            .env("CMAC_CRASH_EXIT_S", seconds)
            .env("CMAC_CRASH_DUMP", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let began = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if began.elapsed() > most {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        (status.and_then(|status| status.code()), text)
    }

    #[test]
    fn a_title_filter_that_hangs_is_ended_after_the_report() {
        let (code, log) = crashed("hangs", "1", s(60));
        assert_eq!(code, Some(ACCESS_VIOLATION), "{log}");
        let report = log.find("cmac: unhandled exception 0xc0000005").expect(&log);
        let dump = log.find("cmac: no memory dump: off").expect(&log);
        let end = log.find(LATE).expect(&log);
        assert!(report < dump && dump < end, "{log}");
        assert!(log.contains("1 s after its crash report"), "{log}");
    }

    /// Another thread keeps the standard error, which the dump's line goes to.
    #[test]
    fn a_report_that_hangs_is_ended_too() {
        let (code, log) = crashed("report hangs", "1", s(60));
        assert_eq!(code, Some(RAISED as i32), "{log}");
        assert!(log.contains("cmac: unhandled exception 0xe0000001"), "{log}");
        assert!(log.contains(LATE) && log.contains("crash report was not written within 5 s"), "{log}");
    }

    /// Without the switch's time nobody ends it.
    #[test]
    fn a_title_filter_that_hangs_is_left_alone_with_the_switch_off() {
        let (code, log) = crashed("hangs, no limit", "0", s(10));
        assert_eq!(code, None, "{log}");
        assert!(log.contains("cmac: unhandled exception 0xc0000005") && !log.contains(LATE), "{log}");
    }

    #[test]
    fn a_title_filter_that_returns_ends_as_before() {
        // Longer than the child gets here: only Windows' own end brings this code.
        let (code, log) = crashed("returns", "600", s(60));
        assert_eq!(code, Some(ACCESS_VIOLATION), "{log}");
        assert!(log.contains("cmac: unhandled exception 0xc0000005") && !log.contains(LATE), "{log}");
    }

    #[test]
    fn a_title_that_takes_the_exception_back_goes_on() {
        let (code, log) = crashed("takes it back", "1", s(60));
        assert_eq!(code, Some(WENT_ON), "{log}");
        assert!(log.contains("cmac: unhandled exception 0xe0000001") && !log.contains(LATE), "{log}");
    }
}
