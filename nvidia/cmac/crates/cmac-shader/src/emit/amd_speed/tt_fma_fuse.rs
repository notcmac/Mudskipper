//! Translator round 1, lane "fma" (2026-12-28, `research/translator/ledger.md` open item 1):
//! a position program's multiply-adds as one fused op the driver cannot split
//! (`CMAC_AMD_XR1_FMA_FUSE`). Off by default; an AMD host only.
//!
//! Today every console `v_fma_f32`, `v_fmaak_f32`, `v_fmamk_f32` and `v_fmac_f32` is lowered as
//! one DXIL `FMad` (`dx.op.tertiary.f32`, opcode 46) with no precise mark [read in code,
//! `lower.rs`]. The AMD driver fuses such an `FMad` into one `v_fma_f32` / `v_fmac_f32` in
//! compute and pixel programs, but splits it into `v_mul_f32` + `v_add_f32` wherever it feeds a
//! vertex or mesh program's position (the driver's position invariance) [measured, RGA gfx1100
//! 2026-12-28: a plain `vs_6_6` with `mad()` into `SV_Position` gives mul + add, the same `mad()`
//! into a texture coordinate gives `v_fma_f32`; translated mesh programs give 0 of 64 and 0 of 123
//! `FMad`s fused]. The console rounds once there; today's split rounds twice.
//!
//! Where this takes the program and the program writes a position (not a pixel or compute
//! program), every `FMad` of the finished module is made DXIL `Fma` (opcode 47, `llvm.fma` in the
//! driver), last, after every clean-up (which reads `FMad` alone, so nothing it decides moves):
//! fused by definition, so no pass may split it. DXIL's validator allows `Fma` for doubles only;
//! the translator signs its containers itself (`container.rs`), and the driver compiles the f32
//! form to `v_fma_f32` / `v_fmac_f32` [measured, RGA gfx1100, 2026-12-28].
//!
//! The `FMad`s of such a program: the console's fused ops above, `v_fma_mix*` and `v_div_fmas_f32`
//! (fused on the console too), the f32 form of the 16-bit multiply-adds (a product of two halves
//! is exact in f32, so fused or not gives the same bits) and the exact-product split of a rounded
//! reciprocal (written for a fused op). The console's unfused `v_mac_f32` / `v_mad_f32` and the
//! legacy forms are a multiply and an add, not an `FMad`, and stay so.
//!
//! NOT today's bits where the driver split the op (the position and what feeds it): one rounding
//! for two, the console's own. Where the driver fused the `FMad` already, the same op. So this is
//! closer to the console than today and different from today: making it a default is the user's
//! picture call, not an exact speed item. Built off.
//!
//! Keys: a program this takes has the tag and this file's code in its own rules digest ([`feed`],
//! from `by_hash::rules_digest_with_scoped`; any stage, as the digest does not know it); no other
//! program's key, and no key on another card or with the switch off, moves. A child of
//! `bitcode::opt` for `Module`'s own fields, as `tt_wave_count` is.

use super::super::{Module, Op};
use crate::emit::shader::Shader;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch: `1` (or any on word) every program, else a list of program hashes (16 hex digits,
/// separated by commas or spaces); unset, an off word or anything it cannot read: off.
pub const SWITCH: &str = "CMAC_AMD_XR1_FMA_FUSE";

/// The rules digest's tag of a program this takes ("XFMA" 1).
const TAG: u64 = 0x5846_4d41_0000_0001;

/// DXIL's `FMad` and `Fma` opcodes (`dx.op.tertiary`).
const FMAD: u64 = 46;
const FMA: i64 = 47;

/// The DXIL semantic kind of a position output.
const POSITION: u8 = 3;

/// What the switch takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sel {
    Off,
    /// Every program.
    All,
    /// These programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Sel {
    /// Whether it takes the program `hash` (`0`: outside a translation, never).
    pub fn takes(&self, hash: u64) -> bool {
        match self {
            Sel::Off => false,
            Sel::All => hash != 0,
            Sel::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// The switch's value read (pure): unset, blank or an off word off; an on word every program;
/// else program hashes, and one word it cannot read turns the whole value off (never a guess).
pub fn parse(value: Option<&str>) -> Sel {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Sel::Off;
    };
    let lower = v.to_ascii_lowercase();
    if matches!(lower.as_str(), "0" | "off" | "false" | "no") {
        return Sel::Off;
    }
    if matches!(lower.as_str(), "1" | "on" | "true" | "yes" | "all") {
        return Sel::All;
    }
    let mut list = Vec::new();
    for word in lower.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.trim_start_matches("0x");
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
            _ => return Sel::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Sel::Off } else { Sel::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's switch on this thread (else off).
    static TEST_SEL: std::cell::RefCell<Option<Sel>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` with the switch as `sel` on this thread.
#[cfg(test)]
pub(crate) fn test_sel<R>(sel: Sel, f: impl FnOnce() -> R) -> R {
    let was = TEST_SEL.replace(Some(sel));
    let r = f();
    TEST_SEL.set(was);
    r
}

/// For tests: the switch asked for [`KEY_TEST_PROGRAMS`] (`asked`) or off, on this thread (the
/// shared key test's form).
#[cfg(test)]
pub(crate) fn test_asked<R>(asked: bool, f: impl FnOnce() -> R) -> R {
    test_sel(if asked { Sel::Programs(KEY_TEST_PROGRAMS.to_vec()) } else { Sel::Off }, f)
}

/// The programs the shared key test names (any two hashes: the switch takes any program).
#[cfg(test)]
pub(crate) const KEY_TEST_PROGRAMS: [u64; 2] = [0x3a08_7a87_f2a2_ad3c, 0xda22_b2ad_fd4f_76d3];

/// The switch as this process has it (the environment read once).
pub fn sel() -> Sel {
    #[cfg(test)]
    {
        TEST_SEL.with_borrow(|s| s.clone().unwrap_or(Sel::Off))
    }
    #[cfg(not(test))]
    {
        static READ: OnceLock<Sel> = OnceLock::new();
        READ.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref())).clone()
    }
}

/// Whether the switch, as `sel` on a host that is AMD's or not (`amd`), takes the program `hash`.
/// Never on another maker's card. Pure.
pub fn takes_for(sel: &Sel, amd: bool, hash: u64) -> bool {
    amd && sel.takes(hash)
}

/// [`takes_for`] in this process.
pub fn takes(hash: u64) -> bool {
    takes_for(&sel(), crate::emit::amd_speed::host_amd(), hash)
}

/// Whether the switch is armed in this process: on and an AMD host.
pub fn armed() -> bool {
    crate::emit::amd_speed::host_amd() && sel() != Sel::Off
}

/// Whether a program whose outputs' kinds are `outputs` and that is a pixel program (`pixel`) or
/// not is one the driver splits a multiply-add in: one that writes a position. Pure.
pub fn position_program(pixel: bool, outputs: impl IntoIterator<Item = u8>) -> bool {
    !pixel && outputs.into_iter().any(|k| k == POSITION)
}

/// The hook last in `Shader`'s finishing (after the clean-up and every later pass): in a program
/// this takes that writes a position, every `FMad` made `Fma`, counted and told. Nothing in any
/// other program, with the switch off or on another card.
pub(in crate::emit) fn run_scoped(s: &mut Shader) {
    let program = crate::emit::by_hash::current_hash();
    if !takes(program) || !position_program(s.pixel, s.outputs.iter().map(|o| o.kind)) {
        return;
    }
    let fused = s.m.fma_fuse();
    survey(program, fused);
}

impl Module {
    /// Every `dx.op.tertiary.f32` `FMad` made `Fma` (the same function and operands, opcode 47);
    /// how many.
    pub(in crate::emit) fn fma_fuse(&mut self) -> u32 {
        let mut fma = None;
        let mut n = 0;
        for i in 0..self.insts.len() {
            let is_fmad = matches!(&self.insts[i].op, Op::Call(f, args)
                if args.len() == 4
                    && self.funcs[*f as usize].name == "dx.op.tertiary.f32"
                    && self.int_k(args[0]) == Some((32, FMAD)));
            if !is_fmad {
                continue;
            }
            let k = *fma.get_or_insert_with(|| self.i32(FMA as u32));
            if let Op::Call(_, args) = &mut self.insts[i].op {
                args[0] = k;
                n += 1;
            }
        }
        n
    }
}

/// The rules digest of `hash` (`by_hash::rules_for`): the tag and this form's code where
/// [`takes`] says so; nothing for every other program, with the switch off or on another card.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    // (the program itself too, so each program taken has a digest of its own)
    f.u64(hash);
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_fma_fuse.rs")).as_bytes()).as_bytes());
    if !ARMED.swap(true, Relaxed) {
        tell(&FuseNote { program: hash, kind: FuseKind::Armed, fused: 0, counts: counts() });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// What a [`FuseNote`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuseKind {
    /// A program was keyed with the switch on (once a process).
    Armed,
    /// A position program's finished module was fused (again whenever a later one changes its
    /// count).
    Fused,
}

impl FuseKind {
    /// Its number in event 725's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            FuseKind::Armed => 0,
            FuseKind::Fused => 1,
        }
    }
}

/// The programs fused since the start (each by its latest translation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FuseCounts {
    pub armed: bool,
    pub programs: u64,
    /// `FMad`s made `Fma`.
    pub fused: u64,
    /// Translations fused (retries included).
    pub runs: u64,
}

/// One thing the form did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FuseNote {
    pub program: u64,
    pub kind: FuseKind,
    /// The translation's `FMad`s made `Fma` (0 for [`FuseKind::Armed`]).
    pub fused: u32,
    pub counts: FuseCounts,
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, u32>,
    runs: u64,
}

impl Survey {
    fn counts(&self) -> FuseCounts {
        FuseCounts {
            armed: ARMED.load(Relaxed),
            programs: self.seen.len() as u64,
            fused: self.seen.values().map(|&n| u64::from(n)).sum(),
            runs: self.runs,
        }
    }
}

static ARMED: AtomicBool = AtomicBool::new(false);
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);
static NOTE: OnceLock<fn(&FuseNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&FuseNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> FuseCounts {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(s) => s.counts(),
        None => FuseCounts { armed: ARMED.load(Relaxed), ..FuseCounts::default() },
    }
}

fn survey(program: u64, fused: u32) {
    let (changed, counts) = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        s.runs += 1;
        let changed = s.seen.insert(program, fused) != Some(fused);
        (changed, s.counts())
    };
    if changed {
        tell(&FuseNote { program, kind: FuseKind::Fused, fused, counts });
    }
}

fn tell(n: &FuseNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::amd_speed::test_host;
    use crate::emit::bitcode::{Attr, Bin, Term, V};
    use crate::emit::container::SigElement;

    const P: u64 = 0x3a08_7a87_f2a2_ad3c;

    #[test]
    fn the_switch_reads_all_a_list_or_off() {
        assert_eq!(parse(None), Sel::Off);
        for off in ["", " ", "0", "off", "OFF", "false", "no"] {
            assert_eq!(parse(Some(off)), Sel::Off, "{off:?}");
        }
        for all in ["1", "on", "true", "yes", "all"] {
            assert_eq!(parse(Some(all)), Sel::All, "{all}");
        }
        assert_eq!(parse(Some("da22b2adfd4f76d3, 3a087a87f2a2ad3c 3a087a87f2a2ad3c")), Sel::Programs(vec![P, 0xda22_b2ad_fd4f_76d3]));
        assert_eq!(parse(Some("3a087a87f2a2ad3c, zz")), Sel::Off, "one word it cannot read");
        assert_eq!(parse(Some("3a087a87f2a2ad3caa")), Sel::Off, "too long");
        assert_eq!(parse(Some("3a087a87f2a2")), Sel::Off, "a short hash");
        assert!(!Sel::All.takes(0), "outside a translation");
    }

    #[test]
    fn it_takes_programs_only_on_an_amd_host() {
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            assert!(takes_for(&sel, true, P));
            assert!(!takes_for(&sel, false, P), "another card (NVIDIA)");
        }
        assert!(!takes_for(&Sel::Off, true, P), "unset");
        assert!(!takes_for(&Sel::Programs(vec![P]), true, P ^ 1), "another program");
        for (amd, on) in [(false, false), (true, true)] {
            test_host(amd, || {
                test_sel(Sel::All, || assert_eq!((takes(P), armed()), (on, on), "amd {amd}"));
                test_sel(Sel::Off, || assert!(!takes(P) && !armed()));
            });
        }
    }

    #[test]
    fn only_a_program_that_writes_a_position_is_fused() {
        assert!(position_program(false, [0, POSITION]));
        assert!(!position_program(false, [0, 16]), "no position: compute, or a vertex program without one");
        assert!(!position_program(true, [POSITION, 16]), "a pixel program");
        assert!(!position_program(false, []), "compute");
    }

    #[test]
    fn the_key_moves_only_for_a_program_it_takes_on_an_amd_host() {
        let digest = |hash: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed(hash, &mut f);
            (fed, f.finish_for_tests())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        for (amd, sel) in [(false, Sel::Off), (false, Sel::All), (true, Sel::Off)] {
            test_host(amd, || {
                test_sel(sel.clone(), || assert_eq!(digest(P), (false, empty), "off: amd {amd}, {sel:?}"));
            });
        }
        test_host(true, || {
            test_sel(Sel::Programs(vec![P]), || {
                let (fed, d) = digest(P);
                assert!(fed && d != empty, "on: keyed");
                assert_eq!(digest(P), (true, d), "the same twice");
                assert_eq!(digest(P ^ 1), (false, empty), "another program");
            });
        });
    }

    // ---- the pass ----

    fn position() -> SigElement {
        SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: POSITION,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        }
    }

    /// A finished module with two `FMad`s (one feeding the other), a multiply and an add (an
    /// unfused `v_mac_f32`'s form) and a `dx.op.binary.f32` call (`FMax`, opcode 35: another op);
    /// a pixel program or not, with a position output or not. The shader and its two `FMad`s.
    fn shader(pixel: bool, with_position: bool) -> (Shader, [V; 2], V) {
        let mut s = Shader::new(pixel);
        if with_position {
            s.outputs.push(position());
        }
        let b = s.entry;
        let f32t = s.t.f32;
        let (x, y, z) = (s.m.f32(1.5f32.to_bits()), s.m.f32(3.0f32.to_bits()), s.m.f32(0.25f32.to_bits()));
        let one = s.op(b, "tertiary.f32", Attr::ReadNone, f32t, 46, &[x, y, z]);
        let two = s.op(b, "tertiary.f32", Attr::ReadNone, f32t, 46, &[one, y, x]);
        let m = s.m.bin(b, Bin::Mul, two, z);
        let add = s.m.bin(b, Bin::Add, m, x);
        let max = s.op(b, "binary.f32", Attr::ReadNone, f32t, 35, &[add, one]);
        s.m.terminate(b, Term::Ret);
        (s, [one, two], max)
    }

    fn opcode(s: &Shader, v: V, name: &str) -> Option<i64> {
        let V::Inst(i) = v else { return None };
        match &s.m.insts[i as usize].op {
            Op::Call(f, args) if s.m.funcs[*f as usize].name == name => s.m.int_value(args[0]),
            _ => None,
        }
    }

    /// The NVIDIA / off path: with the switch off, or set on another card, or for another program,
    /// or in a pixel or compute program, the module is byte for byte as before and nothing is
    /// counted. On an AMD host with the switch taking a position program, both `FMad`s are `Fma`
    /// (the operands as they were) and nothing else moves.
    #[test]
    fn the_off_path_leaves_the_module_byte_for_byte() {
        let run = |amd: bool, sel: Sel, hash: u64, pixel: bool, pos: bool| {
            let (mut s, fmads, max) = shader(pixel, pos);
            let before = s.m.write();
            test_host(amd, || {
                test_sel(sel, || {
                    let _h = crate::emit::by_hash::enter_hash(hash);
                    run_scoped(&mut s);
                })
            });
            let after = s.m.write();
            (before, after, s, fmads, max)
        };
        for (amd, sel, hash, pixel, pos) in [
            (false, Sel::All, P, false, true),
            (false, Sel::Programs(vec![P]), P, false, true),
            (true, Sel::Off, P, false, true),
            (true, Sel::Programs(vec![P]), P ^ 1, false, true),
            (true, Sel::All, P, true, true),
            (true, Sel::All, P, false, false),
        ] {
            let (before, after, ..) = run(amd, sel.clone(), hash, pixel, pos);
            assert_eq!(before, after, "off: amd {amd}, {sel:?}, {hash:x}, pixel {pixel}, position {pos}");
        }
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            let (before, after, s, fmads, max) = run(true, sel.clone(), P, false, true);
            assert_ne!(before, after, "{sel:?}");
            for v in fmads {
                assert_eq!(opcode(&s, v, "dx.op.tertiary.f32"), Some(FMA), "{sel:?}");
            }
            assert_eq!(opcode(&s, max, "dx.op.binary.f32"), Some(35), "another op: as it was");
        }
    }

    #[test]
    fn the_pass_counts_what_it_fused() {
        let (mut s, ..) = shader(false, true);
        assert_eq!(s.m.fma_fuse(), 2);
        assert_eq!(s.m.fma_fuse(), 0, "nothing left");
    }
}
