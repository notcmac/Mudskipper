//! Per-build addresses in known title builds.
//!
//! Only per-build offsets live here (nothing of the title
//! itself). Every lookup checks the build's hash first.

/// First 16 hex digits of the BLAKE3 of the Series X 1.0.2.1 executable.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// The watchdog's heartbeat (title+0x71b6338): a time three of the title's
/// functions store there as it advances. The watchdog thread looks at it
/// once a second and ends the process when it has not changed for 30 looks
/// in a row, or when a section the title marked as GPU work has been open
/// for 300 s (the loop's first form only). The handler it calls decodes
/// "GPU Loc Sig" and writes 0x4d8bd421 to address 0: the kill the crash
/// reports show. Only the watchdog reads the heartbeat, and only to see
/// whether it changed, so a value written to it from outside counts as
/// the title advancing.
const HEARTBEAT: usize = 0x71b6338;

/// The address of the title's watchdog heartbeat ([`HEARTBEAT`]) in the
/// image at `base` whose original BLAKE3 is `hash`; `None` for another build.
pub fn watchdog_heartbeat(base: usize, hash: &blake3::Hash) -> Option<usize> {
    hash.to_hex().starts_with(BUILD_1_0_2_1).then_some(base + HEARTBEAT)
}

/// The watchdog's quit flag (bit 0 of the byte at title+0x71b6340): set,
/// its thread leaves before it counts (found in VIctory-NVIDIA #1428).
const WATCHDOG_QUIT: usize = 0x71b6340;

/// Where the watchdog kills the process (title+0x23cf683):
/// `mov dword ptr [0], 0x4d8bd421`.
const WATCHDOG_TRAP: usize = 0x23cf683;
const WATCHDOG_TRAP_BYTES: [u8; 11] = [0xc7, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00, 0x21, 0xd4, 0x8b, 0x4d];

/// The address of the title's watchdog quit flag ([`WATCHDOG_QUIT`]) in the
/// image at `base` whose original BLAKE3 is `hash`, when the watchdog's trap
/// is where it was found; `None` for another build.
pub fn watchdog_quit_flag(base: usize, hash: &blake3::Hash) -> Option<usize> {
    if !hash.to_hex().starts_with(BUILD_1_0_2_1) {
        return None;
    }
    // SAFETY: inside the mapped image of the build the offsets were read
    // from; code is readable.
    let found = unsafe {
        std::slice::from_raw_parts((base + WATCHDOG_TRAP) as *const u8, WATCHDOG_TRAP_BYTES.len())
    };
    (found == WATCHDOG_TRAP_BYTES).then_some(base + WATCHDOG_QUIT)
}

/// A place where the title ends itself, with what is known of why and what
/// the user can do about it.
pub(crate) struct KnownEnd {
    /// Where in the title: `title+rva`, as the crash report's first line
    /// has it.
    pub rvas: &'static [usize],
    pub cause: &'static str,
    pub what_helps: &'static str,
}

/// The ends of 1.0.2.1 whose cause is known: the table of
/// `docs/troubleshooting-and-crashes.md` (section 3), one entry per heading
/// there, so the crash report can say it where the user reads the address.
/// A test holds the two to the same addresses.
const KNOWN_ENDS: &[KnownEnd] = &[
    KnownEnd {
        rvas: &[0x3e42541],
        // The file named by what it is, not its name (2026-12-11: no game file names in the repository).
        cause: "the game folder has no graphics texture database (34,411,776 bytes), so the title's lookup in the graphics texture database fails as it enters the world",
        what_helps: "restore that file from a complete game package, and check that game-dir.txt names the complete game folder",
    },
    KnownEnd {
        rvas: &[0x247af2d],
        cause: "the title's check of its UI render-target pool, after `resolution` was set to an output size this build has no pool for",
        what_helps: "delete the `resolution` line from data\\7952987A\\settings.ini, or pick one of the sizes F10 lists under Picture, Resolution",
    },
    KnownEnd {
        rvas: &[0x2473e88],
        cause: "the title's render-target alias pool is full: the render targets it needs at one step (rax) are more than the pool holds (rcx)",
        what_helps: "lower the render size (`upscaler_mode = quality` or `balanced`), or set the [untested] quality options in settings.ini back to `default`",
    },
    KnownEnd {
        rvas: &[0x2219650],
        cause: "when rdx and rdi are 0x882000: the Series S profile has no room for native 1920x1080 DLAA (`upscaler_mode = native`)",
        what_helps: "set `upscaler_mode` to `quality` or `performance` in data\\7952987A\\settings.ini, or start with series-x.cmd",
    },
    KnownEnd {
        rvas: &[0x2237178, 0x2237320],
        // Worded without the game's file names (2026-12-10: upstream's text named
        // the executable and its package archives; no game file is named here).
        cause: "the title could not mount its packages: one of its package files is missing, damaged or renamed, or the game's executable is not in the folder of its package files",
        what_helps: "keep the game's executable in the same folder as its package files, then run configure.cmd again",
    },
    KnownEnd {
        rvas: &[0x1ce6e13, 0x29defb1],
        // Worded without the game's file names (2026-12-10), as above.
        // 2026-12-11 (round 3 upstream sync): upstream #5729 (Mert Bak,
        // 067066f2) makes the advice one a player can follow: compare with a
        // fresh extraction of the same build, size first, then a hash.
        cause: "an extracted package file of the game may be smaller than expected, or hold zeros at its expected size, after an interrupted copy or extraction",
        what_helps: "compare the game's package files with a fresh extraction from your verified original archive for the same build; compare size first, then SHA-256 if sizes match",
    },
    KnownEnd {
        rvas: &[0x4dcbc9d],
        cause: "the title could not set up the default playback device, went on without an audio output, and one of its audio command buffers filled",
        what_helps: "set Spatial sound on the playback device once (Windows Settings, System, Sound, the device), then start again; say so in a report if play.log has `hook: audio mix lock not patched`",
    },
    KnownEnd {
        rvas: &[0x2279daa],
        cause: "the title's own streaming deadlock check: it was paused for a scripted prestream while its stream pool was full, which happens when the pool's budget is far below what the title is sized for (6 GB and 8 GB cards, or a low `stream_budget`)",
        what_helps: "set `stream_budget = default` in options.ini (never below the automatic value); on 6 GB and 8 GB cards start with series-s.cmd and lower Texture Detail in F10 instead",
    },
    KnownEnd {
        rvas: &[0x2215c35, WATCHDOG_TRAP],
        cause: "the title's 30-second watchdog ended the run because its main loop stood still (usually pipelines compiling for the first time, or a slow disk)",
        what_helps: "start again: the pipelines compiled so far are kept. CMAC_STACKS_AT_KILL=1 shows what stood still; CMAC_TITLE_WATCHDOG=0 tells the watchdog to quit",
    },
];

/// What is known of an end at `rva` in the image named `image` (the name
/// `PreparedImage::file_name` gives the title's copy, which carries its
/// build); `None` for another module, another build, or a place not in
/// [`KNOWN_ENDS`]. (Allocates nothing: the exception path asks.)
pub(crate) fn known_end(image: &str, rva: usize) -> Option<&'static KnownEnd> {
    if !is_build_1_0_2_1(image) {
        return None;
    }
    KNOWN_ENDS.iter().find(|end| end.rvas.contains(&rva))
}

/// Whether `image` is the title's copy of 1.0.2.1 (`cmac-image-<hash>.dll`, any case).
fn is_build_1_0_2_1(image: &str) -> bool {
    let Some((name, build)) = image.split_at_checked("cmac-image-".len()) else {
        return false;
    };
    let Some((build, extension)) = build.split_at_checked(BUILD_1_0_2_1.len()) else {
        return false;
    };
    name.eq_ignore_ascii_case("cmac-image-")
        && build.eq_ignore_ascii_case(BUILD_1_0_2_1)
        && extension.eq_ignore_ascii_case(".dll")
}

/// What a crash report knows of a fault, for [`known_title_fault`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FaultFacts {
    /// The exception code.
    pub code: u32,
    /// The register r14 at the fault.
    pub r14: u64,
    /// The frame heap base word of the heap in r12 ([`FRAME_HEAP_BASES`]), when it could be read.
    pub heap_base: Option<u64>,
    /// An access violation's kind (0 read, 1 write, 8 execute) and address.
    pub access: Option<(usize, usize)>,
    /// Frame #1's offset, when it is in the same image as the fault.
    pub caller_rva: Option<usize>,
}

/// 2026-12-26 (the AMD speed plan's flights): a fault of the title whose cause was read from its
/// code and dumps, and that no switch makes (`research/speed-plan/exec/crash-xkw.md`,
/// `crash-w0pf.md`). Not a user-facing end ([`KnownEnd`]): it tags the report, so a crash there
/// is not blamed on a switch.
pub(crate) struct KnownFault {
    pub rva: usize,
    pub code: u32,
    /// The words the fault must show besides its address and code.
    pub shows: fn(&FaultFacts) -> bool,
    pub tag: &'static str,
    pub cause: &'static str,
}

/// 1.0.2.1's frame heap base words (one `u64` a heap; the state words follow at +0x77ae340).
pub(crate) const FRAME_HEAP_BASES: usize = 0x77a_e310;
/// Its frame heaps: base words up to the state words.
pub(crate) const FRAME_HEAP_COUNT: u64 = (0x77a_e340 - FRAME_HEAP_BASES as u64) / 8;

/// The frame heap's own `int3` with its state word 0 (r14) and its base word 0: the heap not set
/// up yet. (A heap set up and then drained to state 0 still has its base: not this fault.)
fn frame_heap_unset(facts: &FaultFacts) -> bool {
    facts.r14 == 0 && facts.heap_base == Some(0)
}

/// A write to address 0 from the pool walk's call (+0x15811fb, returning to +0x1581200).
fn pool_walk_null_write(facts: &FaultFacts) -> bool {
    facts.access == Some((1, 0)) && facts.caller_rva == Some(0x158_1200)
}

/// The known title faults of 1.0.2.1.
const KNOWN_FAULTS: &[KnownFault] = &[
    KnownFault {
        rva: 0x3_1f50,
        code: 0x8000_0003,
        shows: frame_heap_unset,
        tag: "title frame heap used before set up",
        cause: "a title thread asked frame heap (r12) for room before the title's init and first frame-ring turn ran \
                (base word and state word r14 = 0); its allocator breaks on its own assert (a start-up race, about 1 run in 200)",
    },
    KnownFault {
        rva: 0x43_b750,
        code: 0xc000_0005,
        shows: pool_walk_null_write,
        tag: "title null write in its pool walk",
        cause: "the title's byte setter wrote through a null pointer of a live pool slot (+0xc38), called from \
                +0x15811fb; seen 0.3-0.8 s after the pass-2 setup teleport (about 2 % of full-track flights)",
    },
];

/// The known title fault at `rva` in the image named `image` that shows `facts`; `None` for another
/// module, another build, or another fault. (Allocates nothing: the exception path asks.)
pub(crate) fn known_title_fault(image: &str, rva: usize, facts: &FaultFacts) -> Option<&'static KnownFault> {
    if !is_build_1_0_2_1(image) {
        return None;
    }
    KNOWN_FAULTS
        .iter()
        .find(|fault| fault.rva == rva && fault.code == facts.code && (fault.shows)(facts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "cmac-image-b99f876b74d4a77f.dll";

    #[test]
    fn a_known_end_is_found_by_the_title_image_and_address() {
        let end = known_end(IMAGE, 0x2279daa).expect("the streaming deadlock check");
        assert!(end.cause.contains("streaming deadlock check"));
        assert!(end.what_helps.contains("stream_budget"));
        // Both addresses of one heading give the same entry.
        let boot = known_end(IMAGE, 0x1ce6e13).unwrap();
        assert!(std::ptr::eq(boot, known_end(IMAGE, 0x29defb1).unwrap()));
        assert!(boot.cause.contains("smaller than expected"));
        assert!(boot.cause.contains("zeros at its expected size"));
        assert!(boot.what_helps.contains("verified original archive for the same build"));
        assert!(boot.what_helps.contains("compare size first, then SHA-256"));
        // Windows hands the file name back as the disk has it.
        assert!(known_end("CMAC-IMAGE-B99F876B74D4A77F.DLL", WATCHDOG_TRAP).is_some());
    }

    #[test]
    fn another_module_build_or_address_is_not_known() {
        // The same number in a module of ours, or in the host's, is not the title's.
        assert!(known_end("cmac.exe", 0x2279daa).is_none());
        assert!(known_end("ntdll.dll", 0x2279daa).is_none());
        // Another build of the title has other code there.
        assert!(known_end("cmac-image-0000000000000000.dll", 0x2279daa).is_none());
        assert!(known_end("cmac-image-b99f876b74d4a77f.dll.bak", 0x2279daa).is_none());
        // An address beside a known one.
        assert!(known_end(IMAGE, 0x2279dab).is_none());
        assert!(known_end(IMAGE, 0).is_none());
    }

    #[test]
    fn every_entry_says_a_cause_and_what_helps_once_per_address() {
        let mut seen = Vec::new();
        for end in KNOWN_ENDS {
            assert!(!end.rvas.is_empty());
            assert!(!end.cause.is_empty() && !end.what_helps.is_empty());
            for rva in end.rvas {
                assert!(!seen.contains(rva), "{rva:#x} is listed twice");
                seen.push(*rva);
            }
        }
    }

    /// The addresses in the headings of section 3 of the troubleshooting
    /// page (`### `+0x3e42541` — ...`, with `or` between two).
    fn documented() -> Vec<usize> {
        let page = include_str!("../../../docs/troubleshooting-and-crashes.md");
        let mut rvas = Vec::new();
        for heading in page.lines().filter(|l| l.starts_with("### `+0x")) {
            let title = heading.split('\u{2014}').next().unwrap();
            for part in title.split('`').filter_map(|p| p.strip_prefix("+0x")) {
                rvas.push(usize::from_str_radix(part, 16).expect(heading));
            }
        }
        rvas
    }

    #[test]
    fn the_table_and_the_troubleshooting_page_name_the_same_addresses() {
        let mut documented = documented();
        let mut known: Vec<usize> = KNOWN_ENDS
            .iter()
            .flat_map(|end| end.rvas.iter().copied())
            .collect();
        documented.sort_unstable();
        known.sort_unstable();
        assert!(
            documented.len() >= 12,
            "the page's headings were not read: {documented:x?}"
        );
        assert_eq!(
            known, documented,
            "an address is in KNOWN_ENDS or in docs/troubleshooting-and-crashes.md (section 3) but not in both"
        );
    }

    /// The frame heap's assert is known only with its state word 0, in this build's image.
    #[test]
    fn the_frame_heap_assert_is_known_with_r14_zero() {
        let facts = FaultFacts { code: 0x8000_0003, r14: 0, heap_base: Some(0), ..Default::default() };
        let fault = known_title_fault(IMAGE, 0x31f50, &facts).expect("the frame heap's assert");
        assert!(fault.tag.contains("frame heap"));
        assert!(known_title_fault("CMAC-IMAGE-B99F876B74D4A77F.DLL", 0x31f50, &facts).is_some());
        // A heap that was set up and is full is another story.
        assert!(known_title_fault(IMAGE, 0x31f50, &FaultFacts { r14: 0x8000_0000_0000_0100, ..facts }).is_none());
        // A heap set up and drained to state 0 keeps its base; a base not read is not known.
        assert!(known_title_fault(IMAGE, 0x31f50, &FaultFacts { heap_base: Some(0x2_0000_0000), ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x31f50, &FaultFacts { heap_base: None, ..facts }).is_none());
        assert_eq!(FRAME_HEAP_COUNT, 6);
        // Another code, place, module or build.
        assert!(known_title_fault(IMAGE, 0x31f50, &FaultFacts { code: 0xc000_0005, ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x31f51, &facts).is_none());
        assert!(known_title_fault("cmac.exe", 0x31f50, &facts).is_none());
        assert!(known_title_fault("cmac-image-0000000000000000.dll", 0x31f50, &facts).is_none());
    }

    /// The null write is known only as a write to 0 from the pool walk's call.
    #[test]
    fn the_pool_walk_null_write_is_known_from_its_caller() {
        let facts =
            FaultFacts { code: 0xc000_0005, r14: 0x9_0738_6580, heap_base: None, access: Some((1, 0)), caller_rva: Some(0x158_1200) };
        let fault = known_title_fault(IMAGE, 0x43b750, &facts).expect("the pool walk's null write");
        assert!(fault.cause.contains("pass-2"));
        // The byte setter has other callers, and a read or a write elsewhere is not this one.
        assert!(known_title_fault(IMAGE, 0x43b750, &FaultFacts { caller_rva: Some(0x1d0_ec29), ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x43b750, &FaultFacts { caller_rva: None, ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x43b750, &FaultFacts { access: Some((0, 0)), ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x43b750, &FaultFacts { access: Some((1, 8)), ..facts }).is_none());
        assert!(known_title_fault(IMAGE, 0x43b750, &FaultFacts { code: 0x8000_0003, ..facts }).is_none());
        // Neither fault is a known end: the troubleshooting page's table stays as it is.
        assert!(known_end(IMAGE, 0x43b750).is_none() && known_end(IMAGE, 0x31f50).is_none());
    }
}
