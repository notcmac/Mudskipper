//! The AMD speed plan's `translator-tune` lane, its translator part (`research/speed-plan/exec/lanes.md`
//! section 4, row 14; black-box codes 721-728, recorded by `cmac-gpu`'s
//! `amd_speed::translator_tune`, as this crate has no black box). Its switches through
//! [`super::switch`] or [`super::Switch`], on an AMD host only. In no translation's key
//! (`crate::amd_speed_sources`): what of it changes a translation keys that program's own rules
//! digest itself ([`feed`]), and only while its switch takes the program.
//!
//! # p02-g2: the 39f0 loop bound read through the first lane (`CMAC_AMD_39F0_HOIST_BOUND`)
//!
//! What it is for (`research/speed-plan/exec/gate-a2-39f0-root.md` section 3) [read in DXIL and
//! ISA, 2026-12-26]: in the big ray program 39f0e9aeb156a61c the bound of its late search loops
//! is a load of group-memory dword 1 at a constant address before the main loop (DXIL `%858`,
//! from the console's `ds_read2_b32 v[1:2], v1 offset1:1` at byte 0x978, its second dword).
//! A group-memory load returns into a VGPR and nothing marks it uniform, so the driver keeps it
//! in a VGPR across the whole main loop, spills it (one store) and reloads it from scratch at
//! every use, one of them inside the search loop: a scratch trip each step.
//!
//! The form: in that program only, on an AMD host only, that one dword's load is read through
//! `waveReadLaneFirst` where it is made. The driver may then hold it in an SGPR (or an SGPR's
//! spill lane, `v_readlane`) instead of a scratch slot. No general "hoist invariants" pass: the
//! reload is where it is because no VGPR is free (max live 254), so only the value's kind changes.
//!
//! Exact, the same value in every lane that runs the load:
//! - the address is a constant of the code (`v_mov_b32 v1, 0`, then `offset1:1`: dword 1; the
//!   DXIL's `getelementptr ... @lds, i32 0, i32 1`), so every lane that runs this load reads the
//!   same dword in the same instruction;
//! - the group is one wave (32 threads at wave32, `threads=32,1,1`), so no other wave writes
//!   group memory between the lanes' reads of one instruction;
//! - so the load gives one value `b` in every running lane, and `waveReadLaneFirst(b) = b` for
//!   any non-empty set of running lanes (code runs only with a lane running). The register
//!   written, its guard and every later use are as before; nothing else in the program changes
//!   but the shader's wave-ops flag, which a program with waves ops has already (39f0 has 464
//!   first-lane reads).
//!
//! Which load [`is_bound_site`] takes: the program's hash, the instruction's byte offset in its
//! code (0x978), its name (`ds_read2_b32`) and the dword of its result (1). The title's code
//! never changes, so the site never moves; anything else is lowered as before.
//!
//! What it does not prove: what amdxc makes of it. The gate is RGA on the offline translation
//! (Stage C pre-flight, `cmac translate --host amd-rdna3 --save` with the switch set): no scratch
//! load of the bound inside the search loops, total scratch ops not up (7,125), SGPR still at
//! most 106 with no new scratch. SGPRs are tight (102 of 106): the old UNIFORM_FIRST loss was
//! more first-lane reads and more scratch, so watch both.
//!
//! Keys: the hook in `lower.rs` (`ds`) is one call into [`bound`]; with the switch off, or on
//! another card, or for any other program, it returns the load as it was and no key moves.
//! A program the switch takes keys its own rules digest with [`TAG`], this file's code and the
//! site ([`feed`], from `by_hash::rules_digest_with_scoped`).
//!
//! Black box: the first key of the program with the switch on says it is armed, each lowering
//! that reads the bound through the first lane says so ([`set_note`], [`HoistNote`]); `cmac-gpu`'s
//! `amd_speed::translator_tune` logs "39f0 loop bound: ..." and records event 721.

use super::Switch;
use crate::emit::bitcode::{Attr, V};
use crate::emit::shader::{Shader, flags};
use crate::ir::Inst;

/// sc-gpu-07's counter (`CMAC_AMD_WAVE_SKIP_COUNT`), for `cmac-gpu`: its code is a child of the
/// clean-up for `Module`'s own fields (`emit/amd_speed/tt_wave_count.rs`).
pub mod wave_count {
    pub use crate::emit::bitcode::opt::tt_wave_count::{
        CELLS, Counted, DWORDS, ENTRY, MIN_CONE, PROGRAM, SITES, WAVE_COUNT, WaveCountNote, count_slot, keyed, lowerings,
        set_note, set_reserved, takes_for,
    };
}

/// p05-a5: native 16-bit fma in 59b1 (`CMAC_AMD_HALF_ALU_FMA`, a sub-switch of the native half
/// form; not today's bits, so off until the user's picture call). Its lowering is
/// `tt_half_fma_lower.rs`, a child of `lower.rs`.
#[path = "tt_half_fma.rs"]
pub mod half_fma;

/// Translator round 1, lane "fma" (2026-12-28): a position program's multiply-adds as one fused op
/// the driver cannot split (`CMAC_AMD_XR1_FMA_FUSE`; not today's bits where the driver split them,
/// so off until the user's picture call). The pass is `tt_fma_fuse.rs`, a child of `bitcode::opt`
/// for `Module`'s own fields.
pub mod fma_fuse {
    pub use crate::emit::bitcode::opt::tt_fma_fuse::{
        FuseCounts, FuseKind, FuseNote, SWITCH, Sel, armed, counts, parse, position_program, sel, set_note, takes, takes_for,
    };
}

/// Translator phase 3 follow-up (2026-12-28, `research/translator/phase3/reopt.md`): empty
/// forwarding blocks removed as LLVM's simplifycfg removes them (`CMAC_AMD_XR3_FORWARDERS`; a
/// CFG-only change, exact by construction; off by default). The pass is `tt_forwarders.rs`, a
/// child of `bitcode::opt` for `Module`'s own fields.
pub mod forwarders {
    pub use crate::emit::bitcode::opt::tt_forwarders::{
        FwdCounts, FwdKind, FwdNote, SWITCH, Sel, armed, counts, parse, sel, set_note, takes, takes_for,
    };
}
/// Translator phase 3, reopt (2026-12-28): the exact integer folds of LLVM's instcombine on the
/// finished module (`CMAC_AMD_XR3_COMBINE`; 64-bit address math in 32 bits, integer compare /
/// select folds). The pass is `tt_xr3_combine.rs`, a child of `bitcode::opt`.
pub mod xr3_combine {
    pub use crate::emit::bitcode::opt::tt_xr3_combine::{
        CombineCounts, CombineKind, CombineNote, Folds, SWITCH, Sel, armed, counts, parse, sel, set_note, takes, takes_for,
    };
}
/// Waste hunt #11 (2026-12-29, `research/wastehunt/list.md`): forwarding blocks that hold phis
/// (the one-latch form's latches) removed as LLVM's simplifycfg removes them
/// (`CMAC_AMD_XR3_60AA`; CFG only, exact by construction; off by default). The pass is
/// `tt_xr3_60aa.rs`, a child of `bitcode::opt`.
pub mod xr3_60aa {
    pub use crate::emit::bitcode::opt::tt_xr3_60aa::{
        SWITCH, X60Counts, X60Kind, X60Note, armed, counts, parse, sel, set_note, takes, takes_for,
    };
    pub use crate::emit::bitcode::opt::tt_forwarders::Sel;
}
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// p02-g2's switch: the 39f0 loop bound read through the first lane, on an AMD host only.
pub const HOIST_BOUND: &str = "CMAC_AMD_39F0_HOIST_BOUND";

static HOIST: Switch = Switch::new(HOIST_BOUND);

/// The program: the big ray program (`by_hash::hash`, the logs' name).
pub const BOUND_PROGRAM: u64 = 0x39f0_e9ae_b156_a61c;

/// The console instruction that loads the bound: its byte offset in the program's code.
pub const BOUND_AT: usize = 0x978;

/// Its name.
pub const BOUND_OP: &str = "ds_read2_b32";

/// The dword of its result that is the bound (`v2` of `v[1:2]`: group-memory dword 1).
pub const BOUND_DWORD: u32 = 1;

/// The rules digest's tag for the program while the switch takes it ("AMDHB" 1).
const TAG: u64 = 0x414d_4448_4200_0001;

#[cfg(test)]
thread_local! {
    /// A test's answer for "set" on this thread (else the environment's).
    static TEST_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The bounds read through the first lane on this thread.
    static TEST_WRAPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// For tests: runs `f` with the switch set (`asked`) or not, on this thread.
#[cfg(test)]
pub(crate) fn test_asked<R>(asked: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_ASKED.replace(Some(asked));
    let r = f();
    TEST_ASKED.set(was);
    r
}

fn asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = TEST_ASKED.get() {
        return asked;
    }
    HOIST.asked()
}

/// Whether the program `hash` has its bound read through the first lane, with the switch set
/// (`asked`) and the host AMD's (`amd`) or not. Pure.
pub const fn takes_for(asked: bool, amd: bool, hash: u64) -> bool {
    super::on_for(asked, amd) && hash == BOUND_PROGRAM
}

/// [`takes_for`] for this process: the switch as set, the host as said.
pub fn takes(hash: u64) -> bool {
    hash == BOUND_PROGRAM && takes_for(asked(), super::host_amd(), hash)
}

/// Whether a group-memory load's dword `dword` of instruction `name` at byte `at` of the
/// program's code is the bound's. Pure.
pub fn is_bound_site(name: &str, at: usize, dword: u32) -> bool {
    at == BOUND_AT && dword == BOUND_DWORD && name == BOUND_OP
}

/// The hook in `lower.rs` (`Lower::ds`, a `ds_read*` dword's load `x` in `block`, the `dword`-th
/// of `inst`'s result): `x` read through the first lane where [`takes`] and [`is_bound_site`]
/// say so, else `x` itself (and nothing is made).
pub(in crate::emit) fn bound(s: &mut Shader, block: usize, inst: &Inst, dword: u32, x: V) -> V {
    if !is_bound_site(inst.name(), inst.machine.offset, dword) {
        return x;
    }
    let program = crate::emit::by_hash::current_hash();
    if !takes(program) {
        return x;
    }
    s.flags |= flags::WAVE_OPS;
    let i32t = s.t.i32;
    let first = s.op(block, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[x]);
    #[cfg(test)]
    TEST_WRAPS.set(TEST_WRAPS.get() + 1);
    let wraps = WRAPS.fetch_add(1, Relaxed) + 1;
    tell(&HoistNote { program, kind: HoistKind::Wrapped, wraps, at: inst.machine.offset, dword });
    first
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag, this file's code
/// and the site, only while [`takes`] says so; nothing (the digest as it was) for every other
/// program, and for this one with the switch off or on another card.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("translator_tune.rs")).as_bytes()).as_bytes());
    f.usize(BOUND_AT);
    f.bytes(BOUND_OP.as_bytes());
    f.u32(BOUND_DWORD);
    if !ARMED.swap(true, Relaxed) {
        tell(&HoistNote { program: hash, kind: HoistKind::Armed, wraps: WRAPS.load(Relaxed), at: BOUND_AT, dword: BOUND_DWORD });
    }
    true
}

/// The case of the shared key test (`amd_speed::key_test`, the next plan's risk-5): 39f0.
#[cfg(test)]
pub(in crate::emit) fn key_case() -> super::key_test::Case {
    super::key_test::Case {
        switch: HOIST_BOUND,
        programs: &[BOUND_PROGRAM],
        feed,
        with: |amd, asked, f| super::test_host(amd, || test_asked(asked, || f())),
        source: include_str!("translator_tune.rs"),
    }
}

// ---- the black box (told to `cmac-gpu`) ----

/// What a [`HoistNote`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoistKind {
    /// The program was keyed with the switch on (once a process).
    Armed,
    /// A lowering of it read the bound through the first lane.
    Wrapped,
}

impl HoistKind {
    /// Its number in event 721's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            HoistKind::Armed => 0,
            HoistKind::Wrapped => 1,
        }
    }
}

/// One thing the form did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoistNote {
    /// The program's hash.
    pub program: u64,
    pub kind: HoistKind,
    /// Bounds read through the first lane in this process so far (lowerings, retries included).
    pub wraps: u64,
    /// The site: the instruction's byte offset and the dword.
    pub at: usize,
    pub dword: u32,
}

/// Whether the program was keyed with the switch on, and the bounds read through the first lane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoistCounts {
    pub armed: bool,
    pub wraps: u64,
}

static ARMED: AtomicBool = AtomicBool::new(false);
static WRAPS: AtomicU64 = AtomicU64::new(0);
static NOTE: OnceLock<fn(&HoistNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&HoistNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> HoistCounts {
    HoistCounts { armed: ARMED.load(Relaxed), wraps: WRAPS.load(Relaxed) }
}

fn tell(n: &HoistNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    #[test]
    fn the_bound_is_read_through_the_first_lane_only_asked_on_an_amd_host_in_39f0() {
        assert!(takes_for(true, true, BOUND_PROGRAM));
        assert!(!takes_for(false, true, BOUND_PROGRAM), "unset");
        assert!(!takes_for(true, false, BOUND_PROGRAM), "another card (NVIDIA)");
        assert!(!takes_for(false, false, BOUND_PROGRAM));
        assert!(!takes_for(true, true, BOUND_PROGRAM ^ 1), "another program");
        assert!(!takes_for(true, true, 0), "outside a translation");
        for (amd, asked, on) in [(false, false, false), (false, true, false), (true, false, false), (true, true, true)] {
            super::super::test_host(amd, || {
                test_asked(asked, || {
                    assert_eq!(takes(BOUND_PROGRAM), on, "amd {amd}, asked {asked}");
                    assert!(!takes(BOUND_PROGRAM ^ 1));
                })
            });
        }
    }

    #[test]
    fn only_the_second_dword_of_the_one_load_is_the_bound() {
        assert!(is_bound_site("ds_read2_b32", 0x978, 1));
        assert!(!is_bound_site("ds_read2_b32", 0x978, 0), "dword 0 is another value (%856)");
        assert!(!is_bound_site("ds_read2_b32", 0x97c, 1));
        assert!(!is_bound_site("ds_read_b64", 0x978, 1));
        assert!(!is_bound_site("ds_read_b32", 0x978, 1));
    }

    /// (2026-12-27, the next plan's risk-5: the shared key test, `amd_speed::key_test`.)
    #[test]
    fn the_key_moves_only_for_39f0_with_the_switch_on_an_amd_host() {
        super::super::key_test::check(&key_case());
    }

    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_NOP: u32 = 0xBF80_0000;

    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    /// A wave32 compute program of one wave with 128 dwords of group memory that loads dwords 0
    /// and 1 with `ds_read2_b32 v[1:2], v1 offset1:1` at byte `at` (`v1 = 0`, as 39f0 at 0x978)
    /// and stores both, lowered as the program `hash` (`lower::lower`, every pass off). Its DXIL
    /// and the bounds read through the first lane.
    fn bound_load(hash: u64, at: usize) -> (Vec<u8>, u32) {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.push(vop1(0x001, 1, 128)); // v_mov_b32 v1, 0
        while words.len() * 4 < at {
            words.push(S_NOP);
        }
        assert_eq!(words.len() * 4, at);
        words.extend_from_slice(&[0xD8DC_0100, 0x0100_0001]); // ds_read2_b32 v[1:2], v1 offset1:1
        words.extend_from_slice(&buffer_store_dword(1, 8, 0));
        words.extend_from_slice(&buffer_store_dword(2, 8, 4));
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            // 5 user SGPRs; LDS_SIZE 1: 512 bytes (128 dwords, as 39f0)
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let was = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(true));
        let before = TEST_WRAPS.replace(0);
        let lowered = {
            let _hash = crate::emit::by_hash::enter_hash(hash);
            crate::emit::with_shader_opt(0, || {
                crate::emit::lower::lower(&crate::emit::lower::Parts {
                    native: &native,
                    p: &p,
                    st: &st,
                    io: &stage_io,
                    res: &res,
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    prims: Vec::new(),
                    mesh_stride: 0,
                })
            })
        };
        let wraps = TEST_WRAPS.replace(before);
        crate::emit::lower::TEST_HOST_WAVE32.set(was);
        (lowered.expect("lower").dxil, wraps)
    }

    /// The NVIDIA / off path: with the switch unset, or set on another card, or for another
    /// program or another site, the DXIL is byte for byte the stock one and nothing is read
    /// through the first lane. On an AMD host with the switch set, 39f0's site is read through
    /// the first lane once, and the DXIL differs.
    ///
    /// Needs the registry's `lower.rs` hook (`research/speed-plan/exec/hooks/translator-tune.md`,
    /// p02-g2); until it is in, the lowering never calls [`bound`].
    #[test]
    fn the_off_path_lowers_byte_for_byte_as_before() {
        let stock = super::super::test_host(false, || test_asked(false, || bound_load(BOUND_PROGRAM, BOUND_AT)));
        assert_eq!(stock.1, 0);
        for (amd, asked) in [(false, true), (true, false)] {
            let off = super::super::test_host(amd, || test_asked(asked, || bound_load(BOUND_PROGRAM, BOUND_AT)));
            assert_eq!(off, stock, "off: amd {amd}, asked {asked}");
        }
        let on = |hash, at| super::super::test_host(true, || test_asked(true, || bound_load(hash, at)));
        let other_program = super::super::test_host(false, || test_asked(false, || bound_load(BOUND_PROGRAM ^ 1, BOUND_AT)));
        assert_eq!(on(BOUND_PROGRAM ^ 1, BOUND_AT), other_program, "another program: as before");
        let other_site = super::super::test_host(false, || test_asked(false, || bound_load(BOUND_PROGRAM, BOUND_AT + 4)));
        assert_eq!(on(BOUND_PROGRAM, BOUND_AT + 4), other_site, "another site: as before");
        let (dxil, wraps) = on(BOUND_PROGRAM, BOUND_AT);
        assert_eq!(wraps, 1, "the one dword read through the first lane");
        assert_ne!(dxil, stock.0);
    }
}
