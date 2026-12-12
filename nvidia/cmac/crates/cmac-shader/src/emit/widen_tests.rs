//! The wave-wide retry ([`super::widen`]) of SCC of a mask operation joined with a scalar test
//! behind a per-lane skip (`lower.rs`: "SCC of a mask operation ... joined with a scalar
//! test"), in thread groups of one console wave and of several, with and without a group
//! barrier in the skipped region.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, its tests unchanged but that the
//! host's widest wave is set (64 lanes, which vodka's tests take from an unset host) rather than
//! left to whatever the thread holds, and that `CMAC_WIDEN_SEEDED` is named
//! ([`super::widen_seeded_on`], ours; vodka has no switch): on for vodka's tests, off for ours
//! of the form before the port (2026-12-10).

use super::{HostShader, ShaderError};
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
use crate::{io, ir, resource, structure};

const S_ENDPGM: u32 = 0xBF81_0000;
const S_BARRIER: u32 = 0xBF8A_0000;
const VCC_LO: u32 = 106;
const EXEC_LO: u32 = 126;

/// SOP1 `s_mov_b32 sdst, src0`.
const fn s_mov_b32(sdst: u32, src0: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | 0x03 << 8 | src0
}

/// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0`.
const fn s_load_dwordx4(dst: u32, base: u32) -> [u32; 2] {
    [0x3D << 26 | 0x02 << 18 | dst << 6 | (base >> 1), 125 << 25]
}

/// The per-lane skip around a mask operation whose SCC ("some lane is left") is read after the
/// join, as the compiler writes it: `v_cmp_eq_u32 vcc, 0, v0` (lane 0), `s_and_saveexec` into
/// `s[20..]` (its SCC, no lane, is what the skip brings), `s_cbranch_execz` over the region,
/// in the region `s_and` of VCC and EXEC into `s[22..]` (its SCC: some lane), then
/// `s_cselect_b32 s23, 1, 0` after the join, EXEC restored, and `v0 = s23`. `barrier`: an
/// `s_barrier` in the region after the `s_and`.
fn scc_after_skip(wave64: bool, barrier: bool) -> Vec<u32> {
    let (saveexec, and, or) = if wave64 { (0x24, 0x0F, 0x11) } else { (0x3C, 0x0E, 0x10) };
    let mut body = vec![
        // v_cmp_eq_u32 vcc, 0, v0
        0x7C00_0000 | 0xC2 << 17 | 128,
        // s_and_saveexec s20, vcc
        0xBE80_0000 | 20 << 16 | saveexec << 8 | VCC_LO,
        // s_cbranch_execz over the region
        0xBF80_0000 | 8 << 16 | (1 + u32::from(barrier)),
        // s_and s22, vcc, exec
        0x8000_0000 | and << 23 | 22 << 16 | EXEC_LO << 8 | VCC_LO,
    ];
    if barrier {
        body.push(S_BARRIER);
    }
    body.extend([
        // s_cselect_b32 s23, 1, 0
        0x8000_0000 | 0x0A << 23 | 23 << 16 | 128 << 8 | 129,
        // s_or exec, exec, s20
        0x8000_0000 | or << 23 | EXEC_LO << 16 | 20 << 8 | EXEC_LO,
        // v_mov_b32 v0, s23
        0x7E00_0000 | 0x001 << 9 | 23,
    ]);
    body
}

/// A console compute program in a group of `threads` (a wave64 one with `wave64`) with a raw
/// buffer view in its table (`s4`, `s0..s3` root constants): `s[8:11]` holds the view, then
/// `body` runs and every lane stores `v0` at byte 0. Translated as [`super::emit`] does, its
/// retries included, on a host of 64-lane waves, with `CMAC_WIDEN_SEEDED` as `seeded`.
fn emitted_with(body: &[u32], threads: u32, wave64: bool, seeded: bool) -> Result<HostShader, ShaderError> {
    let mut words = vec![s_mov_b32(5, 0x80)];
    words.extend_from_slice(&s_load_dwordx4(8, 4));
    words.extend_from_slice(body);
    // buffer_store_dword v0, off, s[8:11], 0
    words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16]);
    words.push(S_ENDPGM);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64,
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
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [threads, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
    // (ours: the host and the switch set for this thread, and put back after)
    let was_wave32 = super::lower::TEST_HOST_WAVE32.replace(Some(false));
    let was_seeded = super::TEST_WIDEN_SEEDED.replace(Some(seeded));
    let shader = super::emit(&c, &native, &p, &st, &io, &res);
    super::TEST_WIDEN_SEEDED.set(was_seeded);
    super::lower::TEST_HOST_WAVE32.set(was_wave32);
    let shader = shader?;
    if let Ok(mut v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
        let mut copy = shader.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
    Ok(shader)
}

/// [`emitted_with`] with `CMAC_WIDEN_SEEDED` on, its default (vodka's form).
fn emitted(body: &[u32], threads: u32, wave64: bool) -> Result<HostShader, ShaderError> {
    emitted_with(body, threads, wave64, true)
}

/// The test program is the case the retry is for: SCC of a mask operation
/// ([`structure::Structured::scc_some`]) joined behind the per-lane skip.
#[test]
fn the_test_program_joins_an_scc_of_a_mask_operation() {
    let body = scc_after_skip(false, false);
    let p = {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(&body);
        words.push(S_ENDPGM);
        words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()
    };
    let p = ir::build(&p, false, 8).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    assert!(!st.scc_some.is_empty(), "no SCC of a mask operation in the test program");
}

/// In a group of one console wave the retry takes the skip wave-wide and the program
/// translates, a barrier in the region or not (the whole group is the wave, which enters or
/// does not).
#[test]
fn an_scc_join_in_a_group_of_one_wave_is_taken_wave_wide() {
    for (threads, wave64) in [(32, false), (64, true)] {
        for barrier in [false, true] {
            let r = emitted(&scc_after_skip(wave64, barrier), threads, wave64);
            assert!(r.is_ok(), "{threads} threads, wave64 {wave64}, barrier {barrier}: {:?}", r.err());
        }
    }
}

/// In a group of several console waves without a barrier in the region each wave takes the
/// skip on its own, as on the console: still taken wave-wide, as before.
#[test]
fn an_scc_join_in_a_group_of_several_waves_without_a_barrier_is_taken_wave_wide() {
    for (threads, wave64) in [(128, false), (128, true)] {
        let r = emitted(&scc_after_skip(wave64, false), threads, wave64);
        assert!(r.is_ok(), "{threads} threads, wave64 {wave64}: {:?}", r.err());
    }
}

/// A barrier after the join, outside the region, in a group of several console waves: every
/// wave reaches it whichever way it went, so the skip is still taken wave-wide.
#[test]
fn an_scc_join_before_a_group_barrier_in_several_waves_is_taken_wave_wide() {
    for (threads, wave64) in [(128, false), (128, true)] {
        let mut body = scc_after_skip(wave64, false);
        body.push(S_BARRIER);
        let r = emitted(&body, threads, wave64);
        assert!(r.is_ok(), "{threads} threads, wave64 {wave64}: {:?}", r.err());
    }
}

/// With an `s_barrier` in the region, in a group of several console waves: a wave with no lane
/// in the region would not reach the barrier the others wait at. Not taken wave-wide; the
/// per-lane form cannot read the SCC either, so the program is refused, not translated into a
/// group barrier only some waves reach.
#[test]
fn an_scc_join_around_a_group_barrier_in_several_waves_is_refused_not_widened() {
    for (threads, wave64) in [(64, false), (128, false), (128, true)] {
        let r = emitted(&scc_after_skip(wave64, true), threads, wave64);
        match r {
            Err(ShaderError::Unsupported { .. }) => {}
            other => panic!("{threads} threads, wave64 {wave64}: {:?}", other.map(|_| "translated")),
        }
    }
}

/// Ours (2026-12-10): the retry starts from the per-lane attempt, so the skip is taken
/// wave-wide in one widened pass; with `CMAC_WIDEN_SEEDED` off as well (this tree's retry
/// already started from the branches named, upstream LarpCity #1769).
#[test]
fn the_retry_takes_the_named_skip_wide_in_one_pass() {
    for seeded in [true, false] {
        super::WIDEN_PASSES.set(0);
        super::WIDENED.set(0);
        let r = emitted_with(&scc_after_skip(false, false), 32, false, seeded);
        assert!(r.is_ok(), "seeded {seeded}: {:?}", r.err());
        assert_eq!(super::WIDENED.get(), 1, "seeded {seeded}");
        assert_eq!(super::WIDEN_PASSES.get(), 1, "seeded {seeded}");
    }
}

/// Ours (2026-12-10): with `CMAC_WIDEN_SEEDED` off the retry is the one before the port; with it
/// on vodka's refusal above holds. Changed 2026-12-11 (round 5 upstream sync): LarpCity
/// (larpcity/larp, GPL-3.0-or-later) #5980 (5abd782a, by ExzoTikStyle) refuses the same widening
/// in its own retry, so with the switch off the barrier in several waves is asked about too and
/// the program is refused either way (before, the switch off took it wave-wide around a barrier
/// only some waves reach).
#[test]
fn without_the_switch_the_barrier_in_several_waves_is_asked_about_too() {
    for (threads, wave64) in [(64, false), (128, false), (128, true)] {
        let body = scc_after_skip(wave64, true);
        for seeded in [false, true] {
            let r = emitted_with(&body, threads, wave64, seeded);
            assert!(
                matches!(r, Err(ShaderError::Unsupported { .. })),
                "{threads} threads, wave64 {wave64}, seeded {seeded}"
            );
        }
    }
}

/// Ours (2026-12-10): `CMAC_WIDEN_SEEDED` is on unless `0` or `off`.
#[test]
fn the_switch_is_on_unless_0_or_off() {
    for (v, on) in [
        (None, true),
        (Some("1"), true),
        (Some("on"), true),
        (Some(""), true),
        (Some("0"), false),
        (Some(" off "), false),
        (Some("OFF"), false),
    ] {
        assert_eq!(super::widen_seeded_from(v), on, "{v:?}");
    }
}
