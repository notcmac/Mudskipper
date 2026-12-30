//! A graphics driver that ends the game by itself leaves a crash report too
//! (`CMAC_DRIVER_ABORT=1`, off unless asked for; 2026-12-30). Off, no library is
//! looked at and none is changed.
//!
//! A driver that finds itself where it cannot go on (NVIDIA's `nvwgf2umx.dll`
//! calls into an object of its own that is already gone, inside
//! `SetPipelineState`) ends the process with a fast fail, `int 29h`: exit code
//! 0xC0000409. Windows then asks no exception handler and no filter, so the
//! crash log said nothing and no dump was written.
//!
//! The C runtime inside such a library asks Windows one thing right before:
//! `IsProcessorFeaturePresent(PF_FASTFAIL_AVAILABLE)`, through the library's
//! import table. The entry for that function is ours in every library of the
//! graphics driver. The question alone is not taken for an end: the
//! instructions behind the call must hold the `int 29h`. Then the report and the
//! memory dump are written as for any other crash (`crash_exit::end_unhandled`),
//! the question is answered as Windows answers it, and the driver ends the
//! process as it was about to. Every other question goes straight on.
//!
//! Nothing here runs while the game is played but a thread that looks for new
//! libraries of the driver, less and less often, for ten minutes: some are
//! loaded only when they are first needed.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HMODULE, STATUS_STACK_BUFFER_OVERRUN};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD, RtlCaptureContext, RtlCaptureStackBackTrace,
    RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW, GetModuleHandleExW,
    GetModuleHandleW, GetProcAddress,
};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, PF_FASTFAIL_AVAILABLE};

use crate::crash::{Aligned16, diagnostic_bytes};

/// Of an exception nothing goes on after.
const EXCEPTION_NONCONTINUABLE: u32 = 1;

/// Windows' own `IsProcessorFeaturePresent`, as the libraries' imports hold it.
static REAL: AtomicUsize = AtomicUsize::new(0);

type Ask = unsafe extern "system" fn(u32) -> i32;

/// Starts the thread that looks for the driver's libraries, with
/// `CMAC_DRIVER_ABORT=1` alone; once, after the crash log is set up. Whether
/// there is one.
pub fn report_driver_aborts() -> bool {
    if !cmac_core::switch::exact_on("CMAC_DRIVER_ABORT", "1") {
        tracing::info!("driver aborts: not reported, the driver is left as it is (on with CMAC_DRIVER_ABORT=1)");
        return false;
    }
    let started = std::thread::Builder::new().name("cmac-driver-end".into()).stack_size(256 << 10).spawn(|| {
        let began = Instant::now();
        let mut known = HashSet::new();
        while let Some(pause) = pause_after(began.elapsed()) {
            for (name, entries) in look(&mut known) {
                tracing::info!(library = %name, entries, "driver aborts: this library's leave a crash report (CMAC_DRIVER_ABORT)");
            }
            std::thread::sleep(pause);
        }
    });
    match started {
        Ok(_) => {
            tracing::info!("driver aborts: a library of the driver that ends the game leaves a crash report (CMAC_DRIVER_ABORT=1)");
            true
        }
        Err(error) => {
            tracing::warn!(%error, "driver aborts: no thread to look for the driver's libraries, they are not reported");
            false
        }
    }
}

/// How long until the next look, `age` after the first; `None`: no more.
fn pause_after(age: Duration) -> Option<Duration> {
    match age.as_secs() {
        0..60 => Some(Duration::from_secs(1)),
        60..600 => Some(Duration::from_secs(10)),
        _ => None,
    }
}

/// Whether the library at `path` came with a graphics driver: Windows keeps
/// drivers' files in its driver store and loads them from there.
fn of_a_driver(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\driverstore\\filerepository\\")
}

/// Stands in at every library of the driver not in `known` yet; their names,
/// with how many entries each had.
fn look(known: &mut HashSet<usize>) -> Vec<(String, usize)> {
    let mut modules: Vec<HMODULE> = vec![std::ptr::null_mut(); 1024];
    let mut bytes = 0;
    let room = size_of_val(modules.as_slice()) as u32;
    // SAFETY: our own process; at most `room` bytes are written.
    if unsafe { K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), room, &mut bytes) } == 0 {
        return Vec::new();
    }
    modules.truncate(bytes as usize / size_of::<HMODULE>());
    let mut found = Vec::new();
    for module in modules {
        let mut path = [0u16; 1024];
        // SAFETY: a module unloaded meanwhile has no name; writes at most the size given.
        let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
        let path = String::from_utf16_lossy(&path[..len.min(path.len())]);
        if !of_a_driver(&path) || known.contains(&(module as usize)) {
            continue;
        }
        // Kept loaded from here on: its import table is read and written below.
        let mut kept = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
        // SAFETY: with this flag the name is an address, here the library's first.
        if unsafe { GetModuleHandleExW(flags, module as *const u16, &mut kept) } == 0 || kept != module {
            continue;
        }
        known.insert(module as usize);
        // SAFETY: a loaded library that stays.
        let entries = unsafe { stand_in(module as usize) };
        if entries != 0 {
            found.push((path.rsplit('\\').next().unwrap_or_default().to_owned(), entries));
        }
    }
    found
}

/// Puts [`asked`] in place of `IsProcessorFeaturePresent` in the import table
/// of the library at `base`; how many entries held it.
///
/// # Safety
/// `base` is a loaded library that is not unloaded any more.
unsafe fn stand_in(base: usize) -> usize {
    // SAFETY: kernel32 is loaded for the life of the process.
    let real = unsafe {
        GetProcAddress(GetModuleHandleW(windows_sys::w!("kernel32.dll")), c"IsProcessorFeaturePresent".as_ptr().cast())
    };
    let Some(real) = real else { return 0 };
    REAL.store(real as usize, Ordering::Release);
    // SAFETY: forwarded.
    let Some((start, end)) = (unsafe { import_table(base) }) else { return 0 };
    let mut entries = 0;
    for at in (start..end).step_by(size_of::<usize>()) {
        // SAFETY: an aligned pointer of the import table, which the loader filled before it gave the library out.
        let entry = unsafe { AtomicUsize::from_ptr(at as *mut usize) };
        if entry.load(Ordering::Relaxed) != real as usize {
            continue;
        }
        let mut before = 0;
        // SAFETY: the entry's page, writable for one store and then as it was. Calls through it go on
        // meanwhile, and find one function or the other.
        unsafe {
            if VirtualProtect(at as *const c_void, size_of::<usize>(), PAGE_READWRITE, &mut before) == 0 {
                continue;
            }
            entry.store(asked as *const () as usize, Ordering::Release);
            VirtualProtect(at as *const c_void, size_of::<usize>(), before, &mut before);
        }
        entries += 1;
    }
    entries
}

/// The import address table of the library at `base`, from its headers.
///
/// # Safety
/// `base` is a loaded library.
unsafe fn import_table(base: usize) -> Option<(usize, usize)> {
    /// Places in the headers of a 64-bit image: the PE header's, then from
    /// there the magic, the image's size, the count of directories and the
    /// directory of the import address table (the thirteenth).
    const PE: usize = 0x3C;
    const MAGIC: usize = 24;
    const IMAGE_SIZE: usize = 24 + 56;
    const DIRECTORIES: usize = 24 + 108;
    const TABLE: usize = 24 + 112 + 12 * 8;
    // SAFETY: inside the headers, which the loader maps whole and checked.
    let word = |at: usize| unsafe { ((base + at) as *const u32).read_unaligned() } as usize;
    let pe = word(PE);
    if word(pe) != 0x4550 || word(pe + MAGIC) & 0xFFFF != 0x20B || word(pe + DIRECTORIES) <= 12 {
        return None;
    }
    let (start, len) = (word(pe + TABLE), word(pe + TABLE + 4));
    let fits = start != 0 && start % size_of::<usize>() == 0 && len % size_of::<usize>() == 0;
    (fits && start + len <= word(pe + IMAGE_SIZE)).then_some((base + start, base + start + len))
}

/// `IsProcessorFeaturePresent` as the driver's libraries call it.
unsafe extern "system" fn asked(feature: u32) -> i32 {
    if feature == PF_FASTFAIL_AVAILABLE {
        let mut caller = std::ptr::null_mut();
        // SAFETY: one return address: this function's.
        if unsafe { RtlCaptureStackBackTrace(1, 1, &mut caller, std::ptr::null_mut()) } == 1 {
            ending(caller as usize);
        }
    }
    // SAFETY: set before any entry was ours; the function has this signature.
    unsafe { std::mem::transmute::<usize, Ask>(REAL.load(Ordering::Acquire))(feature) }
}

/// The fast fail's own code, if the instructions at `code` (what a library goes
/// on with after its question) are the runtime's end: `test eax, eax`, a jump
/// over it, `mov ecx, <code>`, `int 29h`.
fn fast_fail(code: &[u8]) -> Option<u32> {
    let end = code.windows(2).position(|two| two == [0xCD, 0x29])?;
    if !code.starts_with(&[0x85, 0xC0]) {
        return None;
    }
    let number = end.checked_sub(5).and_then(|at| code[at..end].strip_prefix(&[0xB9]));
    Some(number.map_or(0, |n| u32::from_le_bytes([n[0], n[1], n[2], n[3]])))
}

/// The library that asked, and goes on at `at`, is about to end the process:
/// the report, once.
#[cold]
#[inline(never)]
fn ending(at: usize) {
    static SAID: AtomicBool = AtomicBool::new(false);
    let Some(number) = diagnostic_bytes::<16>(at).and_then(|code| fast_fail(&code)) else { return };
    if SAID.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut context = Aligned16(CONTEXT::default());
    // SAFETY: writes this thread's registers into an aligned record.
    unsafe { RtlCaptureContext(&mut context.0) };
    // SAFETY: the registers just taken, on their own stack.
    unsafe { back_to(at, &mut context) };
    let mut record = EXCEPTION_RECORD {
        ExceptionCode: STATUS_STACK_BUFFER_OVERRUN,
        ExceptionFlags: EXCEPTION_NONCONTINUABLE,
        ExceptionAddress: at as *mut c_void,
        NumberParameters: 1,
        ..Default::default()
    };
    record.ExceptionInformation[0] = number as usize;
    let info = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context.0 };
    // SAFETY: a record and registers of this thread, alive until it returns. The process is ended
    // after its time even if the report hangs (`CMAC_CRASH_EXIT_S`).
    unsafe { crate::crash_exit::end_unhandled(&info, None) };
    crate::log_crash(&format!(
        "cmac: a library of the graphics driver ends the game by itself (fast fail {number}: 7 is an abort of its own, 2 a \
         damaged stack) at {}: the report above says what called it",
        crate::locate(at)
    ));
}

/// Unwinds `context`, taken in a function that `at` is a caller of, to there:
/// the report and the dump then begin in the library and not in this file. Left
/// as it is where `at` is not among its first callers.
///
/// # Safety
/// `context` is of this thread, from a function that has not returned.
unsafe fn back_to(at: usize, context: &mut Aligned16) {
    let mut there = Aligned16(context.0);
    for _ in 0..4 {
        let now = &mut there.0;
        let mut image = 0;
        // SAFETY: looks up the function around `Rip`, if it has an entry.
        let entry = unsafe { RtlLookupFunctionEntry(now.Rip, &mut image, std::ptr::null_mut()) };
        if entry.is_null() {
            return;
        }
        let (mut data, mut frame) = (std::ptr::null_mut(), 0);
        // SAFETY: `entry` belongs to `image`; the registers are our copy, of frames still on this stack.
        unsafe {
            RtlVirtualUnwind(UNW_FLAG_NHANDLER, image, now.Rip, entry, now, &mut data, &mut frame, std::ptr::null_mut())
        };
        if now.Rip as usize == at {
            context.0 = there.0;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    use windows_sys::Win32::System::Threading::IsProcessorFeaturePresent;

    /// What the runtime's `abort` goes on with after its question.
    const ABORT: [u8; 11] = [0x85, 0xC0, 0x74, 0x07, 0xB9, 7, 0, 0, 0, 0xCD, 0x29];
    /// The same with the jump the other way round (`jne` for `je`), over the `int 29h` that stands
    /// there all the same. No test ends a process by one: Windows may write a dump of its own for
    /// that, into a folder of the user's where it takes the place of the oldest.
    const JUMPED_OVER: [u8; 11] = [0x85, 0xC0, 0x75, 0x07, 0xB9, 7, 0, 0, 0, 0xCD, 0x29];
    const FOLDER: &str = "CMAC_TEST_DRIVER_END";
    const WAY: &str = "CMAC_TEST_DRIVER_END_WAY";
    const SWITCH: &str = "CMAC_TEST_DRIVER_END_SWITCH";
    const WENT_ON: i32 = 7;

    /// Unset, and with every word but `1`, nothing is started. (In processes of their own: the
    /// environment is the process's.)
    #[test]
    fn it_is_off_unless_asked_for() {
        if let Ok(on) = std::env::var(SWITCH) {
            assert_eq!(report_driver_aborts().to_string(), on);
            return;
        }
        for (value, on) in [(None, false), (Some(""), false), (Some("0"), false), (Some("yes"), false), (Some("1"), true)] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "driver_end::tests::it_is_off_unless_asked_for", "--test-threads=1"]);
            child.env(SWITCH, on.to_string()).env_remove("CMAC_DRIVER_ABORT");
            if let Some(value) = value {
                child.env("CMAC_DRIVER_ABORT", value);
            }
            let output = child.output().unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && said.contains("1 passed"), "{value:?}: {said}");
        }
    }

    #[test]
    fn only_a_fast_fail_behind_the_question_is_an_end() {
        assert_eq!(fast_fail(&ABORT), Some(7));
        assert_eq!(fast_fail(&JUMPED_OVER), Some(7));
        // The check of a function's stack: another number.
        assert_eq!(fast_fail(&[0x85, 0xC0, 0x74, 0x07, 0xB9, 2, 0, 0, 0, 0xCD, 0x29, 0xCC]), Some(2));
        assert_eq!(fast_fail(&[0x85, 0xC0, 0x74, 0x02, 0xCD, 0x29]), Some(0));
        // It keeps the answer, or ends in another way.
        assert_eq!(fast_fail(&[0x89, 0x05, 0, 0, 0, 0, 0xCD, 0x29]), None);
        assert_eq!(fast_fail(&[0x85, 0xC0, 0x0F, 0x95, 0xC0, 0xC3, 0xCC, 0xCC]), None);
        assert_eq!(fast_fail(&[]), None);
    }

    #[test]
    fn a_drivers_libraries_are_told_by_where_they_lie() {
        assert!(of_a_driver(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_0123\nvwgf2umx.dll"));
        assert!(of_a_driver(r"\\?\c:\WINDOWS\system32\driverstore\filerepository\u0123.inf_amd64_4\B1\amdxc64.dll"));
        assert!(!of_a_driver(r"C:\Windows\System32\kernel32.dll"));
        assert!(!of_a_driver(r"D:\Games\DriverStore\nvwgf2umx.dll"));
        assert!(!of_a_driver(""));
    }

    #[test]
    fn the_looks_come_apart_and_end() {
        let s = Duration::from_secs;
        assert_eq!([0, 59, 60, 599, 600].map(|age| pause_after(s(age))), [Some(s(1)), Some(s(1)), Some(s(10)), Some(s(10)), None]);
    }

    /// The child process of the tests below; nothing to do without its words.
    #[test]
    fn a_library_that_asks() {
        let (Ok(way), Some(folder)) = (std::env::var(WAY), std::env::var_os(FOLDER)) else { return };
        // SAFETY: this process's own error mode: Windows makes no report of its own.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
        crate::crash::report_crashes();
        crate::crash::log_crashes_to(std::path::Path::new(&folder).join("crashes.log"));
        if way != "nobody stands in" {
            // SAFETY: this program, which imports the function (below) and is never unloaded.
            assert_ne!(unsafe { stand_in(GetModuleHandleW(std::ptr::null()) as usize) }, 0);
        }
        // `sub rsp, 28h`; `mov ecx, 17h`; `mov rax, <the import>`; `call rax`; then what `way` says.
        let mut code = vec![0x48, 0x83, 0xEC, 0x28, 0xB9, 0x17, 0, 0, 0, 0x48, 0xB8];
        code.extend((IsProcessorFeaturePresent as *const () as usize).to_le_bytes());
        code.extend([0xFF, 0xD0]);
        if way != "only asks" {
            code.extend(JUMPED_OVER);
        }
        code.extend([0x48, 0x83, 0xC4, 0x28, 0xC3]);
        // SAFETY: a page of our own with whole instructions in it, which keep the stack as they found it.
        let answer = unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len());
            std::mem::transmute::<*mut c_void, extern "system" fn() -> i32>(page)()
        };
        assert_eq!(answer, 1, "the answer is Windows' own");
        std::process::exit(WENT_ON);
    }

    /// Runs that child; its exit code, its crash log and its dumps.
    fn ended(way: &str, dump: &str) -> (Option<i32>, String, Vec<Vec<u8>>) {
        let name: String = way.chars().filter(char::is_ascii_alphabetic).collect();
        let folder = std::env::temp_dir().join(format!("cmac-driver-end-{}-{name}-{dump}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "driver_end::tests::a_library_that_asks", "--nocapture", "--test-threads=1"])
            .env(WAY, way)
            .env(FOLDER, &folder)
            .env("CMAC_CRASH_DUMP", dump)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        let log = std::fs::read_to_string(folder.join("crashes.log")).unwrap_or_default();
        let dumps = std::fs::read_dir(&folder)
            .unwrap()
            .map(|file| file.unwrap().path())
            .filter(|path| path.extension().is_some_and(|end| end == "dmp"))
            .map(|path| std::fs::read(path).unwrap())
            .collect();
        let _ = std::fs::remove_dir_all(&folder);
        (status.code(), log, dumps)
    }

    #[test]
    fn a_library_that_ends_the_game_leaves_a_report_and_a_dump() {
        let (code, log, dumps) = ended("ends", "small");
        assert_eq!(code, Some(WENT_ON), "the library goes on after its question: {log}");
        assert_eq!(log.matches("cmac: unhandled exception 0xc0000409 at ").count(), 1, "{log}");
        // Its calls begin in the library that asked, not in this file.
        let place = log.split_once(" 0xc0000409 at ").unwrap().1.split_whitespace().next().unwrap();
        let first = log.lines().find_map(|line| line.trim().strip_prefix("#0")).expect(&log);
        assert_eq!(first.trim(), place, "{log}");
        assert!(log.contains("cmac: memory dump written: "), "{log}");
        assert!(log.contains("ends the game by itself (fast fail 7: "), "{log}");
        assert_eq!(dumps.len(), 1, "{log}");
        assert!(dumps[0].starts_with(b"MDMP"));
    }

    #[test]
    fn a_dump_that_is_not_wanted_is_not_written() {
        let (code, log, dumps) = ended("ends", "0");
        assert_eq!(code, Some(WENT_ON), "{log}");
        assert!(log.contains("cmac: unhandled exception 0xc0000409 at ") && log.contains("no memory dump: off"), "{log}");
        assert_eq!(dumps.len(), 0);
    }

    /// The question alone, as a library may ask it at its start.
    #[test]
    fn a_library_that_only_asks_goes_on() {
        let (code, log, dumps) = ended("only asks", "small");
        assert_eq!((code, log.as_str(), dumps.len()), (Some(WENT_ON), "", 0));
    }

    /// As it is with the switch off: nothing is said of such an end.
    #[test]
    fn without_this_nothing_is_left() {
        let (code, log, dumps) = ended("nobody stands in", "small");
        assert_eq!((code, log.as_str(), dumps.len()), (Some(WENT_ON), "", 0));
    }
}
