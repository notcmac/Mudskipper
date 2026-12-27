//! The next plan's pipe-3 (`research/next-plan/PLAN.md` 2e, wave N3, 2026-12-27): the
//! single-exit cap form, an overhaul hand transform ([`super::overhaul::LOOP_CAPS`],
//! `CMAC_AMD_LOOP_CAPS`): taken only in a program `CMAC_AMD_OVERHAUL` arms on an AMD host, with
//! its own switch on, so only armed programs' keys and translations move.
//!
//! Why: every loop header of the translation counts its passes (`lower.rs` `LOOP_LIMIT`, the hang
//! guard). A loop whose back edge is conditional has its cap folded into its own test (`cond & ok`)
//! and costs the card nothing; a loop whose back edge is unconditional (a `while` shape: the test is
//! in the header) gets a second way out at the back edge, to the program's end (`abort_block`).
//! nvref-5's ablation split by cap kind (`CMAC_DIAG_NO_LOOP_CAPS=k:abort|k:folded`, offline RGA):
//! taking out the abort-form caps alone gives the whole register drop of taking out every cap (9c15
//! 256 -> 186 VGPR and 1,296 B -> 0 scratch, 8bbc 192 -> 144, 915e 238 -> 144, 15c3 192 -> 141, 982f
//! 136 -> 84); the folded caps alone move nothing [measured, research/next-plan/n3/reg-gates.md].
//!
//! The form: in a loop whose back edges are unconditional and that has one exiting block every
//! way round passes ([`plan`]), the back edges just count and go round, and the exiting block's
//! test also leaves where the count has reached the limit; on that way out, the lanes the cap
//! stopped go to the program's end and the others on to the loop's exit. So the loop has one exit,
//! and the cap's end is outside it.
//!
//! Exact, two ways ([`Site::next`]):
//! - the next pass's count, where the loop's blocks after the exiting block (the latch's way back)
//!   are quiet ([`quiet`]): the back edge's own test, moved up. A lane the cap stops skips only those
//!   quiet blocks before it ends; a lane that leaves by the loop's own test is not stopped (it never
//!   reached the back edge before either).
//! - else this pass's count, where the blocks from the header to the exiting test are quiet: the
//!   back edge stopped a lane whose next count reached the limit; that count is this pass's, so the
//!   same lanes end, after running those quiet blocks once more.
//!
//! Quiet: SALU, VALU without lane reads or DPP, scalar and buffer loads (no stores, atomics, group
//! memory, image reads, exports, messages or barriers), so nothing a lane does there is seen by
//! anything once it ends: its registers die with it. Every other loop keeps today's form, and every
//! run that never reaches the limit runs the same operations in the same order (the twin can prove
//! it, `PLAN.md` 5c).
//!
//! Black box: the run's note ([`super::overhaul::told`]: sites = loops taken, left = abort-form
//! caps kept) goes to `cmac-gpu`'s log line and meta `amd.overhaul_transform`.
//!
//! This file is in the overhaul's code ([`super::overhaul::FILES`]) and in no other key.

use std::collections::HashSet;

use crate::gfx10::Fields;
use crate::ir::{Inst, Program};
use crate::structure::LaneExit;

/// Why a capped loop keeps today's form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// A back edge is conditional: the cap is folded into the loop's own test already.
    Folded,
    /// More than one way out (two exiting blocks or targets, an end, an indirect jump), or none.
    OtherExit,
    /// A way round the loop that does not pass its exiting block: the test there would not see
    /// every pass.
    Bypass,
    /// The way out goes back to an earlier block (an outer loop's header) or into a capped loop's
    /// header.
    ExitBack,
    /// The exiting block's branch is taken by the whole wave (`structure_wide`).
    Wide,
    /// An instruction on the way from the header to the exiting test is not quiet ([`quiet`]).
    Loud,
}

/// Whether running or skipping `inst` in a lane that then ends is seen by nothing (module doc): SALU
/// (but MODE writes, messages, barriers, scalar stores), VALU without lane reads or writes and
/// DPP, scalar and buffer loads, waits and branches. Pure.
pub fn quiet(inst: &Inst) -> bool {
    let n = inst.name();
    match &inst.fields {
        Fields::Sop { .. } => !(n.starts_with("s_setreg") || n.starts_with("s_sendmsg") || n.contains("barrier")),
        Fields::Sopp { .. } => {
            n.starts_with("s_waitcnt")
                || n.starts_with("s_cbranch")
                || matches!(n, "s_nop" | "s_branch" | "s_clause" | "s_delay_alu" | "s_inst_prefetch")
        }
        Fields::Smem { .. } => n.starts_with("s_load_") || n.starts_with("s_buffer_load_"),
        Fields::Valu(v) => {
            v.dpp.is_none()
                && !(n.starts_with("v_readlane")
                    || n.starts_with("v_readfirstlane")
                    || n.starts_with("v_writelane")
                    || n.starts_with("v_permlane")
                    || n.starts_with("v_movrel")
                    || n.starts_with("v_interp"))
        }
        Fields::Buffer { lds, .. } => !lds && (n.starts_with("buffer_load_") || n.starts_with("tbuffer_load_")),
        _ => false,
    }
}

/// The blocks of `header`'s natural loop: it and every block that reaches one of its back edges
/// (`back`) without passing it. Pure.
fn body(p: &Program, header: usize, back: &[usize]) -> Vec<bool> {
    let mut inside = vec![false; p.blocks.len()];
    inside[header] = true;
    let mut stack = back.to_vec();
    while let Some(x) = stack.pop() {
        if inside[x] {
            continue;
        }
        inside[x] = true;
        stack.extend(p.blocks[x].preds.iter().copied());
    }
    inside
}

/// The successors of a block as one lane leaves it (`None`: it ends or jumps where it cannot be
/// told).
fn successors(exit: &LaneExit) -> Option<Vec<usize>> {
    match *exit {
        LaneExit::Jump(t) => Some(vec![t]),
        LaneExit::Branch { taken, not_taken, .. } => Some(vec![taken, not_taken]),
        LaneExit::End | LaneExit::Indirect => None,
    }
}

/// The loop's blocks a lane can reach from `header` without passing `at` (`at` itself not
/// included). Pure.
fn before(p: &Program, exits: &[LaneExit], inside: &[bool], header: usize, at: usize) -> Vec<bool> {
    let mut seen = vec![false; p.blocks.len()];
    let mut stack = vec![header];
    while let Some(x) = stack.pop() {
        if x == at || !inside[x] || seen[x] {
            continue;
        }
        seen[x] = true;
        stack.extend(successors(&exits[x]).unwrap_or_default().into_iter().filter(|&t| t != header));
    }
    seen
}

/// The loop's blocks a lane can reach from `at`'s successors in the loop before it is back at
/// `header` (`at` among them only on a way round that does not pass the header). Pure.
fn after(p: &Program, exits: &[LaneExit], inside: &[bool], header: usize, at: usize) -> Vec<bool> {
    let mut seen = vec![false; p.blocks.len()];
    let mut stack = successors(&exits[at]).unwrap_or_default();
    while let Some(x) = stack.pop() {
        if x == header || !inside[x] || seen[x] {
            continue;
        }
        seen[x] = true;
        stack.extend(successors(&exits[x]).unwrap_or_default());
    }
    seen
}

/// Where a capped loop's cap is tested in the single-exit form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    /// The loop's header (its count).
    pub header: usize,
    /// The loop's one exiting block, on every way round: its test also leaves at the limit.
    pub exiting: usize,
    /// The block outside the loop it leaves to.
    pub out: usize,
    /// The test is of the next pass's count (the back edge's own test, moved up): the loop's
    /// blocks after the exiting block are quiet. Else of this pass's count: the blocks from the
    /// header to the exiting test are.
    pub next: bool,
}

/// For a capped loop `header` (a header `lower.rs` counts): where the single-exit form tests its cap,
/// else why not. Taken: every back edge is unconditional (an abort-form cap); the loop has one
/// exiting block, one way out of it, and no end inside; every way round passes the exiting block
/// (no back edge is reached from the header without it, so the test sees every pass); the way out
/// goes forward, not into another capped header; the exiting block's branch is per lane; and the
/// blocks after the exiting block, or else those from the header to it with it, are quiet
/// ([`quiet`]). `exits`: each block's way as a lane leaves it (`Structured::exits`); `rpo`: each
/// block's reverse-postorder index (`usize::MAX`: unreached); `wide`: blocks whose branch the whole
/// wave takes; `counted`: the capped headers. Pure.
pub fn plan(
    p: &Program,
    exits: &[LaneExit],
    rpo: &[usize],
    wide: &HashSet<usize>,
    counted: &HashSet<usize>,
    header: usize,
) -> Result<Site, Kept> {
    let back: Vec<usize> =
        p.blocks[header].preds.iter().copied().filter(|&q| rpo[q] != usize::MAX && rpo[header] <= rpo[q]).collect();
    if back.is_empty() || back.iter().any(|&q| !matches!(exits[q], LaneExit::Jump(t) if t == header)) {
        return Err(Kept::Folded);
    }
    let inside = body(p, header, &back);
    let mut found: Option<(usize, usize)> = None;
    for b in (0..p.blocks.len()).filter(|&b| inside[b]) {
        let Some(next) = successors(&exits[b]) else { return Err(Kept::OtherExit) };
        for t in next.into_iter().filter(|&t| !inside[t]) {
            if found.is_some_and(|f| f != (b, t)) {
                return Err(Kept::OtherExit);
            }
            found = Some((b, t));
        }
    }
    let Some((exiting, out)) = found else { return Err(Kept::OtherExit) };
    if !matches!(exits[exiting], LaneExit::Branch { .. }) {
        return Err(Kept::OtherExit);
    }
    let ahead = before(p, exits, &inside, header, exiting);
    if back.iter().any(|&q| ahead[q]) {
        return Err(Kept::Bypass);
    }
    if rpo[out] == usize::MAX || rpo[out] <= rpo[exiting] || counted.contains(&out) {
        return Err(Kept::ExitBack);
    }
    if wide.contains(&exiting) {
        return Err(Kept::Wide);
    }
    let loud = |b: usize| !p.blocks[b].insts.iter().all(quiet);
    let behind = after(p, exits, &inside, header, exiting);
    if !behind[exiting] && !(0..p.blocks.len()).any(|b| behind[b] && loud(b)) {
        return Ok(Site { header, exiting, out, next: true });
    }
    if loud(exiting) || (0..p.blocks.len()).any(|b| ahead[b] && loud(b)) {
        return Err(Kept::Loud);
    }
    Ok(Site { header, exiting, out, next: false })
}

/// [`plan`] for every capped header: the loops taken and the abort-form caps kept (a conditional
/// back edge's cap is not counted: it is folded already). Pure.
pub fn plan_all(p: &Program, exits: &[LaneExit], rpo: &[usize], wide: &HashSet<usize>, headers: &HashSet<usize>) -> (Vec<Site>, u32) {
    let mut sorted: Vec<usize> = headers.iter().copied().collect();
    sorted.sort_unstable();
    let mut taken = Vec::new();
    let mut kept = 0;
    for h in sorted {
        match plan(p, exits, rpo, wide, headers, h) {
            Ok(site) => taken.push(site),
            Err(Kept::Folded) => {}
            Err(_) => kept += 1,
        }
    }
    // (an exiting block two loops share, an inner loop's leaving the outer one too: both keep
    // today's form, so each test stands for one count)
    let shared = |s: &Site| taken.iter().filter(|t: &&Site| t.exiting == s.exiting).count() > 1;
    let (shared, alone): (Vec<Site>, Vec<Site>) = taken.iter().partition(|s| shared(s));
    (alone, kept + shared.len() as u32)
}

/// The cap a loop of this stage stops at: `lower.rs` `count_iteration`'s rule, kept beside it
/// (`named`: `super::super::loop_limit()`; `limit`: `LOOP_LIMIT`, the value that means "the
/// stage's own"). Pure.
pub const fn limit(named: u32, default: u32, pixel: bool, mesh_or_vertex: bool) -> u32 {
    if named != default {
        named
    } else if pixel {
        1 << 7
    } else if mesh_or_vertex {
        1 << 8
    } else {
        1 << 12
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, resource, structure};

    // Synthetic GFX10 words (as `alike.rs`'s tests): scalar operand codes s0-s105, the integers
    // 0-64 from 128; a VGPR as a VALU source from 256.
    const fn sop1(op: u32, sdst: u32, ssrc0: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | op << 8 | ssrc0
    }
    const fn sop2(op: u32, sdst: u32, ssrc0: u32, ssrc1: u32) -> u32 {
        0x8000_0000 | op << 23 | sdst << 16 | ssrc1 << 8 | ssrc0
    }
    const fn sopc(op: u32, ssrc0: u32, ssrc1: u32) -> u32 {
        0xBF00_0000 | op << 16 | ssrc1 << 8 | ssrc0
    }
    /// A branch from `at` to `to` (byte offsets; `to` may lie before `at`).
    const fn sopp_branch(op: u32, at: u32, to: u32) -> u32 {
        0xBF80_0000 | op << 16 | ((to.wrapping_sub(at).wrapping_sub(4) / 4) & 0xFFFF)
    }
    const fn vop1(op: u32, vdst: u32, src0: u32) -> u32 {
        0x7E00_0000 | vdst << 17 | op << 9 | src0
    }
    const fn int(n: u32) -> u32 {
        128 + n
    }
    const S_MOV_B32: u32 = 0x03;
    const S_ADD_U32: u32 = 0x00;
    const S_CMP_GE_U32: u32 = 0x09;
    const S_CMP_EQ_U32: u32 = 0x06;
    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_NOP: u32 = 0xBF80_0000;
    const S_BRANCH: u32 = 0x02;
    const S_CBRANCH_SCC1: u32 = 0x05;
    const S_CBRANCH_SCC0: u32 = 0x04;
    const V_MOV_B32: u32 = 0x01;
    const V_READFIRSTLANE_B32: u32 = 0x02;
    /// `v_readfirstlane_b32 s5, v1`: a lane read (not quiet).
    const LOUD: u32 = vop1(V_READFIRSTLANE_B32, 5, 256 + 1);
    /// `s_mov_b32 s5, 1` (quiet).
    const CALM: u32 = sop1(S_MOV_B32, 5, int(1));

    /// `while (s4 < s0) { body; s4 += 1 }`: the header tests, the back edge is unconditional.
    /// `head` goes first in the header (0x04), `body` first in the body (0x10).
    fn while_loop(head: u32, body: u32) -> Vec<u32> {
        vec![
            sop1(S_MOV_B32, 4, int(0)),              // 0x00 s4 = 0
            head,                                    // 0x04 header
            sopc(S_CMP_GE_U32, 4, 0),                // 0x08 s4 >= s0
            sopp_branch(S_CBRANCH_SCC1, 0x0c, 0x1c), // 0x0c leave
            body,                                    // 0x10
            sop2(S_ADD_U32, 4, 4, int(1)),           // 0x14 s4 += 1
            sopp_branch(S_BRANCH, 0x18, 0x04),       // 0x18 round
            S_ENDPGM,                                // 0x1c
        ]
    }

    fn analysed(words: &[u32]) -> (Program, Vec<LaneExit>, Vec<usize>) {
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let p = crate::ir::build(&code, true, 8).unwrap();
        let st = structure::structure(&p).unwrap();
        let order = crate::ir::reverse_postorder(&p.blocks);
        let mut rpo = vec![usize::MAX; p.blocks.len()];
        for (n, &b) in order.iter().enumerate() {
            rpo[b] = n;
        }
        (p, st.exits, rpo)
    }

    fn block_at(p: &Program, offset: usize) -> usize {
        p.blocks.iter().position(|b| b.offset == offset).unwrap()
    }

    /// The while loop with a quiet body: the cap is the back edge's own test, moved up to the
    /// header's (the next pass's count). With a lane read in the body but a quiet header: this
    /// pass's count, at the header. Lane reads in both: kept. A wide exiting branch: kept.
    #[test]
    fn a_while_loop_is_taken_by_where_it_is_quiet() {
        for (head, body, want) in [
            (CALM, CALM, Ok(true)),
            (LOUD, CALM, Ok(true)),
            (CALM, LOUD, Ok(false)),
            (LOUD, LOUD, Err(Kept::Loud)),
        ] {
            let (p, exits, rpo) = analysed(&while_loop(head, body));
            let (header, after) = (block_at(&p, 0x04), block_at(&p, 0x1c));
            let counted: HashSet<usize> = [header].into();
            let got = plan(&p, &exits, &rpo, &HashSet::new(), &counted, header);
            assert_eq!(got, want.map(|next| Site { header, exiting: header, out: after, next }), "{head:#x} {body:#x}");
            let (taken, kept) = plan_all(&p, &exits, &rpo, &HashSet::new(), &counted);
            assert_eq!((taken.len(), kept), if want.is_ok() { (1, 0) } else { (0, 1) });
            let wide: HashSet<usize> = [header].into();
            assert_eq!(plan(&p, &exits, &rpo, &wide, &counted, header), Err(Kept::Wide));
        }
    }

    /// A do-while (conditional back edge): its cap is folded into its own test already; not
    /// counted as kept.
    #[test]
    fn a_do_while_is_folded_already() {
        let words = [
            sop1(S_MOV_B32, 4, int(0)),              // 0x00
            sop2(S_ADD_U32, 4, 4, int(1)),           // 0x04 header and latch
            sopc(S_CMP_GE_U32, 4, 0),                // 0x08
            sopp_branch(S_CBRANCH_SCC0, 0x0c, 0x04), // 0x0c round while s4 < s0
            S_ENDPGM,                                // 0x10
        ];
        let (p, exits, rpo) = analysed(&words);
        let header = block_at(&p, 0x04);
        let counted: HashSet<usize> = [header].into();
        assert_eq!(plan(&p, &exits, &rpo, &HashSet::new(), &counted, header), Err(Kept::Folded));
        assert_eq!(plan_all(&p, &exits, &rpo, &HashSet::new(), &counted), (vec![], 0));
    }

    /// The test at the bottom and an unconditional back edge after it: the exiting block is the
    /// bottom one; the latch after it is quiet, so the next pass's count is tested there, whatever
    /// the body above does.
    #[test]
    fn a_bottom_test_with_a_jump_latch_tests_the_next_count() {
        let words = [
            sop1(S_MOV_B32, 4, int(0)),              // 0x00
            LOUD,                                    // 0x04 header: the body
            sop2(S_ADD_U32, 4, 4, int(1)),           // 0x08
            sopc(S_CMP_GE_U32, 4, 0),                // 0x0c
            sopp_branch(S_CBRANCH_SCC1, 0x10, 0x1c), // 0x10 leave
            S_NOP,                                   // 0x14 latch
            sopp_branch(S_BRANCH, 0x18, 0x04),       // 0x18 round
            S_ENDPGM,                                // 0x1c
        ];
        let (p, exits, rpo) = analysed(&words);
        let (header, after) = (block_at(&p, 0x04), block_at(&p, 0x1c));
        let counted: HashSet<usize> = [header].into();
        let want = Site { header, exiting: header, out: after, next: true };
        assert_eq!(plan(&p, &exits, &rpo, &HashSet::new(), &counted, header), Ok(want));
    }

    /// A break out of the body (a second way out): kept.
    #[test]
    fn a_loop_with_a_break_is_kept() {
        let words = [
            sop1(S_MOV_B32, 4, int(0)),              // 0x00
            sopc(S_CMP_GE_U32, 4, 0),                // 0x04 header
            sopp_branch(S_CBRANCH_SCC1, 0x08, 0x24), // 0x08 leave
            sopc(S_CMP_EQ_U32, 4, int(3)),           // 0x0c
            sopp_branch(S_CBRANCH_SCC1, 0x10, 0x20), // 0x10 break
            vop1(V_MOV_B32, 1, 4),                   // 0x14
            sop2(S_ADD_U32, 4, 4, int(1)),           // 0x18
            sopp_branch(S_BRANCH, 0x1c, 0x04),       // 0x1c round
            vop1(V_MOV_B32, 2, int(1)),              // 0x20 after the break
            S_ENDPGM,                                // 0x24
        ];
        let (p, exits, rpo) = analysed(&words);
        let header = block_at(&p, 0x04);
        let counted: HashSet<usize> = [header].into();
        assert_eq!(plan(&p, &exits, &rpo, &HashSet::new(), &counted, header), Err(Kept::OtherExit));
        assert_eq!(plan_all(&p, &exits, &rpo, &HashSet::new(), &counted), (vec![], 1));
    }

    /// The limit is `count_iteration`'s, stage by stage, and a named one wins.
    #[test]
    fn the_limit_is_the_lowerings() {
        const D: u32 = 1 << 20;
        assert_eq!(limit(D, D, true, false), 128);
        assert_eq!(limit(D, D, false, true), 256);
        assert_eq!(limit(D, D, false, false), 4096);
        assert_eq!(limit(64, D, true, false), 64);
    }

    const fn s_load_dwordx4(dst: u32, base: u32) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | dst << 6 | (base >> 1), 125 << 25]
    }
    const fn buffer_store_dword(vdata: u32, srsrc: u32) -> [u32; 2] {
        [0x38 << 26 | 0x1C << 18, 0x80 << 24 | ((srsrc >> 2) & 0x1F) << 16 | vdata << 8]
    }

    /// A wave32 compute program of one wave: `while (s6 < s0) { store s6; s6 += 1 }` (the store
    /// in the body: the header's own count is tested), lowered as the program `hash` (`lower::lower`,
    /// every pass off). Its DXIL.
    fn lowered_loop(hash: u64) -> Vec<u8> {
        let mut w = vec![sop1(S_MOV_B32, 5, int(0))];
        w.extend_from_slice(&s_load_dwordx4(8, 4));
        w.push(sop1(S_MOV_B32, 6, int(0))); // 0x0c
        let header = (w.len() * 4) as u32; // 0x10
        w.push(sopc(S_CMP_GE_U32, 6, 0));
        let leave_at = (w.len() * 4) as u32;
        w.push(0); // the leave branch, below
        w.push(vop1(V_MOV_B32, 1, 6));
        w.extend_from_slice(&buffer_store_dword(1, 8));
        w.push(sop2(S_ADD_U32, 6, 6, int(1)));
        let round_at = (w.len() * 4) as u32;
        w.push(sopp_branch(S_BRANCH, round_at, header));
        let end = (w.len() * 4) as u32;
        w.push(S_ENDPGM);
        w[(leave_at / 4) as usize] = sopp_branch(S_CBRANCH_SCC1, leave_at, end);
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
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [32, 1, 1] }),
            code: w.iter().flat_map(|x| x.to_le_bytes()).collect(),
        };
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let was = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(true));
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
        crate::emit::lower::TEST_HOST_WAVE32.set(was);
        lowered.expect("lower").dxil
    }

    /// Only a translation whose key named the transform takes it: a program keyed without it, or
    /// another program, lowers byte for byte as before; the keyed one differs.
    #[test]
    fn it_runs_only_where_the_key_named_it() {
        use super::super::overhaul as oh;
        const P: u64 = 0x17af_15c4_015c_b4b6;
        let run = |keyed: u64, transforms: &[&'static str], hash: u64| {
            oh::test_setting(oh::Setting::Off, || oh::test_keyed(keyed, transforms, || lowered_loop(hash)))
        };
        let stock = run(P, &[], P);
        assert_eq!(run(P ^ 1, &[oh::LOOP_CAPS], P), stock, "another program keyed");
        assert_eq!(run(P, &[oh::SCALAR_WRAP], P), stock, "keyed without it");
        let other = run(P ^ 1, &[], P ^ 1);
        assert_eq!(run(P, &[oh::LOOP_CAPS], P ^ 1), other, "another program translated");
        assert_ne!(run(P, &[oh::LOOP_CAPS], P), stock, "the keyed program takes it");
    }
}
