//! What a failed run most likely died of, in plain words with its fix, in
//! the display language (2026-12-10).
//!
//! Told generically, without the game's file names; the watchdog offsets are `doctor`'s
//! already ([`doctor::explain`](super::doctor::explain)), whose findings that name a
//! place stay first.
//!
//! Two were told wrongly before: every access violation on an NVIDIA card was the
//! driver's, because the log always names Streamline's files, and one that ended the run
//! with 0xC0000409 was "out of memory".

mod evidence;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::choices::Maker;

/// A cause and its fix: catalog keys (`launcher.crash.*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cause {
    pub(super) issue: &'static str,
    pub(super) fix: &'static str,
}

const fn cause(issue: &'static str, fix: &'static str) -> Cause {
    Cause { issue, fix }
}

const PAGE_FILE: Cause = cause("launcher.crash.page_file.cause", "launcher.crash.page_file.fix");
const UNSUPPORTED_CARD: Cause = cause("launcher.crash.unsupported_card.cause", "launcher.crash.unsupported_card.fix");
const NVIDIA_DRIVER: Cause = cause("launcher.crash.nvidia_driver.cause", "launcher.crash.nvidia_driver.fix");
const AMD_COMPILER: Cause = cause("launcher.crash.amd_compiler.cause", "launcher.crash.amd_compiler.fix");
const ACCESS_VIOLATION: Cause = cause("launcher.crash.access_violation.cause", "launcher.crash.access_violation.fix");
const DEVICE_LOST: Cause = cause("launcher.crash.device_lost.cause", "launcher.crash.device_lost.fix");
const DEVICE_LOST_NVIDIA: Cause = cause("launcher.crash.device_lost.cause", "launcher.crash.device_lost_nvidia.fix");
const OUT_OF_MEMORY: Cause = cause("launcher.crash.out_of_memory.cause", "launcher.crash.out_of_memory.fix");
const PANIC: Cause = cause("launcher.crash.panic.cause", "launcher.crash.panic.fix");
const STOPPED: Cause = cause("launcher.crash.stopped.cause", "launcher.crash.stopped.fix");
// For RivaTuner another port's second advice is to turn frame generation off; it is not
// given here (frame generation stays on), its first one, closing RivaTuner,
// is. (Their words are in the catalogs since the same day; they stood here in English.)
const RIVATUNER: Cause = cause("launcher.crash.rivatuner.cause", "launcher.crash.rivatuner.fix");
const ARCHIVE: Cause = cause("launcher.crash.archive.cause", "launcher.crash.archive.fix");
const WEB_START: Cause = cause("launcher.crash.web_start.cause", "launcher.crash.web_start.fix");
const MISSING_FUNCTION: Cause = cause("launcher.crash.missing_function.cause", "launcher.crash.missing_function.fix");
const AGILITY: Cause = cause("launcher.crash.direct3d_files.cause", "launcher.crash.direct3d_files.fix");
const DEVICE_SETUP: Cause = cause("launcher.crash.device_setup.cause", "launcher.crash.device_setup.fix");
const NO_MEMORY: Cause = cause("launcher.crash.no_memory.cause", "launcher.crash.page_file.fix");
const CPP_ERROR: Cause = cause("launcher.crash.cpp_error.cause", "launcher.crash.access_violation.fix");
const INSTRUCTION: Cause = cause("launcher.crash.instruction.cause", "launcher.crash.instruction.fix");
const MISSING_DLL: Cause = cause("launcher.crash.missing_dll.cause", "launcher.crash.missing_dll.fix");

/// Files of NVIDIA's driver and of its frame generation: a fault in one of
/// them is theirs. (The unlocker's too: it works inside frame generation.)
const NVIDIA_FILES: [&str; 10] = [
    "nvwgf2umx.dll",
    "nvgpucomp64.dll",
    "nvppex.dll",
    "nvpresent64.dll",
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss_g.dll",
    "nvngx_dlssg.dll",
    "nvngx_dlss.dll",
    "mfgunlocker.dll",
];
/// AMD's shader compiler.
const AMD_FILES: [&str; 1] = ["amdxc64.dll"];

/// Cmac's exit code where the card has no hardware ray tracing.
const UNSUPPORTED_CARD_EXIT: u32 = 78;

/// How recent the engine's crash log must be to be this run's.
const RECENT: Duration = Duration::from_secs(120);
/// The crash log's last lines read.
const TAIL_LINES: usize = 24;

/// `doctor`'s findings that only name a kind of failure, which the table
/// here tells better (in the display language, by the exit code); its
/// others name a place or a file and stay first.
pub(super) fn general(key: &str) -> bool {
    matches!(key, "igpu" | "driver" | "page_file" | "crash")
}

/// The likely cause of a run that ended with `code`, from the code and
/// `text` (the end of the run's output and the engine's crash log), on a PC
/// whose card is `maker`'s; `None` where neither says. What is known for
/// certain goes first, a code alone last.
pub(super) fn cause_of(code: u32, text: &str, maker: Maker) -> Option<Cause> {
    let lower = text.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    // Out of commit, whatever the code.
    if has("os error 1455") || has("paging file is too small") || has("llvm error: out of memory") || has("windows commit limit reached while committing") {
        return Some(PAGE_FILE);
    }
    // The engine stops itself at a function it does not have (an abort).
    if matches!(code, 0xC000_0409 | 3)
        && let Some(name) = evidence::missing_function(text)
    {
        return Some(if name.to_ascii_lowercase().ends_with("!hcinitialize") { WEB_START } else { MISSING_FUNCTION });
    }
    let device_lost = || if maker == Maker::NvidiaRtx { DEVICE_LOST_NVIDIA } else { DEVICE_LOST };
    // What the run died of: the fault it reported, where the exit code only
    // says how it ended.
    let fault = evidence::fault_of(code, text);
    let of = fault.as_ref().map_or(code, |fault| fault.code);
    let within = |files: &[&str]| match &fault {
        Some(fault) => fault.within(files),
        // (No report of it in the text: a place in one of the files.)
        None => files.iter().any(|file| lower.contains(&format!("{file}+0x"))),
    };
    if matches!(code, 1 | UNSUPPORTED_CARD_EXIT | 0xE06D_7363) && (has("0x887e0003") || has("d3d12 sdk version configuration")) {
        return Some(AGILITY);
    }
    match of {
        // (The engine ends with this code too where the card is well and only
        // its setting up failed.)
        UNSUPPORTED_CARD_EXIT if has("the d3d12 device was made, but") => Some(DEVICE_SETUP),
        UNSUPPORTED_CARD_EXIT => Some(UNSUPPORTED_CARD),
        0x887A_0005..=0x887A_0007 => Some(device_lost()),
        // A Rust panic ends with either code.
        101 | 0xC000_0409 if has("panicked at") || has("internal error") => Some(PANIC),
        // The driver stopped itself, and the record says where (2026-12-30): a file's name
        // somewhere in the log is not enough here.
        0xC000_0409 if fault.as_ref().is_some_and(|fault| fault.within(&NVIDIA_FILES)) => Some(NVIDIA_DRIVER),
        0xC000_0409 => Some(OUT_OF_MEMORY),
        0x8000_0003 if fault.as_ref().is_some_and(|fault| evidence::archive_unreadable(fault, text)) => Some(ARCHIVE),
        0x8000_0003 => Some(STOPPED),
        0xC000_0005 if fault.as_ref().is_some_and(evidence::Fault::rivatuner_in_frame_generation) => Some(RIVATUNER),
        0xC000_0005 if within(&AMD_FILES) => Some(AMD_COMPILER),
        0xC000_0005 if within(&NVIDIA_FILES) => Some(NVIDIA_DRIVER),
        0xC000_0005 => Some(ACCESS_VIOLATION),
        0xC000_001D => Some(INSTRUCTION),
        // Windows found no DLL of a name the engine imports: it never started.
        0xC000_0135 => Some(MISSING_DLL),
        // A C++ error: by what it says of itself.
        0xE06D_7363 => {
            let words = fault.as_ref().map(evidence::Fault::words).unwrap_or_default();
            let says = |any: &[&str]| any.iter().any(|w| words.contains(w));
            Some(if says(&["887a0005", "887a0006", "887a0007"]) {
                device_lost()
            } else if says(&["bad_alloc", "8007000e", "out of memory"]) {
                NO_MEMORY
            } else {
                CPP_ERROR
            })
        }
        // Another code (a wrapper's): what the text names.
        _ if has("0x887a0005") || has("0x887a0006") || has("dxgi_error_device_removed") || has("dxgi_error_device_hung") => Some(device_lost()),
        _ => None,
    }
}
/// Whether `text` has the record of a fault nobody handled.
pub(super) fn reported(text: &str) -> bool {
    evidence::first_fault(text).is_some()
}

/// Whether the game's own watchdog ended it: the first fault, or one of the calls right
/// before it, is in one of its two places. Under 0xC0000005 too.
pub(super) fn by_the_watchdog(text: &str) -> bool {
    evidence::first_fault(text).is_some_and(|fault| matches!(fault.code, 0xC000_0005 | 0x8000_0003) && fault.in_the_game_at(&[0x221_5c35, 0x23c_f683]))
}

/// The last lines of the newest `crashes.log` in the engines' data folders
/// under `home` (cmac's `cmac\data\<title>`, Mudskipper's `data\<title>`:
/// every title's folder is looked in, none is named) written within
/// [`RECENT`] of `now`; `None` where there is none.
pub(super) fn recent_crash_tail(home: &Path, now: SystemTime) -> Option<String> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for data in [home.join("cmac").join("data"), home.join("data")] {
        let Ok(titles) = std::fs::read_dir(&data) else { continue };
        for title in titles.flatten() {
            let log = title.path().join("crashes.log");
            let Ok(written) = std::fs::metadata(&log).and_then(|m| m.modified()) else { continue };
            if now.duration_since(written).unwrap_or_default() > RECENT {
                continue;
            }
            if newest.as_ref().is_none_or(|(at, _)| written > *at) {
                newest = Some((written, log));
            }
        }
    }
    let (_, log) = newest?;
    let text = super::doctor::tail(&log, 64 << 10);
    let lines: Vec<&str> = text.lines().collect();
    Some(lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table, told by code and by what the crash log names.
    #[test]
    fn each_code_has_its_cause() {
        let nv = Maker::NvidiaRtx;
        assert_eq!(cause_of(1, "Error: The paging file is too small for this operation to complete. (os error 1455)", nv), Some(PAGE_FILE));
        assert_eq!(cause_of(0xC000_0409, "LLVM ERROR: out of memory", Maker::Amd), Some(PAGE_FILE));
        assert_eq!(cause_of(78, "", nv), Some(UNSUPPORTED_CARD));
        assert_eq!(cause_of(0xC000_0005, "exception at nvwgf2umx.dll+0x1234", nv), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(0xC000_0005, "in sl.interposer.dll+0x29158", nv), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(0xC000_0005, "amdxc64.dll+0x99", Maker::Amd), Some(AMD_COMPILER));
        assert_eq!(cause_of(0xC000_0005, "", nv), Some(ACCESS_VIOLATION));
        assert_eq!(cause_of(0x887A_0005, "", nv), Some(DEVICE_LOST_NVIDIA));
        assert_eq!(cause_of(0x887A_0006, "", Maker::Amd), Some(DEVICE_LOST));
        assert_eq!(cause_of(1, "present failed: DXGI_ERROR_DEVICE_REMOVED", Maker::Other), Some(DEVICE_LOST));
        assert_eq!(cause_of(0xC000_0409, "thread 'main' panicked at src/x.rs:1:1", nv), Some(PANIC));
        assert_eq!(cause_of(0xC000_0409, "", nv), Some(OUT_OF_MEMORY));
        assert_eq!(cause_of(0x8000_0003, "", nv), Some(STOPPED));
        assert_eq!(cause_of(1, "nothing known", nv), None);
        // The doctor's general findings give way; its others stay first.
        assert!(general("driver") && general("crash") && !general("files") && !general("watchdog"));
    }

    /// The record of a fault, as the engine writes it.
    fn fault(code: u32, at: &str, detail: &str) -> String {
        format!("cmac: unhandled exception {code:#x} at {at} ({detail})\n  rax 0x0 rbx 0x1\n  #0  {at}\n  #1  cmac.exe+0xd38bef\n  title said: loading\n")
    }

    /// 2026-12-22. A fault is told by where it was: a normal log names
    /// Streamline's files too ("Streamline loaded ..."), and until then every
    /// access violation on an NVIDIA card was told as the driver's.
    #[test]
    fn a_fault_is_told_by_where_it_was() {
        const LOG: &str = "INFO cmac_gpu::dlss: Streamline loaded from C:\\x\\sl.interposer.dll, nvngx_dlss.dll\n";
        let nv = Maker::NvidiaRtx;
        let of = |at: &str| cause_of(0xC000_0005, &format!("{LOG}{}", fault(0xC000_0005, at, "read 0x0: nothing mapped there")), nv);
        assert_eq!(of("cmac-image-0123456789abcdef.dll+0x1234"), Some(ACCESS_VIOLATION));
        assert_eq!(of("nvwgf2umx.dll+0x460be7"), Some(NVIDIA_DRIVER));
        assert_eq!(of("sl.dlss_g.dll+0x6756c"), Some(NVIDIA_DRIVER));
        assert_eq!(of("AMDxc64.dll+0xd5aab3"), Some(AMD_COMPILER));
        // Without its record the code says only so much.
        assert_eq!(cause_of(0xC000_0005, LOG, nv), Some(ACCESS_VIOLATION));
        // It ended the run with another code: the fault is the cause still
        // (told as "out of memory" until then).
        let text = fault(0xC000_0005, "nvwgf2umx.dll+0x460be7", "read 0x444: nothing mapped there");
        assert_eq!(cause_of(0xC000_0409, &text, nv), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(1, &text, nv), None);
    }

    /// 2026-12-30. The driver ends the game by itself with the code that was always told as "out
    /// of memory": it is the driver's where the record of the end lies in one of its files, and
    /// nowhere else.
    #[test]
    fn a_driver_that_stops_itself_is_not_out_of_memory() {
        let nv = Maker::NvidiaRtx;
        let of = |at: &str| cause_of(0xC000_0409, &fault(0xC000_0409, at, "code"), nv);
        assert_eq!(of("nvwgf2umx.dll+0xed57ec"), Some(NVIDIA_DRIVER));
        assert_eq!(of("NVGPUCOMP64.dll+0x1234"), Some(NVIDIA_DRIVER));
        assert_eq!(of("cmac.exe+0xd38bef"), Some(OUT_OF_MEMORY));
        assert_eq!(of("other.dll+0x1234"), Some(OUT_OF_MEMORY));
        // The file named, but no record of an end in it.
        for text in ["", "INFO driver file nvwgf2umx.dll", "nvwgf2umx.dll+0xed57ec", "  title said: unhandled exception 0xc0000409 at nvwgf2umx.dll+0x1"] {
            assert_eq!(cause_of(0xC000_0409, text, nv), Some(OUT_OF_MEMORY), "{text:?}");
        }
        // Called from the driver, stopped elsewhere.
        let called = fault(0xC000_0409, "other.dll+0x1", "code").replace("cmac.exe+0xd38bef", "nvwgf2umx.dll+0x2");
        assert_eq!(cause_of(0xC000_0409, &called, nv), Some(OUT_OF_MEMORY));
        let said = mudskipper_core::i18n::english(NVIDIA_DRIVER.issue).expect("its words").to_ascii_lowercase();
        assert!(said.contains("driver") && !said.contains("memory"), "{said}");
    }

    #[test]
    fn rivatuner_in_frame_generation_is_told() {
        let hooked = evidence::RIVATUNER;
        assert_eq!(cause_of(0xC000_0005, hooked, Maker::NvidiaRtx), Some(RIVATUNER));
        assert_eq!(cause_of(0xC000_0409, hooked, Maker::NvidiaRtx), Some(RIVATUNER));
        assert_eq!(cause_of(0xC000_0005, &hooked.replace("RTSSHooks64.dll", "other.dll"), Maker::NvidiaRtx), Some(NVIDIA_DRIVER));
        assert_eq!(cause_of(0x8000_0003, hooked, Maker::NvidiaRtx), Some(STOPPED), "another end");
        // It is not told to turn frame generation off.
        let fix = mudskipper_core::i18n::english(RIVATUNER.fix).expect("its words");
        assert!(fix.contains("RivaTuner") && !fix.to_ascii_lowercase().contains("frame generation"), "{fix}");
    }

    /// 2026-12-22: frame generation stays on. No cause's fix says
    /// to turn it off or to try without it, in any of the nine languages (the
    /// driver's two said so until that day); each of the two says instead
    /// where the run's log is to be had.
    #[test]
    fn no_fix_says_to_turn_frame_generation_off() {
        use mudskipper_core::i18n;
        // "Frame generation" as each catalog's own rows name it.
        let named = |tag: &str| {
            let messages = i18n::messages(tag).expect("a catalog");
            messages.iter().find(|(k, _)| *k == "launcher.framegen.label").map(|(_, text)| text.to_lowercase()).expect("its name")
        };
        for (tag, _) in i18n::languages() {
            let name = named(tag);
            assert!(name.chars().count() >= 2, "{tag}: {name}");
            for (key, text) in i18n::messages(tag).unwrap().iter().filter(|(k, _)| k.starts_with("launcher.crash.") && k.ends_with(".fix")) {
                assert!(!text.to_lowercase().contains(&name), "{tag}: {key} names frame generation: {text}");
            }
        }
        for key in ["launcher.crash.device_lost.fix", "launcher.crash.nvidia_driver.fix"] {
            let text = i18n::english(key).expect("its words");
            assert!(!text.to_ascii_lowercase().contains("frame generation") && text.contains("Report a problem"), "{key}: {text}");
        }
    }

    /// The other causes of another port's rules, in this engine's words.
    #[test]
    fn the_newer_causes_are_told() {
        let nv = Maker::NvidiaRtx;
        let missing = |name: &str| format!("INFO playing\ncmac: unimplemented import {name} called\n");
        assert_eq!(cause_of(0xC000_0409, &missing("libHttpClient.GDK.dll!HCInitialize"), nv), Some(WEB_START));
        assert_eq!(cause_of(3, &missing("some.dll!Other"), nv), Some(MISSING_FUNCTION));
        assert_eq!(cause_of(1, &missing("some.dll!Other"), nv), None, "it did not end of it");
        let commit = "cmac: Windows commit limit reached while committing 65536 bytes of physical pages: 1455.\n";
        assert_eq!(cause_of(0xC000_0409, commit, nv), Some(PAGE_FILE));
        for code in [1, 78, 0xE06D_7363] {
            assert_eq!(cause_of(code, "host device: no usable D3D12 device (0x887E0003)", nv), Some(AGILITY), "{code}");
        }
        let setup = "host device: the D3D12 device was made, but creating the copy fence failed (x, HRESULT 0x8007000e)";
        assert_eq!(cause_of(78, setup, nv), Some(DEVICE_SETUP));
        assert_eq!(cause_of(0x887A_0007, "", nv), Some(DEVICE_LOST_NVIDIA));
        assert_eq!(cause_of(101, "thread 'main' panicked at src/x.rs:1:1", nv), Some(PANIC));
        assert_eq!(cause_of(0xC000_001D, "", nv), Some(INSTRUCTION));
        assert_eq!(cause_of(0xC000_0135, "", nv), Some(MISSING_DLL));
        for (says, cause) in [
            ("C++ exception: hr 0x887a0005", DEVICE_LOST_NVIDIA),
            ("C++ exception: std::bad_alloc", NO_MEMORY),
            ("C++ exception: something else", CPP_ERROR),
        ] {
            assert_eq!(cause_of(0xE06D_7363, &fault(0xE06D_7363, "KERNELBASE.dll+0x1234", says), nv), Some(cause), "{says}");
        }
        let failed = "WARN dstorage: dstorage: request failed: zlib (archive record was all zeros on both reads) offset=1\n";
        let stop = fault(0x8000_0003, "cmac-image-0123456789abcdef.dll+0x4da6315", "breakpoint");
        assert_eq!(cause_of(0x8000_0003, &format!("{failed}{failed}{stop}"), nv), Some(ARCHIVE));
        assert_eq!(cause_of(0x8000_0003, &format!("{failed}{stop}"), nv), Some(STOPPED));
        // Every cause has words, and none sends the player to Extra settings.
        for cause in [RIVATUNER, ARCHIVE, WEB_START, MISSING_FUNCTION, AGILITY, DEVICE_SETUP, NO_MEMORY, CPP_ERROR, INSTRUCTION, MISSING_DLL] {
            // (In the catalogs since the same day: each key has its English words.)
            let (issue, fix) = (mudskipper_core::i18n::english(cause.issue).expect(cause.issue), mudskipper_core::i18n::english(cause.fix).expect(cause.fix));
            assert!(issue.contains(' ') && fix.contains(' ') && !fix.contains("Extra"), "{issue} {fix}");
        }
    }

    /// The newest crash log of the last two minutes, from either engine's
    /// folder, its last lines; an older one is not this run's.
    #[test]
    fn the_recent_crash_log_is_read() {
        let home = tempfile::tempdir().unwrap();
        let cmac = home.path().join("cmac").join("data").join("0000ABCD");
        let own = home.path().join("data").join("0000ABCD");
        std::fs::create_dir_all(&cmac).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let now = SystemTime::now();
        assert_eq!(recent_crash_tail(home.path(), now), None);
        let lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
        std::fs::write(cmac.join("crashes.log"), lines.join("\n")).unwrap();
        let tail = recent_crash_tail(home.path(), now).unwrap();
        assert_eq!(tail.lines().count(), TAIL_LINES);
        assert!(tail.starts_with("line 16") && tail.ends_with("line 39"));
        // Three minutes on, it is no longer this run's.
        assert_eq!(recent_crash_tail(home.path(), now + Duration::from_secs(180)), None);
        // Mudskipper's own engine's, written later, is the newer.
        let old = std::fs::File::options().write(true).open(cmac.join("crashes.log")).unwrap();
        old.set_modified(now - Duration::from_secs(30)).unwrap();
        std::fs::write(own.join("crashes.log"), "own engine").unwrap();
        assert_eq!(recent_crash_tail(home.path(), now).as_deref(), Some("own engine"));
    }
}
