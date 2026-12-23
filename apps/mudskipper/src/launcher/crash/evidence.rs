//! What a failed run says of its own end, read from its output: the first
//! fault nobody handled, where it was, the calls that led to it, and the
//! game's failed reads before it (2026-12-22).
//!
//! The behaviour is vodka's (skuza-oss/vodka, v0.9.0, GPL-3.0-or-later),
//! `launcher/src-tauri/src/process/evidence.rs` and `diagnose.rs`, commits
//! e0a1e09 (#4897, RivaTuner in DLSS Frame Generation) and cd4a8c7 (#4904,
//! where a stack ends); written anew here for a run's output read afterwards,
//! where vodka's reads the lines as they come.
//!
//! Both engines write a fault the same way: `<engine>: unhandled exception
//! 0xc0000005 at <file>+0x<place> (...)`, the registers, then the calls as
//! `  #0  <file>+0x<place>`, one a line.
//!
//! The first one, where vodka takes the last: a run's output here is that
//! run's alone, and a fault in another thread while the game writes its own
//! crash report is no cause. A record of 2026-12-20 has both: the game's
//! watchdog ended it (0xC0000005), and four seconds later its reporter failed
//! a check of the memory pool (0x80000003), which reads as "graphics too high".

/// The most calls kept of a fault: what is asked of them is near the top.
const CALLS: usize = 8;
/// How many lines before a fault a failed read may be to have to do with it.
const NEAR: usize = 64;

/// A fault nobody handled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Fault<'a> {
    pub(super) code: u32,
    /// The file it was in and the place in it; `None` where nothing was
    /// loaded at that address.
    pub(super) at: Option<(&'a str, u64)>,
    /// The rest of its line, in brackets: what was read or written, or what
    /// was thrown.
    pub(super) detail: &'a str,
    /// The calls that led to it, the last first.
    pub(super) calls: Vec<&'a str>,
    /// What the game itself said just before.
    pub(super) said: Vec<&'a str>,
    /// Its line's number in the text.
    line: usize,
}

impl Fault<'_> {
    /// The file the fault is in, else the first one that called it (a jump
    /// to an address where nothing is).
    pub(super) fn file(&self) -> Option<&str> {
        self.at.map(|(file, _)| file).or_else(|| self.calls.iter().find_map(|call| call.rsplit_once("+0x").map(|(file, _)| file)))
    }

    /// Whether it is in one of `files`, whatever the case of their letters.
    pub(super) fn within(&self, files: &[&str]) -> bool {
        self.file().is_some_and(|file| files.iter().any(|f| file.eq_ignore_ascii_case(f)))
    }

    /// Whether the fault or one of its first three calls is at one of
    /// `places` in the game itself (whose file both engines name `...-image-`
    /// and a number).
    pub(super) fn in_the_game_at(&self, places: &[u64]) -> bool {
        let of = |file: &str, place: u64| file.contains("-image-") && places.contains(&place);
        self.at.is_some_and(|(file, place)| of(file, place)) || self.calls.iter().take(3).filter_map(|call| site(call)).any(|(file, place)| of(file, place))
    }

    /// RivaTuner hooked between NVIDIA's present and its frame generation:
    /// the three calls one after the other, in this order.
    pub(super) fn rivatuner_in_frame_generation(&self) -> bool {
        const ORDER: [&str; 3] = ["NvPresent64.dll", "RTSSHooks64.dll", "sl.dlss_g.dll"];
        self.calls.windows(ORDER.len()).any(|calls| {
            calls.iter().zip(ORDER).all(|(call, file)| site(call).is_some_and(|(named, _)| named.eq_ignore_ascii_case(file)))
        })
    }

    /// What it says it read, wrote or threw, and what the game said, in small
    /// letters.
    pub(super) fn words(&self) -> String {
        format!("{}\n{}", self.detail, self.said.join("\n")).to_ascii_lowercase()
    }
}

/// `<file>+0x<place>`, the file's name of plain letters.
fn site(text: &str) -> Option<(&str, u64)> {
    let (file, place) = text.split_once("+0x")?;
    let plain = !file.is_empty() && file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let place = u64::from_str_radix(place, 16).ok()?;
    plain.then_some((file, place))
}

/// A line of the engine's own, without its name before it (`cmac: `,
/// `Mudskipper: `). A line quoted by the game (`title said: ...`) or by a log
/// has spaces before its colon and stays as it is.
fn own(line: &str) -> &str {
    let line = line.trim();
    match line.split_once(": ") {
        Some((who, rest)) if !who.is_empty() && who.bytes().all(|b| b.is_ascii_alphanumeric()) => rest,
        _ => line,
    }
}

/// The `unhandled exception` line `line`, taken apart.
fn header(line: &str) -> Option<Fault<'_>> {
    let (code, rest) = own(line).strip_prefix("unhandled exception 0x")?.split_once(" at ")?;
    let code = u32::from_str_radix(code, 16).ok()?;
    let (place, detail) = rest.split_once(' ').unwrap_or((rest, ""));
    Some(Fault { code, at: site(place), detail, ..Fault::default() })
}

/// The call `line` names as the `n`th of a fault.
fn call(line: &str, n: usize) -> Option<&str> {
    let (number, place) = line.trim().strip_prefix('#')?.split_once(' ')?;
    let place = place.trim();
    let known = site(place).is_some() || place.strip_prefix("0x").is_some_and(|at| u64::from_str_radix(at, 16).is_ok());
    (number.parse() == Ok(n) && known).then_some(place)
}

/// The faults nobody handled in `text`, a run's output, as they came.
fn faults(text: &str) -> Vec<Fault<'_>> {
    let mut found: Vec<Fault<'_>> = Vec::new();
    let mut calls_over = false;
    for (n, line) in text.lines().enumerate() {
        if let Some(mut fault) = header(line) {
            fault.line = n;
            found.push(fault);
            calls_over = false;
            continue;
        }
        let Some(fault) = found.last_mut() else { continue };
        let line = line.trim();
        if let Some(said) = line.strip_prefix("title said: ") {
            // (The engine's own list of them, right after the calls.)
            if fault.said.len() < CALLS {
                fault.said.push(said);
            }
            calls_over = true;
        } else if calls_over || fault.calls.len() == CALLS {
            calls_over = true;
        } else if let Some(call) = call(line, fault.calls.len()) {
            fault.calls.push(call);
        } else {
            // Whatever comes after the calls ends them: another thread's
            // calls, listed later, are not this fault's (vodka cd4a8c7).
            calls_over = !fault.calls.is_empty();
        }
    }
    found
}

/// The first fault nobody handled in `text`.
pub(super) fn first_fault(text: &str) -> Option<Fault<'_>> {
    faults(text).into_iter().next()
}

/// The fault that ended a run whose exit code is `exit`: the first one, where
/// one of them has that code, or where the run ended itself (0xC0000409, a
/// "fail fast"): the exit code then only says how it ended (vodka's
/// `primary_exception`).
pub(super) fn fault_of<'a>(exit: u32, text: &'a str) -> Option<Fault<'a>> {
    let found = faults(text);
    (exit == 0xC000_0409 || found.iter().any(|fault| fault.code == exit)).then(|| found.into_iter().next()).flatten()
}

/// The function of another program's the game asked for that the engine does
/// not have (`<file>!<function>`), where that is the last thing the run says
/// of its end: the engine stops there by itself.
pub(super) fn missing_function(text: &str) -> Option<&str> {
    let mut found = None;
    for line in text.lines() {
        if header(line).is_some() {
            found = None;
        } else if let Some(name) = own(line).strip_prefix("unimplemented import ").and_then(|l| l.strip_suffix(" called")) {
            found = name.split_once('!').filter(|(file, function)| !file.is_empty() && !function.is_empty()).map(|_| name);
        }
    }
    found
}

/// Whether the game stopped because one of its archives could not be read:
/// it stops at its own check right after its second read of the same kind
/// came back as nothing but zeros (vodka's `ArchiveFailure`, #1346).
pub(super) fn archive_unreadable(fault: &Fault<'_>, text: &str) -> bool {
    const AT: u64 = 0x4da_6315;
    const FAILED: &str = "dstorage: request failed: ";
    if fault.code != 0x8000_0003 || !fault.in_the_game_at(&[AT]) {
        return false;
    }
    let mut zeros = 0;
    for line in text.lines().take(fault.line).skip(fault.line.saturating_sub(NEAR)) {
        if let Some((_, why)) = line.split_once(FAILED) {
            // (Another kind of failure says nothing of the archive.)
            zeros = if why.starts_with("zlib (archive record was all zeros on both reads)") { zeros + 1 } else { 0 };
        } else if line.contains("dstorage: retried archive read") && line.contains("true") {
            // (Read right the second time: `recovered=true`.)
            zeros = 0;
        }
    }
    zeros >= 2
}

/// vodka's own record of #4897, with this engine's name.
#[cfg(test)]
pub(super) const RIVATUNER: &str = "\
cmac: unhandled exception 0xc0000005 at 0x7ffb522b0000 (execute 0x7ffb522b0000: nothing mapped there)
  rax 0x7ffb52280180 rbx 0x0 rcx 0x269d89a5d50 rdx 0x269d21feb20 rsi 0x269d89a5d50 rdi 0x269d21feb20 rsp 0xe73fbf6338 rbp 0xe73fbf6440
  r8 0x505bc r9 0xe73fbf6490 r10 0x13 r11 0xe73fbf6290 r12 0x269c021f058
  #0  0x7ffb522b0000
  #1  NvPresent64.dll+0x3844e
  #2  NvPresent64.dll+0x388d1
  #3  RTSSHooks64.dll+0x71ffb
  #4  sl.dlss_g.dll+0x6756c
  #5  sl.dlss_g.dll+0x4fd25
  #6  sl.dlss_g.dll+0x550ab
  #7  sl.interposer.dll+0x29158
  #8  cmac.exe+0xd38bef
  title said: loading
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_is_read_with_its_calls_and_the_games_words() {
        let fault = first_fault(RIVATUNER).unwrap();
        assert_eq!((fault.code, fault.at), (0xC000_0005, None));
        assert_eq!(fault.calls.len(), CALLS);
        assert_eq!((fault.calls[0], fault.calls[7]), ("0x7ffb522b0000", "sl.interposer.dll+0x29158"));
        assert_eq!(fault.said, ["loading"]);
        assert_eq!(fault.file(), Some("NvPresent64.dll"), "the first that is a file");
        assert!(fault.rivatuner_in_frame_generation());
        // The first fault counts, whichever of them the exit code is of.
        let other = "cmac: unhandled exception 0x80000003 at other.dll+0x12\n  #0  other.dll+0x12\n";
        let both = format!("{other}{RIVATUNER}");
        let fault = first_fault(&both).map(|f| (f.at.unwrap(), f.calls.len(), f.rivatuner_in_frame_generation()));
        assert_eq!(fault, Some((("other.dll", 0x12), 1, false)));
        for exit in [0xC000_0005, 0x8000_0003] {
            assert!(fault_of(exit, &format!("{RIVATUNER}{other}")).unwrap().rivatuner_in_frame_generation());
        }
    }

    /// Only a fault nobody handled, said by the engine itself; and only the
    /// three files in their order (vodka's
    /// `rtss_requires_a_real_unhandled_stack_in_order`).
    #[test]
    fn a_quoted_or_handled_fault_is_none() {
        for line in [
            "cmac: first-chance exception 0xc0000005 at nvwgf2umx.dll+0x460be7",
            "  title said: unhandled exception 0xc0000005 at nvwgf2umx.dll+0x460be7",
            "2026-12-22T10:00:00.1Z  INFO title: unhandled exception 0xc0000005 at nvwgf2umx.dll+0x460be7",
            "cmac: unhandled exception 0xzz at nvwgf2umx.dll+0x1",
        ] {
            assert_eq!(first_fault(line), None, "{line}");
        }
        for other in [
            "  #3  other.dll+0x71ffb",
            "  #3  FakeRTSSHooks64.dll+0x71ffb",
            "  #3  RTSSHooks64.dll+0xNO",
            "  #3  RTSSHooks64.dll+0x71ffb (quoted)",
            "  #8  RTSSHooks64.dll+0x71ffb",
            "  title said: #3  RTSSHooks64.dll+0x71ffb",
        ] {
            let text = RIVATUNER.replace("  #3  RTSSHooks64.dll+0x71ffb", other);
            assert!(!first_fault(&text).unwrap().rivatuner_in_frame_generation(), "{other}");
        }
        assert!(first_fault(&RIVATUNER.replace("RTSSHooks64.dll", "rtssHOOKS64.DLL")).unwrap().rivatuner_in_frame_generation());
    }

    /// Another thread's calls listed after a short stack are not the fault's
    /// (vodka cd4a8c7).
    #[test]
    fn a_stack_ends_at_the_first_other_line() {
        let text = RIVATUNER.replace("  #3  RTSSHooks64", "other thread:\n  #3  RTSSHooks64");
        let fault = first_fault(&text).unwrap();
        assert_eq!(fault.calls.len(), 3);
        assert!(!fault.rivatuner_in_frame_generation());
    }

    #[test]
    fn the_fault_before_a_fail_fast_is_the_cause() {
        assert_eq!(fault_of(0xC000_0409, RIVATUNER).map(|f| f.code), Some(0xC000_0005));
        assert_eq!(fault_of(0xC000_0005, RIVATUNER).map(|f| f.code), Some(0xC000_0005));
        assert_eq!(fault_of(1, RIVATUNER), None, "a run that ended otherwise did not end of it");
        assert_eq!(fault_of(0xC000_0409, "INFO all well"), None);
    }

    #[test]
    fn a_missing_function_is_named_where_the_run_stopped_at_it() {
        let text = "INFO playing\ncmac: unimplemented import SomeWeb.dll!Start called\n  title said: hello\n";
        assert_eq!(missing_function(text), Some("SomeWeb.dll!Start"));
        assert_eq!(missing_function("  title said: unimplemented import a.dll!b called"), None);
        assert_eq!(missing_function(&format!("{text}{RIVATUNER}")), None, "another fault came after it");
    }

    #[test]
    fn two_reads_of_zeros_before_the_games_own_check_are_a_bad_archive() {
        const FAILED: &str = "2026-12-22T10:00:00Z  WARN cmac_hle::modules::dstorage: dstorage: request failed: zlib (archive record was all zeros on both reads) options=0x1 offset=4096 hr=0x8007000d\n";
        const STOP: &str = "cmac: unhandled exception 0x80000003 at cmac-image-0123456789abcdef.dll+0x4da6315\n  #0  cmac-image-0123456789abcdef.dll+0x4da6315\n";
        let bad = |text: String| first_fault(&text).is_some_and(|fault| archive_unreadable(&fault, &text));
        assert!(bad(format!("{FAILED}INFO x\n{FAILED}{STOP}")));
        assert!(!bad(format!("{FAILED}{STOP}")), "one read alone may be tried again");
        assert!(!bad(format!("{FAILED}{FAILED}WARN dstorage: retried archive read with zlib-rs offset=4096 recovered=true\n{STOP}")));
        assert!(!bad(format!("{FAILED}{FAILED}{}{STOP}", "INFO x\n".repeat(NEAR))), "long before");
        assert!(!bad(format!("{FAILED}{FAILED}{}", STOP.replace("0x4da6315", "0x1234"))), "another check");
    }

    /// A real record of this engine's (the game's own watchdog: the fault is
    /// in the function that ends the game, the watchdog calls it).
    #[test]
    fn a_place_in_the_game_is_found_in_the_calls_too() {
        let text = "cmac: unhandled exception 0xc0000005 at cmac-image-0123456789abcdef.dll+0x29e0880 (write 0x0: nothing mapped there)\n  \
                    rax 0x0\n  #0  cmac-image-0123456789abcdef.dll+0x29e0880\n  #1  cmac-image-0123456789abcdef.dll+0x2215c35\n";
        let fault = first_fault(text).unwrap();
        assert!(fault.in_the_game_at(&[0x221_5c35]));
        assert!(!fault.in_the_game_at(&[0x23c_f683]));
        assert!(!first_fault(&text.replace("cmac-image-0123456789abcdef", "other")).unwrap().in_the_game_at(&[0x221_5c35]));
    }
}
