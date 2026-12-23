//! The title's software occlusion test in Rust with AVX-512 in place of the title's own (`CMAC_OCCLUSION_AVX512`),
//! build 1.0.2.1 only.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later), its `larp-recomp` crate: the
//! routines are `crates/larp-recomp/src/occlusion.rs` (here `recomp/occlusion.rs`, which says what was kept), and
//! the switch, the comparison of the title's bytes and the order of the work are after
//! `crates/larp-recomp/src/lib.rs` (`Config`, `verify_target`, `install_detour`, `apply`). Ported 2026-12-22.
//!
//! What it is. The title decides what it need not draw with a small picture of depth that it draws on the
//! processor every frame: 128x72 pixels in twelve tiles of 32x24, four samples a pixel. The meshes that hide
//! things are transformed, their triangles sorted into the tiles (a list of small and one of large triangles a
//! tile) and each tile is drawn. Four routines of the title do that; the source calls two of them the first and
//! second hottest of the title's update threads. Here they are written again in Rust, sixteen samples at a time
//! with AVX-512 (`avx512f` only) where the title takes eight with AVX2, and put in place of the title's.
//!
//! What must hold: the same picture of depth and the same lists, bit for bit, as the source says of its own.
//! `recomp/occlusion/reference.rs` holds a plain reference and the randomised tests against it, and
//! `recomp/occlusion/retail.rs` the source's test against the game's own file.
//!
//! The switch, `CMAC_OCCLUSION_AVX512` (the source's `LARP_OCCLUSION_AVX512`), read once at the start:
//!
//! - unset, `1`, `on`, `true`, `yes`, `auto`: on, as the source ships it. With AVX-512 (the processor's and the
//!   system's, asked at run time) the four routines are replaced; without it the title's own routines stay.
//! - `0`, `off`, `false`, `no`: the title's own routines; nothing of the image is read or written.
//! - `avx2`: the source's second form (AVX2 with FMA), also on a processor with AVX-512.
//!
//! What differs from the source:
//!
//! - One switch. The source also takes `LARP_RECOMP_OCCLUSION` and its master `LARP_RECOMP`, which belong to
//!   the rest of its crate (not ported).
//! - A processor without AVX-512 keeps the title's routines. The source places its AVX2 form there by itself;
//!   here that form is placed only when asked for.
//! - The build is compared first (its hash), then the first 24 bytes of all four routines, and only then is
//!   anything written: all four or none. The source compares the bytes only, each routine by itself.
//! - A build of the engine without optimisation keeps the title's routines (`occlusion::negation_is_fused`
//!   says why: there the routines turn the sign of a "not a number", which the title's do not). The release,
//!   `diag` and `tracy` builds are optimised; the source places its routines in any build.
//! - `cmac_loader::replace` places them: the jump over the routine's first whole instructions, traps over the
//!   rest of those, a relay in a page of ours when the routine of ours is out of a 32-bit jump's reach. The
//!   source keeps a pool of its own for that.

mod occlusion;

use occlusion::Isa;

/// The one build the routines are written for (1.0.2.1, `cmac_game::KNOWN_BUILDS[0]`).
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The switch.
const SWITCH: &str = "CMAC_OCCLUSION_AVX512";

/// What the switch asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The title's own routines.
    Off,
    /// The AVX-512 form where the processor has it, else the title's own.
    Auto,
    /// The AVX2 form.
    Avx2,
}

/// `CMAC_OCCLUSION_AVX512`: on unless turned off, with the source's words for on and off. A value that is none
/// of them is named in the log and leaves it on.
fn asked(value: Option<&str>) -> Asked {
    let Some(text) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Asked::Auto;
    };
    match text.to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Asked::Off,
        "1" | "on" | "true" | "yes" | "auto" => Asked::Auto,
        "avx2" => Asked::Avx2,
        _ => {
            tracing::warn!("occlusion test: {SWITCH}={text} is not 0, 1 or avx2; left on");
            Asked::Auto
        }
    }
}

/// What the processor and the system can run, and what this build of the engine gives on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cpu {
    avx512f: bool,
    avx2_fma: bool,
    /// Whether the routines as built give the title's bits also for a depth that is no number
    /// (`occlusion::negation_is_fused`): so in an optimised build, not in one without optimisation.
    exact: bool,
}

impl Cpu {
    /// This machine's, asked now: the processor's flags and whether the system keeps the registers (the build
    /// itself is for `x86-64-v3` and holds no AVX-512 outside the routines that are only entered after this).
    fn here() -> Self {
        Self {
            avx512f: std::arch::is_x86_feature_detected!("avx512f"),
            avx2_fma: std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma"),
            exact: occlusion::negation_is_fused(),
        }
    }
}

/// What [`place`] did.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Turned off: nothing read, nothing written.
    Off,
    /// Not the build the routines are written for.
    OtherBuild,
    /// On, and the processor has no AVX-512: the title's own.
    NoAvx512,
    /// The AVX2 form asked for on a processor without AVX2 and FMA.
    NoAvx2,
    /// A build of the engine without optimisation, whose routines would not give the title's bits for a depth
    /// that is no number: the title's own.
    NotExact,
    /// These routines' first bytes are not the build's (or lie outside the image): none replaced.
    Differs(Vec<&'static str>),
    /// Replaced, all four unless `failed` names some (each with why).
    Placed { isa: Isa, placed: usize, failed: Vec<String> },
}

/// Replaces the four routines in the image of `size` bytes at `base`, if `asked`, the build and `cpu` allow it
/// and all four begin as the build's do. Writes nothing otherwise.
///
/// # Safety
/// `base` is where an image of `size` bytes is mapped (in a test: memory that can be read wherever one of the
/// four routines would begin); when the build is 1.0.2.1 and the bytes match, the four are the title's routines
/// and no title thread runs yet.
unsafe fn place(asked: Asked, blake3_hex: &str, base: usize, size: usize, cpu: Cpu) -> Outcome {
    if asked == Asked::Off {
        return Outcome::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Outcome::OtherBuild;
    }
    let isa = match asked {
        Asked::Avx2 if cpu.avx2_fma => Isa::Avx2,
        Asked::Avx2 => return Outcome::NoAvx2,
        _ if cpu.avx512f => Isa::Avx512,
        _ => return Outcome::NoAvx512,
    };
    // Bit for bit or not at all: a build that cannot give the title's bits keeps the title's routines.
    if !cpu.exact {
        return Outcome::NotExact;
    }
    let targets = occlusion::targets(isa);
    // All four first: one that differs leaves all four as they are.
    let differs: Vec<&'static str> = targets
        .iter()
        .filter(|t| {
            let inside = t.rva.checked_add(t.prologue.len()).is_some_and(|end| end <= size);
            // SAFETY: inside the mapped image, asked just before.
            !inside || unsafe { std::slice::from_raw_parts((base + t.rva) as *const u8, t.prologue.len()) } != t.prologue
        })
        .map(|t| t.name)
        .collect();
    if !differs.is_empty() {
        return Outcome::Differs(differs);
    }
    // Before the first can be entered: the routine of the title's that a clipped mesh still goes to.
    occlusion::set_image_base(base);
    let mut failed = Vec::new();
    for t in &targets {
        // SAFETY: the start of a routine of this exact image (its hash and 24 bytes compared above), of which
        // `entry` bytes are whole instructions (the test below decodes them); the routine of ours has its
        // signature and does all it did (the source's claim; the tests say how far that is checked here);
        // no title thread runs yet.
        if let Err(e) = unsafe { cmac_loader::replace(base + t.rva, &t.prologue[..t.entry], t.hook) } {
            failed.push(format!("{} at title+{:#x}: {e}", t.name, t.rva));
        }
    }
    Outcome::Placed { isa, placed: targets.len() - failed.len(), failed }
}

/// The start's one line for `outcome`, and whether it is a warning.
fn line(outcome: &Outcome) -> (bool, String) {
    let kept = "occlusion test: the title's own routines";
    match outcome {
        Outcome::Off => (false, format!("{kept} ({SWITCH}=0), nothing placed")),
        Outcome::OtherBuild => (false, format!("{kept} (not build 1.0.2.1), nothing placed")),
        Outcome::NoAvx512 => (
            false,
            format!("{kept} (this processor has no AVX-512; {SWITCH}=avx2 asks for the AVX2 form), nothing placed"),
        ),
        Outcome::NoAvx2 => (true, format!("{kept} ({SWITCH}=avx2 on a processor without AVX2 and FMA), nothing placed")),
        Outcome::NotExact => (
            false,
            format!(
                "{kept} (this build of the engine is not optimised: ours would not give the title's bits for a \
                 depth that is no number), nothing placed"
            ),
        ),
        Outcome::Differs(names) => (
            true,
            format!("{kept}, nothing placed: {} not the code of build 1.0.2.1", names.join(", ")),
        ),
        Outcome::Placed { isa, placed, failed } => {
            let form = match isa {
                Isa::Avx512 => "avx512f",
                Isa::Avx2 => "avx2+fma",
            };
            if failed.is_empty() {
                (false, format!("occlusion test: {placed} of 4 routines of the title replaced in Rust ({form}; on by default, {SWITCH}=0 turns it off)"))
            } else {
                (true, format!("occlusion test: {placed} of 4 routines of the title replaced in Rust ({form}); the title's own kept for {}", failed.join("; ")))
            }
        }
    }
}

/// Puts the occlusion routines of ours in place of the title's in the image of `size` bytes at `base`, as
/// `CMAC_OCCLUSION_AVX512`, the build and the processor allow, and says in one line what was done. Call before
/// the title runs.
///
/// # Safety
/// `base` is where the title's image of `size` bytes is mapped and `blake3_hex` the hash of its file; no title
/// thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    let asked = asked(std::env::var(SWITCH).ok().as_deref());
    // SAFETY: forwarded.
    let outcome = unsafe { place(asked, blake3_hex, base, size, Cpu::here()) };
    match line(&outcome) {
        (true, line) => tracing::warn!("{line}"),
        (false, line) => tracing::info!("{line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use occlusion::{
        OCC_RASTERIZE_LARGE_RVA, OCC_RASTERIZE_SMALL_RVA, OCC_SETUP_AND_BIN_TRIANGLE_RVA, OCC_TRANSFORM_AND_BIN_MESH_RVA,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };

    const BOTH: Cpu = Cpu { avx512f: true, avx2_fma: true, exact: true };
    const NO_512: Cpu = Cpu { avx512f: false, avx2_fma: true, exact: true };
    const NEITHER: Cpu = Cpu { avx512f: false, avx2_fma: false, exact: true };
    /// The owner's processor under a build of the engine without optimisation.
    const NOT_OPTIMISED: Cpu = Cpu { avx512f: true, avx2_fma: true, exact: false };

    /// The image's size in the tests: past the last of the four routines.
    const SIZE: usize = 0x529_0000;
    /// The two stretches of it that are given memory: around the mesh and triangle routines (and the clipped
    /// path between them and the next page), and around the two rasterisers.
    const STRETCHES: [(usize, usize); 2] = [(0x4de_9000, 0x3000), (0x528_3000, 0x2000)];
    /// Where the title's clipped mesh path begins.
    const CLIPPED: usize = 0x4de_a190;

    /// Address space laid out like the title's image at the four routines: their 24 bytes at their places, a
    /// pattern everywhere else in the stretches, and nothing elsewhere.
    struct Image {
        base: usize,
    }

    impl Image {
        fn new() -> Self {
            // SAFETY: address space of our own, reserved and then given memory in two stretches.
            unsafe {
                let base = VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE, PAGE_NOACCESS) as usize;
                assert_ne!(base, 0, "no address space for the image");
                for (at, bytes) in STRETCHES {
                    let got = VirtualAlloc((base + at) as *const _, bytes, MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                    assert!(!got.is_null(), "no memory at image+{at:#x}");
                    for i in 0..bytes {
                        ((base + at + i) as *mut u8).write(Self::pattern(at + i));
                    }
                }
                for t in occlusion::targets(Isa::Avx2) {
                    std::ptr::copy_nonoverlapping(t.prologue.as_ptr(), (base + t.rva) as *mut u8, t.prologue.len());
                }
                Self { base }
            }
        }

        /// What a byte of a stretch holds that is no routine's beginning.
        fn pattern(rva: usize) -> u8 {
            ((rva as u8) ^ ((rva >> 8) as u8)) | 1
        }

        /// The image as it was made, to compare with.
        fn expected() -> Vec<(usize, Vec<u8>)> {
            STRETCHES
                .iter()
                .map(|&(at, bytes)| {
                    let mut stretch: Vec<u8> = (0..bytes).map(|i| Self::pattern(at + i)).collect();
                    for t in occlusion::targets(Isa::Avx2) {
                        if (at..at + bytes).contains(&t.rva) {
                            stretch[t.rva - at..t.rva - at + t.prologue.len()].copy_from_slice(t.prologue);
                        }
                    }
                    (at, stretch)
                })
                .collect()
        }

        fn bytes(&self, rva: usize, n: usize) -> &[u8] {
            // SAFETY: the tests read inside the stretches only.
            unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, n) }
        }

        fn put(&self, rva: usize, bytes: &[u8]) {
            // SAFETY: as above; the stretches are writable.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + rva) as *mut u8, bytes.len()) }
        }

        /// Whether every byte of the stretches is as the image was made, but for `changed` (offset and bytes).
        fn untouched_but(&self, changed: &[(usize, &[u8])]) -> bool {
            Self::expected().into_iter().all(|(at, mut stretch)| {
                for &(rva, bytes) in changed {
                    if (at..at + stretch.len()).contains(&rva) {
                        stretch[rva - at..rva - at + bytes.len()].copy_from_slice(bytes);
                    }
                }
                self.bytes(at, stretch.len()) == stretch
            })
        }

        /// Where the jump placed at `rva` ends up: its target, or the address behind a relay's `jmp [rip+0]`.
        fn jump_target(&self, rva: usize) -> usize {
            let at = self.bytes(rva, 5);
            assert_eq!(at[0], 0xE9, "no jump at image+{rva:#x}");
            let rel = i32::from_le_bytes(at[1..5].try_into().unwrap()) as isize;
            let to = (self.base + rva + 5).wrapping_add_signed(rel);
            // SAFETY: the jump leads to code: the routine of ours, or a relay of fourteen bytes in a page of the
            // loader's.
            let there = unsafe { std::slice::from_raw_parts(to as *const u8, 14) };
            if there[..6] == [0xFF, 0x25, 0, 0, 0, 0] {
                usize::from_le_bytes(there[6..14].try_into().unwrap())
            } else {
                to
            }
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            // SAFETY: reserved by `new`, and no test keeps a pointer into it.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        // The source's `occlusion_env_switches_are_default_on_with_kill_switches`, for the one switch here.
        for on in [None, Some(""), Some("  "), Some("1"), Some("on"), Some("TRUE"), Some(" yes "), Some("auto")] {
            assert_eq!(asked(on), Asked::Auto, "{on:?}");
        }
        for off in ["0", "off", "OFF", "false", " no "] {
            assert_eq!(asked(Some(off)), Asked::Off, "{off}");
        }
        assert_eq!(asked(Some("avx2")), Asked::Avx2);
        assert_eq!(asked(Some(" AVX2 ")), Asked::Avx2);
        // Neither on nor off: on, as unset.
        for other in ["2", "avx512", "none", "fast"] {
            assert_eq!(asked(Some(other)), Asked::Auto, "{other}");
        }
    }

    #[test]
    fn the_build_is_the_one_cmac_knows_as_1_0_2_1() {
        assert_eq!(RETAIL_BUILD, cmac_game::KNOWN_BUILDS[0].blake3);
    }

    #[test]
    fn the_four_routines_are_the_sources_and_do_not_overlap() {
        for isa in [Isa::Avx512, Isa::Avx2] {
            let t = occlusion::targets(isa);
            assert_eq!(
                t.iter().map(|t| t.rva).collect::<Vec<_>>(),
                [0x4de_9760, 0x4de_98b0, 0x528_36e0, 0x528_3bf0],
            );
            assert_eq!(
                [t[0].rva, t[1].rva, t[2].rva, t[3].rva],
                [
                    OCC_TRANSFORM_AND_BIN_MESH_RVA,
                    OCC_SETUP_AND_BIN_TRIANGLE_RVA,
                    OCC_RASTERIZE_SMALL_RVA,
                    OCC_RASTERIZE_LARGE_RVA
                ],
            );
            for t in &t {
                assert_eq!(t.prologue.len(), 24, "{}", t.name);
                assert_ne!(t.hook, 0, "{}", t.name);
            }
            // Four routines of ours, each its own.
            let hooks: std::collections::HashSet<usize> = t.iter().map(|t| t.hook).collect();
            assert_eq!(hooks.len(), 4);
        }
        // The two forms are different code.
        let (a, b) = (occlusion::targets(Isa::Avx512), occlusion::targets(Isa::Avx2));
        assert!(a.iter().zip(&b).all(|(a, b)| a.hook != b.hook));
    }

    /// What is written over is whole instructions: the jump's five bytes end inside none that is left to run,
    /// and `cmac_loader::replace` takes 5 to 19 bytes.
    #[test]
    fn the_bytes_written_over_are_whole_instructions() {
        use iced_x86::{Decoder, DecoderOptions};
        for t in occlusion::targets(Isa::Avx512) {
            assert!((5..=19).contains(&t.entry), "{}: {}", t.name, t.entry);
            let mut decoder = Decoder::with_ip(64, t.prologue, 0x1_4000_0000 + t.rva as u64, DecoderOptions::NONE);
            let mut at = 0;
            let mut boundaries = vec![0];
            while at < t.entry {
                let instruction = decoder.decode();
                assert!(!instruction.is_invalid(), "{}: no instruction at byte {at}", t.name);
                at += instruction.len();
                boundaries.push(at);
            }
            assert_eq!(at, t.entry, "{}: {} bytes end inside an instruction ({boundaries:?})", t.name, t.entry);
        }
    }

    #[test]
    fn off_or_another_build_or_no_avx512_touches_nothing() {
        let image = Image::new();
        let cases: [(Asked, &str, Cpu, Outcome); 11] = [
            // The off value: with the right build and every processor.
            (Asked::Off, RETAIL_BUILD, BOTH, Outcome::Off),
            (Asked::Off, RETAIL_BUILD, NEITHER, Outcome::Off),
            (Asked::Off, RETAIL_BUILD, NOT_OPTIMISED, Outcome::Off),
            // A build of the engine without optimisation: the title's own, whichever form is asked for.
            (Asked::Auto, RETAIL_BUILD, NOT_OPTIMISED, Outcome::NotExact),
            (Asked::Avx2, RETAIL_BUILD, NOT_OPTIMISED, Outcome::NotExact),
            (Asked::Auto, "00", NOT_OPTIMISED, Outcome::OtherBuild),
            // Another build, whatever is asked.
            (Asked::Auto, "00", BOTH, Outcome::OtherBuild),
            (Asked::Avx2, &RETAIL_BUILD[1..], BOTH, Outcome::OtherBuild),
            // No AVX-512: the title's own, not the AVX2 form by itself.
            (Asked::Auto, RETAIL_BUILD, NO_512, Outcome::NoAvx512),
            (Asked::Auto, RETAIL_BUILD, NEITHER, Outcome::NoAvx512),
            (Asked::Avx2, RETAIL_BUILD, NEITHER, Outcome::NoAvx2),
        ];
        for (asked, hash, cpu, expected) in cases {
            // SAFETY: the image of the test; nothing may be written in these cases, which is what is tested.
            let outcome = unsafe { place(asked, hash, image.base, SIZE, cpu) };
            assert_eq!(outcome, expected, "{asked:?} {cpu:?}");
            assert!(image.untouched_but(&[]), "{asked:?} {cpu:?} wrote to the image");
            let (_, line) = line(&outcome);
            assert!(line.ends_with("nothing placed") && line.contains("the title's own routines"), "{line}");
        }
        assert!(line(&Outcome::Off).1.contains("CMAC_OCCLUSION_AVX512=0"));
        // The off value reads nothing either: no image at all.
        // SAFETY: nothing is read or written when it is off, which is what is tested (it would fault here).
        assert_eq!(unsafe { place(Asked::Off, RETAIL_BUILD, 0, 0, BOTH) }, Outcome::Off);
        // SAFETY: as above, for another build.
        assert_eq!(unsafe { place(Asked::Auto, "", 0, 0, BOTH) }, Outcome::OtherBuild);
    }

    #[test]
    fn one_routine_that_differs_leaves_all_four_untouched() {
        let image = Image::new();
        let targets = occlusion::targets(Isa::Avx512);
        // Each routine in turn, at its first, a middle and its last compared byte.
        for (i, t) in targets.iter().enumerate() {
            for byte in [0, 11, 23] {
                let was = image.bytes(t.rva + byte, 1)[0];
                let other = [was ^ 0x40];
                image.put(t.rva + byte, &other);
                for asked in [Asked::Auto, Asked::Avx2] {
                    // SAFETY: the image of the test; nothing may be written, which is what is tested.
                    let outcome = unsafe { place(asked, RETAIL_BUILD, image.base, SIZE, BOTH) };
                    assert_eq!(outcome, Outcome::Differs(vec![t.name]), "routine {i}, byte {byte}");
                    assert!(image.untouched_but(&[(t.rva + byte, &other)]), "routine {i}, byte {byte}: written to");
                    let (warning, line) = line(&outcome);
                    assert!(warning && line.contains(t.name) && line.contains("nothing placed"), "{line}");
                }
                image.put(t.rva + byte, &[was]);
            }
        }
        // Two that differ are both named.
        image.put(targets[1].rva, &[0x90]);
        image.put(targets[3].rva + 5, &[0x90]);
        // SAFETY: as above.
        let outcome = unsafe { place(Asked::Auto, RETAIL_BUILD, image.base, SIZE, BOTH) };
        assert_eq!(outcome, Outcome::Differs(vec![targets[1].name, targets[3].name]));
        // An image that ends before a routine does: none read past its end, none replaced.
        image.put(targets[1].rva, &targets[1].prologue[..1]);
        image.put(targets[3].rva + 5, &targets[3].prologue[5..6]);
        assert!(image.untouched_but(&[]));
        for size in [0, targets[0].rva + 23, targets[3].rva + 23] {
            // SAFETY: as above; `size` keeps the reads inside it.
            let outcome = unsafe { place(Asked::Auto, RETAIL_BUILD, image.base, size, BOTH) };
            assert!(matches!(outcome, Outcome::Differs(ref names) if !names.is_empty()), "{size:#x}: {outcome:?}");
            assert!(image.untouched_but(&[]), "{size:#x}");
        }
    }

    /// Both forms placed in an image like the title's, on this machine if it can run them: the jump leads to
    /// the routine of ours, the bytes behind the entry are as they were, and a triangle sent through the
    /// title's address is sorted as by a direct call.
    #[test]
    fn a_match_places_all_four_and_the_titles_address_runs_ours() {
        // Where the image is, is one value for the process: one test at a time sets it.
        let _one_at_a_time = occlusion::IMAGE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // The placing is what is tested, in any build: a test build without optimisation, which the engine
        // would leave to the title's routines, places them here all the same.
        eprintln!("this build gives the title's bits also for a depth that is no number: {}", Cpu::here().exact);
        let here = Cpu { exact: true, ..Cpu::here() };
        for (asked, isa, can) in [(Asked::Auto, Isa::Avx512, here.avx512f), (Asked::Avx2, Isa::Avx2, here.avx2_fma)] {
            if !can {
                eprintln!("skipped: this processor cannot run {isa:?}");
                continue;
            }
            let image = Image::new();
            // The title's clipped mesh path, which a mesh with the clip flag still goes to: here it counts
            // 5 triangles (`mov eax, 5; ret`).
            image.put(CLIPPED, &[0xB8, 5, 0, 0, 0, 0xC3]);
            let targets = occlusion::targets(isa);
            // SAFETY: the image of the test, with the build's bytes at the four routines; no thread runs it.
            let outcome = unsafe { place(asked, RETAIL_BUILD, image.base, SIZE, here) };
            assert_eq!(outcome, Outcome::Placed { isa, placed: 4, failed: vec![] });
            let (warning, text) = line(&outcome);
            assert!(!warning && text.contains("4 of 4") && text.contains("CMAC_OCCLUSION_AVX512=0"), "{text}");

            let mut changed: Vec<(usize, Vec<u8>)> = vec![(CLIPPED, vec![0xB8, 5, 0, 0, 0, 0xC3])];
            for t in &targets {
                assert_eq!(image.jump_target(t.rva), t.hook, "{}", t.name);
                // The jump, then traps to the end of the whole instructions; the rest as it was.
                let mut entry = image.bytes(t.rva, 5).to_vec();
                entry.resize(t.entry, 0xCC);
                assert_eq!(image.bytes(t.rva, t.entry), entry, "{}", t.name);
                changed.push((t.rva, entry));
            }
            let changed: Vec<(usize, &[u8])> = changed.iter().map(|(rva, bytes)| (*rva, bytes.as_slice())).collect();
            assert!(image.untouched_but(&changed), "{isa:?}: more than the four entries written");

            // Through the title's addresses, against the plain reference.
            let through = occlusion::through_the_titles_addresses(image.base);
            assert!(through.triangle_as_the_reference, "{isa:?}: the triangle routine");
            assert!(through.rasterisers_as_the_reference, "{isa:?}: the rasterisers");
            assert!(through.mesh_as_the_reference, "{isa:?}: the mesh routine");
            assert_eq!(through.clipped_mesh_added, 5, "{isa:?}: a clipped mesh goes to the title's own path");
            // Before the image goes: nothing of ours may still name it.
            occlusion::set_image_base(0);
        }
    }
}
