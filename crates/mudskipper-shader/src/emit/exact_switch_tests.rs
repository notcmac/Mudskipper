//! The exact translation switches of 2026-12-09 (`MUD_JOIN_EDGES`, `MUD_LOOP_EXIT`,
//! `MUD_FIRSTLANE_UNIFORM`; `lower.rs`): console wave32 compute programs from raw GFX10
//! words, lowered with each switch off and on, validated by `dxil.dll` when present and run
//! on the host GPU. Each run is checked against the console's semantics lane by lane, so
//! the forms give the same results; the census says what each switch changed.

use super::census::{self, Census, KINDS};
use super::host::{Dispatch, Host, Root, View};
use super::{HostShader, lower, validator};
use crate::fold::{Asm, Src, int, sgpr, vgpr};
use crate::gfx10::{self, Encoding};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

const S_ENDPGM: u32 = 0xBF81_0000;
const VCC_LO: u8 = 106;
const EXEC_LO: u8 = 126;
/// The lanes of the group: one console wave of 32.
const LANES: usize = 32;

fn op(e: Encoding, name: &str) -> u32 {
    u32::from(gfx10::opcode(e, name).unwrap_or_else(|| panic!("no opcode {name}")))
}

/// Console code being written, with labels for branches.
#[derive(Default)]
struct Code {
    a: Asm,
    labels: std::collections::HashMap<&'static str, usize>,
    jumps: Vec<(usize, &'static str)>,
}

impl Code {
    fn vop2(&mut self, name: &str, d: u8, s0: Src, s1: u8) {
        let (c, lit) = match s0 {
            Src::Code(c) => (u32::from(c), None),
            Src::Lit(l) => (255, Some(l)),
        };
        self.a.words.push(op(Encoding::Vop2, name) << 25 | u32::from(d) << 17 | u32::from(s1) << 9 | c);
        self.a.words.extend(lit);
    }

    fn vopc(&mut self, name: &str, s0: Src, s1: u8) {
        let Src::Code(c) = s0 else { panic!("literal") };
        self.a.words.push(0b011_1110 << 25 | op(Encoding::Vopc, name) << 17 | u32::from(s1) << 9 | u32::from(c));
    }

    /// `buffer_store_dword v<data>, v<addr>, s[8:11], 0 offen offset:<offset>`
    fn store(&mut self, data: u8, addr: u8, offset: u32) {
        self.a.words.push(0x38 << 26 | op(Encoding::Mubuf, "buffer_store_dword") << 18 | 1 << 12 | offset);
        self.a.words.push(0x80 << 24 | 2 << 16 | u32::from(data) << 8 | u32::from(addr));
    }

    fn label(&mut self, name: &'static str) {
        self.labels.insert(name, self.a.words.len());
    }

    fn branch(&mut self, name: &str, to: &'static str) {
        self.jumps.push((self.a.words.len(), to));
        self.a.sopp(name, 0);
    }

    fn words(mut self) -> Vec<u32> {
        for (at, to) in self.jumps {
            let d = self.labels[to] as i64 - at as i64 - 1;
            self.a.words[at] |= u32::from(d as i16 as u16);
        }
        self.a.words
    }
}

/// A wave32 compute program of one wave (thread index in v0) with 4 root constants in
/// s0..s3 and a raw UAV's descriptor in s[8:11], then `body`.
fn native(body: &[u32]) -> NativeProgram {
    let mut words = vec![
        0xBE85_0380, // s_mov_b32 s5, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6 | 2,
        125 << 25, // s_load_dwordx4 s[8:11], s[4:5], 0
    ];
    words.extend_from_slice(body);
    words.push(S_ENDPGM);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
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
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [LANES as u32, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The switches a lowering runs with: join edges, loop exit, uniform first lane.
#[derive(Clone, Copy, Debug)]
struct Switches(bool, bool, bool);

/// `native` lowered for a host of 32-lane waves with `on`, validated, and its census.
fn lowered(native: &NativeProgram, on: Switches) -> (HostShader, Census) {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resources");
    let io = io::raise(&p, native).expect("io");
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    lower::TEST_JOIN_EDGES.set(Some(on.0));
    lower::TEST_LOOP_EXIT.set(Some(on.1));
    lower::TEST_FIRSTLANE_UNIFORM.set(Some(on.2));
    let result = census::counting(|| {
        lower::lower(&lower::Parts {
            native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
    });
    lower::TEST_JOIN_EDGES.set(None);
    lower::TEST_LOOP_EXIT.set(None);
    lower::TEST_FIRSTLANE_UNIFORM.set(None);
    lower::TEST_HOST_WAVE.set(was);
    let result = result.unwrap_or_else(|e| panic!("lower with {on:?}: {e:?}"));
    let shader = HostShader {
        stage: HwStage::Cs,
        dxil: result.dxil,
        user_data: result.user_data,
        samplers: result.samplers,
        static_samplers: Vec::new(),
        root_cbvs: result.root_cbvs,
        root_srvs: result.root_srvs,
        root_uavs: result.root_uavs,
        root_indexed_views: res.root_indexed_views,
    };
    match validator::Validator::load(validator::Validator::default_path().as_deref()) {
        Ok(mut v) => {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).unwrap_or_else(|e| panic!("DXIL validation with {on:?}: {e}"));
        }
        Err(e) => eprintln!("DXIL validator unavailable: {e}"),
    }
    let c = census::take(&shader.dxil).expect("census");
    (shader, c)
}

fn count(c: &Census, kind: &str) -> u32 {
    c.counts[KINDS.iter().position(|k| *k == kind).expect("kind")]
}

/// The UAV (`dwords` dwords) after `shader` ran one group with root constants
/// `constants`; none without a device that takes it.
fn run(shader: &HostShader, constants: &[u32], dwords: u32) -> Option<Vec<u32>> {
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(host) = Host::new(false) else {
        eprintln!("no SM 6.6 hardware device; not run");
        return None;
    };
    let (root, pso) = match host.compute_pipeline(shader) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("the hardware device does not take this program: {e}; not run");
            return None;
        }
    };
    let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
    for u in &shader.user_data {
        if u.root == RootType::Constants {
            ud[u.index as usize] = constants.get(u.dword as usize).copied().unwrap_or(0);
        }
    }
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(ud))],
                views: &[View::RawUav(dwords)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .unwrap_or_else(|e| panic!("dispatch failed: {e}"));
    Some(out[0].clone())
}

/// Compares lane `t`'s `k` dwords of `out` (lane-major) with `want`.
fn check(out: &[u32], k: usize, want: impl Fn(usize, usize) -> u32, what: &[&str], on: Switches, constants: &[u32]) {
    for t in 0..LANES {
        for j in 0..k {
            let (got, w) = (out[t * k + j], want(t, j));
            assert_eq!(got, w, "lane {t} {} with {on:?}, constants {constants:?}", what[j]);
        }
    }
}

/// Every combination of the three switches.
fn every() -> impl Iterator<Item = Switches> {
    (0..8u8).map(|k| Switches(k & 1 != 0, k & 2 != 0, k & 4 != 0))
}

/// Loops whose back edge is a latch of its own (`s_cbranch_* out; ...; s_branch top`): one
/// whose lanes leave at their own counts through `s_cbranch_execz`, one of the whole wave
/// on a scalar count (`s_cbranch_scc1`), and a do-while that comes back through
/// `s_cbranch_execnz`. With `MUD_LOOP_EXIT` no loop returns from inside; with
/// `MUD_JOIN_EDGES` empty edge blocks go; the results are the same in every form.
#[test]
fn loops_of_every_form_count_the_same_with_the_switches() {
    let mut c = Code::default();
    c.vop2("v_and_b32", 1, int(7), 0);
    c.vop2("v_lshrrev_b32", 2, int(4), 0);
    c.vop2("v_mul_u32_u24", 2, sgpr(0), 2);
    c.vop2("v_add_nc_u32", 1, vgpr(1), 2); // limit = (t & 7) + s0 (t >> 4)
    c.a.vop1("v_mov_b32", 3, int(0));
    c.a.vop1("v_mov_b32", 4, int(0));
    c.a.sop1("s_mov_b32", 12, sgpr(EXEC_LO));
    c.label("top");
    c.vopc("v_cmp_lt_u32", vgpr(3), 1); // i < limit
    c.a.sop2("s_and_b32", EXEC_LO, sgpr(EXEC_LO), sgpr(VCC_LO));
    c.branch("s_cbranch_execz", "out");
    c.vop2("v_add_nc_u32", 4, vgpr(4), 3);
    c.vop2("v_add_nc_u32", 3, int(1), 3);
    c.branch("s_branch", "top");
    c.label("out");
    c.a.sop1("s_mov_b32", EXEC_LO, sgpr(12));
    // the wave's own loop: s14 = 0 + 1 + ... + (s1 - 1)
    c.a.sop1("s_mov_b32", 13, int(0));
    c.a.sop1("s_mov_b32", 14, int(0));
    c.label("stop");
    c.a.sopc("s_cmp_ge_u32", sgpr(13), sgpr(1));
    c.branch("s_cbranch_scc1", "sout");
    c.a.sop2("s_add_u32", 14, sgpr(14), sgpr(13));
    c.a.sop2("s_add_u32", 13, sgpr(13), int(1));
    c.branch("s_branch", "stop");
    c.label("sout");
    c.a.vop1("v_mov_b32", 6, int(0));
    c.a.vop1("v_mov_b32", 7, int(1));
    c.label("again");
    c.vop2("v_lshlrev_b32", 7, int(1), 7);
    c.vop2("v_add_nc_u32", 6, int(1), 6);
    c.vopc("v_cmp_ge_u32", vgpr(6), 1); // count >= limit
    c.a.sop2("s_andn2_b32", EXEC_LO, sgpr(EXEC_LO), sgpr(VCC_LO));
    c.branch("s_cbranch_execnz", "again");
    c.a.sop1("s_mov_b32", EXEC_LO, sgpr(12));
    // a loop of the wave with two exits to one join (its count, and a break on the sum):
    // s21 = the sum of 0, 1, ... while i < s1, up to the first at or past s3
    c.a.sop1("s_mov_b32", 20, int(0));
    c.a.sop1("s_mov_b32", 21, int(0));
    c.label("loop2");
    c.a.sopc("s_cmp_ge_u32", sgpr(20), sgpr(1));
    c.branch("s_cbranch_scc1", "out2");
    c.a.sop2("s_add_u32", 21, sgpr(21), sgpr(20));
    c.a.sopc("s_cmp_ge_u32", sgpr(21), sgpr(3));
    c.branch("s_cbranch_scc1", "out2");
    c.a.sop2("s_add_u32", 20, sgpr(20), int(1));
    c.branch("s_branch", "loop2");
    c.label("out2");
    c.a.vop1("v_mov_b32", 8, sgpr(14));
    c.a.vop1("v_mov_b32", 9, sgpr(21));
    c.vop2("v_lshlrev_b32", 5, int(5), 0);
    c.store(3, 5, 0);
    c.store(4, 5, 4);
    c.store(6, 5, 8);
    c.store(7, 5, 12);
    c.store(8, 5, 16);
    c.store(9, 5, 20);
    let program = native(&c.words());
    let (_, plain) = lowered(&program, Switches(false, false, false));
    assert!(count(&plain, "loop_return") >= 3, "the three latch loops return inside: {plain:?}");
    for on in every() {
        let (shader, census) = lowered(&program, on);
        if on.1 {
            assert_eq!(count(&census, "loop_return"), 0, "with {on:?}");
        } else {
            assert_eq!(count(&census, "loop_return"), count(&plain, "loop_return"), "with {on:?}");
        }
        assert_eq!(count(&census, "loop_counter"), count(&plain, "loop_counter"), "with {on:?}");
        if on.0 {
            assert!(count(&census, "blocks") < count(&plain, "blocks"), "with {on:?}: {census:?}");
        }
        for s in [[3u32, 5, 0, 4], [0, 0, 0, 0], [9, 1, 0, 100], [1, 17, 0, 50], [2, 9, 0, 1000]] {
            let Some(out) = run(&shader, &s, (LANES * 8) as u32) else { return };
            let broken = {
                let (mut i, mut sum) = (0u32, 0u32);
                while i < s[1] {
                    sum += i;
                    if sum >= s[3] {
                        break;
                    }
                    i += 1;
                }
                sum
            };
            check(
                &out,
                8,
                |t, j| {
                    let limit = (t as u32 & 7) + s[0] * (t as u32 >> 4);
                    let n = limit.max(1);
                    match j {
                        0 => limit,
                        1 => (0..limit).sum(),
                        2 => n,
                        3 => 1u32.wrapping_shl(n),
                        4 => (0..s[1]).sum(),
                        5 => broken,
                        _ => 0,
                    }
                },
                &["count", "sum", "do-while count", "do-while bits", "the wave's sum", "the sum with a break", "", ""],
                on,
                &s,
            );
        }
    }
}

/// A first-lane read of a partial EXEC (`s_and_saveexec` without a branch: a lane guard),
/// none of whose lanes may be in EXEC (then the console reads lane 0). With
/// `MUD_FIRSTLANE_UNIFORM` its lane read is at one index for the wave; the results are the
/// same.
#[test]
fn a_guarded_first_lane_read_gives_the_same_with_a_uniform_index() {
    let mut c = Code::default();
    c.vop2("v_mul_u32_u24", 1, int(7), 0);
    c.vop2("v_add_nc_u32", 1, int(1), 1); // v1 = 7 t + 1
    c.vopc("v_cmp_le_u32", sgpr(2), 0); // s2 <= t
    c.a.sop1("s_and_saveexec_b32", 16, sgpr(VCC_LO));
    c.a.vop1("v_readfirstlane_b32", 18, vgpr(1));
    c.a.sop1("s_mov_b32", EXEC_LO, sgpr(16));
    c.a.vop1("v_mov_b32", 6, sgpr(18));
    c.vop2("v_lshlrev_b32", 5, int(2), 0);
    c.store(6, 5, 0);
    let program = native(&c.words());
    let (_, plain) = lowered(&program, Switches(false, false, false));
    assert_eq!(count(&plain, "wave_read_lane_varying"), 1, "{plain:?}");
    for on in every() {
        let (shader, census) = lowered(&program, on);
        let varying = if on.2 { 0 } else { 1 };
        assert_eq!(count(&census, "wave_read_lane_varying"), varying, "with {on:?}");
        for s2 in [0u32, 5, 31, 32, 40] {
            let s = [0, 0, s2, 0];
            let Some(out) = run(&shader, &s, LANES as u32) else { return };
            let want = if s2 < LANES as u32 { 7 * s2 + 1 } else { 1 };
            check(&out, 1, |_, _| want, &["first lane"], on, &s);
        }
    }
}

// ---- title memory by address (`MUD_MEMORY_PAGES`, `MUD_MEMORY_UNIFORM`) ----

/// `global_*` (GLOBAL segment, no SGPR base, offset 0): `vdst`, the address pair from
/// `addr`, `data`.
fn global(c: &mut Code, name: &str, vdst: u8, addr: u8, data: u8) {
    c.a.words.push(0x37 << 26 | op(Encoding::Global, name) << 18 | 2 << 14);
    c.a.words.push(u32::from(addr) | u32::from(data) << 8 | u32::from(gfx10::NULL) << 16 | u32::from(vdst) << 24);
}

/// Dwords of each copy of title memory in the test: two 64 KiB pages.
const COPY_DWORDS: usize = 2 << 14;

/// The test's directory of title memory (`SLOT_MEMORY`), page by page: (copy, its start).
/// Page 1 is in copy 1, page 2 in copy 2, page 3 in copy 1 after page 1, page 4 in copy 2
/// after page 2.
fn directory() -> Vec<u32> {
    let mut d = vec![0u32; 2 * 8192];
    for (page, copy, start) in [(1, 1, 0), (2, 2, 0), (3, 1, 0x1_0000), (4, 2, 0x1_0000)] {
        d[2 * page] = copy;
        d[2 * page + 1] = start;
    }
    d
}

/// The first contents of copy `n` (1 or 2).
fn copy_data(n: u32) -> Vec<u32> {
    (0..COPY_DWORDS as u32).map(|i| n << 28 | i).collect()
}

/// `shader` run once with root constants `constants`, the directory and two copies:
/// the output UAV (8 dwords a lane), the copies and the fault notes after it ran.
fn run_memory(shader: &HostShader, constants: &[u32]) -> Option<(Vec<u32>, [Vec<u32>; 2], Vec<u32>)> {
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(host) = Host::new(false) else {
        eprintln!("no SM 6.6 hardware device; not run");
        return None;
    };
    let (root, pso) = match host.compute_pipeline(shader) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("the hardware device does not take this program: {e}; not run");
            return None;
        }
    };
    let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
    for u in &shader.user_data {
        match u.root {
            RootType::Constants => ud[u.index as usize] = constants.get(u.dword as usize).copied().unwrap_or(0),
            // the copies' views from heap slot 1 on (slot 1 itself: no copy)
            RootType::Other(super::USER_MEMORY_BASE) => ud[u.index as usize] = 1,
            _ => {}
        }
    }
    // the root views after the root constants, by register and kind (as `Host` declares them)
    let mut views: Vec<(u8, u8)> = shader.root_cbvs.iter().map(|&r| (r, 0)).collect();
    views.extend(shader.root_srvs.iter().map(|&r| (r, 1)));
    views.extend(shader.root_uavs.iter().map(|&r| (r, 2)));
    views.sort_unstable();
    views.dedup();
    let mut roots = vec![(0, Root::Constants(ud))];
    for (k, &(slot, _)) in views.iter().enumerate() {
        let param = k as u32 + 1;
        if slot == super::SLOT_MEMORY {
            roots.push((param, Root::View { srv: true, data: directory() }));
        } else if slot == super::SLOT_FAULTS {
            roots.push((param, Root::Uav(super::MEMORY_FAULTS)));
        } else {
            panic!("an unexpected root view {slot}");
        }
    }
    let (one, two) = (copy_data(1), copy_data(2));
    let raw = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots,
                views: &[
                    View::RawUav((LANES * 8) as u32),
                    View::RawUav(16),
                    View::TypedUav { data: &one, format: raw, bytes: 4 },
                    View::TypedUav { data: &two, format: raw, bytes: 4 },
                ],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .unwrap_or_else(|e| panic!("dispatch failed: {e}"));
    // (the root UAV, the notes, after the heap's views)
    Some((out[0].clone(), [out[2].clone(), out[3].clone()], out[4].clone()))
}

/// `native` lowered with the memory switches `pages`, `uniform` and `once`
/// (`MUD_FAULT_NOTES_ONCE`; the others as they default), validated, and its census.
fn lowered_memory(native: &NativeProgram, pages: bool, uniform: bool, once: bool) -> (HostShader, Census) {
    lower::TEST_MEMORY_PAGES.set(Some(pages));
    lower::TEST_MEMORY_UNIFORM.set(Some(uniform));
    lower::TEST_FAULT_NOTES_ONCE.set(Some(once));
    let r = lowered(native, Switches(true, true, true));
    lower::TEST_MEMORY_PAGES.set(None);
    lower::TEST_MEMORY_UNIFORM.set(None);
    lower::TEST_FAULT_NOTES_ONCE.set(None);
    r
}

/// Title memory read and written by address through the host's directory: three fields of a
/// record (`node`, `node | 4`, `node | 8`) and their sum stored at `node | 12`, lanes 0-15 in
/// page `s0`, 16-31 in page `s1`: one copy for the wave, two copies, and one copy through
/// two pages, and pages without a copy (zeros read, stores dropped, the pages noted for the
/// host). With `MUD_MEMORY_PAGES` the fields share one lookup; with `MUD_MEMORY_UNIFORM` a
/// wave whose lanes agree reads through one handle; with `MUD_FAULT_NOTES_ONCE` the block's
/// notes are written behind one branch. The results, the stores and the notes are the same
/// in every form.
#[test]
fn title_memory_reads_and_writes_the_same_with_the_memory_switches() {
    let mut c = Code::default();
    c.vop2("v_lshlrev_b32", 1, int(4), 0); // v1 = 16 t
    c.vopc("v_cmp_gt_u32", int(16), 0); // vcc = t < 16
    c.a.vop1("v_mov_b32", 3, sgpr(0));
    c.vop2("v_cndmask_b32", 2, sgpr(1), 3); // v2 = t < 16 ? s0 : s1
    c.vop2("v_lshlrev_b32", 2, int(16), 2); // the page's address
    c.vop2("v_or_b32", 10, vgpr(2), 1); // node
    for (lo, k) in [(12u8, 4), (14, 8), (16, 12)] {
        c.vop2("v_or_b32", lo, int(k), 10);
    }
    for hi in [11u8, 13, 15, 17] {
        c.a.vop1("v_mov_b32", hi, int(0));
    }
    global(&mut c, "global_load_dword", 20, 10, 0);
    global(&mut c, "global_load_dword", 21, 12, 0);
    global(&mut c, "global_load_dword", 22, 14, 0);
    c.vop2("v_add_nc_u32", 23, vgpr(20), 21);
    c.vop2("v_add_nc_u32", 23, vgpr(22), 23);
    global(&mut c, "global_store_dword", 0, 16, 23);
    c.vop2("v_lshlrev_b32", 5, int(5), 0);
    c.store(20, 5, 0);
    c.store(21, 5, 4);
    c.store(22, 5, 8);
    let program = native(&c.words());
    let (_, plain) = lowered_memory(&program, false, false, false);
    assert_eq!(count(&plain, "memory_read"), 4, "a lookup an access: {plain:?}");
    let dir = directory();
    let forms = [false, true].into_iter().flat_map(|once| {
        [(false, false), (true, false), (false, true), (true, true)].map(|(pages, uniform)| (pages, uniform, once))
    });
    for (pages, uniform, once) in forms {
        let (shader, census) = lowered_memory(&program, pages, uniform, once);
        if once && !pages && !uniform {
            // the four notes of the block behind one branch, where each had its own
            assert_eq!(count(&census, "blocks") + 6, count(&plain, "blocks"), "{census:?}");
        }
        // the loads share one lookup, the store (whose page may be closed to stores) its own,
        // whose read of the directory the clean-up joins with theirs in one block
        let lookups = count(&census, "memory_read");
        assert!(if pages { (1..=2).contains(&lookups) } else { lookups == 4 }, "{lookups}: pages {pages}, uniform {uniform}");
        let reads = count(&census, "wave_read_lane") - count(&plain, "wave_read_lane");
        // a first lane's slot an access, or one for the loads' shared slot and one for the store's
        let want = match (uniform, pages) {
            (false, _) => 0,
            (true, false) => 4,
            (true, true) => 2,
        };
        assert_eq!(reads, want, "first-lane slots: pages {pages}, uniform {uniform}");
        // (pages 0 and 5 on have no copy: they read zeros, drop stores and are noted)
        for s in [[1u32, 1], [1, 2], [2, 2], [1, 3], [3, 4], [4, 2], [5, 1], [6, 7], [0, 2]] {
            let Some((out, copies, notes)) = run_memory(&shader, &s) else { return };
            let on = Switches(pages, uniform, once);
            let mut want = [copy_data(1), copy_data(2)];
            let mut fields = vec![[0u32; 3]; LANES];
            let mut noted = vec![0u32; super::MEMORY_FAULTS as usize];
            for (t, f) in fields.iter_mut().enumerate() {
                let page = if t < 16 { s[0] } else { s[1] } as usize;
                let (copy, start) = (dir[2 * page] as usize, dir[2 * page + 1] as usize);
                if copy == 0 {
                    noted[page % (super::MEMORY_FAULTS as usize - 1) + 1] = page as u32;
                    continue;
                }
                let at = (start + 16 * t) / 4;
                let data = &want[copy - 1];
                *f = [data[at], data[at + 1], data[at + 2]];
                let sum = f[0].wrapping_add(f[1]).wrapping_add(f[2]);
                want[copy - 1][at + 3] = sum;
            }
            check(&out, 8, |t, j| if j < 3 { fields[t][j] } else { 0 }, &["node", "node | 4", "node | 8", "", "", "", "", ""], on, &s);
            assert!(copies[0] == want[0] && copies[1] == want[1], "the stores, pages {pages}, uniform {uniform}, once {once}, constants {s:?}");
            // the notes, the sink (dword 0) aside
            assert_eq!(notes[1..], noted[1..], "the notes, pages {pages}, uniform {uniform}, once {once}, constants {s:?}");
        }
    }
}
