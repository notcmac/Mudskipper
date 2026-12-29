//! Clean-up of a finished module before it is written: the lowering emits
//! one instruction after another as the console code names them, and
//! nothing stands between it and the driver's compiler. Every pass here is
//! exact: the module computes the same values and has the same effects for
//! every input.
//!
//! - [`DEAD`]: instructions without an effect whose result nothing reads
//!   are left out (the lowering computes every dword of every register a
//!   console instruction writes; a guarded write reads the register's old
//!   value whether anything reads the new one or not).
//! - [`FOLD`]: integer arithmetic on constants is done here, and identities
//!   (`x + 0`, `x & -1`, a select between a value and itself, a cast there
//!   and back, a join of one value) give their operand. Float arithmetic is
//!   left alone: `x + 0.0` and `x * 1.0` are not `x` for every `x`.
//! - [`REUSE`]: an instruction without an effect whose operands are those
//!   of an earlier one that every path to it has run gives that one's
//!   result (a descriptor handle made again in each block, an index clamped
//!   again, a register read as a float again).
//! - [`FACTS`]: in the blocks only one side of a branch leads to, the
//!   branch's condition is that side's constant, and so is what the
//!   condition was made of (both terms of an `and` that held, the opposite
//!   comparison). The lowering branches on a lane's condition and then
//!   guards each instruction behind the branch with the same condition.
//! - [`LOADS`]: within a block, a read of the same place as an earlier read
//!   gives that one's result while no store, atomic, barrier or other call
//!   with an effect stands between them (another thread's unsynchronised
//!   store may fall between any two reads or before both: the title's code
//!   cannot tell which).
//! - [`FIXED`]: a read of a buffer the program cannot change gives the
//!   result of the same read in a block above it (one every path to it has
//!   run), as a value without an effect does: in a program that stores to
//!   no buffer, every buffer read; in any program, the reads of the host's
//!   own tables (the lists of view slots, the views' shifts and strides).
//!   The handles and bounds made from a slot so read are then one value
//!   for [`REUSE`]. A read whose first place is inside a branch or a loop
//!   stays there. Not by the view's kind alone: a program can hold a
//!   writable view of memory its read-only views lie in (one of the whole
//!   graphics heap, where its constants are).
//!
//! Passes ported from vodka (skuza-oss/vodka, GPL-3.0-or-later; 2026-12-10), each with a
//! bit of its own here (vodka runs them under the bits above):
//!
//! - [`BARRIERS`]: of two group barriers in a block with no memory access between
//!   them, the one whose flags the other covers is left out.
//! - [`GUARDS`]: a select whose result is only ever read where its own condition holds
//!   (or only where it fails), straight or through arithmetic of the lane's own values,
//!   gives the arm it would give there. The lowering guards every write of a register
//!   with the lane's condition and reads the register's old value for the other lanes,
//!   again and again behind the same condition.
//! - [`SELECTS`]: `select(c1, select(c2, a, b), b)` is `select(c1 & c2, a, b)` and its
//!   mirror with `or`; a select, `and` or `or` that both arms of a select share is taken
//!   out of it; and in the arm a select takes where its condition holds (or fails),
//!   through values read once that only compute, another select on that condition gives
//!   its arm for that case.
//!
//! Which passes run is `emit::shader_opt()` (`CMAC_SHADER_OPT`), part of
//! the translation and so of the shader cache's key.

use std::hash::{Hash, Hasher};

use super::{
    Attr, Bin, Cast, Const, Func, FxHashMap, FxHasher, Inst, MdDef, Module, Op, Term, Ty, TypeDef,
    V, for_each_operand, pred, successors,
};
// (2026-12-10: CONSTANTS_REACH, SLOT_MEMORY and USER_DATA_SPACE for the helpers shared by the
// passes ported from vodka)
// (2026-12-11: `heap_view_slot` for upstream LarpCity #5460's `coalesce_raw_loads`, which also
// reads `SLOT_MEMORY`.)
use crate::emit::shader::{
    CONSTANTS_REACH, ROOT_CBV_SPACE, SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES,
    USER_DATA_SPACE, heap_view_slot,
};

mod legacy;
// cmac-key:added-begin
// (2026-12-18: `CMAC_MESH_FOLD`, a later switch's source of its own.)
pub(in crate::emit) mod mesh_fold;
// cmac-key:added-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin lds-trim
// (2026-12-23: the learning plan's C2, `CMAC_LDS_AUTO_TRIM`; a child here for `Module`'s own
// fields, as `mesh_fold` is.)
pub(in crate::emit) mod lds_trim;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// (2026-12-23: the learning plan's §6c rewrite rules, under `CMAC_TUNE`'s part; a child here
// for `Module`'s own fields, as `lds_trim` is; its files are new-work sources of their own.)
#[path = "../new_work/rules/mod.rs"]
pub(in crate::emit) mod rules;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin mesh-one-site
// (2026-12-25, the cut plan's G-K3: `CMAC_AMD_MESH_ONE_SITE`, one site per mesh output on an AMD
// card; a child here for `Module`'s own fields, as `rules` is.)
#[path = "../new_work/mesh_one_site.rs"]
pub(in crate::emit) mod mesh_one_site;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin zero-sign
// (2026-12-25: the cut plan's X3, `CMAC_AMD_ZERO_SIGN`, an AMD host by program; a child here for
// `Module`'s own fields, as `lds_trim` is.)
pub(in crate::emit) mod zero_sign;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// (2026-12-25: the cut plan's X7, `CMAC_AMD_GUARD_SELECTS`, an AMD host by program, under the
// tuning's part (no part bit is left); a child here for `Module`'s own fields, as `rules` is.)
#[path = "../new_work/guard_sel.rs"]
pub(in crate::emit) mod guard_sel;
// (2026-12-25: the cut plan's P11-K1, `CMAC_AMD_GATHER_HOIST`, an AMD host by program, under the
// tuning's part; a child here for `Module`'s own fields, as `guard_sel` is.)
#[path = "../new_work/gather_hoist.rs"]
pub(in crate::emit) mod gather_hoist;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin half-alu
// (2026-12-25: the cut plan's X2 value form, `CMAC_AMD_HALF_VALUE`, a part of the half-alu work; a
// child here for `Module`'s own fields, as `mesh_one_site` is.)
#[path = "../new_work/half_value.rs"]
pub(in crate::emit) mod half_value;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// (2026-12-25: the cut plan's X15, `CMAC_AMD_DEAD_LDS`, an AMD host by program, under the
// tuning's part (no part bit is left); a child here for `Module`'s own fields, as `guard_sel` is.)
#[path = "../new_work/dead_lds.rs"]
pub(in crate::emit) mod dead_lds;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// (2026-12-28, order 66 row 7 "uniform-1": `CMAC_AMD_HELPER_OWN`, the pixel helper-select fold,
// an AMD host by program, under the tuning's part; a child here for `Module`'s own fields and its
// `wave_uniform_set`, as `dead_lds` is.)
#[path = "../new_work/helper_own.rs"]
pub(in crate::emit) mod helper_own;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin keys
// (2026-12-26, the AMD speed plan's sc-gpu-07 counter, `CMAC_AMD_WAVE_SKIP_COUNT`: a53a's
// whole-wave `m == 0` at its big legacy-product selects, an AMD host only; a child here for
// `Module`'s own fields, as `guard_sel` is; keyed in a53a's own digest while on.)
#[path = "../amd_speed/tt_wave_count.rs"]
pub(in crate::emit) mod tt_wave_count;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin keys
// (2026-12-28, translator round 1, lane "fma", `CMAC_AMD_XR1_FMA_FUSE`: a position program's
// `FMad`s made `Fma` last, an AMD host only; a child here for `Module`'s own fields, as
// `tt_wave_count` is; keyed in the programs it takes alone while on.)
#[path = "../amd_speed/tt_fma_fuse.rs"]
pub(in crate::emit) mod tt_fma_fuse;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin keys
// (2026-12-28, translator phase 3 follow-up, `CMAC_AMD_XR3_FORWARDERS`: empty forwarding blocks
// removed last as LLVM's simplifycfg removes them, an AMD host only; a child here for `Module`'s
// own fields, as `tt_fma_fuse` is; keyed in the programs it takes alone while on.)
#[path = "../amd_speed/tt_forwarders.rs"]
pub(in crate::emit) mod tt_forwarders;
// (2026-12-28, translator phase 3 reopt, `CMAC_AMD_XR3_COMBINE`: the exact integer folds of
// LLVM's instcombine (64-bit address math in 32 bits, integer compare / select folds) after the
// clean-up, an AMD host only; a child here for `Module`'s own fields, as `tt_fma_fuse` is.)
#[path = "../amd_speed/tt_xr3_combine.rs"]
pub(in crate::emit) mod tt_xr3_combine;
// (2026-12-29, waste hunt #11, `CMAC_AMD_XR3_60AA`: forwarding blocks that hold phis (the one-latch
// form's latches) removed last as LLVM's simplifycfg removes them, an AMD host only, off by
// default; a child here for `Module`'s own fields, as `tt_forwarders` is.)
#[path = "../amd_speed/tt_xr3_60aa.rs"]
pub(in crate::emit) mod tt_xr3_60aa;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin overhaul
// (2026-12-27, the next plan's wave N2: the overhaul's transforms, `amd_speed::overhaul_xlate`,
// each only in a program `CMAC_AMD_OVERHAUL` arms with its own switch on; a child here for
// `Module`'s own fields, as `tt_wave_count` is; its code keys the armed programs alone.)
#[path = "../amd_speed/overhaul_xlate.rs"]
pub(in crate::emit) mod overhaul_xlate;
// cmac-key:new-work-end
// cmac-key:sibling-end

/// Dead-code elimination.
pub const DEAD: u32 = 1;
/// Constants folded, identities removed.
pub const FOLD: u32 = 2;
/// One instruction for one value.
pub const REUSE: u32 = 4;
/// What a branch taken says about its condition.
pub const FACTS: u32 = 8;
/// One read for one place within a block, while nothing is stored.
pub const LOADS: u32 = 16;
/// One read for one place of a buffer the program cannot change, over the
/// blocks above it.
pub const FIXED: u32 = 64;
/// Not a pass over the module: the lowering of a first-lane read in a
/// wave64 program run as two host waves skips the exchange that asks which
/// half has a lane where every lane is in EXEC (`lower.rs`,
/// `v_readfirstlane_b32`).
pub const FIRST: u32 = 32;
/// Redundant group barriers left out (`Module::dedup_barriers`). From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka holds it; vodka runs it with
/// [`DEAD`], the bit is ours. The bits of the passes ported from vodka go on from `1 << 17`
/// (`1 << 16` is `emit::SAMPLER_WATERFALL`), leaving vodka's own numbers, 128 to 8192, their
/// meaning (2026-12-10).
pub const BARRIERS: u32 = 1 << 17;
/// Selects left out whose result is read only where their own condition decides it
/// (`Module::remove_guarded_selects`). From vodka (skuza-oss/vodka, GPL-3.0-or-later) c89b114,
/// Antigravity (its sprint 8), under vodka's own number; runs with [`DEAD`], as there
/// (2026-12-10).
pub const GUARDS: u32 = 2048;
/// Nested selects joined and what both arms of a select share taken out of it
/// (`Module::simplify_select_trees`), and selects on a condition left out of the arm another
/// select takes on the same condition (`Module::narrow_guarded_selects`). From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka holds it; vodka
/// runs them with [`FOLD`], the bit is ours (2026-12-10).
pub const SELECTS: u32 = 1 << 18;

// The bits of vodka's passes still being ported (2026-12-10), kept here in one place so that
// several people can port at once without meeting in this block: each has its bit, is part of
// [`MODULE`] already, and has its call in `Module::optimise`'s `round_passes` or `after_rounds`
// (or, for those marked "in the walk", is tested inside `Module::merge` by whoever ports it).
// A bit whose pass is not in yet does nothing. Vodka's own bits keep vodka's numbers.

/// Vodka's `INT_RANGE` (def3cc7, Antigravity, sprint 2): unsigned address bounds and chains of
/// integer casts (`simplify_integer`). In the walk.
pub const INT_RANGE: u32 = 128;
/// Vodka's `IDIOMS` (250f2de, 2a524c5, sprints 6 and 7): native bit-field, lane-count and
/// float-class idioms (`fold_idiom`, in the walk), float bits kept as floats through joins
/// (`retype_float_joins`) and quad differences (`fold_quad_derivatives`).
pub const IDIOMS: u32 = 1024;
/// Vodka's `WIDE` (513dffb, 175d868, efcd2ae): contiguous raw SRV loads of a write-free region
/// as one wide load (`coalesce_wide_raw_loads`; 2026-12-11: vodka's `coalesce_raw_loads`, renamed
/// beside upstream LarpCity #5460's own, a narrower pass of [`LOADS`]).
pub const WIDE: u32 = 4096;
/// Vodka's `DOM_LOADS` (efcd2ae): a raw SRV load reused in the blocks its first place
/// dominates while every path between keeps memory as it is. In the walk.
pub const DOM_LOADS: u32 = 8192;
/// The folds vodka's `simplify` and `learn` have beyond this tree's (efcd2ae, #3145, and the
/// sprints): vodka runs them with [`FOLD`], the bit is ours. In the walk.
pub const PEEPHOLES: u32 = 1 << 19;
/// `place_descriptors` (513dffb "S3", efcd2ae): draw-invariant table reads and heap handles
/// placed once in a common dominator. Vodka runs it with [`FIXED`], the bit is ours.
pub const PLACE: u32 = 1 << 20;
/// `hoist_loop_invariant` and `hoist_heap_handles` (513dffb "S3", efcd2ae): what a loop
/// computes alike in every pass, before the loop. Vodka runs them with [`REUSE`], the bit is
/// ours.
pub const HOIST: u32 = 1 << 21;
/// `fold_simple_diamonds` (OceanDrive 73a5cfdb78, by vodka 6d08b4d): a small two-arm diamond
/// of plain arithmetic as selects. Vodka runs it with [`FIXED`], [`FOLD`] and [`DEAD`], the
/// bit is ours.
pub const DIAMONDS: u32 = 1 << 22;
/// The 4-lane descriptor load of vodka 6d08b4d: a table load of up to four dwords (mask 1,
/// 3, 7 or 15) counts as placeable in `place_descriptors`, not only one dword. Ours as a bit.
pub const FOUR_LANE: u32 = 1 << 23;
/// `coalesce_raw_reads` and `widen_raw_reads` (175d868, 2a524c5): adjacent masked raw reads
/// of a block as one. Vodka runs them with [`LOADS`], the bit is ours.
pub const RAW_READS: u32 = 1 << 24;
/// `narrow_raw_loads` as vodka 968eb93 leaves it (PR #142 by nuntax: trailing components
/// only, no leading ones shifted): a wide raw load loads only the components read. Vodka runs
/// it with [`LOADS`] and [`DEAD`], the bit is ours.
pub const NARROW: u32 = 1 << 25;
/// `fold_uniform_wave_reads` and `collapse_invariant_wave_waterfalls` (efcd2ae, #3145): a
/// first-lane read of a value every lane holds alike, and a waterfall loop over one.
/// Vodka runs them with [`FOLD`], the bit is ours.
pub const WAVE_UNIFORM: u32 = 1 << 26;
/// `rewrite_interval_scan_loops` (efcd2ae, #3145): the 176-byte interval scan loop as a
/// wave's joint scan. Vodka runs it with [`FOLD`] and [`WIDE`], the bit is ours.
pub const SCAN: u32 = 1 << 27;
/// 2026-12-15. Opt-in elimination of redundant pixel kills and dead output arms.
pub const DISCARDS: u32 = 1 << 31;

/// The passes over the module.
pub const MODULE: u32 = DEAD
    | FOLD
    | REUSE
    | FACTS
    | LOADS
    | FIXED
    | BARRIERS
    | GUARDS
    | SELECTS
    | INT_RANGE
    | IDIOMS
    | WIDE
    | DOM_LOADS
    | PEEPHOLES
    | PLACE
    | HOIST
    | DIAMONDS
    | FOUR_LANE
    | RAW_READS
    | NARROW
    | WAVE_UNIFORM
    | SCAN
    | DISCARDS;
/// Every pass.
pub const ALL: u32 = MODULE | FIRST;

/// What the instructions a module writes use, of the features a shader
/// declares by flag (the validator's "flags must match usage").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// A wave or quad operation.
    pub wave_ops: bool,
    /// A 64-bit integer, as a result or an operand.
    pub int64: bool,
    /// A typed load of several components from a UAV.
    pub typed_uav_loads: bool,
    /// A handle from the view heap.
    pub heap_views: bool,
    /// A handle from the sampler heap.
    pub heap_samplers: bool,
    /// A 64-bit atomic.
    pub atomic64: bool,
}

const EMPTY_SLOT: u32 = u32::MAX;

/// Result of looking up (and inserting on miss) an instruction in [`InstSet`].
#[derive(Debug)]
enum Lookup {
    /// Identical earlier instruction already present in the set.
    Hit(V),
    /// Newly inserted with this hash (pass `(hash, inst_idx)` to [`InstSet::remove`]).
    Inserted(u64),
    /// Instruction kind is not value-numbered (Phi, Store, AtomicRmw, CmpXchg).
    Unkeyable,
}

/// Open-addressed hash set of instruction indices (`u32`) keyed by structural
/// value-numbering equality over `insts` and `types`, with backward-shift
/// deletion (zero tombstones, zero `Key`/`Vec<V>` heap allocations).
#[derive(Default)]
struct InstSet {
    slots: Vec<(u64, u32)>,
    len: usize,
}

#[inline]
fn inst_key_hash(insts: &[Inst], types: &[TypeDef], i: u32) -> Option<u64> {
    let inst = &insts[i as usize];
    let mut h = FxHasher::default();
    match &inst.op {
        Op::Bin(op, a, b) => {
            // Integer sums, products and bit operations whichever way round;
            // float ones as written (which NaN an operation of two NaNs gives
            // is the hardware's choice by operand).
            let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[inst.ty.0 as usize], TypeDef::Int(_));
            let (a, b) = if commutes && b < a { (*b, *a) } else { (*a, *b) };
            h.add(0);
            h.add(u64::from(*op as u8));
            a.hash(&mut h);
            b.hash(&mut h);
        }
        Op::Cast(op, v) => {
            h.add(1);
            h.add(u64::from(*op as u8));
            h.add(u64::from(inst.ty.0));
            v.hash(&mut h);
        }
        Op::Cmp(p, a, b) => {
            let (p, a, b) = canonical_cmp(*p, *a, *b);
            h.add(2);
            h.add(u64::from(p));
            a.hash(&mut h);
            b.hash(&mut h);
        }
        Op::Select(c, t, f) => {
            h.add(3);
            c.hash(&mut h);
            t.hash(&mut h);
            f.hash(&mut h);
        }
        Op::Extract(a, n) => {
            h.add(4);
            a.hash(&mut h);
            h.add(u64::from(*n));
        }
        Op::Call(f, args) => {
            h.add(5);
            h.add(u64::from(*f));
            h.add(args.len() as u64);
            for a in args {
                a.hash(&mut h);
            }
        }
        Op::Gep(ty, p, idx) => {
            h.add(6);
            h.add(u64::from(ty.0));
            p.hash(&mut h);
            h.add(idx.len() as u64);
            for x in idx {
                x.hash(&mut h);
            }
        }
        Op::Load(p) => {
            h.add(7);
            p.hash(&mut h);
        }
        _ => return None,
    }
    Some(h.finish())
}

#[inline]
fn inst_key_eq(insts: &[Inst], types: &[TypeDef], a_idx: u32, b_idx: u32) -> bool {
    let ia = &insts[a_idx as usize];
    let ib = &insts[b_idx as usize];
    match (&ia.op, &ib.op) {
        (Op::Bin(op1, x1, y1), Op::Bin(op2, x2, y2)) => {
            if op1 != op2 {
                return false;
            }
            let c1 = matches!(op1, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[ia.ty.0 as usize], TypeDef::Int(_));
            let c2 = matches!(op2, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[ib.ty.0 as usize], TypeDef::Int(_));
            let (x1, y1) = if c1 && y1 < x1 { (*y1, *x1) } else { (*x1, *y1) };
            let (x2, y2) = if c2 && y2 < x2 { (*y2, *x2) } else { (*x2, *y2) };
            x1 == x2 && y1 == y2
        }
        (Op::Cast(op1, v1), Op::Cast(op2, v2)) => op1 == op2 && ia.ty == ib.ty && v1 == v2,
        (Op::Cmp(p1, x1, y1), Op::Cmp(p2, x2, y2)) => {
            canonical_cmp(*p1, *x1, *y1) == canonical_cmp(*p2, *x2, *y2)
        }
        (Op::Select(c1, t1, f1), Op::Select(c2, t2, f2)) => c1 == c2 && t1 == t2 && f1 == f2,
        (Op::Extract(x1, n1), Op::Extract(x2, n2)) => x1 == x2 && n1 == n2,
        (Op::Call(f1, args1), Op::Call(f2, args2)) => f1 == f2 && args1 == args2,
        (Op::Gep(ty1, p1, idx1), Op::Gep(ty2, p2, idx2)) => {
            ty1 == ty2 && p1 == p2 && idx1 == idx2
        }
        (Op::Load(p1), Op::Load(p2)) => p1 == p2,
        _ => false,
    }
}

impl InstSet {
    fn grow(&mut self) {
        let new_cap = (self.slots.len() * 2).max(16);
        let mask = new_cap - 1;
        let mut next = vec![(0u64, EMPTY_SLOT); new_cap];
        for &(h, cur) in &self.slots {
            if cur == EMPTY_SLOT {
                continue;
            }
            let mut idx = (h as usize) & mask;
            while next[idx].1 != EMPTY_SLOT {
                idx = (idx + 1) & mask;
            }
            next[idx] = (h, cur);
        }
        self.slots = next;
    }

    fn get_or_insert(&mut self, insts: &[Inst], types: &[TypeDef], i: u32) -> Lookup {
        let Some(hash) = inst_key_hash(insts, types, i) else {
            return Lookup::Unkeyable;
        };
        if !self.slots.is_empty() {
            let mask = self.slots.len() - 1;
            let mut idx = (hash as usize) & mask;
            loop {
                let (h, cur) = self.slots[idx];
                if cur == EMPTY_SLOT {
                    if (self.len + 1) * 10 < self.slots.len() * 7 {
                        self.slots[idx] = (hash, i);
                        self.len += 1;
                        return Lookup::Inserted(hash);
                    }
                    break;
                }
                if h == hash && inst_key_eq(insts, types, cur, i) {
                    return Lookup::Hit(V::Inst(cur));
                }
                idx = (idx + 1) & mask;
            }
        }
        self.grow();
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        while self.slots[idx].1 != EMPTY_SLOT {
            idx = (idx + 1) & mask;
        }
        self.slots[idx] = (hash, i);
        self.len += 1;
        Lookup::Inserted(hash)
    }

    fn remove(&mut self, hash: u64, i: u32) {
        if self.slots.is_empty() {
            return;
        }
        let mask = self.slots.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            let cur = self.slots[idx].1;
            debug_assert_ne!(cur, EMPTY_SLOT, "InstSet::remove of absent entry");
            if cur == EMPTY_SLOT {
                return;
            }
            if cur == i {
                break;
            }
            idx = (idx + 1) & mask;
        }
        let mut hole = idx;
        let mut next = (hole + 1) & mask;
        loop {
            let (h, cur) = self.slots[next];
            if cur == EMPTY_SLOT {
                break;
            }
            let ideal = (h as usize) & mask;
            let dist_hole = hole.wrapping_sub(ideal) & mask;
            let dist_next = next.wrapping_sub(ideal) & mask;
            if dist_hole < dist_next {
                self.slots[hole] = (h, cur);
                hole = next;
            }
            next = (next + 1) & mask;
        }
        self.slots[hole] = (0, EMPTY_SLOT);
        self.len -= 1;
    }

    #[inline]
    fn clear(&mut self) {
        if self.len > 0 {
            self.slots.fill((0, EMPTY_SLOT));
            self.len = 0;
        }
    }
}

/// Precomputed per-function flags for [`Module::merge`]'s [`FIXED`] pass so
/// instruction loops compare integer IDs instead of matching `dx.op.` strings.
struct FixedFuncs {
    buf_load: Vec<bool>,
    annotate: Option<u32>,
    binding: Option<u32>,
}

/// Handle category for guarded same-BB `rawBufferLoad.i32(mask=1)` coalescing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CoalesceHandle {
    /// Host-managed fixed raw tables (`t252`, `t253`, `t255`): non-straddling.
    HostTable,
    /// `SLOT_MEMORY` (`t254`, 64 KiB pages) or a direct `heap_view_slot()`
    /// heap raw SRV: coalesce strictly inside one 16B-aligned granule.
    AlignedGranule16,
}

/// Precomputed per-function category for [`Module::usage`].
#[derive(Clone, Copy)]
enum UsageCall {
    Other,
    Wave,
    Heap,
    Atomic64,
    TypedLoad,
}

/// The blocks reached from the entry, each after the blocks that dominate
/// it, and each block's children in the dominator tree.
struct Tree {
    order: Vec<usize>,
    children: Vec<Vec<usize>>,
    /// Per block: the reached blocks that branch to it, once per edge.
    preds: Vec<Vec<usize>>,
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3): each block's
    // immediate dominator and its depth in the tree, for the passes ported from it that
    // place work before a loop or in a common dominator (2026-12-10). (Their `allow(dead_code)`
    // went once `PLACE` and `HOIST` read them, 2026-12-10.)
    idom: Vec<usize>,
    depth: Vec<usize>,
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3), unchanged (2026-12-10).
impl Tree {
    fn common(&self, mut a: usize, mut b: usize) -> usize {
        while a != b {
            if self.depth[a] >= self.depth[b] {
                a = self.idom[a];
            } else {
                b = self.idom[b];
            }
        }
        a
    }

    /// The block dominating a natural loop from outside, for each member
    /// of that loop. If loops nest, use the outermost one.
    fn loop_preheaders(&self) -> Vec<Option<usize>> {
        let mut headers = vec![None::<usize>; self.preds.len()];
        let mut seen = vec![usize::MAX; self.preds.len()];
        for &header in &self.order[1..] {
            let mut stack = Vec::new();
            for &tail in &self.preds[header] {
                if self.common(header, tail) == header {
                    stack.push(tail);
                }
            }
            if stack.is_empty() {
                continue;
            }
            stack.push(header);
            while let Some(b) = stack.pop() {
                if seen[b] == header {
                    continue;
                }
                seen[b] = header;
                if headers[b].is_none_or(|old| self.depth[header] < self.depth[old]) {
                    headers[b] = Some(header);
                }
                if b != header {
                    stack.extend(&self.preds[b]);
                }
            }
        }
        headers
            .into_iter()
            .map(|h| h.map(|h| self.idom[h]))
            .collect()
    }
}

// 2026-12-11 (round 4 upstream sync, upstream #5929, 5a5ff148): canonical
// comparisons, so `merge` and the dominated facts treat `b > a` as `a < b`.
// Placed after vodka's `Tree` helpers here; upstream has it right after `Tree`.
/// Canonical `(pred, a, b)` for comparison equivalence: symmetric predicates
/// order operands `a <= b`, and greater-than predicates flip to less-than by
/// swapping `(a, b)`. Preserves IEEE-754 NaN semantics for every float
/// predicate (ordered stays ordered, unordered stays unordered).
fn canonical_cmp(p: u8, a: V, b: V) -> (u8, V, V) {
    match p {
        pred::EQ
        | pred::NE
        | pred::OEQ
        | pred::UEQ
        | pred::ONE
        | pred::UNE
        | pred::ORD
        | pred::UNO => {
            if b < a {
                (p, b, a)
            } else {
                (p, a, b)
            }
        }
        pred::IUGT => (pred::IULT, b, a),
        pred::IUGE => (pred::IULE, b, a),
        pred::SGT => (pred::SLT, b, a),
        pred::SGE => (pred::SLE, b, a),
        pred::OGT => (pred::OLT, b, a),
        pred::OGE => (pred::OLE, b, a),
        pred::UGT => (pred::ULT, b, a),
        pred::UGE => (pred::ULE, b, a),
        _ => (p, a, b),
    }
}

/// The comparison that holds exactly when `p` does not (floats 0-15,
/// integers 32-41).
fn opposite(p: u8) -> u8 {
    match p {
        0..=15 => 15 - p,
        pred::EQ => pred::NE,
        pred::NE => pred::EQ,
        pred::IUGT => pred::IULE,
        pred::IULE => pred::IUGT,
        pred::IUGE => pred::IULT,
        pred::IULT => pred::IUGE,
        pred::SGT => pred::SLE,
        pred::SLE => pred::SGT,
        pred::SGE => pred::SLT,
        pred::SLT => pred::SGE,
        _ => {
            debug_assert!(false, "unexpected icmp predicate {p}");
            pred::SGE
        }
    }
}

/// What holds in the block being walked: values that are a known bit there
/// (direct-indexed by instruction ID: `0 = unknown, 1 = false, 2 = true`), and
/// comparisons (by their operands) with a known outcome, backed by flat undo
/// stacks to avoid per-block heap allocations during the dominator-tree walk.
struct Facts {
    bits: Vec<u8>,
    bits_undo: Vec<u32>,
    compares: FxHashMap<(u8, V, V), bool>,
    compares_undo: Vec<(u8, V, V)>,
    // (2026-12-10, from vodka (skuza-oss/vodka, GPL-3.0-or-later) at v0.5.2, its `opt.rs`
    // 528-571, for [`PEEPHOLES`]: pairs of i1 values of which one at least holds, smaller first,
    // with their undo stack; `Module::learn_or_pairs` makes them, `fold_with_facts` reads them)
    or_pairs: FxHashSet<(V, V)>,
    or_pairs_undo: Vec<(V, V)>,
}

// (2026-12-10, vodka's, its `opt.rs` 528: the set of `Facts::or_pairs`)
type FxHashSet<K> = std::collections::HashSet<K, std::hash::BuildHasherDefault<FxHasher>>;

impl Facts {
    fn new(num_insts: usize) -> Self {
        Self {
            bits: vec![0; num_insts],
            bits_undo: Vec::new(),
            compares: FxHashMap::default(),
            compares_undo: Vec::new(),
            or_pairs: FxHashSet::default(),
            or_pairs_undo: Vec::new(),
        }
    }

    // (2026-12-10) vodka's three, its `opt.rs` 555-571, unchanged.
    fn pair_key(a: V, b: V) -> (V, V) {
        if a <= b { (a, b) } else { (b, a) }
    }

    fn record_or_pair(&mut self, a: V, b: V) {
        if a == b {
            return;
        }
        let key = Self::pair_key(a, b);
        if self.or_pairs.insert(key) {
            self.or_pairs_undo.push(key);
        }
    }

    fn has_or_pair(&self, a: V, b: V) -> bool {
        self.or_pairs.contains(&Self::pair_key(a, b))
    }
}

/// What reads a value, for [`GUARDS`]: nothing, only where a select's condition holds (or
/// fails), or anything. From vodka (skuza-oss/vodka, GPL-3.0-or-later) c89b114, Antigravity
/// (its sprint 8), unchanged (2026-12-10).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Demand {
    #[default]
    Unused,
    When(V, bool),
    Always,
}

impl Demand {
    fn record(self, demands: &mut [Self], operand: V) {
        if let V::Inst(i) = operand {
            let previous = &mut demands[i as usize];
            if *previous == Self::Unused {
                *previous = self;
            } else if *previous != self && self != Self::Unused {
                *previous = Self::Always;
            }
        }
    }
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 { !0 } else { (1 << bits) - 1 }
}

/// `x` of `bits` bits as a signed number.
fn signed(bits: u32, x: u64) -> i64 {
    if bits < 64 && x >> (bits - 1) & 1 != 0 {
        (x | !mask(bits)) as i64
    } else {
        x as i64
    }
}

/// What `v` stands for after the replacements so far.
fn resolve(repl: &[Option<V>], mut v: V) -> V {
    while let V::Inst(i) = v {
        match repl[i as usize] {
            Some(r) => v = r,
            None => break,
        }
    }
    v
}

/// Replaces every value `op` reads by `f` of it.
fn map_operands(op: &mut Op, mut f: impl FnMut(V) -> V) {
    match op {
        Op::Bin(_, a, b) | Op::Cmp(_, a, b) | Op::Store(a, b) | Op::AtomicRmw(_, a, b) => {
            *a = f(*a);
            *b = f(*b);
        }
        Op::Cast(_, v) | Op::Extract(v, _) | Op::Load(v) => *v = f(*v),
        Op::Select(a, b, c) | Op::CmpXchg(a, b, c) => {
            *a = f(*a);
            *b = f(*b);
            *c = f(*c);
        }
        Op::Call(_, args) => args.iter_mut().for_each(|a| *a = f(*a)),
        Op::Phi(inc) => inc.iter_mut().for_each(|x| x.0 = f(x.0)),
        Op::Gep(_, p, idx) => {
            *p = f(*p);
            idx.iter_mut().for_each(|i| *i = f(*i));
        }
    }
}

/// What a call does besides returning its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    /// Nothing, and the result depends on the arguments alone for the whole
    /// run of the shader (arithmetic, handles, inputs, constant buffers,
    /// resource sizes).
    Pure,
    /// Nothing, but the result depends on memory a store may change
    /// (buffer and texture reads).
    Reads,
    /// Nothing, but the result depends on which lanes run the instruction
    /// (wave and quad operations).
    Lanes,
    /// Stores, atomics, barriers, outputs, discards: always kept.
    Writes,
}

pub(super) fn effect(f: &Func) -> Effect {
    let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
    match f.attr {
        Some(Attr::ReadNone) => Effect::Pure,
        // A shader cannot write a constant buffer or resize a resource.
        Some(Attr::ReadOnly)
            if name.starts_with("cbufferLoadLegacy") || name.starts_with("getDimensions") =>
        {
            Effect::Pure
        }
        Some(Attr::ReadOnly) if name.starts_with("wave") => Effect::Lanes,
        Some(Attr::ReadOnly) => Effect::Reads,
        // Declared with the attribute of calls that have effects, and have
        // none: they read the other lanes' values.
        _ if name.starts_with("wave") || name.starts_with("quad") => Effect::Lanes,
        _ => Effect::Writes,
    }
}

impl Module {
    /// Runs the clean-up passes named in `passes` ([`ALL`]: every one).
    pub(crate) fn optimise(&mut self, passes: u32) {
        // cmac-key:added-begin
        // (2026-12-18: first, as in vodka 0.7.7; nothing unless the lowering noted a product,
        // which it does with `FAST_MUL_LEGACY` named alone.)
        if passes & DEAD != 0 {
            self.relax_class_products();
        }
        // cmac-key:added-end
        // cmac-key:sibling-begin
        // cmac-key:new-work-begin tune
        // (2026-12-23, the learning plan's B1: a tuned program's hoist budget, `emit::tune`.)
        crate::emit::tune::hoist_begin();
        // cmac-key:new-work-end
        // cmac-key:sibling-end
        // (2026-12-10: made for every set of passes, and again wherever a pass has added a
        // function: the passes ported from vodka make calls of their own.)
        let mut effects = self.effects();
        let mut dead_clean = false;
        if passes & (MODULE & !DEAD & !BARRIERS & !GUARDS & !DISCARDS) != 0 {
            // Values merged in one round can make two joins the same in
            // the next (a loop's registers that only go round), and a
            // branch that goes one way leaves blocks with one way in.
            // `merge`, `retype_float_phis`, and `drop_dead_insts` change no
            // branch target, so the dominator tree holds until `prune` or
            // `simplify_cfg` changes the CFG.
            // (Upstream LarpCity #5460, taken 2026-12-10: eight rounds, with
            // `factor_select_i1` and `coalesce_raw_loads`. Both only read
            // the blocks' terminators, so this tree's kept dominator tree
            // holds across them too.)
            let mut tree = None;
            // (2026-12-11, the vodka ports merged onto upstream #5460: upstream's eight rounds,
            // with the effects made again at the top of a round where a pass ported from vodka
            // has added a function since.)
            for _ in 0..8 {
                if effects.len() != self.funcs.len() {
                    effects = self.effects();
                }
                let effects = effects.as_slice();
                // (What is finite is looked at again once a round has joined
                // the values it made the same: `legacy`.)
                self.nonfinite_cache = None;
                let mut changed = false;
                if passes & FOLD != 0 {
                    changed |= self.factor_select_i1();
                }
                changed |= self.merge(passes, effects, &mut tree);
                if passes & LOADS != 0 {
                    changed |= self.coalesce_raw_loads(effects);
                }
                // From vodka efcd2ae (#3145), where they follow the walk in every round:
                // [`SELECTS`]. They make instructions and change operands, no branch, so the
                // tree holds (2026-12-10). (2026-12-11: after upstream #5460's
                // `factor_select_i1` and `coalesce_raw_loads`, which also run in every round.)
                if passes & SELECTS != 0 {
                    changed |= self.simplify_select_trees();
                    changed |= self.narrow_guarded_selects();
                }
                let mut reached = None;
                if passes & FOLD != 0 {
                    changed |= self.retype_float_phis();
                    let pruned = self.prune();
                    changed |= pruned;
                    if changed {
                        dead_clean = false;
                    }
                    if passes & DEAD != 0 && !dead_clean {
                        // Drop dead ALU and unread phis first so dead diamonds
                        // become empty trampolines for `simplify_cfg`.
                        reached = Some(self.drop_dead_insts(effects));
                        dead_clean = true;
                    }
                    let simplified = self.simplify_cfg(reached);
                    if simplified {
                        dead_clean = false;
                    }
                    if pruned || simplified {
                        tree = None;
                    }
                    changed |= simplified;
                } else if changed {
                    dead_clean = false;
                }
                // The passes ported from vodka that follow the walk in a round. Any of them
                // may have made blocks, branches or functions (2026-12-10).
                if self.round_passes(passes) {
                    changed = true;
                    dead_clean = false;
                    tree = None;
                }
                if !changed {
                    break;
                }
            }
        }
        if effects.len() != self.funcs.len() {
            effects = self.effects();
        }
        // From vodka c89b114 (sprint 8): [`GUARDS`], once the rounds are done and what is dead
        // is gone (a reader that is dead must not count as one). What it changes is looked at
        // by one more walk, as in vodka (2026-12-10).
        if passes & (GUARDS | DEAD) == (GUARDS | DEAD) && !self.blocks.is_empty() {
            if !dead_clean {
                self.drop_dead_insts(&effects);
                dead_clean = true;
            }
            if self.remove_guarded_selects() {
                dead_clean = false;
                if passes & (FOLD | REUSE | FACTS | LOADS | FIXED) != 0 {
                    self.nonfinite_cache = None;
                    self.merge(passes, &effects, &mut None);
                }
            }
        }
        // The passes ported from vodka that run once after the rounds, then one more walk for
        // what they laid open, then the narrowing of the loads that are left: vodka's order
        // (2026-12-10).
        if !self.blocks.is_empty() {
            if self.after_rounds(passes) {
                dead_clean = false;
                if effects.len() != self.funcs.len() {
                    effects = self.effects();
                }
                if passes & (REUSE | FIXED) != 0 {
                    self.nonfinite_cache = None;
                    self.merge(passes & (REUSE | FIXED), &effects, &mut None);
                }
            }
            if passes & (NARROW | DEAD) == (NARROW | DEAD) {
                self.narrow_raw_loads();
                dead_clean = false;
            }
        }
        if passes & DEAD != 0 {
            // 2026-12-15. Rerun reachability even for an output-only edit.
            if passes & DISCARDS != 0 && self.simplify_discarded_outputs() {
                dead_clean = false;
            }
            if effects.len() != self.funcs.len() {
                effects = self.effects();
            }
            if !dead_clean {
                self.drop_dead_insts(&effects);
            }
            self.drop_unused_functions();
            self.drop_unused_tables();
        }
        // From vodka efcd2ae (#3145): after the dead code is gone, as there (2026-12-10).
        if passes & BARRIERS != 0 {
            self.dedup_barriers();
        }
    }

    /// The passes ported from vodka that follow the walk in each round, in the order of
    /// vodka's `optimise`: whether any of them changed the module. Nobody porting a pass
    /// needs to change this function: each pass has its call here already and a stub in its
    /// set's part of the file to fill (2026-12-10).
    fn round_passes(&mut self, passes: u32) -> bool {
        let mut changed = false;
        if passes & WIDE != 0 {
            changed |= self.coalesce_wide_raw_loads();
        }
        if passes & HOIST != 0 {
            changed |= self.hoist_loop_invariant();
            changed |= self.hoist_heap_handles();
        }
        if passes & WAVE_UNIFORM != 0 {
            changed |= self.fold_uniform_wave_reads();
            changed |= self.collapse_invariant_wave_waterfalls();
        }
        if passes & SCAN != 0 {
            changed |= self.rewrite_interval_scan_loops();
        }
        changed
    }

    /// The passes ported from vodka that run once after the rounds, in the order of vodka's
    /// `optimise`: whether any of them changed the module (a pass that cannot tell says it
    /// did). As [`Self::round_passes`]: the calls are here already (2026-12-10).
    fn after_rounds(&mut self, passes: u32) -> bool {
        let mut changed = false;
        if passes & PLACE != 0 {
            changed |= self.place_descriptors(passes & FOUR_LANE != 0);
        }
        // cmac-key:sibling-begin
        // cmac-key:new-work-begin tune
        // (2026-12-25, the cut plan's PO-K8: the place knob's atomic merge, after PLACE has made
        // the splat's table reads one.)
        if crate::emit::tune::merge_atomics() {
            changed |= self.merge_neighbour_atomics();
        }
        // cmac-key:new-work-end
        // cmac-key:sibling-end
        if passes & (DIAMONDS | DEAD) == (DIAMONDS | DEAD) {
            changed |= self.fold_simple_diamonds();
        }
        if passes & (IDIOMS | DEAD) == (IDIOMS | DEAD) {
            changed |= self.retype_float_joins();
            changed |= self.fold_quad_derivatives();
        }
        if passes & (FOLD | DEAD) == (FOLD | DEAD) {
            // 2026-12-16. FAST_FP or the narrowly scoped COLOR_MAD path.
            changed |= self.contract_non_strict_fmad();
        }
        if passes & RAW_READS != 0 {
            changed |= self.coalesce_raw_reads();
        }
        changed
    }

    // ==== SET 1 (memory and descriptors): WIDE, RAW_READS, NARROW, PLACE, FOUR_LANE, HOIST,
    // ==== DIAMONDS. New functions of this set go right below this line; the stubs are replaced
    // ==== by vodka's functions as each is ported (2026-12-10).

    // ---- what a loop or both sides of a branch compute alike: [`HOIST`] ----

    /// True if `idx` can execute in the loop preheader without altering faults or
    /// wave/quad semantics (`in_header`: block unconditionally executes whenever
    /// the loop header runs).
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3,
    /// "S3"), as it stands at v0.5.2, adapted in two places (2026-12-10):
    /// - vodka's `class` takes a read of the host's tables as pure; this tree's `class` does
    ///   not (yet), so the read is asked here by name ([`Self::is_host_table_read`]) and the
    ///   answer is vodka's;
    /// - a read that is pure only because nothing in the program writes what it reads (a
    ///   constant buffer's row, a size query, a constant table's element) moves only from the
    ///   header, as vodka moves the host tables' reads: from a block the loop runs only on some
    ///   paths it would run where the program never read, at a row or index the program may
    ///   have kept in range by that very path (a root view has no bounds). What computes
    ///   without reading memory (arithmetic, `ReadNone` operations, a handle of a literal
    ///   slot) moves from anywhere in the loop, as in vodka.
    fn is_hoistable_pure(&self, effects: &[Effect], idx: u32, in_header: bool) -> bool {
        let host_table = self.is_host_table_read(idx);
        if !host_table && self.class(effects, idx) != Effect::Pure {
            return false;
        }
        match &self.insts[idx as usize].op {
            Op::Bin(op, ..) => in_header || !matches!(op, Bin::SDiv | Bin::UDiv | Bin::URem),
            // (ours, above: a constant table's element)
            Op::Load(_) => in_header,
            Op::Call(f, args) => {
                let name = self.funcs[*f as usize].name.as_str();
                let short = name.strip_prefix("dx.op.").unwrap_or(name);
                if short.starts_with("deriv") {
                    return false;
                }
                if name == "dx.op.createHandleFromHeap" {
                    let non_uniform = args
                        .get(3)
                        .is_some_and(|&v| self.int_k(v) == Some((1, 1)));
                    if non_uniform {
                        return false;
                    }
                    return in_header || args.get(1).is_some_and(|&v| self.int_k(v).is_some());
                }
                if host_table {
                    return in_header;
                }
                // (ours, above: a constant buffer's row or a size query)
                if self.funcs[*f as usize].attr != Some(Attr::ReadNone) {
                    return in_header;
                }
                true
            }
            _ => true,
        }
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"), unchanged
    // (2026-12-10).
    fn operands_outside_loop(&self, def_block: &[usize], in_loop: &[bool], op: &Op) -> bool {
        let mut ok = true;
        for_each_operand(op, |v| {
            if let V::Inst(d) = v {
                let db = def_block[d as usize];
                if db == usize::MAX || in_loop[db] {
                    ok = false;
                }
            }
        });
        ok
    }

    /// [`REUSE`]: hoists pure loop-invariant instructions (handles, annotations,
    /// cbuffer/immutable-table loads, invariant address arithmetic) out of
    /// natural loops into their single unconditional preheader.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3,
    /// "S3"), as it stands at v0.5.2 (vodka runs it with [`REUSE`]; the bit [`HOIST`] is
    /// ours). Unchanged but for what [`Self::is_hoistable_pure`] says. Why it is exact: an
    /// instruction moves only to the block that dominates the loop and branches to its header
    /// and nowhere else, so it runs before the loop exactly when the loop is entered; it
    /// moves only if every operand is made outside the loop, so it gives the same value on
    /// every pass; and only if it reads nothing a store can change and asks nothing of the
    /// other lanes, so it gives that value at any place (2026-12-10).
    fn hoist_loop_invariant(&mut self) -> bool {
        let n = self.blocks.len();
        if n == 0 {
            return false;
        }
        let tree = self.dominator_tree();
        let effects = self.effects();
        let mut headers: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for &h in &tree.order {
            for &p in &tree.preds[h] {
                if Self::dominates(&tree.idom, h, p) {
                    headers.entry(h).or_default().push(p);
                }
            }
        }
        if headers.is_empty() {
            return false;
        }
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &p in &blk.phis {
                def_block[p as usize] = b;
            }
            for &id in &blk.body {
                def_block[id as usize] = b;
            }
        }
        let mut any_changed = false;
        // Innermost headers appear latest in reverse postorder; outer loops may
        // still inherit newly hoisted instructions, so iterate while progress holds.
        loop {
            let mut round_changed = false;
            for &h in tree.order.iter().rev() {
                let Some(tails) = headers.get(&h) else {
                    continue;
                };
                let preheader = tree.idom[h];
                if preheader == h
                    || preheader >= n
                    || !matches!(self.blocks[preheader].term, Some(Term::Br(t)) if t == h)
                {
                    continue;
                }
                let mut in_loop = vec![false; n];
                in_loop[h] = true;
                let mut work = Vec::new();
                for &t in tails {
                    if !in_loop[t] {
                        in_loop[t] = true;
                        work.push(t);
                    }
                }
                while let Some(b) = work.pop() {
                    for &p in &tree.preds[b] {
                        if p < n && !in_loop[p] {
                            in_loop[p] = true;
                            work.push(p);
                        }
                    }
                }
                if !tree.preds[h].iter().all(|&p| in_loop[p] || p == preheader) {
                    continue;
                }
                let loop_blocks: Vec<usize> = tree
                    .order
                    .iter()
                    .copied()
                    .filter(|&b| in_loop[b])
                    .collect();
                let mut hoisted = Vec::new();
                // cmac-key:sibling-begin
                // cmac-key:new-work-begin tune
                // (2026-12-25, the cut plan's PO-K1 step 3: hoist's view-read form, a tuned program's
                // shader-resource texel reads out of a loop that writes only group memory.)
                let views = crate::emit::tune::hoist_view_reads()
                    && self.loop_writes_group_memory_only(&effects, &loop_blocks);
                // cmac-key:new-work-end
                // cmac-key:sibling-end
                for &b in &loop_blocks {
                    let in_header = b == h;
                    let body = std::mem::take(&mut self.blocks[b].body);
                    let mut keep = Vec::with_capacity(body.len());
                    for id in body {
                        // cmac-key:sibling-begin
                        // cmac-key:new-work-begin tune
                        // (2026-12-25, PO-K1 step 3: `is_view_texel_read` says why it is exact.)
                        if views
                            && self.is_view_texel_read(id)
                            && self.operands_outside_loop(
                                &def_block,
                                &in_loop,
                                &self.insts[id as usize].op,
                            )
                            && crate::emit::tune::hoist_take()
                        {
                            crate::emit::tune::note_view_read(id);
                            def_block[id as usize] = preheader;
                            hoisted.push(id);
                            round_changed = true;
                            any_changed = true;
                            continue;
                        }
                        // cmac-key:new-work-end
                        // cmac-key:sibling-end
                        if self.is_hoistable_pure(&effects, id, in_header)
                            && self.operands_outside_loop(
                                &def_block,
                                &in_loop,
                                &self.insts[id as usize].op,
                            )
                        {
                            // cmac-key:sibling-begin
                            // cmac-key:new-work-begin tune
                            // (2026-12-25, P11-K1: a program `CMAC_AMD_GATHER_HOIST` takes moves
                            // arithmetic only, `gather_hoist::loop_take`; yes for any other.)
                            if !gather_hoist::loop_take(self, id) {
                                keep.push(id);
                                continue;
                            }
                            // (2026-12-23, B1: past a tuned program's budget it stays.)
                            if !crate::emit::tune::hoist_take() {
                                keep.push(id);
                                continue;
                            }
                            // cmac-key:new-work-end
                            // cmac-key:sibling-end
                            def_block[id as usize] = preheader;
                            hoisted.push(id);
                            round_changed = true;
                            any_changed = true;
                        } else {
                            keep.push(id);
                        }
                    }
                    self.blocks[b].body = keep;
                }
                if !hoisted.is_empty() {
                    self.blocks[preheader].body.extend(hoisted);
                }
            }
            if !round_changed {
                break;
            }
        }
        any_changed
    }

    // cmac-key:sibling-begin
    // cmac-key:new-work-begin tune
    /// 2026-12-25 (the cut plan's PO-K1 step 3, hoist's view-read form `emit::tune::Hoist::AllViews`).
    /// Whether `idx` is a texel read (`dx.op.textureLoad.*`) of a shader-resource texture: its
    /// handle annotated as a texture kind (1-9: 1D to cube array) with no unordered-access, ordered
    /// or coherent flag (`ResourceProperties` word 0 bits 12-15 clear). Such a view is never written
    /// while the program runs: D3D12 keeps a subresource in a read-only state or in unordered
    /// access for a dispatch, never both, so no lane of any group can change what it reads; a texel
    /// read never faults (past the view's end or through the null view it gives zeros, D3D12's
    /// bounds rule for descriptor views; textures have no root views) and reads no other lane, so it
    /// may run where the program did not run it. With [`Self::loop_writes_group_memory_only`] and
    /// every operand made outside the loop it gives in the preheader the value it gives on every
    /// pass: the move changes no bit the program writes.
    fn is_view_texel_read(&self, idx: u32) -> bool {
        let Op::Call(f, args) = &self.insts[idx as usize].op else {
            return false;
        };
        if !self.funcs[*f as usize].name.starts_with("dx.op.textureLoad.") {
            return false;
        }
        let Some(&V::Inst(handle)) = args.get(1) else {
            return false;
        };
        let Op::Call(annotate, a) = &self.insts[handle as usize].op else {
            return false;
        };
        if self.funcs[*annotate as usize].name != "dx.op.annotateHandle" {
            return false;
        }
        let Some(&V::Const(props)) = a.get(2) else {
            return false;
        };
        let Const::Aggregate(words) = &self.consts[props as usize].1 else {
            return false;
        };
        let Some(word) = words.first().and_then(|&w| self.int_k(V::Const(w))) else {
            return false;
        };
        let kind = word.1 & 0xff;
        (1..=9).contains(&kind) && word.1 & 0xf000 == 0
    }

    /// 2026-12-25 (PO-K1 step 3). Whether the loop of `blocks` writes no memory but group memory:
    /// its stores and atomics go to address space 3, and its only calls with effects are barriers
    /// (which change no memory). A texel read moves out of such a loop only
    /// ([`Self::is_view_texel_read`]); the loop's own writes cannot reach a texture view.
    fn loop_writes_group_memory_only(&self, effects: &[Effect], blocks: &[usize]) -> bool {
        let group = |ptr: V| matches!(self.types[self.type_of(ptr).0 as usize], TypeDef::Ptr(_, 3));
        blocks.iter().all(|&b| {
            self.blocks[b].body.iter().all(|&i| match &self.insts[i as usize].op {
                Op::Store(ptr, _) | Op::AtomicRmw(_, ptr, _) | Op::CmpXchg(ptr, _, _) => group(*ptr),
                Op::Call(f, _) => {
                    effects[*f as usize] != Effect::Writes
                        || self.funcs[*f as usize].name.starts_with("dx.op.barrier")
                }
                _ => true,
            })
        })
    }

    /// 2026-12-25 (the cut plan's PO-K8, the place knob's atomic merge `emit::tune::merge_atomics`).
    /// A splat's no-return atomics, merged across neighbouring lanes.
    ///
    /// The shape (CS_ReconstructSurfaces 11bbed94ee7a3243, a bilinear scatter): a chain of
    /// diamonds after one block `D`, each `from: br c, A, J` (or through an empty block to `J`),
    /// `A` the only write of its block an `atomicBinOp.i32` whose result nobody reads (umax, umin,
    /// imax, imin, or, and), `J` the next diamond's `from`. Every lane that runs `D` runs every
    /// `from`, and nothing enters the chain but through `D`. A pair is two such sites of one
    /// operation and one value on one view: `T` at `(x, y, z)` and `S` at `(x + 1, y, z)` (with the
    /// same clamp of the column, if any): the texel to the right of `T`'s, which in a smooth splat
    /// is the left-hand neighbour lane's `T` texel.
    ///
    /// In `D` each lane reads from the lane before it (`l`, lane index - 1 modulo 64) the address,
    /// guard and value of its `S`, and the lane before's place in `D` from a ballot: `M`, "`l` is
    /// in `D`, my `T` runs, `l`'s `S` runs, and their addresses are the same". With `M` the `T`
    /// atomic takes `op(v_T, v_S of l)`; each lane reads `M` back from the lane after it (`r`, whose
    /// `l` it is: the pairing is the same from both sides) and with it skips its own `S` block.
    ///
    /// Exact: the memory after the dispatch is a function of the multiset of (address, value)
    /// atomics alone, since the operations are commutative and associative and nobody reads their
    /// result; merging `(a, v1)` and `(a, v2)` into `(a, op(v1, v2))` keeps it (`op(op(m, v1), v2) =
    /// op(m, op(v1, v2))`; an address out of the view drops both or neither). Every lane decides
    /// with values that lane `l` and lane `r` made in `D`, where both run, and a lane not in `D`
    /// (or past a 32-lane wave's end) is never paired: its ballot bit is 0, and the reads of it are
    /// chosen by a select only where it is. The skipped `S` block holds no other write and no wave
    /// operation, and its join no phi. The view must be one: the two sites' handles are the same
    /// value or made alike of the same index. A second run finds no pair (`T`'s value is no longer
    /// `S`'s).
    fn merge_neighbour_atomics(&mut self) -> bool {
        #[derive(Clone, Copy)]
        struct Site {
            inst: u32,
            from: usize,
            join: usize,
            on_true: bool,
            cond: V,
            code: i64,
            handle: V,
            at: [V; 3],
            value: V,
        }
        let n = self.blocks.len();
        let effects = self.effects();
        let mut def_block = vec![usize::MAX; self.insts.len()];
        let mut uses = vec![0u32; self.insts.len()];
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for b in 0..n {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def_block[i as usize] = b;
            }
        }
        for b in 0..n {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        uses[d as usize] += 1;
                    }
                });
            }
            match self.blocks[b].term {
                Some(Term::Br(t)) => preds[t].push(b),
                Some(Term::CondBr(c, t, f)) => {
                    if let V::Inst(d) = c {
                        uses[d as usize] += 1;
                    }
                    preds[t].push(b);
                    if f != t {
                        preds[f].push(b);
                    }
                }
                _ => {}
            }
        }
        let mut sites: Vec<Site> = Vec::new();
        for b in 0..n {
            // (a chain's last site may end the program: its block returns, and the other way is
            // empty blocks to a return; `join` is then none, `usize::MAX`)
            let join = match self.blocks[b].term {
                Some(Term::Br(join)) => join,
                Some(Term::Ret) => usize::MAX,
                _ => continue,
            };
            let &[from] = preds[b].as_slice() else { continue };
            if !self.blocks[b].phis.is_empty() || join == b || (join != usize::MAX && !self.blocks[join].phis.is_empty()) {
                continue;
            }
            // the one write, and nothing that looks at other lanes
            let mut write = None;
            let mut plain = true;
            for &i in &self.blocks[b].body {
                match self.class(&effects, i) {
                    Effect::Writes if write.is_none() => write = Some(i),
                    Effect::Pure | Effect::Reads => {}
                    _ => plain = false,
                }
            }
            let (true, Some(inst)) = (plain, write) else { continue };
            let Op::Call(f, args) = &self.insts[inst as usize].op else { continue };
            if self.funcs[*f as usize].name != "dx.op.atomicBinOp.i32" || args.len() != 7 || uses[inst as usize] != 0 {
                continue;
            }
            let Some(code) = self.int_value(args[2]) else { continue };
            if !matches!(code, 1 | 2 | 4..=7) {
                continue;
            }
            let Some(Term::CondBr(cond, t, e)) = self.blocks[from].term else { continue };
            if t == e || (t != b && e != b) {
                continue;
            }
            let on_true = t == b;
            let other = if on_true { e } else { t };
            if join == usize::MAX {
                // (the other way: empty blocks without phis to a return, so skipping the block skips
                // only its atomic)
                let mut at = other;
                let mut ends = false;
                for _ in 0..8 {
                    let blk = &self.blocks[at];
                    if !blk.phis.is_empty() || !blk.body.is_empty() {
                        break;
                    }
                    match blk.term {
                        Some(Term::Ret) => {
                            ends = true;
                            break;
                        }
                        Some(Term::Br(next)) if next != at => at = next,
                        _ => break,
                    }
                }
                if !ends {
                    continue;
                }
                let at = [args[3], args[4], args[5]];
                sites.push(Site { inst, from, join, on_true, cond, code, handle: args[1], at, value: args[6] });
                continue;
            }
            let trampoline = other != join;
            if trampoline
                && !(preds[other] == [from]
                    && self.blocks[other].phis.is_empty()
                    && self.blocks[other].body.is_empty()
                    && matches!(self.blocks[other].term, Some(Term::Br(j)) if j == join))
            {
                continue;
            }
            let into_join = if trampoline { other } else { from };
            let mut want = [b, into_join];
            want.sort_unstable();
            let mut have = preds[join].clone();
            have.sort_unstable();
            if have != want {
                continue;
            }
            let at = [args[3], args[4], args[5]];
            sites.push(Site { inst, from, join, on_true, cond, code, handle: args[1], at, value: args[6] });
        }
        // the chains: a site's next is the site whose `from` is its join
        let mut chains: Vec<Vec<usize>> = Vec::new();
        for (k, s) in sites.iter().enumerate() {
            if sites.iter().any(|o| o.join == s.from) {
                continue;
            }
            let mut chain = vec![k];
            let mut at = *s;
            while let Some(next) = sites.iter().position(|o| o.from == at.join) {
                if chain.contains(&next) || chain.len() > 64 {
                    break;
                }
                chain.push(next);
                at = sites[next];
            }
            if chain.len() >= 2 {
                chains.push(chain);
            }
        }
        let mut note = crate::emit::tune::AtomicMergeNote::default();
        for chain in chains {
            // pairs (S, T): S at T's address one column on
            let mut taken = vec![false; chain.len()];
            let mut pairs: Vec<(Site, Site)> = Vec::new();
            for ti in 0..chain.len() {
                if taken[ti] {
                    continue;
                }
                let t = sites[chain[ti]];
                let found = (0..chain.len()).find(|&si| {
                    let s = sites[chain[si]];
                    si != ti
                        && !taken[si]
                        && s.code == t.code
                        && s.value == t.value
                        && self.same_value(s.handle, t.handle, 6)
                        && self.same_value(s.at[1], t.at[1], 4)
                        && self.same_value(s.at[2], t.at[2], 4)
                        && self.one_column_on(s.at[0], t.at[0])
                });
                if let Some(si) = found {
                    taken[ti] = true;
                    taken[si] = true;
                    pairs.push((sites[chain[si]], t));
                }
            }
            if pairs.is_empty() || pairs.len() > 16 {
                continue;
            }
            let d = sites[chain[0]].from;
            let mut region = vec![false; n];
            for &k in &chain {
                let s = sites[k];
                if s.join != usize::MAX {
                    region[s.join] = true;
                }
                region[def_block[s.inst as usize]] = true;
                if let Some(Term::CondBr(_, t, e)) = self.blocks[s.from].term {
                    region[t] = true;
                    region[e] = true;
                }
            }
            region[d] = false;
            // what each pair needs in `D`, made there of what `D` has
            let mut memo = FxHashMap::default();
            let mut made: Vec<[V; 9]> = Vec::new();
            let mut ok = true;
            for &(s, t) in &pairs {
                let mut row = [V::Const(0); 9];
                let wanted = [s.at[0], s.at[1], s.at[2], s.cond, s.value, t.at[0], t.at[1], t.at[2], t.cond];
                for (slot, v) in row.iter_mut().zip(wanted) {
                    match self.clone_into(v, d, &region, &def_block, &effects, &mut memo) {
                        Some(c) => *slot = c,
                        None => ok = false,
                    }
                }
                made.push(row);
            }
            if !ok {
                // (what was made is unread: the clean-up drops it)
                continue;
            }
            let i32t = self.int(32);
            let yes = self.bool(true);
            let no = self.bool(false);
            let (k0, k1, k31, k32, k63) = (self.i32(0), self.i32(1), self.i32(31), self.i32(32), self.i32(63));
            let lane = self.emit_dx_op(d, "waveGetLaneIndex", Attr::ReadOnly, i32t, 111, &[]);
            let up = self.bin(d, Bin::Add, lane, k63);
            let left = self.bin(d, Bin::And, up, k63);
            let on = self.bin(d, Bin::Add, lane, k1);
            let right = self.bin(d, Bin::And, on, k63);
            let four = self.named_struct("dx.types.fouri32", vec![i32t; 4]);
            let ballot = self.emit_dx_op(d, "waveActiveBallot", Attr::NoUnwind, four, 116, &[yes]);
            let low = self.extract(d, ballot, 0);
            let high = self.extract(d, ballot, 1);
            let active = |m: &mut Module, j: V| {
                let in_low = m.cmp(d, pred::IULT, j, k32);
                let word = m.select(d, in_low, low, high);
                let shift = m.bin(d, Bin::And, j, k31);
                let moved = m.bin(d, Bin::LShr, word, shift);
                let bit = m.bin(d, Bin::And, moved, k1);
                m.cmp(d, pred::NE, bit, k0)
            };
            let left_in = active(self, left);
            let right_in = active(self, right);
            let mut reads: FxHashMap<(V, V), V> = FxHashMap::default();
            let mut read = |m: &mut Module, x: V, from: V| {
                *reads
                    .entry((x, from))
                    .or_insert_with(|| m.emit_dx_op(d, "waveReadLaneAt.i32", Attr::NoUnwind, i32t, 117, &[x, from]))
            };
            let guard = |m: &mut Module, c: V, on_true: bool| if on_true { c } else { m.bin(d, Bin::Xor, c, yes) };
            // the guards of every `S`, a bit each, in one word
            let mut s_guards = k0;
            for (p, (&(s, _), row)) in pairs.iter().zip(&made).enumerate() {
                let g = guard(self, row[3], s.on_true);
                let bit = self.cast(d, Cast::ZExt, g, i32t);
                let kp = self.i32(p as u32);
                let at = self.bin(d, Bin::Shl, bit, kp);
                s_guards = self.bin(d, Bin::Or, s_guards, at);
            }
            let theirs = read(self, s_guards, left);
            let mut merged = k0;
            let mut values = Vec::new();
            for (p, (&(_, t), row)) in pairs.iter().zip(&made).enumerate() {
                let mut same = guard(self, row[8], t.on_true);
                for c in 0..3 {
                    let (sv, tv) = (row[c], row[5 + c]);
                    if self.undef_value(sv) && self.undef_value(tv) {
                        continue;
                    }
                    let l = read(self, sv, left);
                    let eq = self.cmp(d, pred::EQ, l, tv);
                    same = self.bin(d, Bin::And, same, eq);
                }
                let kbit = self.i32(1 << p);
                let g = self.bin(d, Bin::And, theirs, kbit);
                let runs = self.cmp(d, pred::NE, g, k0);
                same = self.bin(d, Bin::And, same, runs);
                // (only where lane `l` is in `D`: what was read of it means nothing elsewhere)
                let m = self.select(d, left_in, same, no);
                let lv = read(self, row[4], left);
                let both = self.combine_atomic(d, t.code, row[4], lv);
                values.push(self.select(d, m, both, row[4]));
                let bit = self.cast(d, Cast::ZExt, m, i32t);
                let kp = self.i32(p as u32);
                let at = self.bin(d, Bin::Shl, bit, kp);
                merged = self.bin(d, Bin::Or, merged, at);
            }
            let back = read(self, merged, right);
            let made_reads = reads.len() as u32;
            for (p, (&(s, t), value)) in pairs.iter().zip(values).enumerate() {
                let kbit = self.i32(1 << p);
                let g = self.bin(d, Bin::And, back, kbit);
                let set = self.cmp(d, pred::NE, g, k0);
                let given = self.select(d, right_in, set, no);
                // `S` runs as before, unless lane `r` took it
                let Some(Term::CondBr(c, a, e)) = self.blocks[s.from].term else { unreachable!("matched above") };
                let c2 = if s.on_true {
                    let keep = self.bin(s.from, Bin::Xor, given, yes);
                    self.bin(s.from, Bin::And, c, keep)
                } else {
                    self.bin(s.from, Bin::Or, c, given)
                };
                self.blocks[s.from].term = Some(Term::CondBr(c2, a, e));
                if let Op::Call(_, args) = &mut self.insts[t.inst as usize].op {
                    args[6] = value;
                }
                note.pairs += 1;
                note.sites += 2;
            }
            note.reads += made_reads;
        }
        if note.pairs == 0 {
            return false;
        }
        crate::emit::tune::note_atomic_merge(note);
        true
    }

    /// 2026-12-25 (PO-K8). Whether `a` and `b` are the same value: the same, or made alike (one
    /// operation, the same operands to `depth`) by pure operations, the host's table reads, or
    /// the handle calls (a handle made of the same index and properties names the same view).
    fn same_value(&self, a: V, b: V, depth: u32) -> bool {
        if a == b {
            return true;
        }
        let (V::Inst(x), V::Inst(y)) = (a, b) else { return false };
        if depth == 0 || self.insts[x as usize].ty != self.insts[y as usize].ty {
            return false;
        }
        let (ox, oy) = (&self.insts[x as usize].op, &self.insts[y as usize].op);
        let alike = match (ox, oy) {
            (Op::Bin(p, ..), Op::Bin(q, ..)) => p == q,
            (Op::Cast(p, _), Op::Cast(q, _)) => p == q,
            (Op::Cmp(p, ..), Op::Cmp(q, ..)) => p == q,
            (Op::Select(..), Op::Select(..)) => true,
            (Op::Extract(_, i), Op::Extract(_, j)) => i == j,
            (Op::Call(f, _), Op::Call(g, _)) if f == g => {
                let name = self.funcs[*f as usize].name.as_str();
                self.funcs[*f as usize].attr == Some(Attr::ReadNone)
                    || matches!(name, "dx.op.createHandleFromHeap" | "dx.op.annotateHandle" | "dx.op.createHandleFromBinding")
                    || (self.is_host_table_read(x) && self.is_host_table_read(y))
            }
            _ => false,
        };
        if !alike {
            return false;
        }
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        for_each_operand(ox, |v| xs.push(v));
        for_each_operand(oy, |v| ys.push(v));
        xs.len() == ys.len() && xs.iter().zip(&ys).all(|(&p, &q)| self.same_value(p, q, depth - 1))
    }

    /// 2026-12-25 (PO-K8). Whether the column `s` is `t + 1`: `add(t, 1)` (either order), each
    /// inside the same `umin` clamps (up to four, as the test shader's two) or none.
    fn one_column_on(&self, s: V, t: V) -> bool {
        let clamp = |v: V| self.op_of(v).and_then(|op| self.umin_limit(op));
        // (the same clamps on both, outermost first, as many as there are: up to four)
        let (mut s, mut t) = (s, t);
        for _ in 0..4 {
            match (clamp(s), clamp(t)) {
                (Some((s2, a)), Some((t2, b))) if a == b => (s, t) = (s2, t2),
                (None, None) => break,
                _ => return false,
            }
        }
        let Some(&Op::Bin(Bin::Add, a, b)) = self.op_of(s) else { return false };
        [(a, b), (b, a)].into_iter().any(|(one, base)| self.int_k(one) == Some((32, 1)) && self.same_value(base, t, 4))
    }

    /// 2026-12-25 (PO-K8). `v` as made in `d`: itself where it is made outside `region` (the
    /// chain's blocks after `D`, which only `D` enters, so whatever the chain uses from outside
    /// it is there in `D`), else a copy of its pure making, made at the end of `d` (`None` where
    /// that would read memory, divide, or look at other lanes).
    fn clone_into(
        &mut self,
        v: V,
        d: usize,
        region: &[bool],
        def_block: &[usize],
        effects: &[Effect],
        memo: &mut FxHashMap<u32, V>,
    ) -> Option<V> {
        let V::Inst(i) = v else { return Some(v) };
        let db = *def_block.get(i as usize)?;
        if db == usize::MAX {
            return None;
        }
        if !region[db] {
            return Some(v);
        }
        if let Some(&c) = memo.get(&i) {
            return Some(c);
        }
        if self.class(effects, i) != Effect::Pure {
            return None;
        }
        let mut op = self.insts[i as usize].op.clone();
        match &op {
            Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..) | Op::Gep(..) | Op::Phi(_) | Op::Load(_) => return None,
            Op::Call(f, _) if !self.funcs[*f as usize].name.starts_with("dx.op.") => return None,
            _ => {}
        }
        let mut operands = Vec::new();
        for_each_operand(&op, |x| operands.push(x));
        let mut mapped = Vec::with_capacity(operands.len());
        for x in operands {
            mapped.push(self.clone_into(x, d, region, def_block, effects, memo)?);
        }
        let mut it = mapped.into_iter();
        map_operands(&mut op, |_| it.next().expect("one value per operand"));
        let ty = self.insts[i as usize].ty;
        let c = self.push(d, ty, op);
        memo.insert(i, c);
        Some(c)
    }

    /// 2026-12-25 (PO-K8). `op(a, b)` of an `atomicBinOp` code (1 and, 2 or, 4 imin, 5 imax,
    /// 6 umin, 7 umax), made in `d`.
    fn combine_atomic(&mut self, d: usize, code: i64, a: V, b: V) -> V {
        let i32t = self.int(32);
        match code {
            1 => self.bin(d, Bin::And, a, b),
            2 => self.bin(d, Bin::Or, a, b),
            // DXIL's binary IMax 37, IMin 38, UMax 39, UMin 40
            4 => self.emit_dx_op(d, "binary.i32", Attr::ReadNone, i32t, 38, &[a, b]),
            5 => self.emit_dx_op(d, "binary.i32", Attr::ReadNone, i32t, 37, &[a, b]),
            6 => self.emit_dx_op(d, "binary.i32", Attr::ReadNone, i32t, 40, &[a, b]),
            _ => self.emit_dx_op(d, "binary.i32", Attr::ReadNone, i32t, 39, &[a, b]),
        }
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    /// Whether an integer division or remainder `op` by `by`, of type `ty`, could fault where
    /// the program did not run it: unless `by` is a constant other than 0 (and, dividing
    /// signed, other than -1, whose quotient of the least number overflows). A float one
    /// never faults. Ours, for [`Self::hoist_heap_handles`], which runs a handle's index
    /// where the program may not have (2026-12-10).
    fn division_may_fault(&self, op: Bin, ty: Ty, by: V) -> bool {
        let Some(bits) = self.int_bits(ty) else {
            return false;
        };
        match op {
            Bin::UDiv | Bin::URem => !matches!(self.int_k(by), Some((_, k)) if k != 0),
            Bin::SDiv => {
                !matches!(self.int_k(by), Some((_, k)) if k != 0 && k != mask(bits))
            }
            _ => false,
        }
    }

    /// [`REUSE`]: hoists duplicate pure `createHandleFromHeap` / `annotateHandle`
    /// chains across sibling branches to their lowest common dominator when all
    /// operands already dominate that block, then lets `merge()` deduplicate them.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3,
    /// "S3"), as it stands at v0.5.2 (vodka runs it with [`REUSE`]; the bit [`HOIST`] is
    /// ours), adapted in two places (2026-12-10): its `Key` is this tree's
    /// [`DescriptorKey`] ([`Self::descriptor_key`], vodka's `key_of`), and an integer
    /// division or remainder in a handle's index moves only where it cannot fault
    /// ([`Self::division_may_fault`]; vodka moves any). Why it is exact: the copies are the
    /// same pure operation on the same operands, each of which is made in a block that
    /// dominates the common one, so the one made there gives each copy's value; it reads no
    /// memory (a handle is made, not used: the heap index the lowering gives a uniform handle
    /// is clamped to the heap, `lower.rs` `heap_index`), and a uniform handle's index is a
    /// value of the wave's scalars, the same for every lane wherever it is made.
    fn hoist_heap_handles(&mut self) -> bool {
        // cmac-key:sibling-begin
        // cmac-key:new-work-begin tune
        // (2026-12-25, P11-K1: not in a program `CMAC_AMD_GATHER_HOIST` takes, which moves
        // arithmetic only, `gather_hoist::skip_handles`.)
        if gather_hoist::skip_handles() {
            return false;
        }
        // cmac-key:new-work-end
        // cmac-key:sibling-end
        let effects = self.effects();
        let is_pure_handle_op = |id: u32| -> bool {
            if self.class(&effects, id) != Effect::Pure {
                return false;
            }
            let inst = &self.insts[id as usize];
            match &inst.op {
                // (ours: no division that could fault, above)
                Op::Bin(op, _, by) => !self.division_may_fault(*op, inst.ty, *by),
                Op::Cmp(..) | Op::Select(..) | Op::Cast(..) => true,
                Op::Call(f, args) => {
                    let f = &self.funcs[*f as usize];
                    f.attr == Some(Attr::ReadNone)
                        && (f.name != "dx.op.createHandleFromHeap"
                            || args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0))))
                }
                _ => false,
            }
        };

        let mut needed = vec![false; self.insts.len()];
        let mut work = Vec::new();
        for blk in &self.blocks {
            for &id in &blk.body {
                if let Op::Call(f, args) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.createHandleFromHeap"
                    && args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0)))
                    && !needed[id as usize]
                {
                    needed[id as usize] = true;
                    work.push(id);
                }
            }
        }
        if work.is_empty() {
            return false;
        }
        while let Some(id) = work.pop() {
            for_each_operand(&self.insts[id as usize].op, |v| {
                if let V::Inst(u) = v
                    && !needed[u as usize]
                    && is_pure_handle_op(u)
                {
                    needed[u as usize] = true;
                    work.push(u);
                }
            });
        }
        for blk in &self.blocks {
            for &id in &blk.body {
                if let Op::Call(f, args) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.annotateHandle"
                    && let Some(&V::Inst(h)) = args.get(1)
                    && needed[h as usize]
                {
                    needed[id as usize] = true;
                }
            }
        }

        let mut any_changed = false;
        for _ in 0..8 {
            let tree = self.dominator_tree();
            if tree.order.len() < 3 {
                break;
            }
            let n = self.blocks.len();
            let mut depth = vec![0usize; n];
            for &b in tree.order.iter().skip(1) {
                depth[b] = depth[tree.idom[b]] + 1;
            }
            let lca_of = |mut a: usize, mut b: usize| -> usize {
                while depth[a] > depth[b] {
                    a = tree.idom[a];
                }
                while depth[b] > depth[a] {
                    b = tree.idom[b];
                }
                while a != b {
                    a = tree.idom[a];
                    b = tree.idom[b];
                }
                a
            };

            let mut def_block = vec![usize::MAX; self.insts.len()];
            for &b in &tree.order {
                for &id in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                    def_block[id as usize] = b;
                }
            }

            let mut index_by_key: FxHashMap<DescriptorKey, usize> = FxHashMap::default();
            let mut groups: Vec<Vec<(usize, u32)>> = Vec::new();
            for &b in &tree.order {
                if b == 0 {
                    continue;
                }
                for &id in &self.blocks[b].body {
                    if !needed[id as usize] {
                        continue;
                    }
                    let Some(key) = self.descriptor_key(&self.insts[id as usize]) else {
                        continue;
                    };
                    if let Some(&gi) = index_by_key.get(&key) {
                        groups[gi].push((b, id));
                    } else {
                        index_by_key.insert(key, groups.len());
                        groups.push(vec![(b, id)]);
                    }
                }
            }

            let mut move_out = vec![false; self.insts.len()];
            let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
            let mut hoist_to: Vec<Vec<u32>> = vec![Vec::new(); n];
            let mut round_changed = false;

            for occs in groups {
                if occs.len() < 2 {
                    continue;
                }
                let first_b = occs[0].0;
                if occs.iter().all(|&(b, _)| b == first_b) {
                    continue;
                }
                let lca = occs.iter().skip(1).fold(first_b, |acc, &(b, _)| lca_of(acc, b));
                if occs.iter().any(|&(b, _)| b == lca) {
                    continue;
                }
                let rep = occs[0].1;
                let mut ready = true;
                for_each_operand(&self.insts[rep as usize].op, |v| {
                    if let V::Inst(op) = v {
                        let db = def_block[op as usize];
                        if db == usize::MAX || !Self::dominates(&tree.idom, db, lca) {
                            ready = false;
                        }
                    }
                });
                if !ready {
                    continue;
                }
                move_out[rep as usize] = true;
                hoist_to[lca].push(rep);
                for &(_, other) in &occs[1..] {
                    repl[other as usize] = Some(V::Inst(rep));
                }
                round_changed = true;
            }

            if !round_changed {
                break;
            }
            any_changed = true;
            for &b in &tree.order {
                self.blocks[b]
                    .body
                    .retain(|&id| !move_out[id as usize] && repl[id as usize].is_none());
                if !hoist_to[b].is_empty() {
                    self.blocks[b].body.extend(hoist_to[b].iter().copied());
                }
            }
            for blk in &mut self.blocks {
                for &id in blk.phis.iter().chain(&blk.body) {
                    map_operands(&mut self.insts[id as usize].op, |v| resolve(&repl, v));
                }
                if let Some(Term::CondBr(c, t, f)) = blk.term {
                    blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
                }
            }
        }
        any_changed
    }

    // ---- the descriptor expressions: [`PLACE`], [`FOUR_LANE`] ----

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3, "S3"):
    // vodka's `key_of`, under its own name here because this tree has no `Key` (upstream's
    // `InstSet` numbers the values in `merge`); `place_descriptors` and `hoist_heap_handles` key
    // their expressions with it. Unchanged otherwise (2026-12-10).
    fn descriptor_key(&self, inst: &super::Inst) -> Option<DescriptorKey> {
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                // Integer sums, products and bit operations whichever way
                // round; float ones commute when fast_fp is enabled.
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && (self.int_bits(inst.ty).is_some()
                        || (self.fast_fp && matches!(self.types[inst.ty.0 as usize], TypeDef::Float)));
                let (a, b) = if commutes && b < a {
                    (*b, *a)
                } else {
                    (*a, *b)
                };
                DescriptorKey::Bin(*op as u8, a, b)
            }
            Op::Cast(op, v) => DescriptorKey::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => DescriptorKey::Cmp(*p, *a, *b),
            Op::Select(c, t, f) => DescriptorKey::Select(*c, *t, *f),
            Op::Extract(a, n) => DescriptorKey::Extract(*a, *n),
            Op::Call(f, args) => {
                let mut key_args = args.clone();
                let name = self.funcs[*f as usize].name.as_str();
                let opcode = key_args.first().and_then(|&v| self.int_value(v));
                let commutes = matches!(
                    (name, key_args.len(), opcode),
                    ("dx.op.binary.i32", 3, Some(37..=40))
                        | ("dx.op.tertiary.i32", 4, Some(48 | 49))
                ) || (self.fast_fp
                    && matches!(
                        (name, key_args.len(), opcode),
                        ("dx.op.binary.f32", 3, Some(35 | 36))
                            | ("dx.op.tertiary.f32", 4, Some(46))
                    ));
                if commutes && key_args[2] < key_args[1] {
                    key_args.swap(1, 2);
                }
                DescriptorKey::Call(*f, key_args)
            }
            Op::Gep(ty, p, idx) => DescriptorKey::Gep(*ty, *p, idx.clone()),
            Op::Load(p) => DescriptorKey::Load(*p),
            _ => return None,
        })
    }

    /// Whether this instruction can be used in a speculative, draw-invariant
    /// computation once its operands are proved invariant. The result marks
    /// instructions worth moving on their own and the unused raw coordinate.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3,
    /// "S3"), with 6d08b4d's four-lane table reads (OceanDrive) behind `four_lane`
    /// ([`FOUR_LANE`]; without it one dword, as 513dffb). Why a moved read is safe in this
    /// tree: `t<SLOT_TABLES>` is a view of the host list's scratch chunk in a one-view table
    /// (`cmac-gpu` `draw.rs`, so it has bounds of its own) that the shader never writes, and
    /// the slots it reads at a literal offset are filled for the draw; the stride and shift
    /// tables are root views without bounds, `SLOT_STRIDES_COUNT` dwords each (`cmac-gpu`
    /// `descriptor/host.rs`), so a read of them moves only where its address is proved below
    /// that, as the lowering's clamp of the heap index makes it (2026-12-10).
    fn descriptor_op(&self, i: u32, four_lane: bool) -> Option<(bool, Option<V>)> {
        let inst = &self.insts[i as usize];
        let helper = Some((false, None));
        let target = Some((true, None));
        match &inst.op {
            Op::Bin(Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor, ..)
                if self.int_bits(inst.ty).is_some() =>
            {
                helper
            }
            Op::Bin(Bin::Shl | Bin::LShr | Bin::AShr, _, amount)
                if self
                    .int_k(*amount)
                    .is_some_and(|(bits, k)| k < u64::from(bits)) =>
            {
                helper
            }
            Op::Cast(Cast::Bitcast | Cast::Trunc | Cast::ZExt | Cast::SExt, _)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..) => helper,
            Op::Call(f, args) => match (self.funcs[*f as usize].name.as_str(), &args[..]) {
                (
                    "dx.op.rawBufferLoad.f32" | "dx.op.rawBufferLoad.i32",
                    [_, h, at, unused, load_mask, _],
                ) if self.undef_value(*unused) && at != unused => {
                    let slot = self.host_table_slot(*h)?;
                    let safe = if slot == SLOT_TABLES {
                        // (vodka 6d08b4d: up to four dwords; 513dffb: one)
                        let lanes_ok = if four_lane {
                            matches!(self.int_k(*load_mask), Some((8, 1 | 3 | 7 | 15)))
                        } else {
                            self.int_k(*load_mask) == Some((8, 1))
                        };
                        lanes_ok && self.fixed_table_offset(*at)
                    } else {
                        // The full stride/shift SRV is allocated once. The
                        // translator clamps the heap index to that range.
                        let lanes = self.int_k(*load_mask)?.1.count_ones();
                        lanes > 0
                            && self.unsigned_max(*at, 32, 8)
                                <= 4 * u64::from(crate::emit::shader::SLOT_STRIDES_COUNT - lanes)
                    };
                    safe.then_some((true, Some(*unused)))
                }
                ("dx.op.cbufferLoadLegacy.i32", _) if self.userdata_row(V::Inst(i)) => helper,
                ("dx.op.createHandleFromBinding", [_, _, index, uniform])
                    if self.int_k(*index).is_some() && self.int_k(*uniform) == Some((1, 0)) =>
                {
                    helper
                }
                ("dx.op.binary.i32", [opcode, _, _])
                    if matches!(self.int_k(*opcode), Some((32, 37..=40))) =>
                {
                    helper
                }
                ("dx.op.createHandleFromHeap", [_, _, _, uniform])
                    if self.int_k(*uniform) == Some((1, 0)) =>
                {
                    target
                }
                ("dx.op.annotateHandle", [_, handle, _]) => Some((
                    self.call_args(*handle, "dx.op.createHandleFromHeap")
                        .is_some(),
                    None,
                )),
                // cmac-key:sibling-begin
                // cmac-key:new-work-begin tune
                // 2026-12-25 (the cut plan's X5, L-K4 Fix A / G-K9 (b)): inside a tuned scope whose
                // place knob is `FirstLane` (AMD only, `tune::place_first_lane`), the first-lane read
                // an AMD host puts in front of a pixel program's heap index (`shader.rs`
                // `heap_handle`, the amdxc guard of #151/#636) is a helper, so the index, the
                // first-lane read, the clamp and the handle move together out of loops and merge.
                // The read is never dropped (IDIOMS' `keep_rlf` and WAVE_UNIFORM's fold still keep
                // it). Exact: the walk numbers a call only once its operand `x` is numbered, that is
                // draw-invariant (constants, fixed-offset host table reads, user-data rows), so every
                // lane of the draw holds the same `x` and the read gives `x` wherever a live lane runs
                // it; the new place dominates the old, so every live lane that ran the old one runs
                // the new one first. Where only helper lanes run it (a speculated block), the value
                // is unobserved: the handle it makes is used only where the old one was, and the
                // heap clamp after it keeps any index in the heap.
                ("dx.op.waveReadLaneFirst.i32", [opcode, _])
                    if self.int_k(*opcode) == Some((32, 118))
                        && crate::emit::tune::place_first_lane() =>
                {
                    helper
                }
                // cmac-key:new-work-end
                // cmac-key:sibling-end
                _ => None,
            },
            _ => None,
        }
    }

    /// Value-number host table and uniform heap-handle expressions across
    /// the whole function. Only constants and previously proved operands
    /// participate, so a loop phi, a lane read or a program buffer read
    /// stops motion through every expression depending on it.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, Antigravity (its sprint 3,
    /// "S3"; vodka runs it with [`FIXED`], the bit [`PLACE`] is ours), unchanged but for
    /// `four_lane` ([`FOUR_LANE`], passed to [`Self::descriptor_op`]) and the answer whether
    /// anything moved (2026-12-10).
    fn place_descriptors(&mut self, four_lane: bool) -> bool {
        let tree = self.dominator_tree();
        let preheader = tree.loop_preheaders();
        let outside_loops = |mut b: usize| {
            while let Some(p) = preheader[b] {
                b = p;
            }
            b
        };
        let mut keys = std::collections::HashMap::new();
        let mut values = Vec::<DescriptorValue>::new();
        let mut numbers = vec![None::<usize>; self.insts.len()];
        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                let Some((target, unused)) = self.descriptor_op(i, four_lane) else {
                    continue;
                };
                let mut canonical = self.insts[i as usize].clone();
                let mut invariant = true;
                map_operands(&mut canonical.op, |v| match v {
                    V::Const(_) if !self.undef_value(v) || Some(v) == unused => v,
                    V::Inst(j) if numbers[j as usize].is_some() => {
                        V::Inst(values[numbers[j as usize].unwrap()].inst)
                    }
                    _ => {
                        invariant = false;
                        v
                    }
                });
                if !invariant {
                    continue;
                }
                let key = self.descriptor_key(&canonical).expect("descriptor expression key");
                let n = *keys.entry(key).or_insert_with(|| {
                    let n = values.len();
                    values.push(DescriptorValue {
                        inst: i,
                        common: b,
                        move_to: None,
                        across_blocks: false,
                    });
                    n
                });
                numbers[i as usize] = Some(n);
                let value = &mut values[n];
                value.across_blocks |= b != value.common;
                value.common = tree.common(b, value.common);
                if target && (value.across_blocks || preheader[b].is_some()) {
                    value.move_to = Some(value.common);
                }
            }
        }

        // Visit users before their operands. Each operand must dominate
        // both its original occurrences and the new place of its user.
        for n in (0..values.len()).rev() {
            let value = &values[n];
            if value.move_to.is_none() {
                continue;
            }
            let i = value.inst;
            let at = outside_loops(value.common);
            values[n].move_to = Some(at);
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(i) = v {
                    let operand = &mut values[numbers[i as usize].expect("invariant operand")];
                    operand.common = tree.common(operand.common, at);
                    operand.move_to = Some(operand.common);
                }
            });
        }
        // cmac-key:sibling-begin
        // cmac-key:new-work-begin tune
        // 2026-12-25 (the cut plan's X5): with the first-lane form, what it did to this program's
        // first-lane reads, for the black box (`tune::note_first_lane`: placed, merged, left).
        if crate::emit::tune::place_first_lane() {
            let mut counts = [0u32; 3];
            for blk in &self.blocks {
                for &i in &blk.body {
                    if self.wave_rlf_arg(V::Inst(i)).is_none() {
                        continue;
                    }
                    let k = match numbers[i as usize].map(|n| &values[n]) {
                        Some(v) if v.move_to.is_some() && v.inst == i => 0,
                        Some(v) if v.move_to.is_some() => 1,
                        _ => 2,
                    };
                    counts[k] += 1;
                }
            }
            crate::emit::tune::note_first_lane(counts);
        }
        // cmac-key:new-work-end
        // cmac-key:sibling-end
        if values.iter().all(|v| v.move_to.is_none()) {
            return false;
        }

        // Emit moved expressions in dependency order before the old body.
        // Phis stay at block entry. Every operand can now use its canonical
        // instruction, including uses from sibling blocks and on phi edges.
        let mut prefix = vec![Vec::new(); self.blocks.len()];
        let mut repl = vec![None; self.insts.len()];
        for value in &values {
            if let Some(b) = value.move_to {
                prefix[b].push(value.inst);
            }
        }
        for &b in &tree.order {
            let mut body = std::mem::take(&mut prefix[b]);
            for i in self.blocks[b].body.drain(..) {
                if let Some(n) = numbers[i as usize]
                    && values[n].move_to.is_some()
                {
                    if values[n].inst != i {
                        repl[i as usize] = Some(V::Inst(values[n].inst));
                    }
                } else {
                    body.push(i);
                }
            }
            self.blocks[b].body = body;
        }
        self.rewrite_values(&repl);
        true
    }

    /// Folds small two-arm diamonds whose memory ops were hoisted out by
    /// `place_descriptors` (such as `in_heap` view-shift diamonds leaving
    /// only `extractvalue` or `slt(entry, 0)` joins) into branchless `select`s
    /// (OceanDrive 73a5cfdb78).
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6d08b4d, which took it from OceanDrive
    /// 73a5cfdb78 (vodka runs it with [`FIXED`], [`FOLD`] and [`DEAD`]; the bit [`DIAMONDS`]
    /// is ours). Vodka's code unchanged but for two things (2026-12-10): it says whether it
    /// folded anything, and what it leaves (a block that now runs straight into the join) is
    /// joined by this tree's `simplify_cfg`, which does what vodka's `merge_linear_blocks`
    /// does after it there. Why it is exact: both arms hold only arithmetic, casts, compares,
    /// selects and extracts, no division, so running both cannot fault or read or write
    /// anything; a value of an arm is read only by the join (the arm dominates nothing else),
    /// and the join's value is now the select of the arm's value on the branch's own
    /// condition, which every lane computes for itself. Only arms of one block each, with no
    /// join of their own and no other way in, of four instructions between them at most.
    fn fold_simple_diamonds(&mut self) -> bool {
        let mut folded = false;
        for _ in 0..8 {
            if self.blocks.len() < 3 {
                break;
            }
            let reached = self.reached();
            let mut incoming_edges = vec![0usize; self.blocks.len()];
            for (b, block) in self.blocks.iter().enumerate() {
                if !reached[b] {
                    continue;
                }
                for &to in successors(block.term).iter() {
                    incoming_edges[to] += 1;
                }
            }
            let mut touched = vec![false; self.blocks.len()];
            let mut repl = vec![None; self.insts.len()];
            let mut changed = false;

            for entry in 0..self.blocks.len() {
                if !reached[entry] || touched[entry] {
                    continue;
                }
                let Some(Term::CondBr(cond, t, f)) = self.blocks[entry].term else {
                    continue;
                };
                if t == f {
                    continue;
                }
                let is_arm = |b: usize, m: usize, incoming: &[usize], touched: &[bool]| {
                    b != 0
                        && b != entry
                        && b != m
                        && !touched[b]
                        && incoming[b] == 1
                        && self.blocks[b].phis.is_empty()
                        && matches!(self.blocks[b].term, Some(Term::Br(x)) if x == m)
                };

                let Some(Term::Br(m)) = self.blocks[t].term else {
                    continue;
                };
                if m == 0
                    || m == entry
                    || touched[m]
                    || !is_arm(t, m, &incoming_edges, &touched)
                    || !is_arm(f, m, &incoming_edges, &touched)
                {
                    continue;
                }

                let pure_inst = |i: u32| {
                    matches!(
                        &self.insts[i as usize].op,
                        Op::Extract(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..)
                    ) || matches!(
                        &self.insts[i as usize].op,
                        Op::Bin(op, ..)
                            if !matches!(op, Bin::SDiv | Bin::UDiv | Bin::URem)
                    )
                };
                let tb = &self.blocks[t].body;
                let fb = &self.blocks[f].body;
                if tb.len() + fb.len() > 4
                    || !tb.iter().all(|&i| pure_inst(i))
                    || !fb.iter().all(|&i| pure_inst(i))
                {
                    continue;
                }
                let has_extract = tb
                    .iter()
                    .chain(fb.iter())
                    .any(|&i| matches!(self.insts[i as usize].op, Op::Extract(..)));
                let is_in_heap_cmp = matches!(
                    self.op_of(cond),
                    Some(&Op::Cmp(pred::SLT, _, zero)) if self.int_k(zero) == Some((32, 0))
                );
                if !has_extract && !is_in_heap_cmp {
                    continue;
                }

                let mut phi_pairs = Vec::with_capacity(self.blocks[m].phis.len());
                let mut phis_ok = true;
                for &p in &self.blocks[m].phis {
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        phis_ok = false;
                        break;
                    };
                    let vt = incoming.iter().rfind(|&&(_, from)| from == t).map(|&(v, _)| v);
                    let vf = incoming.iter().rfind(|&&(_, from)| from == f).map(|&(v, _)| v);
                    let (Some(vt), Some(vf)) = (vt, vf) else {
                        phis_ok = false;
                        break;
                    };
                    let ty = self.insts[p as usize].ty;
                    let select_legal = matches!(
                        self.types[ty.0 as usize],
                        TypeDef::Int(_) | TypeDef::Float | TypeDef::Double
                    );
                    if vt != vf && !select_legal {
                        phis_ok = false;
                        break;
                    }
                    phi_pairs.push((p, vt, vf));
                }
                if !phis_ok {
                    continue;
                }

                let arm_t = std::mem::take(&mut self.blocks[t]);
                self.blocks[entry].body.extend(arm_t.body);
                let arm_f = std::mem::take(&mut self.blocks[f]);
                self.blocks[entry].body.extend(arm_f.body);
                touched[t] = true;
                touched[f] = true;

                let mut remaining_phis = Vec::new();
                for (p, vt, vf) in phi_pairs {
                    let sel = if vt == vf { vt } else { self.select(entry, cond, vt, vf) };
                    let Op::Phi(incoming) = &mut self.insts[p as usize].op else {
                        unreachable!()
                    };
                    incoming.retain(|&(_, from)| reached[from] && from != t && from != f);
                    if incoming.is_empty() {
                        repl[p as usize] = Some(sel);
                    } else {
                        incoming.push((sel, entry));
                        remaining_phis.push(p);
                    }
                }
                self.blocks[m].phis = remaining_phis;
                self.blocks[entry].term = Some(Term::Br(m));
                incoming_edges[m] = incoming_edges[m].saturating_sub(1);
                touched[entry] = true;
                touched[m] = true;
                changed = true;
            }

            if !changed {
                break;
            }
            folded = true;
            if repl.iter().any(Option::is_some) {
                repl.resize(self.insts.len(), None);
                self.rewrite_values(&repl);
            }
        }
        // (ours: vodka's `merge_linear_blocks` after it, here the tree's own join of a block
        // with its only successor)
        if folded {
            self.simplify_cfg(None);
        }
        folded
    }

    // ---- the raw loads: [`WIDE`], [`RAW_READS`], [`NARROW`] ----

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) def3cc7 and 175d868, unchanged: this set's own copies of two readers
    // SET A ports under their own names (`low_zero_bits`, `nonwrapping_max_sum`); one copy goes when
    // the sets are joined (2026-12-10).
    fn set1_low_zero_bits(&self, v: V) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return (k as u32).trailing_zeros();
        }
        let V::Inst(id) = v else {
            return 0;
        };
        match &self.insts[id as usize].op {
            Op::Bin(Bin::Shl, _, s) => self.int_k(*s).map_or(0, |(_, k)| k.min(32) as u32),
            Op::Bin(Bin::Mul | Bin::And, a, b) => {
                let za = self.int_k(*a).map_or(0, |(_, k)| (k as u32).trailing_zeros());
                let zb = self.int_k(*b).map_or(0, |(_, k)| (k as u32).trailing_zeros());
                za.max(zb)
            }
            _ => 0,
        }
    }

    /// The sum in UMax(sum, term) is already at least term if it cannot wrap.
    fn set1_nonwrapping_max_sum(&self, op: &Op) -> Option<V> {
        let (a, b) = self.binary_i32_operands(op, 39)?;
        for (sum, term) in [(a, b), (b, a)] {
            if let Some(&Op::Bin(Bin::Add, x, y)) = self.op_of(sum)
                && (term == x || term == y)
                && self.add_cannot_wrap(x, y, 32, 8)
            {
                return Some(sum);
            }
        }
        None
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 175d868 (sprint 5) and efcd2ae, unchanged (2026-12-10).
    /// Split an address into shared dynamic terms and a literal displacement.
    /// Only flatten an addition after proving it cannot wrap, and an OR
    /// after proving its literal sets only bits that are zero in the base.
    fn split_byte_address(&self, at: V, depth: u32, terms: &mut Vec<V>, offset: &mut u32) {
        if let Some((32, k)) = self.int_k(at) {
            *offset += k as u32;
            return;
        }
        if depth != 0
            && let Some(op) = self.op_of(at)
        {
            let next = depth - 1;
            if let Some((x, limit)) = self.umin_limit(op)
                && self.unsigned_max(x, 32, 8) <= limit
            {
                return self.split_byte_address(x, next, terms, offset);
            }
            if let Some(sum) = self.set1_nonwrapping_max_sum(op) {
                return self.split_byte_address(sum, next, terms, offset);
            }
            if let Op::Select(c, _, sum) = *op
                && let Some(&Op::Cmp(pred::IULT, checked_sum, base)) = self.op_of(c)
                && sum == checked_sum
                && let Some(&Op::Bin(Bin::Add, a, b)) = self.op_of(sum)
                && (base == a || base == b)
                && self.add_cannot_wrap(a, b, 32, 8)
            {
                return self.split_byte_address(sum, next, terms, offset);
            }
            if let Op::Bin(Bin::Add, a, b) = *op
                && self.add_cannot_wrap(a, b, 32, 8)
            {
                self.split_byte_address(a, next, terms, offset);
                return self.split_byte_address(b, next, terms, offset);
            }
            if let Op::Bin(Bin::Or, a, b) = *op {
                for (base, literal) in [(a, b), (b, a)] {
                    if let Some((32, k)) = self.int_k(literal)
                        && self.low_bits_zero(base, u64::BITS - k.leading_zeros(), 6)
                    {
                        *offset += k as u32;
                        return self.split_byte_address(base, next, terms, offset);
                    }
                }
            }
        }
        terms.push(at);
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 175d868 (sprint 5), unchanged (2026-12-10).
    fn raw_read_args(&self, v: V) -> Option<(u32, &[V], u32)> {
        let Op::Call(f, args) = self.op_of(v)? else {
            return None;
        };
        if !matches!(
            self.funcs[*f as usize].name.as_str(),
            "dx.op.rawBufferLoad.i32" | "dx.op.rawBufferLoad.f32"
        ) {
            return None;
        }
        let [_, _, at, element, mask, align] = args[..] else {
            return None;
        };
        // Raw, byte-addressed loads. Structured accesses have different
        // bounds, including the stride of the individual record.
        if !self.undef_value(element)
            || self.undef_value(at)
            || !self
                .int_k(align)
                .is_some_and(|(bits, k)| bits == 32 && k >= 4)
        {
            return None;
        }
        let width = match self.int_k(mask) {
            Some((8, 1)) => 1,
            Some((8, 3)) => 2,
            Some((8, 7)) => 3,
            Some((8, 15)) => 4,
            _ => return None,
        };
        Some((*f, args, width))
    }

    fn raw_read(&self, i: u32) -> Option<RawRead> {
        let (func, args, width) = self.raw_read_args(V::Inst(i))?;
        if width == 4 {
            return None;
        }
        let [_, handle, at, _, _, align] = args[..] else {
            unreachable!()
        };
        let mut terms = Vec::new();
        let mut offset = 0;
        self.split_byte_address(at, 6, &mut terms, &mut offset);
        terms.sort_unstable();
        if terms.is_empty() && offset % 4 != 0 {
            return None;
        }
        Some(RawRead {
            inst: i,
            func,
            handle,
            align,
            terms,
            offset,
            width,
        })
    }

    /// [`RAW_READS`]. Adjacent raw reads of a block through one handle, at addresses that are
    /// the same terms plus consecutive literal offsets, are one read of up to four dwords at
    /// the first one's place, while no write or barrier stands between them. Whether any were
    /// joined.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 175d868 and 2a524c5 (sprints 5 and 7), unchanged but for the
    /// result (2026-12-10).
    ///
    /// Keep the original value extracts in place with new lane numbers.
    /// Status belongs to the whole vector access, so any status or other
    /// aggregate use prevents merging that call.
    fn coalesce_raw_reads(&mut self) -> bool {
        let effects = self.effects();
        let mut unmergeable = vec![false; self.insts.len()];
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                let op = &self.insts[i as usize].op;
                if let Op::Extract(v, lane @ 0..=3) = *op
                    && self
                        .raw_read_args(v)
                        .is_some_and(|(_, _, width)| lane < width)
                {
                    continue;
                }
                for_each_operand(op, |v| {
                    if let V::Inst(i) = v {
                        unmergeable[i as usize] = true;
                    }
                });
            }
        }
        let mut lanes = vec![None; self.insts.len()];
        let mut pending = Vec::<RawRead>::with_capacity(4);
        let mut width = 0;
        for b in 0..self.blocks.len() {
            for n in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[n];
                if let Some(read) = self.raw_read(i) {
                    if pending.first().is_some_and(|first| {
                        first.func != read.func
                            || first.handle != read.handle
                            || first.align != read.align
                            || first.terms != read.terms
                            || first.offset.checked_add(4 * width) != Some(read.offset)
                            || read.width + width > 4
                    }) || unmergeable[i as usize]
                    {
                        self.widen_raw_reads(&mut pending, &mut lanes);
                        width = 0;
                    }
                    if !unmergeable[i as usize] {
                        width += read.width;
                        pending.push(read);
                        if width == 4 {
                            self.widen_raw_reads(&mut pending, &mut lanes);
                            width = 0;
                        }
                    }
                } else if self.class(&effects, i) == Effect::Writes {
                    // Even an SRV may alias a writable view. Stop at writes
                    // and barriers without needing an alias analysis.
                    self.widen_raw_reads(&mut pending, &mut lanes);
                    width = 0;
                }
            }
            self.widen_raw_reads(&mut pending, &mut lanes);
            width = 0;
        }
        if lanes.iter().all(Option::is_none) {
            return false;
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&i| lanes[i as usize].is_none());
            for &i in &blk.body {
                if let Op::Extract(V::Inst(r), lane) = &mut self.insts[i as usize].op
                    && let Some((first, component)) = lanes[*r as usize]
                {
                    *r = first;
                    *lane += component;
                }
            }
        }
        true
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 175d868 (sprint 5), unchanged (2026-12-10).
    fn widen_raw_reads(&mut self, pending: &mut Vec<RawRead>, lanes: &mut [Option<(u32, u32)>]) {
        if let [first, later @ ..] = pending.as_slice()
            && !later.is_empty()
        {
            let mut width = first.width;
            for read in later {
                lanes[read.inst as usize] = Some((first.inst, width));
                width += read.width;
            }
            let mask = self.i8((1 << width) - 1);
            let Op::Call(_, args) = &mut self.insts[first.inst as usize].op else {
                unreachable!()
            };
            args[4] = mask;
        }
        pending.clear();
    }

    /// [`WIDE`].
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb, 175d868 and efcd2ae (#3145), as it stands at v0.5.2
    /// (2026-12-10).
    ///
    /// Merges contiguous non-overlapping raw-buffer SRV `rawBufferLoad` calls in
    /// the same block and memory region (up to 4 dwords, `mask = 1/3/7`) into a
    /// single wide load placed at the earliest load in the run.
    ///
    /// (2026-12-11: vodka's name is `coalesce_raw_loads`; renamed when the ports met upstream
    /// LarpCity #5460, whose own `coalesce_raw_loads` (in [`LOADS`]) joins only one-dword loads of
    /// the host's tables and of memory within a 16-byte granule. This pass runs after it in a
    /// round and joins what it leaves: any raw SRV, up to four dwords.)
    fn coalesce_wide_raw_loads(&mut self) -> bool {
        let mut repl_extract: FxHashMap<(u32, u32), (V, u32)> = FxHashMap::default();
        let mut only_extract_uses = vec![true; self.insts.len()];
        for blk in &self.blocks {
            for &p in &blk.phis {
                for_each_operand(&self.insts[p as usize].op, |v| {
                    if let V::Inst(id) = v {
                        only_extract_uses[id as usize] = false;
                    }
                });
            }
            for &id in &blk.body {
                if matches!(self.insts[id as usize].op, Op::Extract(V::Inst(_), 0..=3)) {
                    continue;
                }
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v {
                        only_extract_uses[src as usize] = false;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(id), _, _)) = blk.term {
                only_extract_uses[id as usize] = false;
            }
        }
        let effects = self.effects();
        let i32_ty = self.int(32);
        let mut def_block = vec![usize::MAX; self.insts.len()];
        let mut def_pos = vec![usize::MAX; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &p in &blk.phis {
                def_block[p as usize] = b;
            }
            for (pos, &id) in blk.body.iter().enumerate() {
                def_block[id as usize] = b;
                def_pos[id as usize] = pos;
            }
        }
        let is_before = |v: V, b: usize, pos: usize| -> bool {
            let V::Inst(id) = v else {
                return true;
            };
            (id as usize) < def_block.len()
                && (def_block[id as usize] != b || def_pos[id as usize] < pos)
        };

        #[derive(Clone)]
        struct Candidate {
            pos: usize,
            inst: u32,
            handle: V,
            terms: Vec<V>,
            clamped_2gb: bool,
            off: u32,
            width: u32,
            addr: V,
        }

        let mut any_changed = false;
        let num_blocks = self.blocks.len();
        for b in 0..num_blocks {
            let body_len = self.blocks[b].body.len();
            let mut region_id = 0usize;
            let mut by_key: std::collections::BTreeMap<(usize, V, Vec<V>, bool, u32), Vec<Candidate>> =
                std::collections::BTreeMap::new();
            for pos in 0..body_len {
                let id = self.blocks[b].body[pos];
                if self.class(&effects, id) == Effect::Writes {
                    region_id += 1;
                    continue;
                }
                let Some((f, args, _)) = self.raw_srv_load(id) else {
                    continue;
                };
                if !only_extract_uses[id as usize] {
                    continue;
                }
                let [_, handle, index, elem_off, mask_v, align_v] = args else {
                    continue;
                };
                if !matches!(
                    elem_off,
                    V::Const(c) if matches!(self.consts[*c as usize].1, Const::Undef)
                ) {
                    continue;
                }
                if self.int_k(*align_v) != Some((32, 4)) {
                    continue;
                }
                let Some((8, mask_bits)) = self.int_k(*mask_v) else {
                    continue;
                };
                let width = match mask_bits {
                    1 => 1,
                    3 => 2,
                    7 => 3,
                    _ => continue,
                };
                let Some((terms, off, clamped_2gb)) = self.raw_load_terms_offset(*index) else {
                    continue;
                };
                if !terms.is_empty() && off >= 0x1000_0000 {
                    continue;
                }
                by_key
                    .entry((region_id, *handle, terms.clone(), clamped_2gb, f))
                    .or_default()
                    .push(Candidate {
                        pos,
                        inst: id,
                        handle: *handle,
                        terms,
                        clamped_2gb,
                        off,
                        width,
                        addr: *index,
                    });
            }
            if by_key.is_empty() {
                continue;
            }
            let mut removed = vec![false; body_len];
            let mut insertions: Vec<(usize, u32)> = Vec::new();
            for (_, mut cands) in by_key {
                if cands.len() < 2 {
                    continue;
                }
                cands.sort_by_key(|c| (c.off, c.pos));
                let mut i = 0;
                while i < cands.len() {
                    let run_start = cands[i].off;
                    let mut run = vec![cands[i].clone()];
                    let mut cur_end = run_start.saturating_add(4 * cands[i].width);
                    let mut j = i + 1;
                    while j < cands.len() && cur_end - run_start < 16 {
                        if let Some(new_end) = cands[j].off.checked_add(4 * cands[j].width)
                            && cands[j].off >= cur_end
                            && cands[j].off <= cur_end + 4
                            && new_end - run_start <= 16
                        {
                            cur_end = new_end;
                            run.push(cands[j].clone());
                            j += 1;
                        } else if cands[j].off < cur_end {
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    let total_dwords = (cur_end - run_start) / 4;
                    i = if run.len() >= 2 { j } else { i + 1 };
                    if run.len() < 2 {
                        continue;
                    }
                    let first_pos = run.iter().map(|c| c.pos).min().unwrap();
                    let min_cand = &run[0];
                    if !is_before(min_cand.handle, b, first_pos) {
                        continue;
                    }
                    if !min_cand
                        .terms
                        .iter()
                        .all(|&t| is_before(t, b, first_pos))
                    {
                        continue;
                    }
                    let wide_mask = self.i8(((1u32 << total_dwords) - 1) as u8);
                    let wide_addr = if is_before(min_cand.addr, b, first_pos) {
                        min_cand.addr
                    } else if !min_cand.terms.is_empty() {
                        let mut acc = min_cand.terms[0];
                        for &t in &min_cand.terms[1..] {
                            let add_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i32_ty,
                                op: Op::Bin(Bin::Add, acc, t),
                            });
                            insertions.push((first_pos, add_id));
                            acc = V::Inst(add_id);
                        }
                        if min_cand.off != 0 {
                            let off_c = self.i32(min_cand.off);
                            let add_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i32_ty,
                                op: Op::Bin(Bin::Add, acc, off_c),
                            });
                            insertions.push((first_pos, add_id));
                            acc = V::Inst(add_id);
                        }
                        if min_cand.clamped_2gb {
                            let sig = self.func_ty(i32_ty, vec![i32_ty; 3]);
                            let V::Func(bin_f) = self.function(
                                "dx.op.binary.i32",
                                sig,
                                Some(Attr::ReadNone),
                                false,
                            ) else {
                                unreachable!()
                            };
                            let k40 = self.i32(40);
                            let k_limit = self.i32(0x7fff_ffc0);
                            let umin_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i32_ty,
                                op: Op::Call(bin_f, vec![k40, acc, k_limit]),
                            });
                            insertions.push((first_pos, umin_id));
                            acc = V::Inst(umin_id);
                        }
                        acc
                    } else {
                        continue;
                    };

                    if let Op::Call(_, ref mut args) = self.insts[min_cand.inst as usize].op {
                        args[2] = wide_addr;
                        args[4] = wide_mask;
                    }
                    if min_cand.pos != first_pos {
                        removed[min_cand.pos] = true;
                        insertions.push((first_pos, min_cand.inst));
                    }
                    let wide_v = V::Inst(min_cand.inst);
                    for c in &run {
                        let lane_base = (c.off - run_start) / 4;
                        if c.inst != min_cand.inst {
                            removed[c.pos] = true;
                        }
                        for k in 0..c.width {
                            let dst_lane = lane_base + k;
                            if !(c.inst == min_cand.inst && dst_lane == k) {
                                repl_extract.insert((c.inst, k), (wide_v, dst_lane));
                            }
                        }
                    }
                    any_changed = true;
                }
            }
            if !removed.iter().any(|&r| r) && insertions.is_empty() {
                continue;
            }
            insertions.sort_by_key(|&(pos, _)| pos);
            let old_body = std::mem::take(&mut self.blocks[b].body);
            let mut new_body = Vec::with_capacity(old_body.len() + insertions.len());
            let mut ins_it = insertions.into_iter().peekable();
            for (pos, id) in old_body.into_iter().enumerate() {
                while let Some(&(ins_pos, ins_id)) = ins_it.peek()
                    && ins_pos == pos
                {
                    new_body.push(ins_id);
                    ins_it.next();
                }
                if !removed[pos] {
                    new_body.push(id);
                }
            }
            for (_, ins_id) in ins_it {
                new_body.push(ins_id);
            }
            self.blocks[b].body = new_body;
        }
        if !repl_extract.is_empty() {
            for inst in &mut self.insts {
                if let Op::Extract(V::Inst(src), k) = inst.op
                    && let Some(&(new_v, new_k)) = repl_extract.get(&(src, k))
                {
                    inst.op = Op::Extract(new_v, new_k);
                }
            }
        }
        any_changed
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae (#3145), unchanged (2026-12-10).
    fn raw_load_terms_offset(&self, v: V) -> Option<(Vec<V>, u32, bool)> {
        // Peel the top-level 2 GiB Blackwell raw-buffer OOB clamp (`0x7fff_ffc0`,
        // 64 KiB past `CONSTANTS_REACH = 0x7fff_0000`) when the inner address is
        // split solely via provably non-wrapping additions/ORs.
        if let Some(op) = self.op_of(v)
            && let Some((inner, 0x7fff_ffc0)) = self.umin_limit(op)
        {
            let mut terms = Vec::new();
            let mut offset = 0u32;
            self.split_byte_address(inner, 6, &mut terms, &mut offset);
            terms.sort_unstable();
            return Some((terms, offset, true));
        }
        let mut terms = Vec::new();
        let mut offset = 0u32;
        self.split_byte_address(v, 6, &mut terms, &mut offset);
        if terms.len() == 1 && terms[0] == v && offset == 0 {
            let (base, off) = self.raw_addr_base_offset(v)?;
            let t = base.into_iter().collect();
            return Some((t, off, false));
        }
        terms.sort_unstable();
        Some((terms, offset, false))
    }

    fn raw_addr_base_offset(&self, v: V) -> Option<(Option<V>, u32)> {
        if let Some((32, k)) = self.int_k(v) {
            return Some((None, k as u32));
        }
        if let V::Inst(id) = v {
            match &self.insts[id as usize].op {
                Op::Bin(Bin::Add, a, b) => {
                    if let Some((32, k)) = self.int_k(*b) {
                        return Some((Some(*a), k as u32));
                    }
                    if let Some((32, k)) = self.int_k(*a) {
                        return Some((Some(*b), k as u32));
                    }
                }
                Op::Bin(Bin::Or, a, b) => {
                    let (base, k) = if let Some((32, k)) = self.int_k(*b) {
                        (*a, k as u32)
                    } else if let Some((32, k)) = self.int_k(*a) {
                        (*b, k as u32)
                    } else {
                        return Some((Some(v), 0));
                    };
                    if k == 0 || self.set1_low_zero_bits(base) >= (32 - k.leading_zeros()) {
                        return Some((Some(base), k));
                    }
                }
                _ => {}
            }
        }
        Some((Some(v), 0))
    }

    /// [`NARROW`].
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae (#3145) as 968eb93 leaves it (PR #142 by nuntax),
    /// unchanged (2026-12-10).
    ///
    /// Trims unused trailing components from wide
    /// `dx.op.rawBufferLoad.{f32,i32}` calls (`mask` in `{3, 7, 15}`), reducing
    /// VGPR return-tuple pressure and L1 memory bandwidth.
    ///
    /// Unused leading components stay: a load is never moved forward to its
    /// first used component. `LuminanceMinMaxDownsampleInitCS`
    /// (`5e436c09d90ed218`) reads its luminance floor as the third float of a
    /// three-float load at +64 of its constants; read as one float at +72 the
    /// floor came back wrong on RTX 50 cards (drivers 610.x), and the
    /// auto-exposure ran away to white in 21:9 cutscenes, where the black
    /// bars leave the floor as the only lower bound (PR #142 by @nuntax).
    fn narrow_raw_loads(&mut self) {
        let reached = self.reached();
        // Bitmask of extracted lanes 0..=3; `0xFF` means a non-extract or status (lane 4) use.
        let mut used_lanes = vec![0u8; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &p in &blk.phis {
                for_each_operand(&self.insts[p as usize].op, |v| {
                    if let V::Inst(src) = v {
                        used_lanes[src as usize] = 0xFF;
                    }
                });
            }
            for &id in &blk.body {
                if let Op::Extract(V::Inst(src), lane) = self.insts[id as usize].op {
                    if lane <= 3 {
                        if used_lanes[src as usize] != 0xFF {
                            used_lanes[src as usize] |= 1u8 << lane;
                        }
                    } else {
                        used_lanes[src as usize] = 0xFF;
                    }
                    continue;
                }
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v {
                        used_lanes[src as usize] = 0xFF;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(src), _, _)) = blk.term {
                used_lanes[src as usize] = 0xFF;
            }
        }
        for b in 0..self.blocks.len() {
            if !reached[b] {
                continue;
            }
            for pos in 0..self.blocks[b].body.len() {
                let id = self.blocks[b].body[pos];
                let lanes = used_lanes[id as usize];
                if lanes == 0 || lanes == 0xFF {
                    continue;
                }
                let Some((_, _, orig_w)) = self.raw_read_args(V::Inst(id)) else {
                    continue;
                };
                let max_lane = 31 - u32::from(lanes).leading_zeros();
                if max_lane + 1 < orig_w {
                    let new_mask = self.i8(((1u32 << (max_lane + 1)) - 1) as u8);
                    if let Op::Call(_, ref mut mut_args) = self.insts[id as usize].op {
                        mut_args[4] = new_mask;
                    }
                }
            }
        }
    }

    // ==== END OF SET 1 ====

    // 2026-12-15. Adapted from vodka #2512 (c109b7e, GPL-3.0-or-later).
    // Only the final store loses the arm belonging to a killed lane.
    // Leave the original select in SSA for derivatives and other readers.
    fn simplify_discarded_outputs(&mut self) -> bool {
        if !self.funcs.iter().any(|f| f.name == "dx.op.discard") {
            return false;
        }
        let inverse = |m: &Self, a: V, b: V| {
            let xor = |v, test| matches!(m.op_of(v), Some(&Op::Bin(Bin::Xor, x, y))
                if (x == test && m.int_k(y) == Some((1, 1))) ||
                   (y == test && m.int_k(x) == Some((1, 1))));
            xor(a, b) || xor(b, a)
        };
        let mut changed = false;
        let mut killed = Vec::new();
        for b in 0..self.blocks.len() {
            killed.clear();
            let mut body = std::mem::take(&mut self.blocks[b].body);
            body.retain(|&id| {
                let idx = id as usize;
                let Op::Call(f, args) = &self.insts[idx].op else { return true };
                let name = &self.funcs[*f as usize].name;
                if name == "dx.op.discard" && args.len() == 2 {
                    let cond = args[1];
                    if self.int_k(cond) == Some((1, 0)) || killed.contains(&cond) {
                        changed = true;
                        return false;
                    }
                    killed.push(cond);
                } else if !killed.is_empty() && args.len() == 5 && name.starts_with("dx.op.storeOutput.")
                    && let Some(&Op::Select(cond, yes, no)) = self.op_of(args[4])
                    && let Some(value) = killed.iter().find_map(|&dead| {
                        if dead == cond { Some(no) }
                        else if inverse(self, cond, dead) { Some(yes) }
                        else { None }
                    })
                    && let Op::Call(_, args) = &mut self.insts[idx].op
                {
                    args[4] = value;
                    changed = true;
                }
                true
            });
            self.blocks[b].body = body;
        }
        changed
    }

    /// The flags of the group barrier `inst_idx` is, if it is one with constant flags.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka
    /// holds it (2026-12-10).
    fn barrier_mode(&self, inst_idx: u32) -> Option<u32> {
        let Op::Call(f, args) = &self.insts[inst_idx as usize].op else {
            return None;
        };
        if self.funcs[*f as usize].name == "dx.op.barrier"
            && let Some(&mode) = args.get(1)
            && let Some((_, bits)) = self.int_k(mode)
        {
            return Some(bits as u32);
        }
        None
    }

    /// Drops redundant back-to-back `dx.op.barrier` calls within a block when no
    /// memory read or write stands between them and one barrier's fence flags cover the other.
    ///
    /// [`BARRIERS`]. Every thread that passes one of the two passes the other, and no thread
    /// reads or writes memory between them, so what any thread can see after the pair is what
    /// it sees after the one that is kept.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka
    /// holds it, unchanged (2026-12-10).
    fn dedup_barriers(&mut self) {
        let effects = self.effects();
        for b in 0..self.blocks.len() {
            if self.blocks[b].body.len() < 2 {
                continue;
            }
            let mut body = std::mem::take(&mut self.blocks[b].body);
            let mut keep = vec![true; body.len()];
            let mut last: Option<(usize, u32)> = None;
            let mut changed = false;
            for (pos, &inst_idx) in body.iter().enumerate() {
                if let Some(mode) = self.barrier_mode(inst_idx) {
                    if let Some((prev_pos, prev_mode)) = last {
                        if (prev_mode & mode) == mode {
                            keep[pos] = false;
                            changed = true;
                        } else if (prev_mode & mode) == prev_mode {
                            keep[prev_pos] = false;
                            last = Some((pos, mode));
                            changed = true;
                        } else {
                            last = Some((pos, mode));
                        }
                    } else {
                        last = Some((pos, mode));
                    }
                } else {
                    let sync_break = match &self.insts[inst_idx as usize].op {
                        Op::Load(..) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
                        Op::Call(f, _) => {
                            self.funcs[*f as usize].name == "dx.op.barrier"
                                || matches!(
                                    self.class(&effects, inst_idx),
                                    Effect::Reads | Effect::Writes
                                )
                        }
                        _ => false,
                    };
                    if sync_break {
                        last = None;
                    }
                }
            }
            if changed {
                let mut k = 0;
                body.retain(|_| {
                    let r = keep[k];
                    k += 1;
                    r
                });
            }
            self.blocks[b].body = body;
        }
    }

    /// Per function: what a call of it does.
    pub(super) fn effects(&self) -> Vec<Effect> {
        self.funcs.iter().map(effect).collect()
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) c89b114, Antigravity (its sprint 8), as
    // it stands at v0.5.2: [`GUARDS`] (2026-12-10).
    /// Operations whose output depends only on the operands of this lane.
    /// Memory, handles and operations that observe other lanes end the walk.
    fn propagates_demand(&self, op: &Op) -> bool {
        match op {
            Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) => true,
            Op::Call(f, args) => {
                let Some(name) = self.funcs[*f as usize].name.strip_prefix("dx.op.") else {
                    return false;
                };
                match name.split('.').next().unwrap() {
                    "unary" => args
                        .first()
                        .and_then(|&v| self.int_value(v))
                        .is_some_and(|code| matches!(code, 6..=29)),
                    "binary"
                    | "tertiary"
                    | "unaryBits"
                    | "isSpecialFloat"
                    | "legacyF16ToF32"
                    | "legacyF32ToF16" => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Trace use conditions back from register selects, including through
    /// shared ALU expressions if every use needs the same lanes.
    fn remove_guarded_selects(&mut self) -> bool {
        let tree = self.dominator_tree();
        let effects = self.effects();
        let mut demands = vec![Demand::Unused; self.insts.len()];
        let mut repl = vec![None; self.insts.len()];
        // A phi is an edge use and can refer to an instruction on a back
        // edge. Seed it before the walk and keep it outside select domains.
        for &b in &tree.order {
            if let Some(Term::CondBr(c, ..)) = self.blocks[b].term {
                Demand::Always.record(&mut demands, c);
            }
            for &p in &self.blocks[b].phis {
                for_each_operand(&self.insts[p as usize].op, |v| {
                    Demand::Always.record(&mut demands, v);
                });
            }
        }
        let mut changed = false;
        for &b in tree.order.iter().rev() {
            for &i in self.blocks[b].body.iter().rev() {
                let op = &self.insts[i as usize].op;
                let demand = demands[i as usize];
                if demand == Demand::Unused && !self.has_effect(&effects, i) {
                    continue;
                }
                if let Op::Select(c, t, f) = *op {
                    if let Demand::When(guard, holds) = demand
                        && guard == c
                    {
                        let chosen = if holds { t } else { f };
                        demand.record(&mut demands, chosen);
                        repl[i as usize] = Some(chosen);
                        changed = true;
                    } else {
                        Demand::Always.record(&mut demands, c);
                        Demand::When(c, true).record(&mut demands, t);
                        Demand::When(c, false).record(&mut demands, f);
                    }
                } else {
                    let operands = if self.propagates_demand(op) {
                        demand
                    } else {
                        Demand::Always
                    };
                    for_each_operand(op, |v| operands.record(&mut demands, v));
                }
            }
        }
        if changed {
            for blk in &mut self.blocks {
                blk.body.retain(|&i| repl[i as usize].is_none());
            }
            self.rewrite_values(&repl);
        }
        changed
    }

    /// The blocks reached from the entry.
    pub(super) fn reached(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        if self.blocks.is_empty() {
            return seen;
        }
        let mut stack = vec![0usize];
        seen[0] = true;
        while let Some(b) = stack.pop() {
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    fn dominator_tree(&self) -> Tree {
        let n = self.blocks.len();
        let succs = |b: usize| successors(self.blocks[b].term);
        // Reverse postorder, as `write` lays the blocks out.
        let mut seen = vec![false; n];
        let mut post = Vec::new();
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let (b, k) = *top;
            top.1 += 1;
            match succs(b).get(k) {
                Some(&s) if !seen[s] => {
                    seen[s] = true;
                    stack.push((s, 0));
                }
                Some(_) => {}
                None => {
                    post.push(b);
                    stack.pop();
                }
            }
        }
        post.reverse();
        let order = post;
        let mut number = vec![usize::MAX; n];
        for (k, &b) in order.iter().enumerate() {
            number[b] = k;
        }
        let mut preds = vec![Vec::new(); n];
        for &b in &order {
            for &s in succs(b).iter() {
                preds[s].push(b);
            }
        }
        // Immediate dominators (Cooper, Harvey and Kennedy's iteration).
        let mut idom = vec![usize::MAX; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    if new == usize::MAX {
                        new = p;
                        continue;
                    }
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while number[x] > number[y] {
                            x = idom[x];
                        }
                        while number[y] > number[x] {
                            y = idom[y];
                        }
                    }
                    new = x;
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); n];
        // (2026-12-10, from vodka 513dffb: the depths, and the dominators kept)
        let mut depth = vec![0; n];
        for &b in &order[1..] {
            children[idom[b]].push(b);
            depth[b] = depth[idom[b]] + 1;
        }
        Tree {
            order,
            children,
            preds,
            idom,
            depth,
        }
    }

    /// Notes that `v` (an i1) is `holds` in the block being walked, and what
    /// follows from it for the values `v` was made of.
    fn learn(&self, repl: &[Option<V>], v: V, holds: bool, facts: &mut Facts, depth: u32) {
        let v = resolve(repl, v);
        let V::Inst(i) = v else { return };
        if facts.bits[i as usize] != 0 {
            return;
        }
        facts.bits[i as usize] = if holds { 2 } else { 1 };
        facts.bits_undo.push(i);
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            // Both terms of an `and` that holds hold; neither of an `or`
            // that does not.
            Op::Bin(Bin::And, a, b) if holds => {
                self.learn(repl, a, true, facts, depth - 1);
                self.learn(repl, b, true, facts, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds => {
                self.learn(repl, a, false, facts, depth - 1);
                self.learn(repl, b, false, facts, depth - 1);
            }
            Op::Bin(Bin::Xor, a, b) => {
                let (a, b) = (resolve(repl, a), resolve(repl, b));
                let (x, k) = match (self.int_k(a), self.int_k(b)) {
                    (None, Some((1, k))) => (a, k),
                    (Some((1, k)), None) => (b, k),
                    _ => return,
                };
                self.learn(repl, x, holds != (k != 0), facts, depth - 1);
            }
            Op::Select(c, t, f) if self.int_bits(self.insts[i as usize].ty) == Some(1) => {
                let (c, t, f) = (resolve(repl, c), resolve(repl, t), resolve(repl, f));
                // If exactly one arm is a constant equal to `!holds`, the select
                // can evaluate to `holds` only by taking the other arm.
                let is_bool_k = |val: V, expected: bool| {
                    self.int_k(val) == Some((1, u64::from(expected)))
                };
                match (is_bool_k(t, !holds), is_bool_k(f, !holds)) {
                    (true, false) => {
                        self.learn(repl, c, false, facts, depth - 1);
                        self.learn(repl, f, holds, facts, depth - 1);
                    }
                    (false, true) => {
                        self.learn(repl, c, true, facts, depth - 1);
                        self.learn(repl, t, holds, facts, depth - 1);
                    }
                    (false, false) => {
                        if t == f {
                            self.learn(repl, t, holds, facts, depth - 1);
                        } else if !holds && t == c {
                            self.learn(repl, c, false, facts, depth - 1);
                            self.learn(repl, f, false, facts, depth - 1);
                        } else if holds && f == c {
                            self.learn(repl, c, true, facts, depth - 1);
                            self.learn(repl, t, true, facts, depth - 1);
                        } else {
                            // Common-conjunct (`holds == true`, `Bin::And`) or
                            // common-disjunct (`holds == false`, `Bin::Or`) learning:
                            // any value implied by BOTH arms must equal `holds`
                            // regardless of `c`.
                            let want_op = if holds { Bin::And } else { Bin::Or };
                            let implied = |v: V| -> [Option<V>; 3] {
                                if let V::Inst(j) = v
                                    && let Op::Bin(op, x, y) = self.insts[j as usize].op
                                    && op == want_op
                                {
                                    [Some(v), Some(resolve(repl, x)), Some(resolve(repl, y))]
                                } else {
                                    [Some(v), None, None]
                                }
                            };
                            let ts = implied(t);
                            let fs = implied(f);
                            for tv in ts.into_iter().flatten() {
                                if fs.contains(&Some(tv)) {
                                    self.learn(repl, tv, holds, facts, depth - 1);
                                }
                            }
                        }
                    }
                    (true, true) => {}
                }
            }
            // The comparison itself and its opposite, both canonicalised so
            // flipped operands (`b > a` vs `a < b`) hit the same entry.
            Op::Cmp(p, a, b) => {
                let (a, b) = (resolve(repl, a), resolve(repl, b));
                for (key, val) in [
                    (canonical_cmp(p, a, b), holds),
                    (canonical_cmp(opposite(p), a, b), !holds),
                ] {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        facts.compares.entry(key)
                    {
                        e.insert(val);
                        facts.compares_undo.push(key);
                    }
                }
            }
            _ => {}
        }
    }

    fn int_bits(&self, ty: Ty) -> Option<u32> {
        match self.types[ty.0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// Whether constant `v` (`from -> to`) can be bitcast without emitting an instruction.
    fn can_const_bitcast(&self, v: V, from: Ty, to: Ty) -> bool {
        let V::Const(c) = v else { return false };
        let Some(to_ty) = self.types.get(to.0 as usize) else {
            return false;
        };
        let to_float = matches!(to_ty, TypeDef::Float);
        match self.consts.get(c as usize).map(|(_, k)| k) {
            Some(Const::Int(bits)) if to_float && self.int_bits(from) == Some(32) => {
                let b32 = *bits as u32;
                !((b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0)
            }
            Some(Const::Float(_)) if self.int_bits(to) == Some(32) => true,
            Some(Const::Undef) => true,
            _ => false,
        }
    }

    /// Whether `v` (`from -> to`) can be reinterpreted without emitting a bitcast instruction.
    fn can_free_bitcast(&self, v: V, from: Ty, to: Ty) -> bool {
        if let V::Inst(j) = v
            && let Op::Cast(Cast::Bitcast, z) = self.insts[j as usize].op
            && self.type_of(z) == to
        {
            return true;
        }
        self.can_const_bitcast(v, from, to)
    }

    /// Constant bitcast `from -> to` without emitting an instruction,
    /// rejecting signaling-NaN integer bit patterns into `f32`.
    fn const_bitcast(&mut self, v: V, from: Ty, to: Ty) -> Option<V> {
        let V::Const(c) = v else { return None };
        let to_float = matches!(self.types.get(to.0 as usize)?, TypeDef::Float);
        match self.consts.get(c as usize)?.1 {
            Const::Int(bits) if to_float && self.int_bits(from) == Some(32) => {
                let b32 = bits as u32;
                if (b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0 {
                    return None;
                }
                Some(self.f32(b32))
            }
            Const::Float(bits) if self.int_bits(to) == Some(32) => {
                Some(self.int_const(to, i64::from(bits as i32)))
            }
            Const::Undef => Some(self.undef(to)),
            _ => None,
        }
    }

    /// Reinterprets `v` (`from -> to`) for free when `v` is an inverse bitcast
    /// from `to` or a bitcastable constant.
    fn free_bitcast(&mut self, v: V, from: Ty, to: Ty) -> Option<V> {
        if let V::Inst(j) = v
            && let Op::Cast(Cast::Bitcast, z) = self.insts[j as usize].op
            && self.type_of(z) == to
        {
            return Some(z);
        }
        self.const_bitcast(v, from, to)
    }

    /// An integer constant's width and value (the bits of that width).
    pub(crate) fn int_k(&self, v: V) -> Option<(u32, u64)> {
        let V::Const(i) = v else { return None };
        let (ty, Const::Int(x)) = &self.consts[i as usize] else {
            return None;
        };
        let bits = self.int_bits(*ty)?;
        Some((bits, *x as u64 & mask(bits)))
    }

    /// The constant `x` of the integer type `ty`, kept sign-extended as
    /// [`Module::i32`] and [`Module::bool`] keep theirs.
    fn k(&mut self, ty: Ty, bits: u32, x: u64) -> V {
        self.int_const(ty, signed(bits, x & mask(bits)))
    }

    // ==== SET A (the walk): INT_RANGE, PEEPHOLES, IDIOMS' `fold_idiom`, DOM_LOADS. This set
    // ==== alone changes `learn`, `simplify`, `class`, `fixed_read`, `merge`, `Facts` and the
    // ==== instruction keys. New functions of this set go right below this line (2026-12-10).

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) def3cc7, Antigravity (its sprint 2), as it
    // stands at v0.5.2, unchanged: [`INT_RANGE`] (2026-12-10).
    /// The sum in UMax(sum, term) is already at least term if it cannot wrap.
    fn nonwrapping_max_sum(&self, op: &Op) -> Option<V> {
        let (a, b) = self.binary_i32_operands(op, 39)?;
        for (sum, term) in [(a, b), (b, a)] {
            if let Some(&Op::Bin(Bin::Add, x, y)) = self.op_of(sum)
                && (term == x || term == y)
                && self.add_cannot_wrap(x, y, 32, 8)
            {
                return Some(sum);
            }
        }
        None
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) def3cc7, Antigravity (its sprint 2), as it
    // stands at v0.5.2, unchanged: [`INT_RANGE`]. The lowering guards every byte offset it
    // makes (`shifted`'s "did the sum wrap", the clamps of a slot to its table, the masks that
    // align an address); where the bounds of the operands show that the guard cannot change
    // the value, the value goes without it. Exact given `unsigned_max` (the shared helpers),
    // which rests on two facts of the host, both checked against this tree's `cmac-gpu`:
    // a tagged table entry's offset is at most `CONSTANTS_REACH` (`HostHeap::heap_view` gives
    // a place only to bytes that end inside the heap view, itself cut to that length), and a
    // `SLOT_SHIFTS` dword is 0, 4, 8 or 12 (`raw_window`) for every slot a raw read may go
    // through; a slot that shows a ray-tracing structure holds `SHIFT_STRUCTURE` there, and a
    // raw read through such a slot is undefined with or without the guard (2026-12-10).
    /// Folds integer address operations and composes casts without changing width or signedness.
    fn simplify_integer(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let inst = &self.insts[i as usize];
        match inst.op {
            Op::Cmp(pred::IULT, sum, base) => {
                let &Op::Bin(Bin::Add, a, b) = self.op_of(sum)? else {
                    return None;
                };
                let bits = self.int_bits(self.type_of(sum))?;
                if (base == a || base == b) && self.add_cannot_wrap(a, b, bits, 8) {
                    return Some(self.bool(false));
                }
                None
            }
            Op::Call(..) => {
                if let Some(sum) = self.nonwrapping_max_sum(&inst.op) {
                    return Some(sum);
                }
                let (x, limit) = self.umin_limit(&inst.op)?;
                if self.unsigned_max(x, 32, 6) <= limit {
                    return Some(x);
                }
                if self.int_k(x).is_some() {
                    return Some(self.k(inst.ty, 32, limit));
                }
                // If the outer clamp is tighter, apply it directly to the input.
                if let V::Inst(inner) = x
                    && let Some((input, _)) = self.umin_limit(&self.insts[inner as usize].op)
                    && let Op::Call(_, args) = &mut self.insts[i as usize].op
                {
                    for arg in &mut args[1..] {
                        if *arg == x {
                            *arg = input;
                        }
                    }
                    *changed = true;
                }
                None
            }
            Op::Bin(Bin::And, a, b) => {
                let (x, bits, k) = self
                    .int_k(b)
                    .map(|(w, k)| (a, w, k))
                    .or_else(|| self.int_k(a).map(|(w, k)| (b, w, k)))?;
                let max = self.unsigned_max(x, bits, 6);
                let possible = u64::MAX.checked_shr(max.leading_zeros()).unwrap_or(0);
                let cleared = possible & !k;
                let count = u64::BITS - cleared.leading_zeros();
                self.low_bits_zero(x, count, 4).then_some(x)
            }
            Op::Cast(outer @ (Cast::Trunc | Cast::ZExt | Cast::SExt), V::Inst(inner)) => {
                let Op::Cast(extension @ (Cast::ZExt | Cast::SExt), x) =
                    self.insts[inner as usize].op
                else {
                    return None;
                };
                let cast = match outer {
                    Cast::Trunc => {
                        let to = self.int_bits(inst.ty)?;
                        let from = self.int_bits(self.type_of(x))?;
                        match to.cmp(&from) {
                            std::cmp::Ordering::Less => Cast::Trunc,
                            std::cmp::Ordering::Equal => return Some(x),
                            std::cmp::Ordering::Greater => extension,
                        }
                    }
                    Cast::SExt => extension,
                    Cast::ZExt if extension == Cast::ZExt => Cast::ZExt,
                    _ => return None,
                };
                self.insts[i as usize].op = Op::Cast(cast, x);
                *changed = true;
                None
            }
            _ => None,
        }
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae (#3145 as vodka holds it), as it
    // stands at v0.5.2: [`DOM_LOADS`]'s key of a raw SRV load. Vodka's is `Key::BufferRead`;
    // this tree has no `Key` (upstream's `InstSet` took its place), so the key is its three
    // fields as a tuple: the memory region the load is in, its function and its arguments
    // (2026-12-10).
    fn raw_srv_key(&self, i: u32, region: usize) -> Option<(usize, u32, Vec<V>)> {
        let (f, args, _) = self.raw_srv_load(i)?;
        // Handle, offset, mask and alignment must all match the dominating load.
        Some((region, f, args.to_vec()))
    }

    // ---- IDIOMS, the part in the walk: from vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de
    // ---- and 2a524c5 (Antigravity, its sprints 6 and 7), as they stand at v0.5.2 (its `opt.rs`
    // ---- 1218-1254, 1484-1702, 3734-3785), unchanged (2026-12-10). The lowering spells out
    // ---- in plain arithmetic what the host has one operation for (a bit field, the lanes
    // ---- below this one, a count of low ones) and reads a lane of a value every lane holds
    // ---- alike; these give the host's operation or the value. `match_mbcnt_clamped_32` is
    // ---- one of the PEEPHOLES readers, here first because `lane_count_pair` needs it.

    fn match_mbcnt_clamped_32(&self, v: V) -> Option<V> {
        let V::Inst(idx) = v else {
            return None;
        };
        match &self.insts[idx as usize].op {
            Op::Select(cond, t, f) => {
                let V::Inst(ci) = *cond else { return None };
                let Op::Cmp(p, x, k) = self.insts[ci as usize].op else {
                    return None;
                };
                if self.int_k(k) != Some((32, 32)) {
                    return None;
                }
                match p {
                    pred::IUGE if self.int_k(*t) == Some((32, 32)) && *f == x => Some(x),
                    pred::IULT if self.int_k(*f) == Some((32, 32)) && *t == x => Some(x),
                    _ => None,
                }
            }
            Op::Call(f, args) if self.funcs[*f as usize].name == "dx.op.binary.i32" => {
                let [op_v, a, b] = args.as_slice() else {
                    return None;
                };
                if self.int_k(*op_v) != Some((32, 40)) {
                    return None;
                }
                if self.int_k(*b) == Some((32, 32)) {
                    Some(*a)
                } else if self.int_k(*a) == Some((32, 32)) {
                    Some(*b)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn rounded_half_source(&self, v: V) -> Option<V> {
        self.unary_arg(v, "dx.op.legacyF32ToF16", 130)
    }

    /// The widening conversion consumes only the low half of its operand.
    fn widened_half_source(&self, bits: V) -> Option<V> {
        let bits = self.and_mask(bits, 0xffff).unwrap_or(bits);
        if let Some(&Op::Bin(Bin::LShr, packed, shift)) = self.op_of(bits)
            && self.int_value(shift) == Some(16)
        {
            let high = |v| match self.op_of(v) {
                Some(&Op::Bin(Bin::Shl, x, n)) if self.int_value(n) == Some(16) => {
                    self.rounded_half_source(x)
                }
                _ => None,
            };
            return match self.op_of(packed) {
                Some(&Op::Bin(Bin::Or, a, b)) => [(a, b), (b, a)].into_iter().find_map(|(a, b)| {
                    (self.unsigned_max(b, 32, 6) <= 0xffff)
                        .then(|| high(a))
                        .flatten()
                }),
                _ => high(packed),
            };
        }
        if let Some(&Op::Bin(Bin::Or, a, b)) = self.op_of(bits) {
            return [(a, b), (b, a)].into_iter().find_map(|(a, b)| {
                self.rounded_half_source(a)
                    .filter(|_| self.low_bits_zero(b, 16, 6))
            });
        }
        self.rounded_half_source(bits)
    }

    fn low_ones_width(&self, v: V) -> Option<V> {
        let &Op::Bin(Bin::Sub, shifted, one) = self.op_of(v)? else {
            return None;
        };
        let &Op::Bin(Bin::Shl, base, n) = self.op_of(shifted)? else {
            return None;
        };
        (self.int_k(one) == Some((32, 1)) && base == one).then_some(n)
    }

    /// The comparison of an unsigned value against 32, with the true side
    /// taken at 32 and above.
    fn at_least_32(&self, test: V) -> Option<V> {
        match *self.op_of(test)? {
            Op::Cmp(pred::IUGE, x, n) | Op::Cmp(pred::IULE, n, x)
                if self.int_k(n) == Some((32, 32)) =>
            {
                Some(x)
            }
            Op::Cmp(pred::IUGT, x, n) | Op::Cmp(pred::IULT, n, x)
                if self.int_k(n) == Some((32, 31)) =>
            {
                Some(x)
            }
            _ => None,
        }
    }

    fn countbits_clamp(&self, bits: V) -> Option<V> {
        let &Op::Select(test, full, partial) = self.op_of(bits)? else {
            return None;
        };
        let x = self.at_least_32(test)?;
        let n = self.low_ones_width(partial)?;
        if self.int_k(full) != Some((32, u32::MAX.into())) {
            return None;
        }
        if self.and_mask(n, 31) == Some(x) || (n == x && self.unsigned_max(x, 32, 6) <= 31) {
            return Some(x);
        }
        // Reuse may have narrowed (x & 63) & 31 to x & 31.
        let base = self.and_mask(x, 63)?;
        (self.and_mask(n, 31) == Some(base)).then_some(x)
    }

    fn lane_count_pair(&self, a: V, b: V) -> Option<V> {
        for (low, high) in [(a, b), (b, a)] {
            let candidate = |low, high| {
                let y = self.match_mbcnt_clamped_32(high)?;
                let &Op::Select(test, zero, sub) = self.op_of(y)? else {
                    return None;
                };
                let &Op::Bin(Bin::Sub, x, n) = self.op_of(sub)? else {
                    return None;
                };
                let clamped = self.match_mbcnt_clamped_32(low) == Some(x);
                if !clamped && !(low == x && self.unsigned_max(x, 32, 6) <= 32) {
                    return None;
                }
                let low_half = match *self.op_of(test)? {
                    Op::Cmp(pred::IULT, v, k) | Op::Cmp(pred::IUGT, k, v) => {
                        v == x && self.int_k(k) == Some((32, 32))
                    }
                    Op::Cmp(pred::IULE, v, k) | Op::Cmp(pred::IUGE, k, v) => {
                        v == x && self.int_k(k) == Some((32, 31))
                    }
                    _ => false,
                };
                (low_half && self.int_k(n) == Some((32, 32)) && self.int_k(zero) == Some((32, 0)))
                    .then_some(x)
            };
            if let Some(x) = candidate(low, high) {
                return Some(x);
            }
        }
        None
    }

    fn replace_with_umin(&mut self, i: u32, x: V, limit: u32, changed: &mut bool) -> Option<V> {
        if self.unsigned_max(x, 32, 8) <= u64::from(limit) {
            return Some(x);
        }
        let ty = self.int(32);
        let ty = self.func_ty(ty, vec![ty; 3]);
        let V::Func(f) = self.function("dx.op.binary.i32", ty, Some(Attr::ReadNone), false) else {
            unreachable!()
        };
        let code = self.i32(40);
        let k = self.i32(limit);
        self.insts[i as usize].op = Op::Call(f, vec![code, x, k]);
        *changed = true;
        None
    }

    /// Recognise the two-instruction forms of a narrow bitfield extract.
    /// Keep the operation in the same block and preserve its i32 result.
    fn bitfield_extract(&mut self, i: u32) -> Option<(u32, u32, V, V)> {
        if self.int_bits(self.insts[i as usize].ty) != Some(32) {
            return None;
        }
        let shift = |v| match self.int_k(v) {
            Some((32, n @ 0..=31)) => Some(n as u32),
            _ => None,
        };
        match self.insts[i as usize].op {
            Op::Bin(Bin::And, a, b) => {
                let (x, bits) = self
                    .int_k(b)
                    .map(|bits| (a, bits))
                    .or_else(|| self.int_k(a).map(|bits| (b, bits)))?;
                let (32, bits) = bits else { return None };
                let width = bits.trailing_ones();
                if !(1..=31).contains(&width) || mask(width) != bits {
                    return None;
                }
                let &Op::Bin(Bin::LShr, value, offset) = self.op_of(x)? else {
                    return None;
                };
                // Unlike a plain shift, Ubfe takes its offset modulo 32.
                (self.unsigned_max(offset, 32, 6) <= 31).then_some((52, width, offset, value))
            }
            Op::Bin(right @ (Bin::LShr | Bin::AShr), x, r) => {
                let &Op::Bin(Bin::Shl, value, l) = self.op_of(x)? else {
                    return None;
                };
                let (l, r) = (shift(l)?, shift(r)?);
                if l == 0 || r < l {
                    return None;
                }
                let opcode = if right == Bin::AShr { 51 } else { 52 };
                Some((opcode, 32 - r, self.i32(r - l), value))
            }
            _ => None,
        }
    }

    fn fold_idiom(&mut self, i: u32, uniform: &[bool], changed: &mut bool) -> Option<V> {
        if let Some((opcode, width, offset, value)) = self.bitfield_extract(i) {
            let ty = self.int(32);
            let sig = self.func_ty(ty, vec![ty; 4]);
            let V::Func(f) = self.function("dx.op.tertiary.i32", sig, Some(Attr::ReadNone), false)
            else {
                unreachable!()
            };
            let code = self.i32(opcode);
            let width = self.i32(width);
            self.insts[i as usize].op = Op::Call(f, vec![code, width, offset, value]);
            *changed = true;
            return None;
        }
        if let Op::Bin(Bin::Add, a, b) = self.insts[i as usize].op
            && let Some(x) = self.lane_count_pair(a, b)
        {
            return self.replace_with_umin(i, x, 64, changed);
        }
        let v = V::Inst(i);
        // cmac-key:added-begin
        // 2026-12-18. `CMAC_F16_HOST` (`Module::half_host`): the fold below without the rest
        // of `FAST_FP`. A half widened straight after its narrowing is the f32 it was
        // narrowed from: the value keeps the f32's bits where the console's had 11.
        if self.half_host
            && !self.fast_fp
            && let Some(bits) = self.unary_arg(v, "dx.op.legacyF16ToF32", 131)
        {
            return self.widened_half_source(bits);
        }
        // cmac-key:added-end
        if self.fast_fp
            && let Some(bits) = self.unary_arg(v, "dx.op.legacyF16ToF32", 131)
        {
            return self.widened_half_source(bits);
        }
        if let Some(bits) = self.unary_arg(v, "dx.op.unaryBits.i32", 31) {
            if let Some((32, bits)) = self.int_k(bits) {
                return Some(self.i32(bits.count_ones()));
            }
            if let Some(x) = self.countbits_clamp(bits) {
                return self.replace_with_umin(i, x, 32, changed);
            }
            let n = self.low_ones_width(bits)?;
            return (self.unsigned_max(n, 32, 6) <= 31).then_some(n);
        }
        // cmac-key:sibling-begin
        // 2026-12-22 (one engine for both makers; larp-amd 4.7.1, iceboerg00/larp-amd,
        // GPL-3.0-or-later, 9fc9808c: every RX 6000 lost the device entering the world when its
        // translator clean-up removed these): a first-lane read made for a heap index on an AMD
        // host ([`Module::keep_rlf`]) stays, uniform or not.
        if self.keep_rlf.get(i as usize) == Some(&true) {
            return None;
        }
        // cmac-key:sibling-end
        let x = self
            .unary_arg(v, "dx.op.waveReadLaneFirst.i32", 118)
            .or_else(|| {
                let &[opcode, x, _] = self.call_args(v, "dx.op.waveReadLaneAt.i32")? else {
                    return None;
                };
                (self.int_value(opcode) == Some(117)).then_some(x)
            })?;
        // Every legal source lane has the same value. The DXIL result is
        // undefined on inactive sources and helpers. In particular, replacing
        // both reads of a uniform value in the ballot + helper fallback lets the
        // selects collapse and leaves any independent ballot users intact.
        self.uniform_value(x, uniform).then_some(x)
    }

    fn uniform_value(&self, v: V, uniform: &[bool]) -> bool {
        match v {
            V::Const(c) => self.consts[c as usize].1 != Const::Undef,
            V::Inst(i) => uniform[i as usize],
            _ => false,
        }
    }

    /// Track values that agree even when lanes arrive by different paths.
    /// A join of distinct values, an input, or a lane-dependent call is unknown.
    fn uniform_inst(&self, i: u32, uniform: &[bool], read_only: bool, ff: &FixedFuncs) -> bool {
        let same = |v| self.uniform_value(v, uniform);
        match &self.insts[i as usize].op {
            Op::Bin(_, a, b) | Op::Cmp(_, a, b) => same(*a) && same(*b),
            Op::Cast(_, a) | Op::Extract(a, _) => same(*a),
            Op::Select(c, a, b) => same(*c) && same(*a) && same(*b),
            Op::Call(f, args) => {
                let name = self.funcs[*f as usize]
                    .name
                    .strip_prefix("dx.op.")
                    .unwrap_or("");
                match name.split_once('.').map_or(name, |(class, _)| class) {
                    "unary" => {
                        // Derivatives depend on neighbouring lanes even with readnone.
                        args.first()
                            .and_then(|&code| self.int_value(code))
                            .is_some_and(|code| matches!(code, 6..=7 | 12..=29))
                            && args.iter().copied().all(same)
                    }
                    "binary"
                    | "tertiary"
                    | "unaryBits"
                    | "isSpecialFloat"
                    | "legacyF16ToF32"
                    | "legacyF32ToF16"
                    | "groupId"
                    | "createHandleFromBinding"
                    | "createHandleFromHeap"
                    | "annotateHandle"
                    | "cbufferLoadLegacy" => args.iter().copied().all(same),
                    "rawBufferLoad" | "bufferLoad" if self.fixed_read(i, read_only, ff) => {
                        // Raw loads have an unused element offset, represented by undef.
                        args.iter().enumerate().all(|(n, &v)| same(v)
                            || (n == 3 && name.starts_with("rawBufferLoad.")
                                && matches!(v, V::Const(c) if self.consts[c as usize].1 == Const::Undef)))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    // ---- PEEPHOLES: the folds of vodka's `simplify` (skuza-oss/vodka, GPL-3.0-or-later; its
    // ---- `opt.rs` 2152-3294 at v0.5.2, from 15818ed, 99b03b8, 175d868, 250f2de and later) that
    // ---- upstream LarpCity's own `simplify` does not make, with the readers they need (its 1029,
    // ---- 1158, 1256-1449, 3296-3323, 4216). They run in the walk right after `simplify`, as a
    // ---- function of their own so that the merge onto upstream's newer `simplify` (#5460) keeps
    // ---- both. Left to upstream's (it has them since #5460): a division and a remainder by a
    // ---- power of two, an `xor` of an `xor` with constants, `and`/`or` absorption and a value
    // ---- with its own `not`, an inverted select condition, selects of bits as `and`/`or`/`xor`,
    // ---- `UMin` identities and bounds, and its bitcast folds (stricter than vodka's about
    // ---- signalling NaNs) (2026-12-10).

    /// The `x` of `select(x < 32, 0, x - 32)`: the lanes past the low half.
    fn match_mbcnt_excess_32(&self, v: V) -> Option<V> {
        let V::Inst(idx) = v else {
            return None;
        };
        let Op::Select(cond, t, f) = self.insts[idx as usize].op else {
            return None;
        };
        let V::Inst(ci) = cond else { return None };
        let Op::Cmp(p, x, k) = self.insts[ci as usize].op else {
            return None;
        };
        if self.int_k(k) != Some((32, 32)) {
            return None;
        }
        let is_sub_32 = |sub_v: V| -> bool {
            let V::Inst(si) = sub_v else { return false };
            matches!(
                self.insts[si as usize].op,
                Op::Bin(Bin::Sub, a, b) if a == x && self.int_k(b) == Some((32, 32))
            )
        };
        match p {
            pred::IULT if self.int_k(t) == Some((32, 0)) && is_sub_32(f) => Some(x),
            pred::IUGE if self.int_k(f) == Some((32, 0)) && is_sub_32(t) => Some(x),
            _ => None,
        }
    }

    /// The most a 32-bit value can be, as far as `depth` levels of it show. The lane index is
    /// below the host's wave (`lower::host_max_wave`).
    fn u32_upper_bound(&self, v: V, depth: u32) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return k as u32;
        }
        if depth == 0 {
            return u32::MAX;
        }
        let V::Inst(idx) = v else {
            return u32::MAX;
        };
        match &self.insts[idx as usize].op {
            Op::Bin(Bin::And, a, b) => self
                .u32_upper_bound(*a, depth - 1)
                .min(self.u32_upper_bound(*b, depth - 1)),
            Op::Bin(Bin::LShr, a, b) => {
                if let Some((32, sh)) = self.int_k(*b)
                    && sh < 32
                {
                    self.u32_upper_bound(*a, depth - 1) >> sh
                } else {
                    u32::MAX
                }
            }
            Op::Bin(Bin::Add, a, b) => self
                .u32_upper_bound(*a, depth - 1)
                .saturating_add(self.u32_upper_bound(*b, depth - 1)),
            Op::Cast(Cast::ZExt, x) => {
                if let Some(from_bits) = self.int_bits(self.type_of(*x))
                    && from_bits < 32
                {
                    let src_max = ((1u64 << from_bits) - 1) as u32;
                    self.u32_upper_bound(*x, depth - 1).min(src_max)
                } else {
                    u32::MAX
                }
            }
            Op::Select(_cond, t, f) => {
                if let Some(x) = self.match_mbcnt_excess_32(v) {
                    let ub = self.u32_upper_bound(x, depth - 1);
                    if ub < u32::MAX {
                        return ub.saturating_sub(32);
                    }
                }
                self.u32_upper_bound(*t, depth - 1)
                    .max(self.u32_upper_bound(*f, depth - 1))
            }
            Op::Call(f, args) if self.funcs[*f as usize].name == "dx.op.binary.i32" => {
                if let [op_v, a, b] = args.as_slice()
                    && self.int_k(*op_v) == Some((32, 40))
                {
                    self.u32_upper_bound(*a, depth - 1)
                        .min(self.u32_upper_bound(*b, depth - 1))
                } else {
                    u32::MAX
                }
            }
            Op::Call(f, _) if self.funcs[*f as usize].name == "dx.op.waveGetLaneIndex" => {
                let mw = crate::emit::lower::host_max_wave();
                if mw > 0 && mw <= 64 { mw - 1 } else { u32::MAX }
            }
            _ => u32::MAX,
        }
    }

    /// `x` and the constant `k` of `x + k` or `x - k` (as `x + -k`), of width `bits`.
    fn split_add_sub_k(&self, bits: u32, v: V) -> Option<(V, u64)> {
        let V::Inst(id) = v else { return None };
        match self.insts[id as usize].op {
            Op::Bin(Bin::Add, a, b) => {
                if let Some((b_bits, kb)) = self.int_k(b)
                    && b_bits == bits
                {
                    Some((a, kb))
                } else if let Some((a_bits, ka)) = self.int_k(a)
                    && a_bits == bits
                {
                    Some((b, ka))
                } else {
                    None
                }
            }
            Op::Bin(Bin::Sub, a, b) => {
                if let Some((b_bits, kb)) = self.int_k(b)
                    && b_bits == bits
                {
                    Some((a, kb.wrapping_neg()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// How many low bits of a 32-bit value are known to be zero.
    fn low_zero_bits(&self, v: V) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return (k as u32).trailing_zeros();
        }
        let V::Inst(id) = v else {
            return 0;
        };
        match &self.insts[id as usize].op {
            Op::Bin(Bin::Shl, _, s) => self.int_k(*s).map_or(0, |(_, k)| k.min(32) as u32),
            Op::Bin(Bin::Mul | Bin::And, a, b) => {
                let za = self.int_k(*a).map_or(0, |(_, k)| (k as u32).trailing_zeros());
                let zb = self.int_k(*b).map_or(0, |(_, k)| (k as u32).trailing_zeros());
                za.max(zb)
            }
            _ => 0,
        }
    }

    /// A heap index every lane of a wave holds alike: a constant, or a first-lane read.
    fn is_wave_uniform_handle_index(&self, v: V) -> bool {
        if self.int_k(v).is_some() {
            return true;
        }
        let V::Inst(i) = v else {
            return false;
        };
        let Op::Call(f, _) = &self.insts[i as usize].op else {
            return false;
        };
        self.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32"
    }

    /// Per instruction: how the handles `createHandleFromHeap` makes with it as their index
    /// take it (`1` = uniform, `2` = non-uniform, `0` = none).
    ///
    /// Keeps a `getDimensions` non-uniform handle's index separate from a uniform load handle's
    /// index in [`Self::merge`] so AMD's `amdxc64` does not crash (`+0x861b9f`, read `0x8`,
    /// cmac `#1723`).
    ///
    /// (From vodka 6afd6b4 and 4cfce85, unchanged; it matters for cmac on an AMD card, which
    /// the launcher can pick. It only keeps apart what `REUSE` and `LOADS` would join, so it
    /// is exact everywhere (2026-12-10).)
    fn heap_index_kinds(&self) -> Vec<u8> {
        const UNIFORM_INDEX: u8 = 1;
        const NON_UNIFORM_INDEX: u8 = 2;
        let mut kinds = vec![0u8; self.insts.len()];
        for blk in &self.blocks {
            for &id in &blk.body {
                let Some(inst) = self.insts.get(id as usize) else { continue };
                let Op::Call(f, args) = &inst.op else { continue };
                let Some(func) = self.funcs.get(*f as usize) else { continue };
                if !func.name.starts_with("dx.op.createHandleFromHeap") {
                    continue;
                }
                let (Some(&V::Inst(index)), Some(&flag)) = (args.get(1), args.get(3)) else {
                    continue;
                };
                if let Some(slot) = kinds.get_mut(index as usize) {
                    *slot |= match self.int_k(flag) {
                        Some((_, 0)) => UNIFORM_INDEX,
                        _ => NON_UNIFORM_INDEX,
                    };
                }
            }
        }
        kinds
    }

    /// (2026-12-10, vodka's `kinds_apart` in its `merge`) Whether `i` must not be joined with
    /// `first`: they index heap handles one uniformly and one not.
    fn heap_kinds_apart(kinds: Option<&[u8]>, i: u32, first: V) -> bool {
        let (Some(kinds), V::Inst(f)) = (kinds, first) else {
            return false;
        };
        let (a, b) = (kinds[i as usize], kinds[f as usize]);
        a != 0 && b != 0 && a != b
    }

    /// (2026-12-10, vodka's `merge`) `first` takes the place of `i`: it now indexes what `i`
    /// did.
    fn heap_kinds_join(kinds: Option<&mut Vec<u8>>, i: u32, first: V) {
        if let (Some(kinds), V::Inst(f)) = (kinds, first) {
            kinds[f as usize] |= kinds[i as usize];
        }
    }

    /// [`PEEPHOLES`]: the value instruction `i` is known to have without it, or simpler
    /// operands for it (`changed` says so), by the folds of vodka's `simplify` this tree's and
    /// upstream's do not make. Each arm is vodka's, in its order (2026-12-10).
    fn peephole(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let ty = self.insts[i as usize].ty;
        match self.insts[i as usize].op {
            Op::Bin(op, a, b) => {
                // Floats with fast maths only (`emit::FAST_FP`, off by default).
                if self.fast_fp && matches!(self.types[ty.0 as usize], TypeDef::Float) {
                    let fa = self.set_a_f32_value(a).filter(|x| x.is_finite());
                    let fb = self.set_a_f32_value(b).filter(|x| x.is_finite());
                    if let (Some(x), Some(y)) = (fa, fb) {
                        let r = match op {
                            Bin::Add => Some(x + y),
                            Bin::Sub => Some(x - y),
                            Bin::Mul => Some(x * y),
                            Bin::SDiv if y != 0.0 => Some(x / y),
                            _ => None,
                        };
                        if let Some(r) = r.filter(|r| r.is_finite()) {
                            return Some(self.f32(r.to_bits()));
                        }
                    }
                    // (2026-12-10: vodka's guards `if y == 0.0` and the like written as
                    // patterns, which match by `==` alike, for this tree's clippy)
                    match (op, fa, fb) {
                        (Bin::Add, _, Some(0.0)) => return Some(a),
                        (Bin::Add, Some(0.0), _) => return Some(b),
                        (Bin::Sub, Some(0.0), _) => return self.negated_float(b),
                        (Bin::Sub, _, Some(0.0)) => return Some(a),
                        (Bin::Sub, _, _) if a == b => return Some(self.f32(0)),
                        (Bin::Mul, _, Some(1.0)) => return Some(a),
                        (Bin::Mul, Some(1.0), _) => return Some(b),
                        (Bin::Mul, _, Some(0.0)) => return Some(self.f32(0)),
                        (Bin::Mul, Some(0.0), _) => return Some(self.f32(0)),
                        (Bin::Mul, None, Some(y)) => {
                            if let Some(na) = self.negated_float(a) {
                                let neg_y = self.f32((-y).to_bits());
                                self.insts[i as usize].op = Op::Bin(Bin::Mul, na, neg_y);
                                *changed = true;
                                return None;
                            }
                            return None;
                        }
                        (Bin::Mul, Some(x), None) => {
                            if let Some(nb) = self.negated_float(b) {
                                let neg_x = self.f32((-x).to_bits());
                                self.insts[i as usize].op = Op::Bin(Bin::Mul, neg_x, nb);
                                *changed = true;
                                return None;
                            }
                            return None;
                        }
                        (Bin::SDiv, _, Some(1.0)) => return Some(a),
                        (Bin::SDiv, None, Some(y)) if y.is_normal() => {
                            let inv = 1.0f32 / y;
                            if inv.is_normal() {
                                let inv_v = self.f32(inv.to_bits());
                                self.insts[i as usize].op = Op::Bin(Bin::Mul, a, inv_v);
                                *changed = true;
                            }
                            return None;
                        }
                        _ => return None,
                    }
                }
                let bits = self.int_bits(ty)?;
                let (ka, kb) = (self.int_k(a).map(|k| k.1), self.int_k(b).map(|k| k.1));
                if ka.is_some() && kb.is_some() {
                    // (`simplify` folds two constants.)
                    return None;
                }
                let all = mask(bits);
                match (op, ka, kb) {
                    (Bin::And, _, Some(m)) | (Bin::And, Some(m), _) if bits == 32 => {
                        let (inner, kv) = if kb.is_some() { (a, b) } else { (b, a) };
                        let m32 = m as u32;
                        // `((x << k) >> k) & m` -> `x & m` where `m` has no bit the shifts drop.
                        if let V::Inst(li) = inner
                            && let Op::Bin(Bin::LShr, sv, lshr_kv) = self.insts[li as usize].op
                            && let Some((32, k_sh)) = self.int_k(lshr_kv)
                            && k_sh > 0
                            && k_sh < 32
                            && let V::Inst(si) = sv
                            && let Op::Bin(Bin::Shl, x, shl_kv) = self.insts[si as usize].op
                            && self.int_k(shl_kv) == Some((32, k_sh))
                            && (m32 >> (32 - k_sh)) == 0
                        {
                            self.insts[i as usize].op = Op::Bin(Bin::And, x, kv);
                            *changed = true;
                            return None;
                        }
                        if m32 < u32::MAX && (m32 + 1).is_power_of_two() {
                            let k_bits = (m32 + 1).trailing_zeros();
                            // `and(Ubfe(w, off, x), (1 << k) - 1)` -> `Ubfe(k, off, x)` when
                            // `k < w`, or `inner` when `k >= w`.
                            if let Some(&[op_v, w_v, off_v, val_v]) =
                                self.call_args(inner, "dx.op.tertiary.i32")
                                && self.int_value(op_v) == Some(52)
                                && let Some(w) = self.int_value(w_v)
                                && (1..32).contains(&w)
                            {
                                let w32 = w as u32;
                                if k_bits >= w32 {
                                    return Some(inner);
                                }
                                if let V::Inst(ui) = inner
                                    && let Op::Call(uf, _) = self.insts[ui as usize].op
                                {
                                    let kw = self.i32(k_bits);
                                    self.insts[i as usize].op =
                                        Op::Call(uf, vec![op_v, kw, off_v, val_v]);
                                    *changed = true;
                                    return None;
                                }
                            }
                            if self.u32_upper_bound(inner, 4) <= m32 {
                                return Some(inner);
                            }
                            // `(x + y) & m` -> `y & m` where `x` has no low bit `m` keeps.
                            if let V::Inst(ai) = inner
                                && let Op::Bin(Bin::Add, x, y) = self.insts[ai as usize].op
                            {
                                let p_bits = (m32 + 1).trailing_zeros();
                                let rem = if self.low_zero_bits(x) >= p_bits {
                                    Some(y)
                                } else if self.low_zero_bits(y) >= p_bits {
                                    Some(x)
                                } else {
                                    None
                                };
                                if let Some(other) = rem {
                                    if self.u32_upper_bound(other, 4) <= m32 {
                                        return Some(other);
                                    }
                                    self.insts[i as usize].op = Op::Bin(Bin::And, other, kv);
                                    *changed = true;
                                    return None;
                                }
                            }
                        }
                    }
                    (Bin::Mul, _, Some(kb))
                        if bits == 32 && kb > 1 && (kb as u32).is_power_of_two() =>
                    {
                        let shift = self.k(ty, 32, u64::from((kb as u32).trailing_zeros()));
                        self.insts[i as usize].op = Op::Bin(Bin::Shl, a, shift);
                        *changed = true;
                        return None;
                    }
                    (Bin::Mul, Some(ka), _)
                        if bits == 32 && ka > 1 && (ka as u32).is_power_of_two() =>
                    {
                        let shift = self.k(ty, 32, u64::from((ka as u32).trailing_zeros()));
                        self.insts[i as usize].op = Op::Bin(Bin::Shl, b, shift);
                        *changed = true;
                        return None;
                    }
                    // (vodka's arm is `Sub | Xor`; upstream has the `xor`.)
                    (Bin::Sub, _, _) if a == b => return Some(self.k(ty, bits, 0)),
                    (Bin::Add, None, None) => {
                        // The lanes below this one counted in two halves, added again.
                        if let (Some(x1), Some(x2)) =
                            (self.match_mbcnt_clamped_32(a), self.match_mbcnt_excess_32(b))
                            && x1 == x2
                        {
                            return Some(x1);
                        }
                        if let (Some(x1), Some(x2)) =
                            (self.match_mbcnt_clamped_32(b), self.match_mbcnt_excess_32(a))
                            && x1 == x2
                        {
                            return Some(x1);
                        }
                        // `countbits(c ? 0 : x) + countbits(c ? x : 0)` -> `countbits(x)`.
                        let countbits_zero_select = |v: V| -> Option<(u32, V, V, bool, V)> {
                            let V::Inst(ci) = v else { return None };
                            let Op::Call(f, args) = &self.insts[ci as usize].op else {
                                return None;
                            };
                            if self.funcs[*f as usize].name != "dx.op.unaryBits.i32" {
                                return None;
                            }
                            let [op_v, sel_v] = args.as_slice() else {
                                return None;
                            };
                            if self.int_k(*op_v) != Some((32, 31)) {
                                return None;
                            }
                            let V::Inst(si) = *sel_v else { return None };
                            let Op::Select(c, t, f_arm) = self.insts[si as usize].op else {
                                return None;
                            };
                            if self.int_k(t) == Some((32, 0)) {
                                Some((*f, *op_v, c, false, f_arm))
                            } else if self.int_k(f_arm) == Some((32, 0)) {
                                Some((*f, *op_v, c, true, t))
                            } else {
                                None
                            }
                        };
                        if let (
                            Some((f, op_v, ca, xa_on_true, xa)),
                            Some((_, _, cb, xb_on_true, xb)),
                        ) = (countbits_zero_select(a), countbits_zero_select(b))
                            && ca == cb
                            && xa == xb
                            && xa_on_true != xb_on_true
                        {
                            self.insts[i as usize].op = Op::Call(f, vec![op_v, xa]);
                            *changed = true;
                            return None;
                        }
                    }
                    _ => {}
                }
                // `(x << a) >> b`: no bit of `x` lost, a shift by `b - a`; else a mask.
                if op == Bin::LShr
                    && let Some(kb) = kb.filter(|&n| n < u64::from(bits))
                    && let Some(&Op::Bin(Bin::Shl, x, left)) = self.op_of(a)
                    && let Some((w, ka)) = self.int_k(left)
                    && w == bits
                {
                    if bits == 32
                        && ka > 0
                        && ka <= kb
                        && self.u32_upper_bound(x, 4) <= (u32::MAX >> (ka as u32))
                    {
                        if ka == kb {
                            return Some(x);
                        }
                        let diff = self.k(ty, 32, kb - ka);
                        self.insts[i as usize].op = Op::Bin(Bin::LShr, x, diff);
                        *changed = true;
                        return None;
                    }
                    if ka == kb {
                        let low = self.k(ty, bits, all >> kb);
                        self.insts[i as usize].op = Op::Bin(Bin::And, x, low);
                        *changed = true;
                        return None;
                    }
                }
                // `(x + k1) + k2` and `(x + k1) - k2`: one constant.
                if op == Bin::Add
                    && let Some((inner_v, k2)) = match (ka, kb) {
                        (None, Some(k)) => Some((a, k)),
                        (Some(k), None) => Some((b, k)),
                        _ => None,
                    }
                    && let Some((x, k_inner)) = self.split_add_sub_k(bits, inner_v)
                {
                    let net = k_inner.wrapping_add(k2) & all;
                    if net == 0 {
                        return Some(x);
                    }
                    let kv = self.k(ty, bits, net);
                    self.insts[i as usize].op = Op::Bin(Bin::Add, x, kv);
                    *changed = true;
                    return None;
                }
                if op == Bin::Sub
                    && let Some(k2) = kb
                    && let Some((x, k_inner)) = self.split_add_sub_k(bits, a)
                {
                    let net = k_inner.wrapping_sub(k2) & all;
                    if net == 0 {
                        return Some(x);
                    }
                    let kv = self.k(ty, bits, net);
                    self.insts[i as usize].op = Op::Bin(Bin::Add, x, kv);
                    *changed = true;
                    return None;
                }
                // Reassociate constant pairs: `(x op k1) op k2 -> x op (k1 op k2)` (vodka's
                // takes `xor` too; upstream has that one).
                if matches!(op, Bin::And | Bin::Or) {
                    let (inner_v, k2) = match (ka, kb) {
                        (None, Some(k)) => (a, k),
                        (Some(k), None) => (b, k),
                        _ => return None,
                    };
                    if let V::Inst(j) = inner_v
                        && let Op::Bin(op2, x, y) = self.insts[j as usize].op
                        && op2 == op
                    {
                        let pair = match (self.int_k(x), self.int_k(y)) {
                            (None, Some((_, k1))) => Some((x, k1)),
                            (Some((_, k1)), None) => Some((y, k1)),
                            _ => None,
                        };
                        if let Some((base, k1)) = pair {
                            let combined = if op == Bin::And { k1 & k2 } else { k1 | k2 };
                            if op == Bin::Or && combined == 0 {
                                return Some(base);
                            }
                            if op == Bin::And && combined == all {
                                return Some(base);
                            }
                            if op == Bin::And && combined == 0 {
                                return Some(self.k(ty, bits, 0));
                            }
                            let kc = self.k(ty, bits, combined);
                            self.insts[i as usize].op = Op::Bin(op, base, kc);
                            *changed = true;
                        }
                    }
                }
                None
            }
            Op::Cmp(p, a, b) if (pred::EQ..=pred::SLE).contains(&p) => {
                if (self.int_k(a).is_some() && self.int_k(b).is_some()) || a == b {
                    // (`simplify` decides these.)
                    return None;
                }
                // Against a constant above all the value can be.
                if let Some((32, kb)) = self.int_k(b) {
                    let ub = self.u32_upper_bound(a, 4);
                    if ub < kb as u32 {
                        return match p {
                            pred::IULT | pred::IULE | pred::NE => Some(self.bool(true)),
                            pred::IUGE | pred::IUGT | pred::EQ => Some(self.bool(false)),
                            _ => None,
                        };
                    }
                }
                if matches!(p, pred::EQ | pred::NE) {
                    for (cand, other) in [(a, b), (b, a)] {
                        // `countbits(x) == 0` is `x == 0`.
                        if self.int_k(other) == Some((32, 0))
                            && let V::Inst(ci) = cand
                            && let Op::Call(f, args) = &self.insts[ci as usize].op
                            && self.funcs[*f as usize].name == "dx.op.unaryBits.i32"
                            && let [op_v, x] = args.as_slice()
                            && self.int_k(*op_v) == Some((32, 31))
                        {
                            self.insts[i as usize].op = Op::Cmp(p, *x, other);
                            *changed = true;
                            return None;
                        }
                        // `UMin(x, k) == 0` with `k != 0` is `x == 0`.
                        if self.int_k(other) == Some((32, 0))
                            && let V::Inst(ci) = cand
                            && let Op::Call(f, args) = &self.insts[ci as usize].op
                            && self.funcs[*f as usize].name == "dx.op.binary.i32"
                            && let [op_v, x, k_v] = args.as_slice()
                            && self.int_k(*op_v) == Some((32, 40))
                            && (self.int_k(*k_v).is_some_and(|(kb, kv)| kb == 32 && kv != 0)
                                || self.int_k(*x).is_some_and(|(kb, kv)| kb == 32 && kv != 0))
                        {
                            let val = if self.int_k(*k_v).is_some_and(|(kb, kv)| kb == 32 && kv != 0)
                            {
                                *x
                            } else {
                                *k_v
                            };
                            self.insts[i as usize].op = Op::Cmp(p, val, other);
                            *changed = true;
                            return None;
                        }
                        // A select of two constants against one of them is its condition.
                        if let Some((bits_k, k)) = self.int_k(other)
                            && let V::Inst(si) = cand
                            && let Op::Select(c, t, f) = self.insts[si as usize].op
                            && let (Some((bits_t, kt)), Some((bits_f, kf))) =
                                (self.int_k(t), self.int_k(f))
                            && bits_t == bits_k
                            && bits_f == bits_k
                            && self.int_bits(self.type_of(c)) == Some(1)
                        {
                            if k == kt && k != kf {
                                if p == pred::EQ {
                                    return Some(c);
                                }
                                let bt = self.bool(true);
                                self.insts[i as usize].op = Op::Bin(Bin::Xor, c, bt);
                                *changed = true;
                                return None;
                            }
                            if k == kf && k != kt {
                                if p == pred::NE {
                                    return Some(c);
                                }
                                let bt = self.bool(true);
                                self.insts[i as usize].op = Op::Bin(Bin::Xor, c, bt);
                                *changed = true;
                                return None;
                            }
                            if k != kt && k != kf {
                                return Some(self.bool(p == pred::NE));
                            }
                        }
                    }
                }
                None
            }
            Op::Select(c, t, f) => {
                // `x >= k ? k : x` (a `UMin` spelt out) where `x` is at most `k`.
                if self.int_bits(ty) == Some(32)
                    && let V::Inst(ci) = c
                    && let Op::Cmp(p, x, kv) = self.insts[ci as usize].op
                    && let Some((32, k)) = self.int_k(kv)
                {
                    let is_umin_k = match p {
                        pred::IUGE | pred::IUGT => t == kv && f == x,
                        pred::IULT | pred::IULE => t == x && f == kv,
                        _ => false,
                    };
                    if is_umin_k && u64::from(self.u32_upper_bound(x, 4)) <= k {
                        return Some(x);
                    }
                }
                None
            }
            Op::Extract(V::Inst(agg), idx) => {
                // The words of a ballot past the host's wave are zero.
                if let Op::Call(f, _) = &self.insts[agg as usize].op
                    && self.funcs[*f as usize].name == "dx.op.waveActiveBallot"
                {
                    let mw = crate::emit::lower::host_max_wave();
                    if (mw > 0 && mw <= 32 && idx >= 1) || (mw > 0 && mw <= 64 && idx >= 2) {
                        return Some(self.k(ty, 32, 0));
                    }
                }
                None
            }
            Op::Call(f, ref args) => {
                let name = self.funcs[f as usize].name.as_str();
                if name == "dx.op.unaryBits.i32"
                    && let [op_v, x] = args.as_slice()
                    && let Some((32, op_code @ (31 | 32))) = self.int_k(*op_v)
                {
                    let x = *x;
                    // Countbits (31) and FirstbitLo (32) of a constant.
                    if let Some((32, kx)) = self.int_k(x) {
                        let res = match op_code {
                            31 => u64::from((kx as u32).count_ones()),
                            _ => {
                                let k32 = kx as u32;
                                if k32 == 0 {
                                    u64::from(u32::MAX)
                                } else {
                                    u64::from(k32.trailing_zeros())
                                }
                            }
                        };
                        return Some(self.k(ty, 32, res));
                    }
                    if op_code == 31 {
                        let extract_low_mask_shift = |val: V| -> Option<V> {
                            let V::Inst(sub_i) = val else { return None };
                            let Op::Bin(Bin::Sub, shl_v, one_v) = self.insts[sub_i as usize].op
                            else {
                                return None;
                            };
                            if self.int_k(one_v) != Some((32, 1)) {
                                return None;
                            }
                            let V::Inst(shl_i) = shl_v else { return None };
                            let Op::Bin(Bin::Shl, one2_v, sh_v) = self.insts[shl_i as usize].op
                            else {
                                return None;
                            };
                            (self.int_k(one2_v) == Some((32, 1))).then_some(sh_v)
                        };
                        // `countbits((1 << n) - 1)` is `n` for `n` below 32.
                        if let Some(sh_v) = extract_low_mask_shift(x) {
                            if let V::Inst(sh_i) = sh_v
                                && let Op::Bin(Bin::And, _, m31) = self.insts[sh_i as usize].op
                                && self.int_k(m31) == Some((32, 31))
                            {
                                return Some(sh_v);
                            }
                            if self.u32_upper_bound(sh_v, 4) < 32 {
                                return Some(sh_v);
                            }
                        }
                        // `countbits(n >= 32 ? ~0 : (1 << n) - 1)` is `n >= 32 ? 32 : n`.
                        if let V::Inst(sel_i) = x
                            && let Op::Select(cond, t, f_arm) = self.insts[sel_i as usize].op
                            && let V::Inst(cmp_i) = cond
                            && let Op::Cmp(p, below, k32) = self.insts[cmp_i as usize].op
                            && self.int_k(k32) == Some((32, 32))
                        {
                            let matches_low_mask = |val: V| -> bool {
                                let Some(sh_v) = extract_low_mask_shift(val) else {
                                    return false;
                                };
                                if sh_v == below {
                                    return true;
                                }
                                let V::Inst(and_i) = sh_v else { return false };
                                matches!(
                                    self.insts[and_i as usize].op,
                                    Op::Bin(Bin::And, b2, m31)
                                        if b2 == below && self.int_k(m31) == Some((32, 31))
                                )
                            };
                            let rewrite_select = if p == pred::IUGE
                                && self.int_k(t) == Some((32, 0xffff_ffff))
                                && matches_low_mask(f_arm)
                            {
                                Some(Op::Select(cond, k32, below))
                            } else if p == pred::IULT
                                && self.int_k(f_arm) == Some((32, 0xffff_ffff))
                                && matches_low_mask(t)
                            {
                                Some(Op::Select(cond, below, k32))
                            } else {
                                None
                            };
                            if let Some(op) = rewrite_select {
                                self.insts[i as usize].op = op;
                                *changed = true;
                                return None;
                            }
                        }
                    }
                }
                // Bfrev (30) of a constant.
                if name == "dx.op.unary.i32"
                    && let [op_v, x] = args.as_slice()
                    && self.int_k(*op_v) == Some((32, 30))
                    && let Some((32, kx)) = self.int_k(*x)
                {
                    return Some(self.k(ty, 32, u64::from((kx as u32).reverse_bits())));
                }
                // A heap handle of an index every lane holds alike is not non-uniform.
                if name == "dx.op.createHandleFromHeap"
                    && let Some(&idx) = args.get(1)
                    && let Some(&nu) = args.get(3)
                    && self.int_k(nu) == Some((1, 1))
                    && self.is_wave_uniform_handle_index(idx)
                {
                    let f_false = self.bool(false);
                    if let Op::Call(_, ref mut mut_args) = self.insts[i as usize].op {
                        mut_args[3] = f_false;
                        *changed = true;
                    }
                    return None;
                }
                // IMax (37), IMin (38), UMax (39): one operand twice, an identity, a bound or
                // two constants (UMin (40) is upstream's).
                if name == "dx.op.binary.i32"
                    && let &[opcode, a, b] = args.as_slice()
                    && self.int_bits(ty) == Some(32)
                {
                    let code = self.int_value(opcode)?;
                    // (The folds below read both orders: `a` and `b` as they were serve.)
                    if matches!(code, 37..=40) {
                        self.commute_call_operands(i, changed);
                    }
                    if !matches!(code, 37..=39) {
                        return None;
                    }
                    if a == b {
                        return Some(a);
                    }
                    for (val, k) in [(a, b), (b, a)] {
                        if let Some((_, kv)) = self.int_k(k) {
                            match (code, kv as u32) {
                                (39, 0) => return Some(val),
                                (39, u32::MAX) => return Some(k),
                                (37, 0x8000_0000) | (38, 0x7FFF_FFFF) => return Some(val),
                                (37, 0x7FFF_FFFF) | (38, 0x8000_0000) => return Some(k),
                                _ => {}
                            }
                        }
                    }
                    let ((_, x), (_, y)) = (self.int_k(a)?, self.int_k(b)?);
                    let keep_a = match code {
                        37 => (x as i32) >= (y as i32),
                        38 => (x as i32) <= (y as i32),
                        _ => x >= y,
                    };
                    return Some(if keep_a { a } else { b });
                }
                if name == "dx.op.tertiary.i32"
                    && let &[opcode, a, b, c] = args.as_slice()
                    && self.int_bits(ty) == Some(32)
                {
                    let opcode = self.int_value(opcode)?;
                    // IMad (48), UMad (49).
                    if matches!(opcode, 48 | 49) {
                        // (The folds below read `a` and `b` alike.)
                        self.commute_call_operands(i, changed);
                        let (ka, kb, kc) =
                            (self.int_value(a), self.int_value(b), self.int_value(c));
                        self.insts[i as usize].op = match (ka, kb, kc) {
                            (Some(x), Some(y), Some(z)) => {
                                return Some(self.i32(
                                    (x as u32).wrapping_mul(y as u32).wrapping_add(z as u32),
                                ));
                            }
                            (Some(0), _, _) | (_, Some(0), _) => return Some(c),
                            (Some(1), _, _) => Op::Bin(Bin::Add, b, c),
                            (_, Some(1), _) => Op::Bin(Bin::Add, a, c),
                            (_, _, Some(0)) => Op::Bin(Bin::Mul, a, b),
                            _ => return None,
                        };
                        *changed = true;
                        return None;
                    }
                    // Ubfe(width, offset, value): constant-fold or collapse
                    // Ubfe(w, off, x << off) -> x & mask.
                    if opcode == 52
                        && let (Some(w), Some(off)) = (self.int_value(a), self.int_value(b))
                        && w < 32
                        && off < 32
                    {
                        let (w, off) = (w as u32, off as u32);
                        if w == 0 {
                            return Some(self.i32(0));
                        }
                        if let Some(val) = self.int_value(c) {
                            let v = val as u32;
                            let res = if w + off < 32 {
                                (v << (32 - w - off)) >> (32 - w)
                            } else {
                                v >> off
                            };
                            return Some(self.i32(res));
                        }
                        if off > 0
                            && let V::Inst(ci) = c
                            && let Op::Bin(Bin::Shl, x, sk) = self.insts[ci as usize].op
                            && self.int_k(sk) == Some((32, u64::from(off)))
                        {
                            let eff_w = w.min(32 - off);
                            let m = self.i32((1u32 << eff_w) - 1);
                            self.insts[i as usize].op = Op::Bin(Bin::And, x, m);
                            *changed = true;
                            return None;
                        }
                    }
                }
                // FMax (35), FMin (36).
                if name == "dx.op.binary.f32"
                    && let [op_v, a, b] = args.as_slice()
                    && let Some((32, op_code @ (35 | 36))) = self.int_k(*op_v)
                {
                    let (a, b) = (*a, *b);
                    // (With fast maths vodka keys them either way round; see
                    // `commute_call_operands`. The folds below read both orders.)
                    if self.fast_fp {
                        self.commute_call_operands(i, changed);
                    }
                    if let (Some(ka), Some(kb)) = (self.float_k(a), self.float_k(b))
                        && ka.is_finite()
                        && kb.is_finite()
                        && (self.fast_fp
                            || !(ka == 0.0 && kb == 0.0 && ka.to_bits() != kb.to_bits()))
                    {
                        let res = if op_code == 35 { ka.max(kb) } else { ka.min(kb) };
                        return Some(self.f32(res.to_bits()));
                    }
                    if a == b && (self.fast_fp || self.bounded(a, 4).is_some()) {
                        return Some(a);
                    }
                    if self.fast_fp {
                        for (v, k) in [(a, b), (b, a)] {
                            if let Some(k) = self.set_a_f32_value(k)
                                && (if op_code == 35 { k <= 0.0 } else { k >= 1.0 })
                                && self.is_unit_interval(v, 3)
                            {
                                return Some(v);
                            }
                        }
                        let other_code = if op_code == 35 { 36 } else { 35 };
                        let bin_f32 = |v: V, want: u64| -> Option<(V, V)> {
                            let V::Inst(vi) = v else { return None };
                            let Op::Call(vf, vargs) = &self.insts[vi as usize].op else {
                                return None;
                            };
                            if self.funcs[*vf as usize].name == "dx.op.binary.f32"
                                && let [vop, va, vb] = vargs.as_slice()
                                && self.int_k(*vop) == Some((32, want))
                            {
                                Some((*va, *vb))
                            } else {
                                None
                            }
                        };
                        // `FMin(FMax(x, k1), k2)` / `FMax(FMin(x, k1), k2)`:
                        // - If `k1 == 0.0, k2 == 1.0` (or `1.0, 0.0`): fold to `Saturate(x)`.
                        // - If `FMin(FMax(x, k1), k2)` with `k2 <= k1`: always `k2`.
                        // - If `FMax(FMin(x, k1), k2)` with `k2 >= k1`: always `k2`.
                        for (inner_v, outer_k_v) in [(a, b), (b, a)] {
                            if let Some(k2) = self.float_k(outer_k_v)
                                && k2.is_finite()
                                && let Some((ia, ib)) = bin_f32(inner_v, other_code)
                            {
                                for (x, inner_k_v) in [(ia, ib), (ib, ia)] {
                                    if let Some(k1) = self.float_k(inner_k_v)
                                        && k1.is_finite()
                                    {
                                        if (op_code == 36 && k1 == 0.0 && k2 == 1.0)
                                            || (op_code == 35 && k1 == 1.0 && k2 == 0.0)
                                        {
                                            let f32t = self.float();
                                            let i32t = self.int(32);
                                            let sig = self.func_ty(f32t, vec![i32t, f32t]);
                                            let V::Func(uf) = self.function(
                                                "dx.op.unary.f32",
                                                sig,
                                                Some(Attr::ReadNone),
                                                false,
                                            ) else {
                                                unreachable!()
                                            };
                                            let k7 = self.i32(7);
                                            self.insts[i as usize].op = Op::Call(uf, vec![k7, x]);
                                            *changed = true;
                                            return None;
                                        }
                                        if (op_code == 36 && k2 <= k1)
                                            || (op_code == 35 && k2 >= k1)
                                        {
                                            return Some(self.f32(k2.to_bits()));
                                        }
                                    }
                                }
                            }
                        }
                        // GCN `v_med3_f32(x, lo, hi)` with constant bounds `lo <= hi`:
                        // `FMax(FMin(x, lo), FMin(FMax(x, lo), hi))` -> `FMin(FMax(x, lo), hi)`
                        // and dual `FMin(FMax(x, hi), FMax(FMin(x, hi), lo))` -> `FMax(FMin(x, hi), lo)`.
                        for (clamp_side, inner_side) in [(b, a), (a, b)] {
                            if let Some((ca, cb)) = bin_f32(clamp_side, other_code)
                                && let Some((pa, pb)) = bin_f32(inner_side, other_code)
                            {
                                for (mx_v, k2_v) in [(ca, cb), (cb, ca)] {
                                    if let Some(k2) = self.float_k(k2_v)
                                        && k2.is_finite()
                                        && let Some((ma, mb)) = bin_f32(mx_v, op_code)
                                    {
                                        for (x1, k1_v) in [(ma, mb), (mb, ma)] {
                                            if let Some(k1) = self.float_k(k1_v)
                                                && k1.is_finite()
                                                && ((op_code == 35 && k1 <= k2)
                                                    || (op_code == 36 && k1 >= k2))
                                            {
                                                let matches_p = (pa == x1
                                                    && self.float_k(pb) == Some(k1))
                                                    || (pb == x1 && self.float_k(pa) == Some(k1));
                                                if matches_p {
                                                    return Some(clamp_side);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // Also catch the post-saturate form of `v_med3_f32(x, 0.0, 1.0)`:
                        // `FMax(FMin(x, k), Saturate(x))` with `k <= 0.0` -> `Saturate(x)`
                        // `FMin(FMax(x, k), Saturate(x))` with `k >= 1.0` -> `Saturate(x)`
                        for (sat_side, inner_side) in [(b, a), (a, b)] {
                            if let V::Inst(si) = sat_side
                                && let Op::Call(sf, sargs) = &self.insts[si as usize].op
                                && self.funcs[*sf as usize].name == "dx.op.unary.f32"
                                && let [sop, sx] = sargs.as_slice()
                                && self.int_k(*sop) == Some((32, 7))
                                && let Some((pa, pb)) = bin_f32(inner_side, other_code)
                            {
                                let matches_bound = [(pa, pb), (pb, pa)].into_iter().any(|(px, pk)| {
                                    px == *sx
                                        && self.float_k(pk).is_some_and(|k| {
                                            k.is_finite()
                                                && ((op_code == 35 && k <= 0.0)
                                                    || (op_code == 36 && k >= 1.0))
                                        })
                                });
                                if matches_bound {
                                    return Some(sat_side);
                                }
                            }
                        }
                    }
                    let same_op = |v: V| -> Option<(V, V)> {
                        let V::Inst(vi) = v else { return None };
                        let Op::Call(vf, vargs) = &self.insts[vi as usize].op else {
                            return None;
                        };
                        if self.funcs[*vf as usize].name == "dx.op.binary.f32"
                            && let [vop, va, vb] = vargs.as_slice()
                            && self.int_k(*vop) == Some((32, op_code))
                        {
                            Some((*va, *vb))
                        } else {
                            None
                        }
                    };
                    // `FMax(FMax(x, y), y)` is `FMax(x, y)`.
                    if let Some((ia, ib)) = same_op(a)
                        && (ia == b || ib == b)
                    {
                        return Some(a);
                    }
                    if let Some((ia, ib)) = same_op(b)
                        && (ia == a || ib == a)
                    {
                        return Some(b);
                    }
                    // `FMax(FMax(x, k1), k2)` is `FMax(x, max(k1, k2))`.
                    for (nested, outer_k_v) in [(a, b), (b, a)] {
                        if let Some(k2) = self.float_k(outer_k_v)
                            && k2.is_finite()
                            && let Some((ia, ib)) = same_op(nested)
                        {
                            for (inner_x, inner_k_v) in [(ia, ib), (ib, ia)] {
                                if let Some(k1) = self.float_k(inner_k_v)
                                    && k1.is_finite()
                                    && (self.fast_fp
                                        || !(k1 == 0.0
                                            && k2 == 0.0
                                            && k1.to_bits() != k2.to_bits()))
                                {
                                    let merged_k =
                                        if op_code == 35 { k1.max(k2) } else { k1.min(k2) };
                                    let kv = self.f32(merged_k.to_bits());
                                    if let Op::Call(_, ref mut mut_args) =
                                        self.insts[i as usize].op
                                    {
                                        mut_args[1] = inner_x;
                                        mut_args[2] = kv;
                                        *changed = true;
                                    }
                                    return None;
                                }
                            }
                        }
                    }
                    return None;
                }
                // FMad (46).
                if name == "dx.op.tertiary.f32"
                    && let &[opcode, a, b, c] = args.as_slice()
                    && self.int_k(opcode) == Some((32, 46))
                {
                    if self.fast_fp {
                        self.commute_call_operands(i, changed);
                        let fa = self.set_a_f32_value(a).filter(|x| x.is_finite());
                        let fb = self.set_a_f32_value(b).filter(|x| x.is_finite());
                        let fc = self.set_a_f32_value(c).filter(|x| x.is_finite());
                        if let (Some(x), Some(y), Some(z)) = (fa, fb, fc) {
                            let r = x * y + z;
                            if r.is_finite() {
                                return Some(self.f32(r.to_bits()));
                            }
                        }
                        if fa == Some(0.0) || fb == Some(0.0) {
                            return Some(c);
                        }
                        if fa == Some(1.0) {
                            self.insts[i as usize].op = Op::Bin(Bin::Add, b, c);
                            *changed = true;
                            return None;
                        }
                        if fb == Some(1.0) {
                            self.insts[i as usize].op = Op::Bin(Bin::Add, a, c);
                            *changed = true;
                            return None;
                        }
                        if fc == Some(0.0) {
                            self.insts[i as usize].op = Op::Bin(Bin::Mul, a, b);
                            *changed = true;
                            return None;
                        }
                        // Fold sign negations into constants or cancel double negation:
                        // `FMad(-a, -b, c) -> FMad(a, b, c)`
                        // `FMad(-a, k, c) -> FMad(a, -k, c)`
                        // (2026-12-10: `commute_call_operands` may have swapped `a` and `b`
                        // in the call; the arguments are written back as a pair, so the
                        // order read above serves.)
                        if let (Some(na), Some(nb)) = (self.negated_float(a), self.negated_float(b))
                        {
                            if let Op::Call(_, ref mut mut_args) = self.insts[i as usize].op {
                                mut_args[1] = na;
                                mut_args[2] = nb;
                                *changed = true;
                            }
                            return None;
                        }
                        if let (Some(na), Some(kb)) = (self.negated_float(a), fb) {
                            let neg_k = self.f32((-kb).to_bits());
                            if let Op::Call(_, ref mut mut_args) = self.insts[i as usize].op {
                                mut_args[1] = na;
                                mut_args[2] = neg_k;
                                *changed = true;
                            }
                            return None;
                        }
                        if let (Some(ka), Some(nb)) = (fa, self.negated_float(b)) {
                            let neg_k = self.f32((-ka).to_bits());
                            if let Op::Call(_, ref mut mut_args) = self.insts[i as usize].op {
                                mut_args[1] = neg_k;
                                mut_args[2] = nb;
                                *changed = true;
                            }
                            return None;
                        }
                    } else if let (Some(ka), Some(kb), Some(kc)) =
                        (self.float_k(a), self.float_k(b), self.float_k(c))
                        && ka.is_finite()
                        && kb.is_finite()
                        && kc.is_finite()
                    {
                        let res = ka.mul_add(kb, kc);
                        if res != 0.0
                            || ((ka.is_sign_negative() ^ kb.is_sign_negative())
                                == kc.is_sign_negative())
                        {
                            return Some(self.f32(res.to_bits()));
                        }
                    }
                    return None;
                }
                // Saturate (7) and FAbs (6) with fast maths.
                if self.fast_fp
                    && name == "dx.op.unary.f32"
                    && let &[opcode, a] = args.as_slice()
                {
                    let op = self.int_value(opcode);
                    if op == Some(7) {
                        if let Some(x) = self.set_a_f32_value(a).filter(|v| v.is_finite()) {
                            return Some(self.f32(x.clamp(0.0, 1.0).to_bits()));
                        }
                        if self.unary_float_arg(a, 7).is_some() {
                            return Some(a);
                        }
                        if let Some(&[inner_op, x, y]) = self.call_args(a, "dx.op.binary.f32")
                            && self.int_value(inner_op) == Some(35)
                        {
                            for (v, lower) in [(x, y), (y, x)] {
                                if self.set_a_f32_value(lower).is_some_and(|k| k <= 0.0) {
                                    self.insts[i as usize].op = Op::Call(f, vec![opcode, v]);
                                    *changed = true;
                                    break;
                                }
                            }
                        }
                    } else if op == Some(6) {
                        if let Some(x) = self.set_a_f32_value(a).filter(|v| v.is_finite()) {
                            return Some(self.f32(x.abs().to_bits()));
                        }
                        if self.unary_float_arg(a, 6).is_some() {
                            return Some(a);
                        }
                        if let Some(v) = self.negated_float(a) {
                            self.insts[i as usize].op = Op::Call(f, vec![opcode, v]);
                            *changed = true;
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// The value of an f32 constant; `None` for anything else (vodka's `Module::f32_value`, its
    /// `bitcode.rs` 441-449, here under SET A's name, as `bitcode.rs` is SET B's) (2026-12-10).
    fn set_a_f32_value(&self, v: V) -> Option<f32> {
        match v {
            V::Const(i) => match self.consts[i as usize].1 {
                Const::Float(bits) => Some(f32::from_bits(bits)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `x` of `0.0 - x`.
    fn negated_float(&self, v: V) -> Option<V> {
        let &Op::Bin(Bin::Sub, zero, x) = self.op_of(v)? else {
            return None;
        };
        (self.set_a_f32_value(zero) == Some(0.0)).then_some(x)
    }

    /// The argument of the float unary DXIL operation `opcode` that `v` is.
    fn unary_float_arg(&self, v: V, opcode: i64) -> Option<V> {
        let &[code, x] = self.call_args(v, "dx.op.unary.f32")? else {
            return None;
        };
        (self.int_value(code) == Some(opcode)).then_some(x)
    }

    /// True if `v` is provably in `[0.0, 1.0]` (saturate, unit constant, select/phi of unit values).
    fn is_unit_interval(&self, v: V, depth: u32) -> bool {
        if let Some(k) = self.set_a_f32_value(v) {
            return (0.0..=1.0).contains(&k);
        }
        if self.unary_float_arg(v, 7).is_some() {
            return true;
        }
        if depth == 0 {
            return false;
        }
        match self.op_of(v) {
            Some(&Op::Select(_, a, b)) => {
                self.is_unit_interval(a, depth - 1) && self.is_unit_interval(b, depth - 1)
            }
            Some(Op::Phi(inc)) if !inc.is_empty() && inc.len() <= 4 => {
                inc.iter().all(|&(x, _)| self.is_unit_interval(x, depth - 1))
            }
            _ => false,
        }
    }

    /// (2026-12-10) Vodka keys IMax/IMin/UMax/UMin and IMad/UMad (and with fast maths
    /// FMax/FMin/FMad) whichever way round their first two operands are (its `KeyCtx::
    /// call_commutes`, 149-187). This tree's keys (as upstream's) see no function names or
    /// constants, so the walk puts those two operands in one order instead, which gives the
    /// same reuse: a constant last, else the earlier value first. Returns whether it swapped
    /// them.
    fn commute_call_operands(&mut self, i: u32, changed: &mut bool) -> bool {
        let rank = |v: V| (matches!(v, V::Const(_)), v);
        let Op::Call(_, args) = &mut self.insts[i as usize].op else {
            return false;
        };
        if args.len() < 3 || rank(args[2]) >= rank(args[1]) {
            return false;
        }
        args.swap(1, 2);
        *changed = true;
        true
    }

    // ---- PEEPHOLES, the pairs that hold: from vodka (skuza-oss/vodka, GPL-3.0-or-later) at
    // ---- v0.5.2, its `learn` (`opt.rs` 1045-1113) where it records them, `bool_not` (1029) and
    // ---- `fold_with_facts` (1116-1137), 2026-12-10. Upstream (#5460) learns the bits of i1
    // ---- selects in its own `learn` but keeps no such pairs; walked apart from `learn` here, so
    // ---- that both trees' `learn` stays as it is and the pairs come only with their bit.

    /// `x` of `x ^ true`.
    fn bool_not(&self, v: V) -> Option<V> {
        let V::Inst(xi) = v else { return None };
        let Op::Bin(Bin::Xor, x, y) = self.insts[xi as usize].op else {
            return None;
        };
        if self.int_k(y) == Some((1, 1)) {
            Some(x)
        } else if self.int_k(x) == Some((1, 1)) {
            Some(y)
        } else {
            None
        }
    }

    /// Notes the pairs of i1 values of which one at least holds in the block being walked, as
    /// `v` is `holds` there: the steps of vodka's `learn` that lead to one, the same depth.
    /// (vodka stops where a bit is known already; here `learn` has just marked them, so the
    /// depth alone bounds the walk, and a pair seen twice is kept once.)
    fn learn_or_pairs(&self, v: V, holds: bool, facts: &mut Facts, depth: u32) {
        let V::Inst(i) = v else { return };
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            Op::Bin(Bin::And, a, b) if holds => {
                self.learn_or_pairs(a, true, facts, depth - 1);
                self.learn_or_pairs(b, true, facts, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) => {
                if holds {
                    facts.record_or_pair(a, b);
                } else {
                    self.learn_or_pairs(a, false, facts, depth - 1);
                    self.learn_or_pairs(b, false, facts, depth - 1);
                }
            }
            Op::Bin(Bin::Xor, a, b) => {
                let (x, k) = match (self.int_k(a), self.int_k(b)) {
                    (None, Some((1, k))) => (a, k),
                    (Some((1, k)), None) => (b, k),
                    _ => return,
                };
                self.learn_or_pairs(x, holds != (k != 0), facts, depth - 1);
            }
            Op::Select(c, t, f) if self.int_bits(self.insts[i as usize].ty) == Some(1) => {
                let kt = self.int_k(t).map(|k| k.1);
                let kf = self.int_k(f).map(|k| k.1);
                if holds {
                    if kt == Some(0) {
                        self.learn_or_pairs(c, false, facts, depth - 1);
                        self.learn_or_pairs(f, true, facts, depth - 1);
                    } else if kf == Some(0) {
                        self.learn_or_pairs(c, true, facts, depth - 1);
                        self.learn_or_pairs(t, true, facts, depth - 1);
                    } else if kt == Some(1) {
                        facts.record_or_pair(c, f);
                    }
                } else if kt == Some(1) {
                    self.learn_or_pairs(c, false, facts, depth - 1);
                    self.learn_or_pairs(f, false, facts, depth - 1);
                } else if kf == Some(1) {
                    self.learn_or_pairs(c, true, facts, depth - 1);
                    self.learn_or_pairs(t, false, facts, depth - 1);
                } else if kt == Some(0)
                    && let Some(nf) = self.bool_not(f)
                {
                    facts.record_or_pair(c, nf);
                }
            }
            _ => {}
        }
    }

    /// Simplifies boolean/select expressions implied by dominated [`Facts`].
    fn fold_with_facts(&self, facts: &Facts, i: u32, yes: V) -> Option<V> {
        if facts.or_pairs.is_empty() {
            return None;
        }
        match self.insts[i as usize].op {
            Op::Bin(Bin::Or, a, b) if facts.has_or_pair(a, b) => Some(yes),
            Op::Select(c, t, f) => {
                let V::Inst(fi) = f else { return None };
                match self.insts[fi as usize].op {
                    Op::Bin(Bin::And, p, q)
                        if (p == t && facts.has_or_pair(c, q))
                            || (q == t && facts.has_or_pair(c, p)) =>
                    {
                        Some(t)
                    }
                    Op::Select(c2, t2, _) if t2 == t && facts.has_or_pair(c, c2) => Some(t),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    // ==== END OF SET A ====

    /// Whether `f` with `args` is `dx.op.binary.i32` `UMin` (opcode 40),
    /// returning its two operands `(a, b)`.
    fn umin_args(&self, f: u32, args: &[V]) -> Option<(V, V)> {
        if args.len() == 3
            && self.int_k(args[0]) == Some((32, 40))
            && self.funcs[f as usize].name == "dx.op.binary.i32"
        {
            Some((args[1], args[2]))
        } else {
            None
        }
    }

    /// Whether `v` is a `Const::Undef`.
    fn is_undef(&self, v: V) -> bool {
        matches!(v, V::Const(i) if self.consts[i as usize].1 == Const::Undef)
    }

    /// If `v` is an `i1` boolean NOT (`xor x, true`), returns `Some(x)`.
    fn is_i1_not(&self, v: V) -> Option<V> {
        let V::Inst(j) = v else { return None };
        let inst = &self.insts[j as usize];
        if self.int_bits(inst.ty) != Some(1) {
            return None;
        }
        let Op::Bin(Bin::Xor, a, b) = inst.op else {
            return None;
        };
        if self.int_k(b) == Some((1, 1)) {
            Some(a)
        } else if self.int_k(a) == Some((1, 1)) {
            Some(b)
        } else {
            None
        }
    }

    /// The value instruction `i` is known to have without it, if any: a
    /// constant or an earlier value. May instead give `i` simpler operands
    /// (`changed` says so).
    fn simplify(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let ty = self.insts[i as usize].ty;
        if self.legacy.contains(&i) && matches!(self.insts[i as usize].op, Op::Select(..)) {
            return self.legacy_product(i, changed);
        }
        match self.insts[i as usize].op {
            Op::Bin(op, a, b) => {
                // Floats: `x + 0.0`, `x * 1.0` and the like are not `x` for
                // every `x` (a negative zero, a signalling NaN).
                let bits = self.int_bits(ty)?;
                let (ka, kb) = (self.int_k(a).map(|k| k.1), self.int_k(b).map(|k| k.1));
                let all = mask(bits);
                if let (Some(x), Some(y)) = (ka, kb) {
                    // A shift by the width or more and a division by zero
                    // have no defined result: left as they are.
                    let amount = u32::try_from(y).ok().filter(|&y| y < bits);
                    let r = match op {
                        Bin::Add => x.wrapping_add(y),
                        Bin::Sub => x.wrapping_sub(y),
                        Bin::Mul => x.wrapping_mul(y),
                        Bin::And => x & y,
                        Bin::Or => x | y,
                        Bin::Xor => x ^ y,
                        Bin::Shl => x << amount?,
                        Bin::LShr => x >> amount?,
                        Bin::AShr => (signed(bits, x) >> amount?) as u64,
                        Bin::UDiv if y != 0 => x / y,
                        Bin::URem if y != 0 => x % y,
                        _ => return None,
                    };
                    return Some(self.k(ty, bits, r));
                }
                match (op, ka, kb) {
                    (
                        Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::LShr | Bin::AShr,
                        _,
                        Some(0),
                    ) => return Some(a),
                    (Bin::Add | Bin::Or | Bin::Xor, Some(0), _) => return Some(b),
                    (Bin::Mul | Bin::UDiv, _, Some(1)) => return Some(a),
                    (Bin::Mul, Some(1), _) => return Some(b),
                    (Bin::Mul | Bin::And, _, Some(0)) => return Some(b),
                    (Bin::Mul | Bin::And, Some(0), _) => return Some(a),
                    (Bin::And, _, Some(m)) if m == all => return Some(a),
                    (Bin::And, Some(m), _) if m == all => return Some(b),
                    (Bin::Or, _, Some(m)) if m == all => return Some(b),
                    (Bin::Or, Some(m), _) if m == all => return Some(a),
                    (Bin::And | Bin::Or, _, _) if a == b => return Some(a),
                    _ => {}
                }
                match op {
                    Bin::UDiv => {
                        if let Some(k) = kb
                            && k > 1
                            && k.is_power_of_two()
                        {
                            let shift = u64::from(k.trailing_zeros());
                            let ks = self.k(ty, bits, shift);
                            self.insts[i as usize].op = Op::Bin(Bin::LShr, a, ks);
                            *changed = true;
                        }
                        None
                    }
                    Bin::URem => {
                        if let Some(k) = kb {
                            if k == 1 {
                                return Some(self.k(ty, bits, 0));
                            }
                            if k > 1 && k.is_power_of_two() {
                                let km = self.k(ty, bits, k - 1);
                                self.insts[i as usize].op = Op::Bin(Bin::And, a, km);
                                *changed = true;
                            }
                        }
                        None
                    }
                    Bin::Xor => {
                        if a == b && !self.is_undef(a) {
                            return Some(self.k(ty, bits, 0));
                        }
                        let (other, k_outer) = match (ka, kb) {
                            (None, Some(k)) => (a, k),
                            (Some(k), None) => (b, k),
                            _ => return None,
                        };
                        if let V::Inst(j) = other
                            && let Op::Bin(Bin::Xor, x, y) = self.insts[j as usize].op
                        {
                            let inner = match (self.int_k(x), self.int_k(y)) {
                                (None, Some((_, k_inner))) => Some((x, k_inner)),
                                (Some((_, k_inner)), None) => Some((y, k_inner)),
                                _ => None,
                            };
                            if let Some((base, k_inner)) = inner {
                                let combined = (k_outer ^ k_inner) & all;
                                if combined == 0 {
                                    return Some(base);
                                }
                                let kc = self.k(ty, bits, combined);
                                self.insts[i as usize].op = Op::Bin(Bin::Xor, base, kc);
                                *changed = true;
                            }
                        }
                        None
                    }
                    Bin::And => {
                        let is_and_with = |m: &Self, inner: V, needle: V| -> bool {
                            matches!(
                                inner,
                                V::Inst(j) if matches!(
                                    m.insts[j as usize].op,
                                    Op::Bin(Bin::And, x, y) if x == needle || y == needle
                                )
                            )
                        };
                        if is_and_with(self, b, a) {
                            return Some(b);
                        }
                        if is_and_with(self, a, b) {
                            return Some(a);
                        }
                        let is_or_with = |m: &Self, inner: V, needle: V| -> bool {
                            !m.is_undef(needle)
                                && matches!(
                                    inner,
                                    V::Inst(j) if matches!(
                                        m.insts[j as usize].op,
                                        Op::Bin(Bin::Or, x, y)
                                            if (x == needle && !m.is_undef(y))
                                                || (y == needle && !m.is_undef(x))
                                    )
                                )
                        };
                        if is_or_with(self, b, a) {
                            return Some(a);
                        }
                        if is_or_with(self, a, b) {
                            return Some(b);
                        }
                        let is_not_of = |m: &Self, v: V, target: V| -> bool {
                            if m.is_undef(target) {
                                return false;
                            }
                            let V::Inst(j) = v else { return false };
                            let Op::Bin(Bin::Xor, x, y) = m.insts[j as usize].op else {
                                return false;
                            };
                            (x == target && m.int_k(y).is_some_and(|(_, k)| k == all))
                                || (y == target && m.int_k(x).is_some_and(|(_, k)| k == all))
                        };
                        if is_not_of(self, b, a) || is_not_of(self, a, b) {
                            return Some(self.k(ty, bits, 0));
                        }
                        None
                    }
                    Bin::Or => {
                        let is_or_with = |m: &Self, inner: V, needle: V| -> bool {
                            matches!(
                                inner,
                                V::Inst(j) if matches!(
                                    m.insts[j as usize].op,
                                    Op::Bin(Bin::Or, x, y) if x == needle || y == needle
                                )
                            )
                        };
                        if is_or_with(self, b, a) {
                            return Some(b);
                        }
                        if is_or_with(self, a, b) {
                            return Some(a);
                        }
                        let is_and_with = |m: &Self, inner: V, needle: V| -> bool {
                            !m.is_undef(needle)
                                && matches!(
                                    inner,
                                    V::Inst(j) if matches!(
                                        m.insts[j as usize].op,
                                        Op::Bin(Bin::And, x, y)
                                            if (x == needle && !m.is_undef(y))
                                                || (y == needle && !m.is_undef(x))
                                    )
                                )
                        };
                        if is_and_with(self, b, a) {
                            return Some(a);
                        }
                        if is_and_with(self, a, b) {
                            return Some(b);
                        }
                        let is_not_of = |m: &Self, v: V, target: V| -> bool {
                            if m.is_undef(target) {
                                return false;
                            }
                            let V::Inst(j) = v else { return false };
                            let Op::Bin(Bin::Xor, x, y) = m.insts[j as usize].op else {
                                return false;
                            };
                            (x == target && m.int_k(y).is_some_and(|(_, k)| k == all))
                                || (y == target && m.int_k(x).is_some_and(|(_, k)| k == all))
                        };
                        if is_not_of(self, b, a) || is_not_of(self, a, b) {
                            return Some(self.k(ty, bits, all));
                        }
                        None
                    }
                    _ => None,
                }
            }
            Op::Cmp(p, a, b) if p <= pred::TRUE => {
                // Two float constants compare one way (`v_mul_legacy` asks
                // whether its constant factor is zero).
                if let (V::Const(x), V::Const(y)) = (a, b)
                    && let (Const::Float(x), Const::Float(y)) =
                        (&self.consts[x as usize].1, &self.consts[y as usize].1)
                {
                    let (x, y) = (f32::from_bits(*x), f32::from_bits(*y));
                    let unordered = x.is_nan() || y.is_nan();
                    // Bits 0-2 of a predicate: equal, greater, less; bit 3:
                    // or unordered.
                    let holds = if unordered {
                        p & 8 != 0
                    } else {
                        (p & 1 != 0 && x == y) || (p & 2 != 0 && x > y) || (p & 4 != 0 && x < y)
                    };
                    return Some(self.bool(holds));
                }
                // `fcmp oeq x, 0.0` is unconditionally false when `x` is provably
                // normal, non-zero, and finite (e.g. `clamp(v, 1e-6, 1.0)`).
                if p == pred::OEQ {
                    let other = if self.float_k(b).is_some_and(|k| k == 0.0) {
                        Some(a)
                    } else if self.float_k(a).is_some_and(|k| k == 0.0) {
                        Some(b)
                    } else {
                        None
                    };
                    if other.is_some_and(|v| self.is_provably_nonzero_finite_f32(v)) {
                        return Some(self.bool(false));
                    }
                }
                None
            }
            Op::Cmp(p, a, b) => {
                if !(pred::EQ..=pred::SLE).contains(&p) {
                    return None;
                }
                let holds = |x: u64, y: u64, bits: u32| {
                    let (sx, sy) = (signed(bits, x), signed(bits, y));
                    match p {
                        pred::EQ => x == y,
                        pred::NE => x != y,
                        pred::IUGT => x > y,
                        pred::IUGE => x >= y,
                        pred::IULT => x < y,
                        pred::IULE => x <= y,
                        pred::SGT => sx > sy,
                        pred::SGE => sx >= sy,
                        pred::SLT => sx < sy,
                        _ => sx <= sy,
                    }
                };
                if let (Some((bits, x)), Some((_, y))) = (self.int_k(a), self.int_k(b)) {
                    return Some(self.bool(holds(x, y, bits)));
                }
                if a == b {
                    return Some(self.bool(holds(0, 0, 32)));
                }
                // A bit widened and tested again is the bit.
                if p == pred::NE
                    && self.int_k(b).is_some_and(|k| k.1 == 0)
                    && let V::Inst(z) = a
                    && let Op::Cast(Cast::ZExt, x) = self.insts[z as usize].op
                    && self.type_of(x) == ty
                {
                    return Some(x);
                }
                None
            }
            Op::Select(mut c, mut t, mut f) => {
                if let Some((_, c_val)) = self.int_k(c) {
                    return Some(if c_val != 0 { t } else { f });
                }
                if t == f {
                    return Some(t);
                }
                if self.int_bits(ty) == Some(1)
                    && self.int_k(t) == Some((1, 1))
                    && self.int_k(f) == Some((1, 0))
                {
                    return Some(c);
                }
                let mut inner = false;
                // Invert `select(xor(c, true), t, f)` -> `select(c, f, t)` for any type.
                while let Some(inner_c) = self.is_i1_not(c) {
                    if inner_c == c {
                        break;
                    }
                    c = inner_c;
                    std::mem::swap(&mut t, &mut f);
                    inner = true;
                }
                if let Some((_, c_val)) = self.int_k(c) {
                    return Some(if c_val != 0 { t } else { f });
                }
                // Under the same condition an inner select is one of its
                // operands (two guarded writes of one register in a row).
                while let V::Inst(x) = t
                    && let Op::Select(c2, t2, _) = self.insts[x as usize].op
                    && c2 == c
                {
                    (t, inner) = (t2, true);
                }
                while let V::Inst(x) = f
                    && let Op::Select(c2, _, f2) = self.insts[x as usize].op
                    && c2 == c
                {
                    (f, inner) = (f2, true);
                }
                if t == f {
                    return Some(t);
                }
                if self.int_bits(ty) == Some(1) {
                    if !self.is_undef(c) {
                        // Under `c == true`: `and(c, x) == x` and `or(!c, x) == x`.
                        for _ in 0..8 {
                            let V::Inst(x) = t else { break };
                            let next = match self.insts[x as usize].op {
                                Op::Select(c2, t2, _) if c2 == c => Some(t2),
                                Op::Bin(Bin::And, a, b) if a == c && !self.is_undef(b) => Some(b),
                                Op::Bin(Bin::And, a, b) if b == c && !self.is_undef(a) => Some(a),
                                Op::Bin(Bin::Or, a, b)
                                    if self.is_i1_not(a) == Some(c) && !self.is_undef(b) =>
                                {
                                    Some(b)
                                }
                                Op::Bin(Bin::Or, a, b)
                                    if self.is_i1_not(b) == Some(c) && !self.is_undef(a) =>
                                {
                                    Some(a)
                                }
                                _ => None,
                            };
                            match next {
                                Some(n) if n != t => {
                                    t = n;
                                    inner = true;
                                }
                                _ => break,
                            }
                        }
                        // Under `c == false`: `or(c, x) == x` and `and(!c, x) == x`.
                        for _ in 0..8 {
                            let V::Inst(x) = f else { break };
                            let next = match self.insts[x as usize].op {
                                Op::Select(c2, _, f2) if c2 == c => Some(f2),
                                Op::Bin(Bin::Or, a, b) if a == c && !self.is_undef(b) => Some(b),
                                Op::Bin(Bin::Or, a, b) if b == c && !self.is_undef(a) => Some(a),
                                Op::Bin(Bin::And, a, b)
                                    if self.is_i1_not(a) == Some(c) && !self.is_undef(b) =>
                                {
                                    Some(b)
                                }
                                Op::Bin(Bin::And, a, b)
                                    if self.is_i1_not(b) == Some(c) && !self.is_undef(a) =>
                                {
                                    Some(a)
                                }
                                _ => None,
                            };
                            match next {
                                Some(n) if n != f => {
                                    f = n;
                                    inner = true;
                                }
                                _ => break,
                            }
                        }
                        // Under `c == true`: `c` and `or(c, x)` evaluate to `true`.
                        let t_implied_true = t == c
                            || matches!(
                                t,
                                V::Inst(x) if matches!(
                                    self.insts[x as usize].op,
                                    Op::Bin(Bin::Or, a, b)
                                        if (a == c && !self.is_undef(b))
                                            || (b == c && !self.is_undef(a))
                                )
                            );
                        if t_implied_true {
                            t = self.bool(true);
                            inner = true;
                        }
                        // Under `c == false`: `c` and `and(c, x)` evaluate to `false`.
                        let f_implied_false = f == c
                            || matches!(
                                f,
                                V::Inst(x) if matches!(
                                    self.insts[x as usize].op,
                                    Op::Bin(Bin::And, a, b)
                                        if (a == c && !self.is_undef(b))
                                            || (b == c && !self.is_undef(a))
                                )
                            );
                        if f_implied_false {
                            f = self.bool(false);
                            inner = true;
                        }
                        if t == f {
                            return Some(t);
                        }
                    }
                    let t_true = self.int_k(t) == Some((1, 1));
                    let t_false = self.int_k(t) == Some((1, 0));
                    let f_true = self.int_k(f) == Some((1, 1));
                    let f_false = self.int_k(f) == Some((1, 0));
                    if t_true && f_false {
                        return Some(c);
                    }
                    if t_false && f_true {
                        let yes = self.bool(true);
                        self.insts[i as usize].op = Op::Bin(Bin::Xor, c, yes);
                        *changed = true;
                        return self.simplify(i, changed);
                    }
                    if !self.is_undef(c) {
                        // `select(c, !c, f)` / `select(c, and(!c, x), f)` -> `and(!c, f)`
                        // (zero-alloc: `!c` already exists).
                        let t_not_c = if self.is_i1_not(t) == Some(c) {
                            Some(t)
                        } else if let V::Inst(x) = t
                            && let Op::Bin(Bin::And, a, b) = self.insts[x as usize].op
                        {
                            if self.is_i1_not(a) == Some(c) && !self.is_undef(b) {
                                Some(a)
                            } else if self.is_i1_not(b) == Some(c) && !self.is_undef(a) {
                                Some(b)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(not_c) = t_not_c
                            && !self.is_undef(f)
                        {
                            self.insts[i as usize].op = Op::Bin(Bin::And, not_c, f);
                            *changed = true;
                            return self.simplify(i, changed);
                        }
                        // `select(c, t, !c)` / `select(c, t, or(!c, x))` -> `or(t, !c)`
                        // (zero-alloc: `!c` already exists).
                        let f_not_c = if self.is_i1_not(f) == Some(c) {
                            Some(f)
                        } else if let V::Inst(x) = f
                            && let Op::Bin(Bin::Or, a, b) = self.insts[x as usize].op
                        {
                            if self.is_i1_not(a) == Some(c) && !self.is_undef(b) {
                                Some(a)
                            } else if self.is_i1_not(b) == Some(c) && !self.is_undef(a) {
                                Some(b)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(not_c) = f_not_c
                            && !self.is_undef(t)
                        {
                            self.insts[i as usize].op = Op::Bin(Bin::Or, t, not_c);
                            *changed = true;
                            return self.simplify(i, changed);
                        }
                    }
                    if f_false && !self.is_undef(t) {
                        if t == c {
                            return Some(c);
                        }
                        self.insts[i as usize].op = Op::Bin(Bin::And, c, t);
                        *changed = true;
                        return self.simplify(i, changed);
                    }
                    if t_true && !self.is_undef(f) {
                        if f == c {
                            return Some(c);
                        }
                        self.insts[i as usize].op = Op::Bin(Bin::Or, c, f);
                        *changed = true;
                        return self.simplify(i, changed);
                    }
                }
                if self.types[ty.0 as usize] == TypeDef::Float
                    && self.float_k(t).is_some_and(|k| k.to_bits() == 0)
                    && let V::Inst(m_id) = f
                    && self.insts[m_id as usize].ty == ty
                    && let Op::Bin(Bin::Mul, ma, mb) = self.insts[m_id as usize].op
                {
                    let eq_zero_operand = |m: &Self, v: V| -> Option<V> {
                        let V::Inst(ci) = v else { return None };
                        let Op::Cmp(pred::OEQ, x, y) = m.insts[ci as usize].op else {
                            return None;
                        };
                        if m.float_k(y).is_some_and(|k| k == 0.0) {
                            Some(x)
                        } else if m.float_k(x).is_some_and(|k| k == 0.0) {
                            Some(y)
                        } else {
                            None
                        }
                    };
                    // Each rule below gives the select's own value, the sign of a zero
                    // product included: a finite or nonzero factor alone does not, as
                    // `-3 * 0` is -0 where the select gives +0.
                    if let Some(z_arg) = eq_zero_operand(self, c)
                        && (z_arg == ma || z_arg == mb)
                    {
                        // Half-finite legacy_mul: `select(fcmp oeq z_arg, 0.0, 0.0, fmul(ma, mb))`.
                        if self.is_provably_nonzero_finite_f32(z_arg) {
                            return Some(f);
                        }
                        let fin_a = self.is_provably_finite_f32(ma, 6);
                        let fin_b = self.is_provably_finite_f32(mb, 6);
                        if fin_a
                            && fin_b
                            && self.is_provably_nonneg_f32(ma, 6)
                            && self.is_provably_nonneg_f32(mb, 6)
                        {
                            return Some(f);
                        }
                    } else if let V::Inst(oi) = c
                        && let Op::Bin(Bin::Or, c1, c2) = self.insts[oi as usize].op
                        && let (Some(z1), Some(z2)) =
                            (eq_zero_operand(self, c1), eq_zero_operand(self, c2))
                        && ((z1 == ma && z2 == mb) || (z1 == mb && z2 == ma))
                    {
                        // Full legacy_mul: `select(or(fcmp oeq a, 0.0, fcmp oeq b, 0.0), 0.0, fmul(a, b))`.
                        let nz_a = self.is_provably_nonzero_finite_f32(ma);
                        let nz_b = self.is_provably_nonzero_finite_f32(mb);
                        if nz_a && nz_b {
                            return Some(f);
                        }
                        let fin_a = self.is_provably_finite_f32(ma, 6);
                        let fin_b = self.is_provably_finite_f32(mb, 6);
                        if fin_a
                            && fin_b
                            && self.is_provably_nonneg_f32(ma, 6)
                            && self.is_provably_nonneg_f32(mb, 6)
                        {
                            return Some(f);
                        }
                        let (c_ma, c_mb) = if z1 == ma { (c1, c2) } else { (c2, c1) };
                        if nz_a {
                            c = c_mb;
                            inner = true;
                        } else if nz_b {
                            c = c_ma;
                            inner = true;
                        }
                    }
                }
                if inner {
                    self.insts[i as usize].op = Op::Select(c, t, f);
                    *changed = true;
                }
                None
            }
            Op::Cast(op, x) => {
                let from = self.type_of(x);
                let through = match x {
                    V::Inst(y) => match self.insts[y as usize].op {
                        Op::Cast(op2, z) => Some((op2, z)),
                        _ => None,
                    },
                    _ => None,
                };
                match op {
                    Cast::Bitcast => {
                        if from == ty {
                            return Some(x);
                        }
                        // There and back: the bits are the same.
                        if let Some((Cast::Bitcast, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        let is_i32_f32_pair = (self.int_bits(from) == Some(32)
                            && self.types[ty.0 as usize] == TypeDef::Float)
                            || (self.types[from.0 as usize] == TypeDef::Float
                                && self.int_bits(ty) == Some(32));
                        if is_i32_f32_pair
                            && let V::Inst(s) = x
                            && let Op::Select(c, a, b) = self.insts[s as usize].op
                            && self.can_free_bitcast(a, from, ty)
                            && self.can_free_bitcast(b, from, ty)
                        {
                            let a2 = self.free_bitcast(a, from, ty).expect("pre-checked a");
                            let b2 = self.free_bitcast(b, from, ty).expect("pre-checked b");
                            self.insts[i as usize].op = Op::Select(c, a2, b2);
                            *changed = true;
                            return None;
                        }
                        self.const_bitcast(x, from, ty)
                    }
                    Cast::ZExt | Cast::SExt | Cast::Trunc => {
                        let to = self.int_bits(ty)?;
                        if let Some((bits, k)) = self.int_k(x) {
                            let k = if op == Cast::SExt {
                                signed(bits, k) as u64
                            } else {
                                k
                            };
                            return Some(self.k(ty, to, k));
                        }
                        // Widened and narrowed again.
                        if op == Cast::Trunc
                            && let Some((Cast::ZExt | Cast::SExt, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        None
                    }
                    _ => None,
                }
            }
            Op::Call(f, ref args) => {
                let (a, b) = self.umin_args(f, args)?;
                if self.int_bits(ty) != Some(32) {
                    return None;
                }
                if a == b {
                    return Some(a);
                }
                let ka = self.int_k(a).map(|k| k.1 as u32);
                let kb = self.int_k(b).map(|k| k.1 as u32);
                if let (Some(x), Some(y)) = (ka, kb) {
                    return Some(self.k(ty, 32, u64::from(x.min(y))));
                }
                if kb == Some(0) {
                    return Some(b);
                }
                if ka == Some(0) {
                    return Some(a);
                }
                if let Some(k) = kb
                    && self.known_u32_max(a, 12) <= k
                {
                    return Some(a);
                }
                if let Some(k) = ka
                    && self.known_u32_max(b, 12) <= k
                {
                    return Some(b);
                }
                // UMin(UMin(x, const_a), const_b) -> UMin(x, min(const_a, const_b)).
                let inner_const = |m: &Self, v: V| -> Option<(V, u32)> {
                    let V::Inst(j) = v else { return None };
                    let Op::Call(jf, jargs) = &m.insts[j as usize].op else {
                        return None;
                    };
                    let (x, y) = m.umin_args(*jf, jargs)?;
                    if let Some((_, c)) = m.int_k(y) {
                        Some((x, c as u32))
                    } else if let Some((_, c)) = m.int_k(x) {
                        Some((y, c as u32))
                    } else {
                        None
                    }
                };
                if let Some(k) = kb
                    && let Some((x, kc)) = inner_const(self, a)
                    && k < kc
                {
                    if let Op::Call(_, args) = &mut self.insts[i as usize].op {
                        args[1] = x;
                    }
                    *changed = true;
                    return None;
                }
                if let Some(k) = ka
                    && let Some((x, kc)) = inner_const(self, b)
                    && k < kc
                {
                    if let Op::Call(_, args) = &mut self.insts[i as usize].op {
                        args[2] = x;
                    }
                    *changed = true;
                    return None;
                }
                None
            }
            _ => None,
        }
    }

    /// What kind of instruction `i` is for merging.
    fn class(&self, effects: &[Effect], i: u32) -> Effect {
        match &self.insts[i as usize].op {
            Op::Bin(..)
            | Op::Cast(..)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Gep(..) => Effect::Pure,
            Op::Load(p) => {
                // A constant table reads the same whatever is stored.
                let base = match *p {
                    V::Inst(g) => match &self.insts[g as usize].op {
                        Op::Gep(_, base, _) => *base,
                        _ => *p,
                    },
                    _ => *p,
                };
                match base {
                    V::Global(g) if self.globals[g as usize].init.is_some() => Effect::Pure,
                    _ => Effect::Reads,
                }
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => Effect::Writes,
            Op::Phi(_) => Effect::Lanes,
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, as it stands at v0.5.2
            // (2026-12-10): a raw read of one of the host's own root tables (`t<SLOT_TABLES>`,
            // `t<SLOT_SHIFTS>`, `t<SLOT_MEMORY>`, `t<SLOT_STRIDES>` in `ROOT_CBV_SPACE`, an SRV)
            // is a value without an effect, reused across writes and back edges: no view of
            // the title's lies in them and no program writes them. The lists, shifts and
            // strides are written before a list that reads them is submitted (`cmac-gpu`
            // `descriptor/host.rs` `set_shift`); the memory directory may be written by the
            // processor while a list runs (`pipeline/host.rs` keeps it `DATA_VOLATILE`), with
            // nothing that orders that write against the program's reads, so one read of an
            // entry gives what every read of it could have given. The passes ported from vodka
            // that place or hoist work count on this. And an effect not in the table yet (a
            // function a pass added) is read off the function, as in vodka.
            Op::Call(f, _) => {
                if self.is_host_table_read(i) {
                    Effect::Pure
                } else {
                    effects
                        .get(*f as usize)
                        .copied()
                        .unwrap_or_else(|| effect(&self.funcs[*f as usize]))
                }
            }
        }
    }

    /// Whether the program holds a store to a buffer or an atomic (texture
    /// stores change no buffer).
    fn stores_to_buffers(&self) -> bool {
        let is_store: Vec<bool> = self
            .funcs
            .iter()
            .map(|f| {
                let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
                name.starts_with("bufferStore")
                    || name.starts_with("rawBufferStore")
                    || name.starts_with("atomic")
            })
            .collect();
        if !is_store.iter().any(|&s| s) {
            return false;
        }
        self.blocks.iter().flat_map(|blk| &blk.body).any(|&i| {
            matches!(self.insts[i as usize].op, Op::Call(f, _) if is_store[f as usize])
        })
    }

    fn fixed_funcs(&self) -> FixedFuncs {
        let mut buf_load = Vec::with_capacity(self.funcs.len());
        let mut annotate = None;
        let mut binding = None;
        for (idx, f) in self.funcs.iter().enumerate() {
            let name = f.name.as_str();
            let short = name.strip_prefix("dx.op.").unwrap_or(name);
            buf_load.push(short.starts_with("rawBufferLoad") || short.starts_with("bufferLoad"));
            if name == "dx.op.annotateHandle" {
                annotate = Some(idx as u32);
            } else if name == "dx.op.createHandleFromBinding" {
                binding = Some(idx as u32);
            }
        }
        FixedFuncs { buf_load, annotate, binding }
    }

    /// [`FIXED`]: whether `i` reads a buffer the program cannot change:
    /// any buffer read where the program stores to none (`every`), else a
    /// read of one of the host's own tables, which no view of the title's
    /// lies in.
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae and 250f2de, as it stands at
    // v0.5.2 (2026-12-10): a function past the end of `ff` (one a fold made during the walk) is
    // no buffer read; the binding must be one register named by its literal index, uniformly
    // (a singleton, which no other binding aliases); and the host's memory directory
    // (`SLOT_MEMORY`) counts as one of its tables, as in `class`. IDIOMS' `uniform_inst` asks
    // this too.
    fn fixed_read(&self, i: u32, every: bool, ff: &FixedFuncs) -> bool {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return false;
        };
        if !ff.buf_load.get(*f as usize).copied().unwrap_or(false) {
            return false;
        }
        if every {
            return true;
        }
        let call = |v: V, expected_fn: Option<u32>| -> Option<&[V]> {
            let target = expected_fn?;
            let V::Inst(a) = v else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            (*f == target).then_some(&args[..])
        };
        // The handle's binding: (first, last, space, class), class 0 an SRV.
        let binding = || -> Option<bool> {
            let [_, bound, _] = call(*args.get(1)?, ff.annotate)? else {
                return None;
            };
            let [_, V::Const(bind), index, nonuniform] = call(*bound, ff.binding)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[*bind as usize].1 else {
                return None;
            };
            // (2026-12-11: vodka's stricter binding test, which upstream LarpCity #5460's addition of
            // `SLOT_MEMORY` to the host's tables is part of already.)
            let reg = |k: usize| self.int_k(V::Const(fields[k])).map(|(_, v)| v);
            if fields.len() != 4
                || self.int_k(*nonuniform) != Some((1, 0))
                || reg(0)? != reg(1)?
                || self.int_k(*index)?.1 != reg(0)?
            {
                return None;
            }
            let r = u8::try_from(reg(0)?).ok()?;
            Some(
                matches!(r, SLOT_TABLES | SLOT_SHIFTS | SLOT_MEMORY | SLOT_STRIDES)
                    && reg(2)? == u64::from(ROOT_CBV_SPACE)
                    && reg(3)? == 0,
            )
        };
        binding().unwrap_or(false)
    }

    /// Extracts `((func_id, handle, index, elem_off), mask)` from a
    /// `dx.op.rawBufferLoad.*` (opcode 139) call with a valid constant mask `1..=15`.
    fn raw_buf_load_info(&self, i: u32, raw_buf_load_fn: &[bool]) -> Option<((u32, V, V, V), u8)> {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        // (2026-12-11: `get`, as a function made during the walk by a fold ported from vodka is
        // past the end of the list and is no raw load.)
        if !raw_buf_load_fn.get(*f as usize).copied().unwrap_or(false) || args.len() != 6 {
            return None;
        }
        if self.int_k(args[0]) != Some((32, 139)) {
            return None;
        }
        let (_, m) = self.int_k(args[4])?;
        let m = m as u8;
        if m == 0 || m > 15 {
            return None;
        }
        Some(((*f, args[1], args[2], args[3]), m))
    }

    /// [`FOLD`], [`REUSE`], [`FACTS`], [`LOADS`] and [`FIXED`]: one walk over the
    /// dominator tree (`tree`, made here when the caller has none). Returns whether anything
    /// changed.
    fn merge(&mut self, passes: u32, effects: &[Effect], tree: &mut Option<Tree>) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let tree = &*tree.get_or_insert_with(|| self.dominator_tree());
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as it stands at v0.5.2: IDIOMS'
        // `uniform_inst` asks `fixed_read` too, so the read-only test and the functions it
        // looks for are taken for either bit (2026-12-10).
        let immutable_reads = passes & (FIXED | IDIOMS) != 0 && !self.stores_to_buffers();
        let fixed_funcs = (passes & (FIXED | IDIOMS) != 0).then(|| self.fixed_funcs());
        let fixed = (passes & FIXED != 0).then_some(immutable_reads);
        // (2026-12-10, vodka 2a524c5: [`IDIOMS`]) Per instruction walked: whether every lane
        // that runs it gets the same value, whichever way the lanes came.
        let mut uniform = (passes & IDIOMS != 0).then(|| vec![false; self.insts.len()]);
        // cmac-key:sibling-begin
        // 2026-12-22. The first-lane reads an AMD host made for heap indices, which IDIOMS' read
        // fold must leave (`fold_idiom`; larp-amd 4.7.1). None on any other host
        // (`lower::heap_first_lane_enabled`; `CMAC_HEAP_FIRST_LANE=0` turns both off).
        self.keep_rlf = if passes & IDIOMS != 0 && crate::emit::lower::heap_first_lane_enabled() {
            self.heap_first_lane_reads()
        } else {
            Vec::new()
        };
        // cmac-key:sibling-end
        // (2026-12-10, vodka 6afd6b4 and 4cfce85: with [`PEEPHOLES`]) How each value indexes
        // heap handles: one that indexes them uniformly is not joined with one that does not
        // (`heap_index_kinds`, an AMD compiler crash).
        let mut index_kinds = (passes & PEEPHOLES != 0).then(|| self.heap_index_kinds());
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, as it stands at v0.5.2:
        // [`DOM_LOADS`]. Each block's memory region at its start (`memory_regions`: a block
        // whose ways in all leave the same region keeps it, a back edge or a write starts a
        // new one); a raw SRV load is reused in a block it dominates while the region there
        // is still the one it was read in, so no write stands on any way between (2026-12-10).
        let regions = (passes & DOM_LOADS != 0).then(|| self.memory_regions(tree, effects));
        // (2026-12-11: upstream LarpCity #5460's reuse of a raw load by one of a wider mask, beside
        // the vodka ports above when the two met.)
        let raw_buf_load_fn: Vec<bool> = self
            .funcs
            .iter()
            .map(|f| {
                let short = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
                short.starts_with("rawBufferLoad.")
            })
            .collect();
        let has_raw_load = raw_buf_load_fn.iter().any(|&x| x);
        // A narrower `rawBufferLoad` may reuse an earlier wider-mask load only
        // when it has no `extractvalue(..., 4)` (residency/OOB status) or
        // non-extract use, because OOB status can differ across widths.
        let raw_load_unsafe_narrow: Vec<bool> = if has_raw_load {
            let mut flags = vec![false; self.insts.len()];
            for blk in &self.blocks {
                for &u in blk.phis.iter().chain(&blk.body) {
                    match &self.insts[u as usize].op {
                        Op::Extract(V::Inst(src), lane) => {
                            if *lane >= 4 {
                                flags[*src as usize] = true;
                            }
                        }
                        op => {
                            for_each_operand(op, |v| {
                                if let V::Inst(src) = v {
                                    flags[src as usize] = true;
                                }
                            });
                        }
                    }
                }
                if let Some(Term::CondBr(V::Inst(src), ..)) = blk.term {
                    flags[src as usize] = true;
                }
            }
            flags
        } else {
            Vec::new()
        };
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut changed = false;
        // Joins of one value: until none is left (one gone can leave
        // another with one value).
        if passes & FOLD != 0 {
            let mut again = true;
            while again {
                again = false;
                for &b in &tree.order {
                    for &p in &self.blocks[b].phis {
                        if repl[p as usize].is_some() {
                            continue;
                        }
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            continue;
                        };
                        let mut one = None;
                        let mut same = true;
                        for &(v, _) in incoming {
                            let v = resolve(&repl, v);
                            if v == V::Inst(p) {
                                continue;
                            }
                            match one {
                                None => one = Some(v),
                                Some(o) if o == v => {}
                                Some(_) => same = false,
                            }
                        }
                        if let (true, Some(v)) = (same, one) {
                            repl[p as usize] = Some(v);
                            again = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        // The values every path to the block being walked has computed
        // (those of the blocks above it in the tree, and its own so far).
        let mut known = InstSet::default();
        let mut known_undo: Vec<(u64, u32)> = Vec::new();
        let mut known_raw: FxHashMap<(u32, V, V, V), (u8, u32)> = FxHashMap::default();
        let mut known_raw_undo: Vec<((u32, V, V, V), Option<(u8, u32)>)> = Vec::new();
        // (2026-12-10, vodka efcd2ae: [`DOM_LOADS`]) The raw SRV loads of the blocks above the
        // block being walked and of its own so far, by region, function and arguments.
        let mut known_dom_loads: FxHashMap<(usize, u32, Vec<V>), V> = FxHashMap::default();
        let mut dom_loads_undo: Vec<(usize, u32, Vec<V>)> = Vec::new();
        // The reads of the block being walked since its last store.
        let mut read = InstSet::default();
        let mut read_raw: FxHashMap<(u32, V, V, V), (u8, u32)> = FxHashMap::default();
        let mut facts = Facts::new(self.insts.len());
        let mut joins: FxHashMap<Vec<(usize, V)>, V> = FxHashMap::default();
        // (the keys of `joins` taken back for the next block's: it is only looked up in)
        let mut key: Vec<(usize, V)> = Vec::new();
        let mut spare_keys: Vec<Vec<(usize, V)>> = Vec::new();
        let (yes, no) = (self.bool(true), self.bool(false));
        // (2026-12-10: and the marks of `dom_loads_undo` and `facts.or_pairs_undo`, as vodka's;
        // 2026-12-11: and upstream LarpCity #5460's of `known_raw_undo`)
        enum Step {
            Enter(usize),
            Leave(usize, usize, usize, usize, usize, usize),
        }
        let mut steps = vec![Step::Enter(0)];
        while let Some(step) = steps.pop() {
            let b = match step {
                Step::Enter(b) => b,
                Step::Leave(known_mark, raw_mark, dom_mark, bits_mark, cmp_mark, or_mark) => {
                    for (hash, idx) in known_undo.drain(known_mark..) {
                        known.remove(hash, idx);
                    }
                    for (key, prev) in known_raw_undo.drain(raw_mark..).rev() {
                        match prev {
                            Some(val) => {
                                known_raw.insert(key, val);
                            }
                            None => {
                                known_raw.remove(&key);
                            }
                        }
                    }
                    for k in dom_loads_undo.drain(dom_mark..) {
                        known_dom_loads.remove(&k);
                    }
                    for idx in facts.bits_undo.drain(bits_mark..) {
                        facts.bits[idx as usize] = 0;
                    }
                    for k in facts.compares_undo.drain(cmp_mark..) {
                        facts.compares.remove(&k);
                    }
                    for pair in facts.or_pairs_undo.drain(or_mark..) {
                        facts.or_pairs.remove(&pair);
                    }
                    continue;
                }
            };
            let known_mark = known_undo.len();
            let raw_mark = known_raw_undo.len();
            let dom_mark = dom_loads_undo.len();
            let bits_mark = facts.bits_undo.len();
            let cmp_mark = facts.compares_undo.len();
            let or_mark = facts.or_pairs_undo.len();
            // Reached from one block alone, by one side of its branch: the
            // condition is that side's, here and in every block below.
            if passes & FACTS != 0
                && let [p] = tree.preds[b][..]
                && let Some(Term::CondBr(c, t, f)) = self.blocks[p].term
                && t != f
            {
                // (2026-12-11: upstream LarpCity #5460's depth of 32 for `learn`; vodka's pairs keep
                // its 8.)
                // (2026-12-11, round 4 upstream sync: upstream #5929, 5a5ff148, gives
                // `learn` the replacements, resolving each value it walks.)
                self.learn(&repl, c, b == t, &mut facts, 32);
                // (2026-12-10, vodka's `learn` at v0.5.2: [`PEEPHOLES`], the pairs of which
                // one holds, below the same branch)
                if passes & PEEPHOLES != 0 {
                    self.learn_or_pairs(resolve(&repl, c), b == t, &mut facts, 8);
                }
            }
            let has_bits = !facts.bits_undo.is_empty();
            let known_bit = |facts_bits: &[u8], v: V| match v {
                V::Inst(idx) => match facts_bits[idx as usize] {
                    2 => yes,
                    1 => no,
                    _ => v,
                },
                _ => v,
            };
            // (2026-12-10, vodka efcd2ae: [`DOM_LOADS`]) The block's memory region, until a
            // write in it starts the next.
            let mut region = regions.as_ref().map_or(0, |r| r[b]);
            read.clear();
            read_raw.clear();
            // Two joins of the same values from the same blocks are one.
            if passes & REUSE != 0 && self.blocks[b].phis.len() > 1 {
                spare_keys.extend(joins.drain().map(|(k, _)| k));
                for &p in &self.blocks[b].phis {
                    if repl[p as usize].is_some() {
                        continue;
                    }
                    let ty = self.insts[p as usize].ty;
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        continue;
                    };
                    key.clear();
                    for &(v, from) in incoming {
                        key.push((from, resolve(&repl, v)));
                    }
                    key.sort_unstable();
                    // The type too: an undefined value of one type is not
                    // that of another.
                    key.push((ty.0 as usize, V::Global(u32::MAX)));
                    match joins.get(&key) {
                        // (2026-12-10, vodka 6afd6b4: not two heap indices of different kinds)
                        Some(&first) if !Self::heap_kinds_apart(index_kinds.as_deref(), p, first) => {
                            Self::heap_kinds_join(index_kinds.as_mut(), p, first);
                            repl[p as usize] = Some(first);
                            changed = true;
                        }
                        Some(_) => {}
                        None => {
                            let next = spare_keys.pop().unwrap_or_default();
                            joins.insert(std::mem::replace(&mut key, next), V::Inst(p));
                        }
                    }
                }
            }
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = Vec::with_capacity(body.len());
            for i in body {
                map_operands(&mut self.insts[i as usize].op, |v| {
                    let v = resolve(&repl, v);
                    if !has_bits {
                        return v;
                    }
                    let bit = known_bit(&facts.bits, v);
                    changed |= bit != v;
                    bit
                });
                if !facts.compares.is_empty()
                    && let Op::Cmp(p, x, y) = self.insts[i as usize].op
                    && let Some(&holds) = facts.compares.get(&canonical_cmp(p, x, y))
                {
                    repl[i as usize] = Some(if holds { yes } else { no });
                    changed = true;
                    continue;
                }
                if passes & FOLD != 0
                    && let Some(v) = self.simplify(i, &mut changed)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                // From vodka's `simplify` (skuza-oss/vodka, GPL-3.0-or-later, v0.5.2):
                // [`PEEPHOLES`], the folds this tree's and upstream's `simplify` do not make
                // (2026-12-10).
                if passes & PEEPHOLES != 0
                    && let Some(v) = self.peephole(i, &mut changed)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                // (2026-12-10, vodka's at v0.5.2, its `opt.rs` 4422-4428: what the pairs that
                // hold here decide, [`PEEPHOLES`] with [`FACTS`])
                if passes & (FACTS | PEEPHOLES) == FACTS | PEEPHOLES
                    && let Some(v) = self.fold_with_facts(&facts, i, yes)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                // From vodka def3cc7 (sprint 2): [`INT_RANGE`], after the folds as there
                // (2026-12-10).
                if passes & INT_RANGE != 0
                    && let Some(v) = self.simplify_integer(i, &mut changed)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                // From vodka 250f2de and 2a524c5 (sprints 6 and 7): [`IDIOMS`], after the
                // integer folds as there; what is kept is then marked uniform or not
                // (2026-12-10).
                if let Some(uniform) = &mut uniform {
                    if let Some(v) = self.fold_idiom(i, uniform, &mut changed) {
                        repl[i as usize] = Some(v);
                        changed = true;
                        continue;
                    }
                    let ff = fixed_funcs.as_ref().expect("fixed_funcs built for IDIOMS");
                    uniform[i as usize] = self.uniform_inst(i, uniform, immutable_reads, ff);
                }
                let class = self.class(effects, i);
                let unchanging = match class {
                    // (2026-12-10, vodka efcd2ae: a read of the host's own tables is a value
                    // without an effect (`class`); with [`FIXED`] it is reused even without
                    // [`REUSE`], as this tree's `fixed_read` reused it before.)
                    Effect::Pure => {
                        (passes & REUSE != 0) || (fixed.is_some() && self.is_host_table_read(i))
                    }
                    Effect::Reads => fixed.is_some_and(|every| {
                        let ff = fixed_funcs.as_ref().expect("fixed_funcs built for FIXED");
                        self.fixed_read(i, every, ff)
                    }),
                    _ => false,
                };
                // (2026-12-11: and a read of the host's own tables, which vodka's `class` takes as
                // a value without an effect (efcd2ae), so that upstream LarpCity #5460's reuse by a
                // load of a wider mask still finds those reads when the two meet.)
                let raw_info = if has_raw_load && matches!(class, Effect::Reads | Effect::Pure) {
                    self.raw_buf_load_info(i, &raw_buf_load_fn)
                } else {
                    None
                };
                if unchanging {
                    if let Some((rkey, cur_mask)) = raw_info
                        && let Some(&(prev_mask, prev_id)) = known_raw.get(&rkey)
                        && (prev_mask & cur_mask) == cur_mask
                        && (prev_mask == cur_mask || !raw_load_unsafe_narrow[i as usize])
                    {
                        repl[i as usize] = Some(V::Inst(prev_id));
                        changed = true;
                        continue;
                    }
                    match known.get_or_insert(&self.insts, &self.types, i) {
                        // (2026-12-10, vodka 6afd6b4: not two heap indices of different kinds)
                        Lookup::Hit(first)
                            if !Self::heap_kinds_apart(index_kinds.as_deref(), i, first) =>
                        {
                            Self::heap_kinds_join(index_kinds.as_mut(), i, first);
                            repl[i as usize] = Some(first);
                            changed = true;
                            continue;
                        }
                        Lookup::Hit(_) => {}
                        Lookup::Inserted(hash) => known_undo.push((hash, i)),
                        Lookup::Unkeyable => {}
                    }
                    if let Some((rkey, cur_mask)) = raw_info {
                        let prev = known_raw.get(&rkey).copied();
                        if prev.is_none_or(|(pm, _)| cur_mask.count_ones() > pm.count_ones()) {
                            known_raw.insert(rkey, (cur_mask, i));
                            known_raw_undo.push((rkey, prev));
                        }
                    }
                } else {
                    // (2026-12-11, the vodka ports merged onto upstream LarpCity #5460: upstream
                    // makes the block's own reuse below an `else` of `unchanging`; vodka's
                    // `DOM_LOADS` goes first in it, as vodka has it, and the block's own reuse
                    // then runs for what it left, as it did there.)
                    if regions.is_some()
                        && class == Effect::Reads
                        && let Some(key) = self.raw_srv_key(i, region)
                    {
                        // From vodka efcd2ae: [`DOM_LOADS`], a raw SRV load of the same place in
                        // the same region in a block above (2026-12-10).
                        if let Some(&first) = known_dom_loads.get(&key) {
                            repl[i as usize] = Some(first);
                            changed = true;
                            continue;
                        }
                        known_dom_loads.insert(key.clone(), V::Inst(i));
                        dom_loads_undo.push(key);
                    }
                    if passes & LOADS != 0 && matches!(class, Effect::Reads | Effect::Lanes) {
                        // Reads of memory, and wave operations (the same lanes run
                        // the whole block): the block's own earlier one.
                        if let Some((rkey, cur_mask)) = raw_info
                            && let Some(&(prev_mask, prev_id)) = read_raw.get(&rkey)
                            && (prev_mask & cur_mask) == cur_mask
                            && (prev_mask == cur_mask || !raw_load_unsafe_narrow[i as usize])
                        {
                            repl[i as usize] = Some(V::Inst(prev_id));
                            changed = true;
                            continue;
                        }
                        if let Lookup::Hit(first) = read.get_or_insert(&self.insts, &self.types, i)
                            // (2026-12-10, vodka 6afd6b4: not two heap indices of different kinds)
                            && !Self::heap_kinds_apart(index_kinds.as_deref(), i, first)
                        {
                            Self::heap_kinds_join(index_kinds.as_mut(), i, first);
                            repl[i as usize] = Some(first);
                            changed = true;
                            continue;
                        }
                        if let Some((rkey, cur_mask)) = raw_info {
                            let prev = read_raw.get(&rkey).copied();
                            if prev.is_none_or(|(pm, _)| cur_mask.count_ones() > pm.count_ones()) {
                                read_raw.insert(rkey, (cur_mask, i));
                            }
                        }
                    }
                }
                if class == Effect::Writes {
                    // (2026-12-10, vodka efcd2ae: [`DOM_LOADS`]'s next region, numbered as
                    // `memory_regions` numbers it)
                    region = self.blocks.len() + i as usize;
                    read.clear();
                    read_raw.clear();
                }
                kept.push(i);
            }
            self.blocks[b].body = kept;
            if let Some(Term::CondBr(c, mut t, mut f)) = self.blocks[b].term {
                let mut c = resolve(&repl, c);
                if has_bits {
                    c = known_bit(&facts.bits, c);
                }
                if passes & FOLD != 0 {
                    while let Some(inner_c) = self.is_i1_not(c) {
                        let next_c = resolve(&repl, inner_c);
                        let next_c = if has_bits {
                            known_bit(&facts.bits, next_c)
                        } else {
                            next_c
                        };
                        if next_c == c {
                            break;
                        }
                        c = next_c;
                        std::mem::swap(&mut t, &mut f);
                        changed = true;
                    }
                }
                self.blocks[b].term = Some(Term::CondBr(c, t, f));
            }
            steps.push(Step::Leave(known_mark, raw_mark, dom_mark, bits_mark, cmp_mark, or_mark));
            for &c in tree.children[b].iter().rev() {
                steps.push(Step::Enter(c));
            }
        }
        if !changed {
            return false;
        }
        // Everything that read a replaced value reads its replacement
        // (joins read values from blocks walked after them).
        for blk in &mut self.blocks {
            blk.phis.retain(|&p| repl[p as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// Every operand, join and branch condition that reads a replaced value reads its
    /// replacement; a replaced join leaves its block. (`merge`'s last step as a function of
    /// its own, as in vodka, for the passes ported from it; 2026-12-10.)
    fn rewrite_values(&mut self, repl: &[Option<V>]) {
        // Everything that read a replaced value reads its replacement
        // (joins read values from blocks walked after them).
        for blk in &mut self.blocks {
            blk.phis.retain(|&p| repl[p as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(repl, v));
            }
        }
    }

    // cmac-key:added-begin
    /// 2026-12-18. From vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7, its
    /// `CLASS_CONE_MUL` (`relax_class_products`): in a program that tests a float class, an
    /// exact legacy product whose factors pass the test of the fast product
    /// (`Module::class_products`) stays exact only where a class test, an ordered or
    /// unordered compare, or a strict output can read it (their backward cones); elsewhere
    /// its select gives way to the plain product, as in a program without a test. Returns
    /// whether a product changed.
    pub(crate) fn relax_class_products(&mut self) -> bool {
        if self.class_products.is_empty() {
            return false;
        }
        let noted = std::mem::take(&mut self.class_products);
        let mut strict = self.strict_fp_insts();
        let inputs = self.class_inputs.clone();
        self.backward_cone(&inputs, &mut strict);
        let mut repl = vec![None; self.insts.len()];
        let mut changed = false;
        for i in noted {
            if strict[i as usize] {
                continue;
            }
            let Op::Select(_, zero, product) = self.insts[i as usize].op else {
                continue;
            };
            let V::Inst(p) = product else {
                continue;
            };
            if self.float_k(zero).map(f32::to_bits) != Some(0)
                || !matches!(self.insts[p as usize].op, Op::Bin(Bin::Mul, _, _))
            {
                continue;
            }
            repl[i as usize] = Some(product);
            // (ours: `CMAC_LEGACY_MUL=data`'s clean-up no longer looks at it)
            self.legacy.remove(&i);
            changed = true;
        }
        if changed {
            for blk in &mut self.blocks {
                blk.body.retain(|&i| repl[i as usize].is_none());
            }
            self.rewrite_values(&repl);
        }
        changed
    }
    // cmac-key:added-end

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka
    // holds it, unchanged: [`SELECTS`] (2026-12-10).
    /// Collapses nested `select` chains and factors common outer `select`/`and`/`or`
    /// operations out of `select` arms so duplicated per-lane guard trees shrink
    /// exponentially and expose CSE opportunities in `merge()`.
    fn simplify_select_trees(&mut self) -> bool {
        let mut any_changed = false;
        let i1_ty = self.int(1);
        for _ in 0..4 {
            let reached = self.reached();
            let mut uses = vec![0u32; self.insts.len()];
            for (b, blk) in self.blocks.iter().enumerate() {
                if !reached[b] {
                    continue;
                }
                for &id in blk.phis.iter().chain(&blk.body) {
                    for_each_operand(&self.insts[id as usize].op, |v| {
                        if let V::Inst(u) = v {
                            uses[u as usize] += 1;
                        }
                    });
                }
                if let Some(Term::CondBr(V::Inst(u), _, _)) = blk.term {
                    uses[u as usize] += 1;
                }
            }
            let mut round_changed = false;
            let num_blocks = self.blocks.len();
            for b in 0..num_blocks {
                if !reached[b] || self.blocks[b].body.is_empty() {
                    continue;
                }
                let old_body = std::mem::take(&mut self.blocks[b].body);
                let mut new_body = Vec::with_capacity(old_body.len());
                for i in old_body {
                    let ty = self.insts[i as usize].ty;
                    if let Op::Select(c, t, f) = self.insts[i as usize].op {
                        // 1. `select(c1, select(c2, a, b), b)` -> `select(c1 & c2, a, b)`
                        if let V::Inst(ti) = t
                            && uses[ti as usize] == 1
                            && let Op::Select(c2, a, b_arm) = self.insts[ti as usize].op
                            && b_arm == f
                        {
                            let m_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i1_ty,
                                op: Op::Bin(Bin::And, c, c2),
                            });
                            uses.push(1);
                            uses[ti as usize] = 0;
                            self.insts[i as usize].op = Op::Select(V::Inst(m_id), a, f);
                            new_body.push(m_id);
                            new_body.push(i);
                            round_changed = true;
                            continue;
                        }
                        // 2. `select(c1, a, select(c2, a, b))` -> `select(c1 | c2, a, b)`
                        if let V::Inst(fi) = f
                            && uses[fi as usize] == 1
                            && let Op::Select(c2, a, b_arm) = self.insts[fi as usize].op
                            && a == t
                        {
                            let m_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i1_ty,
                                op: Op::Bin(Bin::Or, c, c2),
                            });
                            uses.push(1);
                            uses[fi as usize] = 0;
                            self.insts[i as usize].op = Op::Select(V::Inst(m_id), t, b_arm);
                            new_body.push(m_id);
                            new_body.push(i);
                            round_changed = true;
                            continue;
                        }
                        // 3. `select(c1, or(c2, x), x)` (i1) -> `or(c1 & c2, x)`
                        if ty == i1_ty
                            && let V::Inst(ti) = t
                            && uses[ti as usize] == 1
                            && let Op::Bin(Bin::Or, oa, ob) = self.insts[ti as usize].op
                            && (oa == f || ob == f)
                        {
                            let c2 = if oa == f { ob } else { oa };
                            let m_id = self.insts.len() as u32;
                            self.insts.push(Inst {
                                ty: i1_ty,
                                op: Op::Bin(Bin::And, c, c2),
                            });
                            uses.push(1);
                            uses[ti as usize] = 0;
                            self.insts[i as usize].op = Op::Bin(Bin::Or, V::Inst(m_id), f);
                            new_body.push(m_id);
                            new_body.push(i);
                            round_changed = true;
                            continue;
                        }
                        // 4. Factor identical outer select/and/or out of both arms when at least
                        //    one arm is single-use (net instruction count <= 0 and exposes CSE):
                        //    `select(c, op(k, a), op(k, b))` -> `op(k, select(c, a, b))`
                        if let (V::Inst(ti), V::Inst(fi)) = (t, f)
                            && ti != fi
                            && (uses[ti as usize] == 1 || uses[fi as usize] == 1)
                        {
                            let factored = match (
                                self.insts[ti as usize].op.clone(),
                                self.insts[fi as usize].op.clone(),
                            ) {
                                (Op::Select(d1, a1, b1), Op::Select(d2, a2, b2)) if d1 == d2 => {
                                    if a1 == a2 {
                                        Some((Op::Select(c, b1, b2), true, d1, a1))
                                    } else if b1 == b2 {
                                        Some((Op::Select(c, a1, a2), false, d1, b1))
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            };
                            if let Some((inner_op, shared_true, d1, k)) = factored {
                                let s_id = self.insts.len() as u32;
                                self.insts.push(Inst { ty, op: inner_op });
                                uses.push(1);
                                uses[ti as usize] = uses[ti as usize].saturating_sub(1);
                                uses[fi as usize] = uses[fi as usize].saturating_sub(1);
                                self.insts[i as usize].op = if shared_true {
                                    Op::Select(d1, k, V::Inst(s_id))
                                } else {
                                    Op::Select(d1, V::Inst(s_id), k)
                                };
                                new_body.push(s_id);
                                new_body.push(i);
                                round_changed = true;
                                continue;
                            }
                            if self.int_bits(ty).is_some()
                                && let (Op::Bin(bop1, a1, b1), Op::Bin(bop2, a2, b2)) = (
                                    self.insts[ti as usize].op.clone(),
                                    self.insts[fi as usize].op.clone(),
                                )
                                && bop1 == bop2
                                && matches!(bop1, Bin::And | Bin::Or)
                            {
                                let shared = if a1 == a2 {
                                    Some((a1, b1, b2))
                                } else if a1 == b2 {
                                    Some((a1, b1, a2))
                                } else if b1 == a2 {
                                    Some((b1, a1, b2))
                                } else if b1 == b2 {
                                    Some((b1, a1, a2))
                                } else {
                                    None
                                };
                                if let Some((k, o1, o2)) = shared {
                                    let s_id = self.insts.len() as u32;
                                    self.insts.push(Inst {
                                        ty,
                                        op: Op::Select(c, o1, o2),
                                    });
                                    uses.push(1);
                                    uses[ti as usize] = uses[ti as usize].saturating_sub(1);
                                    uses[fi as usize] = uses[fi as usize].saturating_sub(1);
                                    self.insts[i as usize].op = Op::Bin(bop1, k, V::Inst(s_id));
                                    new_body.push(s_id);
                                    new_body.push(i);
                                    round_changed = true;
                                    continue;
                                }
                            }
                        }
                    }
                    new_body.push(i);
                }
                self.blocks[b].body = new_body;
            }
            if !round_changed {
                break;
            }
            any_changed = true;
        }
        any_changed
    }

    /// [`SELECTS`]: in the arm a select takes where its condition holds (or fails), reached
    /// through values read once that only compute, another select on the same condition gives
    /// its arm for that case.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, larpcity/larp #3145 as vodka
    /// holds it, unchanged (2026-12-10).
    fn narrow_guarded_selects(&mut self) -> bool {
        let reached = self.reached();
        let mut uses = vec![0u32; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(u), _, _)) = blk.term {
                uses[u as usize] += 1;
            }
        }
        let is_safe_passthrough = |id: u32, insts: &[Inst], funcs: &[Func]| -> bool {
            let eff = match &insts[id as usize].op {
                Op::Call(f, _) => effect(&funcs[*f as usize]),
                _ => Effect::Pure,
            };
            if eff != Effect::Pure {
                return false;
            }
            matches!(
                insts[id as usize].op,
                Op::Bin(b, ..) if !matches!(b, Bin::SDiv | Bin::UDiv | Bin::URem)
            ) || matches!(
                insts[id as usize].op,
                Op::Cast(..) | Op::Cmp(..) | Op::Extract(..) | Op::Select(..)
            )
        };
        let mut dead_q = Vec::new();
        let drop_dead_uses = |dead_q: &mut Vec<u32>,
                              uses: &mut [u32],
                              insts: &[Inst],
                              funcs: &[Func]| {
            while let Some(d) = dead_q.pop() {
                let is_pure = match &insts[d as usize].op {
                    Op::Call(f, _) => effect(&funcs[*f as usize]) == Effect::Pure,
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
                    _ => true,
                };
                if !is_pure {
                    continue;
                }
                for_each_operand(&insts[d as usize].op, |v| {
                    if let V::Inst(op) = v
                        && uses[op as usize] > 0
                    {
                        uses[op as usize] -= 1;
                        if uses[op as usize] == 0 {
                            dead_q.push(op);
                        }
                    }
                });
            }
        };
        // 2026-12-11, from vodka (skuza-oss/vodka, GPL-3.0-or-later) 8c65543 (v0.5.5, its #222,
        // isolated by Heyguys34): values that are already dead (no use) give back the uses they
        // hold before the walk, so a value read by a live arm and by dead code counts only the
        // live use. With the skip of dead selects below, this is vodka's fix of this pass: a
        // select made dead earlier in the backward walk was still visited, and it rewrote an
        // operand its dead arm shared with a live one to that dead arm's choice, so the live
        // code read the wrong value. Vodka found it in about 5% of all pipelines (red smoke
        // and explosions); here it is also the likely cause of clothing (chains, shirts, hats)
        // drawn stretched and deformed (the user's report, 2026-12-11). Changes the
        // translation of the programs it touched, so those pipelines are made again once.
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                if uses[id as usize] == 0 {
                    dead_q.push(id);
                }
            }
        }
        drop_dead_uses(&mut dead_q, &mut uses, &self.insts, &self.funcs);

        let mut changed = false;
        let block_count = self.blocks.len();
        for b in (0..block_count).rev() {
            if !reached[b] {
                continue;
            }
            for idx in (0..self.blocks[b].body.len()).rev() {
                let s_id = self.blocks[b].body[idx];
                // (vodka 8c65543, 2026-12-11: a select no live code reads any more is left
                // alone; rewriting through it corrupted the live arm, see above.)
                if uses[s_id as usize] == 0 {
                    continue;
                }
                let Op::Select(cond, t, f) = self.insts[s_id as usize].op else {
                    continue;
                };
                let mut stack = vec![(t, true), (f, false)];
                let mut seen = std::collections::HashSet::new();
                while let Some((val, want)) = stack.pop() {
                    let V::Inst(u) = val else {
                        continue;
                    };
                    if uses[u as usize] != 1
                        || !seen.insert(u)
                        || !is_safe_passthrough(u, &self.insts, &self.funcs)
                    {
                        continue;
                    }
                    let mut op = self.insts[u as usize].op.clone();
                    let mut local_changed = false;
                    let mut next = Vec::new();
                    map_operands(&mut op, |v| {
                        if let V::Inst(s2) = v
                            && let Op::Select(c2, t2, f2) = self.insts[s2 as usize].op
                            && c2 == cond
                        {
                            let chosen = if want { t2 } else { f2 };
                            if chosen != v {
                                if uses[s2 as usize] > 0 {
                                    uses[s2 as usize] -= 1;
                                    if uses[s2 as usize] == 0 {
                                        dead_q.push(s2);
                                    }
                                }
                                if let V::Inst(cn) = chosen {
                                    uses[cn as usize] += 1;
                                }
                                drop_dead_uses(&mut dead_q, &mut uses, &self.insts, &self.funcs);
                                local_changed = true;
                                next.push(chosen);
                                return chosen;
                            }
                        }
                        next.push(v);
                        v
                    });
                    if local_changed {
                        self.insts[u as usize].op = op;
                        changed = true;
                    }
                    for nv in next {
                        stack.push((nv, want));
                    }
                }
            }
        }
        changed
    }

    /// Classifies handles provably safe from straddling for same-BB scalar
    /// `rawBufferLoad.i32(mask=1)` coalescing.
    fn coalesce_handle_kind(
        &self,
        h: V,
        ff: &FixedFuncs,
        heap_fn: Option<u32>,
    ) -> Option<CoalesceHandle> {
        let call = |v: V, expected_fn: Option<u32>| -> Option<&[V]> {
            let target = expected_fn?;
            let V::Inst(a) = v else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            (*f == target).then_some(&args[..])
        };
        let annotated = call(h, ff.annotate)?;
        let raw_h = *annotated.get(1)?;
        if let Some(made) = call(raw_h, ff.binding) {
            let V::Const(bind) = *made.get(1)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[bind as usize].1 else {
                return None;
            };
            let field = |n: usize| match self.consts[*fields.get(n)? as usize].1 {
                Const::Int(x) => Some(x as u64 & 0xffff_ffff),
                _ => None,
            };
            if field(2)? != u64::from(ROOT_CBV_SPACE) || field(3)? != 0 {
                return None;
            }
            let slot = field(0)?;
            if slot == u64::from(SLOT_TABLES)
                || slot == u64::from(SLOT_SHIFTS)
                || slot == u64::from(SLOT_STRIDES)
            {
                return Some(CoalesceHandle::HostTable);
            }
            if slot == u64::from(SLOT_MEMORY) {
                return Some(CoalesceHandle::AlignedGranule16);
            }
            return None;
        }
        if let Some(made) = call(raw_h, heap_fn) {
            // Must be view heap (`sampler == false`) and raw SRV (`props0 == 11`, not UAV).
            if self.int_k(*made.get(2)?) != Some((1, 0)) {
                return None;
            }
            let V::Const(props) = *annotated.get(2)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return None;
            };
            let props0 = match self.consts[*fields.first()? as usize].1 {
                Const::Int(x) => x as u64 & 0xffff_ffff,
                _ => return None,
            };
            if props0 != 11 {
                return None;
            }
            let heap_slot = u64::from(heap_view_slot());
            let mut idx = *made.get(1)?;
            // Unwrap optional `UMin(idx, VIEW_LIMIT)` clamp emitted by `Shader::heap_handle`.
            if let V::Inst(u) = idx
                && let Op::Call(uf, uargs) = &self.insts[u as usize].op
                && let Some((a, b)) = self.umin_args(*uf, uargs)
            {
                if self.int_k(b).is_some_and(|(_, lim)| lim >= heap_slot) {
                    idx = a;
                } else if self.int_k(a).is_some_and(|(_, lim)| lim >= heap_slot) {
                    idx = b;
                }
            }
            if self.int_k(idx) == Some((32, heap_slot)) {
                return Some(CoalesceHandle::AlignedGranule16);
            }
        }
        None
    }

    /// Decomposes a post-clamp byte offset into `(base, delta)` by unwrapping
    /// only `Bin::Add` with a constant and `Bin::Or` with a constant strictly
    /// below the base's provable alignment (NEVER looking through `UMin` or
    /// `Select`/`shifted` clamps).
    fn decompose_raw_offset(&self, mut v: V) -> (Option<V>, u32) {
        let mut delta = 0u32;
        for _ in 0..8 {
            if let Some((32, k)) = self.int_k(v) {
                return (None, delta.wrapping_add(k as u32));
            }
            let V::Inst(idx) = v else {
                return (Some(v), delta);
            };
            match self.insts[idx as usize].op {
                Op::Bin(Bin::Add, a, b) => {
                    if let Some((32, k)) = self.int_k(b) {
                        delta = delta.wrapping_add(k as u32);
                        v = a;
                    } else if let Some((32, k)) = self.int_k(a) {
                        delta = delta.wrapping_add(k as u32);
                        v = b;
                    } else {
                        return (Some(v), delta);
                    }
                }
                Op::Bin(Bin::Or, a, b) => {
                    if let Some((32, k)) = self.int_k(b) {
                        let k32 = k as u32;
                        if k32 < self.known_align(a, 12) {
                            delta = delta.wrapping_add(k32);
                            v = a;
                            continue;
                        }
                    } else if let Some((32, k)) = self.int_k(a) {
                        let k32 = k as u32;
                        if k32 < self.known_align(b, 12) {
                            delta = delta.wrapping_add(k32);
                            v = b;
                            continue;
                        }
                    }
                    return (Some(v), delta);
                }
                _ => return (Some(v), delta),
            }
        }
        (Some(v), delta)
    }

    /// Guarded same-BB post-clamp coalescing of adjacent scalar
    /// `rawBufferLoad.i32(mask=1)` calls on provably non-straddling handles
    /// into 2/3/4-dword vector loads (`mask = 3/7/15`) with true alignment.
    fn coalesce_raw_loads(&mut self, effects: &[Effect]) -> bool {
        let Some(raw_load_i32_fn) = self
            .funcs
            .iter()
            .position(|f| f.name == "dx.op.rawBufferLoad.i32")
            .map(|i| i as u32)
        else {
            return false;
        };
        let ff = self.fixed_funcs();
        let heap_fn = self
            .funcs
            .iter()
            .position(|f| f.name == "dx.op.createHandleFromHeap")
            .map(|i| i as u32);
        let n_insts = self.insts.len();
        let mut unsafe_coalesce = vec![false; n_insts];
        let mut has_extract0 = vec![false; n_insts];
        for blk in &self.blocks {
            for &u in blk.phis.iter().chain(&blk.body) {
                match &self.insts[u as usize].op {
                    Op::Extract(V::Inst(src), 0) => has_extract0[*src as usize] = true,
                    Op::Extract(V::Inst(src), _) => unsafe_coalesce[*src as usize] = true,
                    op => for_each_operand(op, |v| {
                        if let V::Inst(src) = v {
                            unsafe_coalesce[src as usize] = true;
                        }
                    }),
                }
            }
            if let Some(Term::CondBr(V::Inst(src), ..)) = blk.term {
                unsafe_coalesce[src as usize] = true;
            }
        }

        const COALESCE_MAX_DIST: usize = 24;

        #[derive(Clone, Copy)]
        struct Cand {
            id: u32,
            pos: usize,
            handle: V,
            elem_off: V,
            off: V,
            base: Option<V>,
            delta: u32,
            orig_align: u32,
            kind: CoalesceHandle,
        }

        let reached = self.reached();
        let mut widened: Vec<(u32, u8, u32)> = Vec::new();
        let mut rewrites: Vec<Option<(u32, u32)>> = vec![None; n_insts];
        let mut seg: Vec<Cand> = Vec::new();

        let flush_seg = |m: &Self,
                         seg: &mut Vec<Cand>,
                         widened: &mut Vec<(u32, u8, u32)>,
                         rewrites: &mut [Option<(u32, u32)>]| {
            if seg.len() < 2 {
                seg.clear();
                return;
            }
            let mut consumed = vec![false; seg.len()];
            for i in 0..seg.len() {
                if consumed[i] {
                    continue;
                }
                let c0 = seg[i];
                if m.known_u32_max(c0.off, 12) > 0x7fff_ffc0 {
                    continue;
                }
                if c0.kind == CoalesceHandle::AlignedGranule16
                    && c0.base.is_some_and(|b| m.known_align(b, 12) < 16)
                {
                    continue;
                }
                let mut lanes: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                let mut n = 1usize;
                for k in 1..4usize {
                    if c0.kind == CoalesceHandle::AlignedGranule16
                        && (c0.delta % 16) + 4 * (k as u32 + 1) > 16
                    {
                        break;
                    }
                    let want_delta = c0.delta.wrapping_add(4 * (k as u32));
                    let mut found = false;
                    for j in (i + 1)..seg.len() {
                        if seg[j].pos - c0.pos > COALESCE_MAX_DIST {
                            break;
                        }
                        if !consumed[j]
                            && seg[j].handle == c0.handle
                            && seg[j].elem_off == c0.elem_off
                            && seg[j].base == c0.base
                            && seg[j].delta == want_delta
                        {
                            lanes[k - 1].push(j);
                            found = true;
                        }
                    }
                    if !found {
                        break;
                    }
                    n = k + 1;
                }
                if n >= 2 {
                    consumed[i] = true;
                    for k in 1..n {
                        for &j in &lanes[k - 1] {
                            consumed[j] = true;
                            rewrites[seg[j].id as usize] = Some((c0.id, k as u32));
                        }
                    }
                    let new_mask = (1u8 << n) - 1;
                    let prov_align = m.known_align(c0.off, 12).max(c0.orig_align);
                    let new_align = if prov_align >= 16 {
                        16
                    } else if prov_align >= 8 {
                        8
                    } else {
                        4
                    };
                    widened.push((c0.id, new_mask, new_align));
                }
            }
            seg.clear();
        };

        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            seg.clear();
            for (pos, &id) in blk.body.iter().enumerate() {
                if self.class(effects, id) == Effect::Writes {
                    flush_seg(self, &mut seg, &mut widened, &mut rewrites);
                    continue;
                }
                if unsafe_coalesce[id as usize] || !has_extract0[id as usize] {
                    continue;
                }
                let Op::Call(f, args) = &self.insts[id as usize].op else {
                    continue;
                };
                if *f != raw_load_i32_fn
                    || args.len() != 6
                    || self.int_k(args[0]) != Some((32, 139))
                    || !self.is_undef(args[3])
                    || self.int_k(args[4]) != Some((8, 1))
                {
                    continue;
                }
                let Some(kind) = self.coalesce_handle_kind(args[1], &ff, heap_fn) else {
                    continue;
                };
                let orig_align = self.int_k(args[5]).map_or(4, |(_, a)| a as u32);
                let (base, delta) = self.decompose_raw_offset(args[2]);
                seg.push(Cand {
                    id,
                    pos,
                    handle: args[1],
                    elem_off: args[3],
                    off: args[2],
                    base,
                    delta,
                    orig_align,
                    kind,
                });
            }
            flush_seg(self, &mut seg, &mut widened, &mut rewrites);
        }

        if widened.is_empty() {
            return false;
        }
        for (id, new_mask, new_align) in widened {
            let m_val = self.i8(new_mask);
            let a_val = self.i32(new_align);
            if let Op::Call(_, args) = &mut self.insts[id as usize].op {
                args[4] = m_val;
                args[5] = a_val;
            }
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&id| rewrites[id as usize].is_none());
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &u in &blk.body {
                if let Op::Extract(V::Inst(src), 0) = insts[u as usize].op
                    && let Some((target, lane)) = rewrites[src as usize]
                {
                    insts[u as usize].op = Op::Extract(V::Inst(target), lane);
                }
            }
        }
        true
    }

    /// Rewrites single-use `select i1 (c, a, and(a, b))` into `and(a, or(c, b))`
    /// and `select i1 (c, or(a, b), a)` into `or(a, and(c, b))` in place (2 -> 2
    /// ops, zero new allocations) when the inner `and`/`or` is in the same block
    /// and `c` dominates it, unlocking `FACTS` `learn(And/Or)` and CSE.
    fn factor_select_i1(&mut self) -> bool {
        let n_insts = self.insts.len();
        if self.blocks.is_empty() || n_insts == 0 {
            return false;
        }
        let reached = self.reached();
        let mut use_count = vec![0u32; n_insts];
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v {
                        use_count[src as usize] = use_count[src as usize].saturating_add(1);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), ..)) = blk.term {
                use_count[c as usize] = use_count[c as usize].saturating_add(1);
            }
        }
        let mut def_block = vec![usize::MAX; n_insts];
        let mut def_pos = vec![0usize; n_insts];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &p in &blk.phis {
                def_block[p as usize] = b;
                def_pos[p as usize] = 0;
            }
            for (k, &id) in blk.body.iter().enumerate() {
                def_block[id as usize] = b;
                def_pos[id as usize] = k + 1;
            }
        }

        let mut mutated = vec![false; n_insts];
        let mut changed = false;

        for b in 0..self.blocks.len() {
            if !reached[b] {
                continue;
            }
            let body_len = self.blocks[b].body.len();
            for idx in 0..body_len {
                let id = self.blocks[b].body[idx];
                let ty = self.insts[id as usize].ty;
                if mutated[id as usize] || self.int_bits(ty) != Some(1) {
                    continue;
                }
                let Op::Select(c, t, f) = self.insts[id as usize].op else {
                    continue;
                };
                if self.is_undef(c)
                    || self.int_k(c).is_some()
                    || self.is_undef(t)
                    || self.is_undef(f)
                {
                    continue;
                }
                let c_doms_u = |u: u32| -> bool {
                    match c {
                        V::Inst(cid) => {
                            let cb = def_block[cid as usize];
                            if cb == usize::MAX {
                                false
                            } else if cb == b {
                                def_pos[cid as usize] < def_pos[u as usize]
                            } else {
                                true
                            }
                        }
                        _ => true,
                    }
                };

                // Pattern 1: `select(c, a, u)` where single-use `u = and(a, b)` ->
                // `u = or(c, b)`, `id = and(a, u)`.
                if let V::Inst(u) = f
                    && u != id
                    && use_count[u as usize] == 1
                    && !mutated[u as usize]
                    && def_block[u as usize] == b
                    && self.insts[u as usize].ty == ty
                    && c_doms_u(u)
                    && let Op::Bin(Bin::And, x, y) = self.insts[u as usize].op
                {
                    let other = if x == t {
                        Some(y)
                    } else if y == t {
                        Some(x)
                    } else {
                        None
                    };
                    if let Some(other) = other
                        && !self.is_undef(other)
                    {
                        self.insts[u as usize].op = Op::Bin(Bin::Or, c, other);
                        self.insts[id as usize].op = Op::Bin(Bin::And, t, V::Inst(u));
                        mutated[u as usize] = true;
                        mutated[id as usize] = true;
                        changed = true;
                        continue;
                    }
                }

                // Pattern 2: `select(c, u, a)` where single-use `u = or(a, b)` ->
                // `u = and(c, b)`, `id = or(a, u)`.
                if let V::Inst(u) = t
                    && u != id
                    && use_count[u as usize] == 1
                    && !mutated[u as usize]
                    && def_block[u as usize] == b
                    && self.insts[u as usize].ty == ty
                    && c_doms_u(u)
                    && let Op::Bin(Bin::Or, x, y) = self.insts[u as usize].op
                {
                    let other = if x == f {
                        Some(y)
                    } else if y == f {
                        Some(x)
                    } else {
                        None
                    };
                    if let Some(other) = other
                        && !self.is_undef(other)
                    {
                        self.insts[u as usize].op = Op::Bin(Bin::And, c, other);
                        self.insts[id as usize].op = Op::Bin(Bin::Or, f, V::Inst(u));
                        mutated[u as usize] = true;
                        mutated[id as usize] = true;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// [`FOLD`]: a branch on a constant goes one way. The side not taken
    /// loses the branching block's values at its joins, and so do the joins
    /// of blocks that nothing reaches any more. Returns whether a branch
    /// changed.
    fn prune(&mut self) -> bool {
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                continue;
            };
            // Both sides one block: two edges into it, left as they are.
            if t == f {
                continue;
            }
            let Some((_, k)) = self.int_k(c) else {
                continue;
            };
            let (taken, not) = if k != 0 { (t, f) } else { (f, t) };
            self.blocks[b].term = Some(Term::Br(taken));
            changed = true;
            for n in 0..self.blocks[not].phis.len() {
                let p = self.blocks[not].phis[n];
                if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                    incoming.retain(|&(_, from)| from != b);
                }
            }
        }
        if !changed {
            return false;
        }
        let reached = self.reached();
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for (_, blk) in blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &p in &blk.phis {
                if let Op::Phi(incoming) = &mut insts[p as usize].op {
                    incoming.retain(|&(_, from)| reached[from]);
                }
            }
        }
        true
    }

    /// Simplifies the CFG in place by folding identical-target conditional
    /// branches (`CondBr(_, t, t)` -> `Br(t)`), threading empty phi-free
    /// trampolines into phi-free targets, and coalescing single-predecessor
    /// unconditional chains (`a: Br(b)` into `a`).
    fn simplify_cfg(&mut self, reached: Option<Vec<bool>>) -> bool {
        let n = self.blocks.len();
        if n <= 1 {
            return false;
        }
        let mut reached = reached.unwrap_or_else(|| self.reached());
        let mut pred_count = vec![0usize; n];
        for b in 0..n {
            if !reached[b] {
                continue;
            }
            for &s in successors(self.blocks[b].term).iter() {
                pred_count[s] += 1;
            }
        }
        let resolve_opt = |repl: &[Option<V>], v: V| -> V {
            if repl.is_empty() { v } else { resolve(repl, v) }
        };
        let mut repl: Vec<Option<V>> = Vec::new();
        let mut phi_marks = vec![0u32; self.insts.len()];
        let mut phi_gen = 0u32;
        let mut any_changed = false;
        let mut any_phi_replaced = false;

        loop {
            let mut round = false;

            // 1. Fold `CondBr(_, t, t)` -> `Br(t)` when every phi in `t`
            // agrees on a single incoming value for `b`.
            for b in 0..n {
                if !reached[b] {
                    continue;
                }
                let Some(Term::CondBr(_, t, f)) = self.blocks[b].term else {
                    continue;
                };
                if t != f {
                    continue;
                }
                let mut can_fold = true;
                for &p in &self.blocks[t].phis {
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        can_fold = false;
                        break;
                    };
                    let mut vals = incoming
                        .iter()
                        .filter(|&&(_, from)| from == b)
                        .map(|&(v, _)| resolve_opt(&repl, v));
                    if let Some(first) = vals.next()
                        && !vals.all(|v| v == first)
                    {
                        can_fold = false;
                        break;
                    }
                }
                if !can_fold {
                    continue;
                }
                for &p in &self.blocks[t].phis {
                    if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                        let mut kept_one = false;
                        incoming.retain(|&(_, from)| {
                            if from == b {
                                if kept_one {
                                    return false;
                                }
                                kept_one = true;
                            }
                            true
                        });
                    }
                }
                self.blocks[b].term = Some(Term::Br(t));
                pred_count[t] -= 1;
                round = true;
                any_changed = true;
            }

            // 2. Coalesce single-predecessor unconditional fallthrough `a -> b`.
            for a in 0..n {
                if !reached[a] {
                    continue;
                }
                while let Some(Term::Br(b)) = self.blocks[a].term {
                    if b == 0 || b == a || pred_count[b] != 1 {
                        break;
                    }
                    let mut phi_vals: Vec<(u32, V)> = Vec::new();
                    let mut ok = true;
                    if !self.blocks[b].phis.is_empty() {
                        phi_gen += 1;
                        for &pid in &self.blocks[b].phis {
                            phi_marks[pid as usize] = phi_gen;
                        }
                    }
                    for &p in &self.blocks[b].phis {
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            ok = false;
                            break;
                        };
                        let mut from_a = incoming
                            .iter()
                            .filter(|&&(_, from)| from == a)
                            .map(|&(v, _)| resolve_opt(&repl, v));
                        let Some(first) = from_a.next() else {
                            ok = false;
                            break;
                        };
                        if !from_a.all(|v| v == first) {
                            ok = false;
                            break;
                        }
                        if let V::Inst(id) = first {
                            if phi_marks[id as usize] == phi_gen {
                                ok = false;
                                break;
                            }
                            #[cfg(debug_assertions)]
                            debug_assert!(
                                !self.blocks[b].body.contains(&id),
                                "coalesced block {b} phi references instruction {id} in its own body"
                            );
                        }
                        phi_vals.push((p, first));
                    }
                    if !ok {
                        break;
                    }
                    if !phi_vals.is_empty() && repl.is_empty() {
                        repl.resize(self.insts.len(), None);
                    }
                    for (p, v) in phi_vals {
                        repl[p as usize] = Some(v);
                        any_phi_replaced = true;
                    }
                    let b_body = std::mem::take(&mut self.blocks[b].body);
                    let b_term = self.blocks[b].term.take();
                    self.blocks[b].phis.clear();
                    self.blocks[a].body.extend(b_body);
                    self.blocks[a].term = b_term;
                    reached[b] = false;
                    pred_count[b] = 0;

                    let succs = successors(b_term);
                    for (idx, &s) in succs.iter().enumerate() {
                        if succs[..idx].contains(&s) {
                            continue;
                        }
                        for &q in &self.blocks[s].phis {
                            if let Op::Phi(incoming) = &mut self.insts[q as usize].op {
                                for (_, from) in incoming.iter_mut() {
                                    if *from == b {
                                        *from = a;
                                    }
                                }
                            }
                        }
                    }
                    round = true;
                    any_changed = true;
                }
            }

            // 3. Thread jumps through empty phi-free trampolines (`e: Br(t)` with
            //    phi-free `t != 0`): `CondBr` threading preserves critical-edge
            //    splitters (dedicated exits and preheaders), while `Br` threading
            //    may point multiple predecessors at a phi-free target (repaired by
            //    `single_latches()` before `write()`):
            //    - Fold dead diamonds (`CondBr(_, a, b)` where both arms reach the
            //      same phi-free target `t`) -> `Br(t)`.
            //    - Thread `Br(dst)` -> `Br(t)`.
            //    - Thread a `CondBr` arm only when it holds the unique entry chain
            //      to a single-predecessor `t`.
            let mut thread_next = vec![None; n];
            for e in 1..n {
                if reached[e]
                    && self.blocks[e].phis.is_empty()
                    && self.blocks[e].body.is_empty()
                    && let Some(Term::Br(t)) = self.blocks[e].term
                    && t != 0
                    && t != e
                    && self.blocks[t].phis.is_empty()
                {
                    thread_next[e] = Some(t);
                }
            }
            let mut state = vec![0u8; n];
            state[0] = 2;
            let mut dest: Vec<usize> = (0..n).collect();
            let mut stack: Vec<usize> = Vec::new();
            for start in 1..n {
                if state[start] != 0 || thread_next[start].is_none() {
                    state[start] = 2;
                    continue;
                }
                stack.clear();
                let mut cur = start;
                let final_dest = loop {
                    if state[cur] == 2 {
                        break dest[cur];
                    }
                    if state[cur] == 1 {
                        let cyc_start =
                            stack.iter().position(|&b| b == cur).expect("cycle node on stack");
                        let rep = stack[cyc_start..]
                            .iter()
                            .copied()
                            .min_by_key(|&b| (pred_count[b] <= 1, b))
                            .expect("non-empty cycle");
                        if let Some(old_next) = thread_next[rep].take() {
                            self.blocks[rep].term = Some(Term::Br(rep));
                            pred_count[old_next] -= 1;
                            pred_count[rep] += 1;
                            round = true;
                            any_changed = true;
                        }
                        break rep;
                    }
                    if let Some(nxt) = thread_next[cur] {
                        state[cur] = 1;
                        stack.push(cur);
                        cur = nxt;
                    } else {
                        state[cur] = 2;
                        dest[cur] = cur;
                        break cur;
                    }
                };
                for b in stack.drain(..) {
                    state[b] = 2;
                    dest[b] = final_dest;
                }
            }

            let can_single_thread = |arm: usize, target: usize, pred_count: &[usize]| -> bool {
                if arm == target || !reached[target] || pred_count[target] != 1 {
                    return false;
                }
                let mut cur = arm;
                let mut steps = 0usize;
                while cur != target {
                    if pred_count[cur] != 1 || steps >= n {
                        return false;
                    }
                    let Some(nxt) = thread_next[cur] else {
                        return false;
                    };
                    cur = nxt;
                    steps += 1;
                }
                true
            };

            // Phase 3A: rewrite non-trampoline predecessors first so trampolines keep
            // stable terminators until Phase 3B reaps dead ones.
            for p in 0..n {
                if !reached[p] || thread_next[p].is_some() {
                    continue;
                }
                match self.blocks[p].term {
                    Some(Term::Br(dst)) => {
                        let ta = dest[dst];
                        if ta != dst {
                            self.blocks[p].term = Some(Term::Br(ta));
                            pred_count[dst] -= 1;
                            pred_count[ta] += 1;
                            round = true;
                            any_changed = true;
                        }
                    }
                    Some(Term::CondBr(c, a, b)) => {
                        let (ta, tb) = (dest[a], dest[b]);
                        if ta == tb && self.blocks[ta].phis.is_empty() {
                            self.blocks[p].term = Some(Term::Br(ta));
                            pred_count[a] -= 1;
                            pred_count[b] -= 1;
                            pred_count[ta] += 1;
                            round = true;
                            any_changed = true;
                        } else if ta != tb {
                            let mut na = a;
                            let mut nb = b;
                            let mut term_changed = false;
                            if a != ta && can_single_thread(a, ta, &pred_count) {
                                na = ta;
                                pred_count[a] -= 1;
                                pred_count[ta] += 1;
                                term_changed = true;
                            }
                            if b != tb && can_single_thread(b, tb, &pred_count) {
                                nb = tb;
                                pred_count[b] -= 1;
                                pred_count[tb] += 1;
                                term_changed = true;
                            }
                            if term_changed {
                                self.blocks[p].term = Some(Term::CondBr(c, na, nb));
                                round = true;
                                any_changed = true;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let reap_dead_trampolines = |blocks: &mut [super::Block],
                                         reached: &mut [bool],
                                         pred_count: &mut [usize],
                                         thread_next: &[Option<usize>],
                                         round: &mut bool,
                                         any_changed: &mut bool| {
                let mut dead_q = Vec::new();
                for e in 1..n {
                    if reached[e] && pred_count[e] == 0 && thread_next[e].is_some() {
                        dead_q.push(e);
                    }
                }
                let mut qi = 0;
                while qi < dead_q.len() {
                    let e = dead_q[qi];
                    qi += 1;
                    if !reached[e] {
                        continue;
                    }
                    if let Some(Term::Br(nxt)) = blocks[e].term {
                        reached[e] = false;
                        blocks[e].term = None;
                        pred_count[nxt] -= 1;
                        if reached[nxt] && pred_count[nxt] == 0 && thread_next[nxt].is_some() {
                            dead_q.push(nxt);
                        }
                        *round = true;
                        *any_changed = true;
                    }
                }
            };

            // Phase 3B: reap dead trampolines using live terminators.
            reap_dead_trampolines(
                &mut self.blocks,
                &mut reached,
                &mut pred_count,
                &thread_next,
                &mut round,
                &mut any_changed,
            );

            // Phase 3C: shorten any surviving trampoline chains (critical-edge splitters).
            for e in 1..n {
                if !reached[e] || thread_next[e].is_none() {
                    continue;
                }
                if let Some(Term::Br(dst)) = self.blocks[e].term {
                    let ta = dest[dst];
                    if ta != dst {
                        self.blocks[e].term = Some(Term::Br(ta));
                        pred_count[dst] -= 1;
                        pred_count[ta] += 1;
                        round = true;
                        any_changed = true;
                    }
                }
            }

            // Phase 3D: reap interior trampolines orphaned by Phase 3C.
            reap_dead_trampolines(
                &mut self.blocks,
                &mut reached,
                &mut pred_count,
                &thread_next,
                &mut round,
                &mut any_changed,
            );

            // 4. Thread single-predecessor empty trampolines `p -> e -> t` into
            //    PHI-bearing target blocks `t` when all five safety preconditions hold:
            //    (1) `e` is a live, empty, phi-free `Br(t)` (`e != 0`, `t != 0`, `t != e`,
            //        `!t.phis.is_empty()`) with unique live predecessor `p != e` ending in `CondBr`.
            //    (2) `p` is not already a predecessor of `t` (other arm != `t` and no PHI in `t`
            //        already references `p`).
            //    (3) `t` does not dominate `p` (prevents back-edge / shared-latch creation).
            //    (4) `p -> e -> t` does not exit any natural loop `h` that does not dominate `t`
            //        (preserves dedicated loop exits into multi-predecessor blocks).
            //    (5) Rewrite `p`'s terminator, update `(v, e) -> (v, p)` in `t`'s PHIs, and reap `e`.
            let phi_trampolines: Vec<(usize, usize)> = (1..n)
                .filter_map(|e| {
                    if reached[e]
                        && pred_count[e] == 1
                        && self.blocks[e].phis.is_empty()
                        && self.blocks[e].body.is_empty()
                        && let Some(Term::Br(t)) = self.blocks[e].term
                        && t != 0
                        && t != e
                        && reached[t]
                        && !self.blocks[t].phis.is_empty()
                    {
                        Some((e, t))
                    } else {
                        None
                    }
                })
                .collect();

            if !phi_trampolines.is_empty() {
                let (rpo, preds, idom) = self.analyze();
                let dominates = |a: usize, mut b: usize| loop {
                    if a == b {
                        return true;
                    }
                    if b == 0 || idom[b] == usize::MAX {
                        return false;
                    }
                    b = idom[b];
                };
                let mut latches: Vec<Vec<usize>> = vec![Vec::new(); n];
                for &h in &rpo {
                    for &u in &preds[h] {
                        if dominates(h, u) {
                            latches[h].push(u);
                        }
                    }
                }
                let mut vis_mark = vec![0u32; n];
                let mut vis_gen = 0u32;
                let mut stk: Vec<usize> = Vec::new();
                let mut exits_loop = |p: usize, t: usize| -> bool {
                    let mut h = p;
                    loop {
                        if dominates(h, t) {
                            return false;
                        }
                        if !latches[h].is_empty() {
                            if p == h {
                                return true;
                            }
                            vis_gen += 1;
                            vis_mark[h] = vis_gen;
                            stk.clear();
                            for &u in &latches[h] {
                                if u == p {
                                    return true;
                                }
                                if vis_mark[u] != vis_gen {
                                    vis_mark[u] = vis_gen;
                                    stk.push(u);
                                }
                            }
                            while let Some(cur) = stk.pop() {
                                for &pr in &preds[cur] {
                                    if pr == p {
                                        return true;
                                    }
                                    if vis_mark[pr] != vis_gen {
                                        vis_mark[pr] = vis_gen;
                                        stk.push(pr);
                                    }
                                }
                            }
                        }
                        if h == 0 || idom[h] == usize::MAX || idom[h] == h {
                            return false;
                        }
                        h = idom[h];
                    }
                };

                for (e, t) in phi_trampolines {
                    if !reached[e] || !reached[t] || preds[e].len() != 1 {
                        continue;
                    }
                    let p = preds[e][0];
                    if p == e || !reached[p] {
                        continue;
                    }
                    let Some(Term::CondBr(c, a, b)) = self.blocks[p].term else {
                        continue;
                    };
                    let (new_term, other) = if a == e && b != e {
                        (Term::CondBr(c, t, b), b)
                    } else if b == e && a != e {
                        (Term::CondBr(c, a, t), a)
                    } else {
                        continue;
                    };
                    if other == t {
                        continue;
                    }
                    let already_in_phi = self.blocks[t].phis.iter().any(|&phi| {
                        matches!(
                            &self.insts[phi as usize].op,
                            Op::Phi(inc) if inc.iter().any(|&(_, from)| from == p)
                        )
                    });
                    if already_in_phi {
                        continue;
                    }
                    if dominates(t, p) || exits_loop(p, t) {
                        continue;
                    }
                    self.blocks[p].term = Some(new_term);
                    for &phi in &self.blocks[t].phis {
                        if let Op::Phi(incoming) = &mut self.insts[phi as usize].op {
                            for (_, from) in incoming.iter_mut() {
                                if *from == e {
                                    *from = p;
                                }
                            }
                        }
                    }
                    reached[e] = false;
                    self.blocks[e].term = None;
                    pred_count[e] = 0;
                    round = true;
                    any_changed = true;
                }
            }

            if !round {
                break;
            }
        }

        if any_phi_replaced {
            for b in 0..n {
                if !reached[b] {
                    continue;
                }
                if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                    self.blocks[b].term = Some(Term::CondBr(resolve(&repl, c), t, f));
                }
            }
            let (blocks, insts) = (&self.blocks, &mut self.insts);
            for (b, blk) in blocks.iter().enumerate() {
                if !reached[b] {
                    continue;
                }
                for &i in blk.phis.iter().chain(&blk.body) {
                    map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
                }
            }
        }

        any_changed
    }

    // ==== SET B (waves and float joins): WAVE_UNIFORM, SCAN, the two IDIOMS passes that run
    // ==== after the rounds, and `emit::FAST_FP`'s multiply-add. New functions of this set go
    // ==== right below this line; the stubs are replaced by vodka's functions as each is
    // ==== ported (2026-12-10).

    /// Computes which SSA values are guaranteed wave-uniform across all active lanes.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae (larpcity/larp #3145 as vodka
    /// holds it), as it stands at v0.5.2: an optimistic fixpoint that starts with every value
    /// uniform and takes out those whose operands, or (for a join) the branches between its
    /// way in and its block, are not. For [`WAVE_UNIFORM`] (2026-12-10).
    ///
    /// Ours (2026-12-10): a value made inside a loop that holds a branch on a condition that
    /// is not uniform is not uniform where it is read outside that loop. Its lanes may leave
    /// the loop in different rounds, each holding the value of its own last round (vodka's
    /// test of the joins covers a read through a join behind the loop, not a plain read of a
    /// value of the loop, which this tree's SSA allows where the loop's block dominates it).
    fn wave_uniform_set(&self) -> Vec<bool> {
        let mut uni = vec![false; self.insts.len()];
        let tree = (!self.blocks.is_empty()).then(|| self.dominator_tree());
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &p in &blk.phis {
                def_block[p as usize] = b;
            }
        }
        // (ours, 2026-12-10: the loops and what they make that is read outside them)
        let loops = tree.as_ref().map(|t| self.set_b_loop_escapes(t)).unwrap_or_default();
        // cmac-key:sibling-begin
        // cmac-key:new-work-begin tune
        // (2026-12-28, xr1 helper gate: while `CMAC_AMD_HELPER_OWN`'s fold asks, a lane branch whose
        // arms meet again at its post-dominator inside a join's region, before any way out of
        // it, does not make the join a lane value; nothing for any other caller, `helper_own::rejoins`.)
        let rejoin = helper_own::rejoin_tree(self);
        // cmac-key:new-work-end
        // cmac-key:sibling-end
        let op_uniform = |id: u32, uni: &[bool]| -> bool {
            let is_u = |v: V| match v {
                V::Const(_) | V::Global(_) | V::Func(_) => true,
                V::Inst(i) => uni[i as usize],
            };
            match &self.insts[id as usize].op {
                Op::Bin(_, a, b) | Op::Cmp(_, a, b) => is_u(*a) && is_u(*b),
                Op::Cast(_, v) | Op::Extract(v, _) => is_u(*v),
                Op::Select(c, t, f) => {
                    (is_u(*t) && is_u(*f))
                        && (is_u(*c)
                            || self.wave_rlf_arg(*t) == Some(*f)
                            || self.wave_rlf_arg(*f) == Some(*t))
                }
                Op::Phi(incoming) => {
                    let Some(ref tree) = tree else {
                        return false;
                    };
                    let b = def_block[id as usize];
                    if b == usize::MAX || b == 0 || tree.idom[b] == usize::MAX {
                        return false;
                    }
                    if !incoming.iter().all(|&(v, _)| is_u(v)) {
                        return false;
                    }
                    let n_blocks = self.blocks.len();
                    let mut visited = vec![false; n_blocks];
                    let mut can_escape = vec![false; n_blocks];
                    let mut region = Vec::new();
                    let mut stack = Vec::new();
                    for &(_, pred) in incoming {
                        if pred >= n_blocks || tree.idom[pred] == usize::MAX {
                            return false;
                        }
                        let stop = if Self::dominates(&tree.idom, b, pred) {
                            b
                        } else {
                            tree.idom[b]
                        };
                        for &u in &region {
                            visited[u] = false;
                            can_escape[u] = false;
                        }
                        region.clear();
                        stack.clear();
                        stack.push(pred);
                        visited[pred] = true;
                        region.push(pred);
                        while let Some(x) = stack.pop() {
                            if x == stop {
                                continue;
                            }
                            if x == 0 {
                                return false;
                            }
                            for &p in &tree.preds[x] {
                                if !visited[p] {
                                    visited[p] = true;
                                    region.push(p);
                                    stack.push(p);
                                }
                            }
                        }
                        let mut changed_esc = true;
                        while changed_esc {
                            changed_esc = false;
                            for &u in &region {
                                if u == pred || u == stop || can_escape[u] {
                                    continue;
                                }
                                let escapes = successors(self.blocks[u].term).iter().any(|&s| {
                                    !visited[s]
                                        || (stop == b && s == stop)
                                        || (s != pred && s != stop && can_escape[s])
                                });
                                if escapes {
                                    can_escape[u] = true;
                                    changed_esc = true;
                                }
                            }
                        }
                        for &x in &region {
                            let Some(Term::CondBr(c, t, f)) = self.blocks[x].term else {
                                continue;
                            };
                            if is_u(c) {
                                continue;
                            }
                            if x == pred || x == stop {
                                // cmac-key:sibling-begin
                                // cmac-key:new-work-begin tune
                                // (a loop's own header only: the branch at a join's dominator
                                // or at the way in stays a lane choice of the way in)
                                if x != pred
                                    && stop == b
                                    && helper_own::rejoins(self, rejoin.as_deref(), &visited, x, [t, f], [stop, pred, b])
                                {
                                    continue;
                                }
                                // cmac-key:new-work-end
                                // cmac-key:sibling-end
                                return false;
                            }
                            if !visited[t]
                                || !visited[f]
                                || (stop == b && (t == stop || f == stop))
                                || can_escape[t]
                                || can_escape[f]
                            {
                                // cmac-key:sibling-begin
                                // cmac-key:new-work-begin tune
                                if helper_own::rejoins(self, rejoin.as_deref(), &visited, x, [t, f], [stop, pred, b]) {
                                    continue;
                                }
                                // cmac-key:new-work-end
                                // cmac-key:sibling-end
                                return false;
                            }
                        }
                    }
                    true
                }
                Op::Call(f, args) => {
                    let name = self.funcs[*f as usize].name.as_str();
                    let short = name.strip_prefix("dx.op.").unwrap_or(name);
                    if short.starts_with("groupId.")
                        || short.starts_with("waveReadLaneFirst.")
                        || short.starts_with("waveActiveAllEqual.")
                        || short.starts_with("waveActiveOp.")
                        || short.starts_with("waveActiveBit.")
                        || short == "waveAnyTrue"
                        || short == "waveAllTrue"
                        || short == "waveActiveBallot"
                        || short == "createHandleFromBinding"
                    {
                        true
                    } else if short.starts_with("cbufferLoadLegacy.") {
                        args.get(1).is_some_and(|&h| is_u(h))
                            && args.get(2).is_some_and(|&row| is_u(row))
                    } else if short == "createHandleFromHeap" {
                        args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0)))
                            || args.get(1).is_some_and(|&idx| is_u(idx))
                    } else if short == "annotateHandle" {
                        args.get(1).is_some_and(|&h| is_u(h))
                    } else if short.starts_with("waveReadLaneAt.") {
                        args.get(2).is_some_and(|&lane| is_u(lane))
                    } else if short.starts_with("rawBufferLoad.") {
                        self.raw_srv_load(id).is_some()
                            && args.get(1).is_some_and(|&h| is_u(h))
                            && args.get(2).is_some_and(|&idx| is_u(idx))
                            && args.get(3).is_none_or(|&off| {
                                matches!(
                                    off,
                                    V::Const(c) if matches!(self.consts[c as usize].1, Const::Undef)
                                ) || is_u(off)
                            })
                    } else if short.starts_with("unary.")
                        || short.starts_with("unaryBits.")
                        || short.starts_with("binary.")
                        || short.starts_with("tertiary.")
                        || short.starts_with("isSpecialFloat.")
                        || short.starts_with("dot")
                    {
                        args.iter().skip(1).all(|&a| is_u(a))
                    } else {
                        // cmac-key:sibling-begin
                        // cmac-key:new-work-begin tune
                        // (2026-12-28, xr1 helper gate: the legacy half conversions are a value of
                        // their operand alone, for `CMAC_AMD_HELPER_OWN`'s fold only)
                        if rejoin.is_some() && helper_own::pure_call(short) {
                            return args.iter().skip(1).all(|&a| is_u(a));
                        }
                        // cmac-key:new-work-end
                        // cmac-key:sibling-end
                        false
                    }
                }
                _ => false,
            }
        };
        // Ours (2026-12-10): only the instructions in a block. One a pass took out of its block
        // keeps the function number it had (`drop_unused_functions` renumbers only those in a
        // block), which may name another function now or none; nothing in a block reads it.
        let mut in_block = vec![false; self.insts.len()];
        let mut ids: Vec<u32> = Vec::new();
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                if !in_block[i as usize] {
                    in_block[i as usize] = true;
                    ids.push(i);
                }
            }
        }
        for &id in &ids {
            if matches!(
                self.insts[id as usize].op,
                Op::Bin(..)
                    | Op::Cmp(..)
                    | Op::Cast(..)
                    | Op::Extract(..)
                    | Op::Select(..)
                    | Op::Phi(..)
                    | Op::Call(..)
            ) {
                uni[id as usize] = true;
            }
        }
        loop {
            let mut changed = false;
            for &id in &ids {
                if uni[id as usize] && !op_uniform(id, &uni) {
                    uni[id as usize] = false;
                    changed = true;
                }
            }
            // Ours (2026-12-10): what a loop with a lane branch makes is not uniform where it
            // is read outside it (see above). A branch found not uniform in this sweep can
            // make a loop such a loop, so this joins the fixpoint.
            for (blocks, escaping) in &loops {
                let lane_branch = blocks.iter().any(|&b| {
                    matches!(self.blocks[b].term, Some(Term::CondBr(V::Inst(c), _, _)) if !uni[c as usize])
                });
                if lane_branch {
                    for &x in escaping {
                        if uni[x as usize] {
                            uni[x as usize] = false;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        uni
    }

    /// Ours, for [`Self::wave_uniform_set`] (2026-12-10): each natural loop of the reached
    /// blocks (all the back edges to one header together), as its blocks and the values made
    /// in them that something outside them reads: an instruction of a block outside, a branch
    /// outside, or a join through an edge from a block outside (a join's read is at the end
    /// of the block its value comes from).
    fn set_b_loop_escapes(&self, tree: &Tree) -> Vec<(Vec<usize>, Vec<u32>)> {
        let n = self.blocks.len();
        let mut loops: Vec<(Vec<usize>, Vec<bool>)> = Vec::new();
        for &header in &tree.order {
            let tails: Vec<usize> = tree.preds[header]
                .iter()
                .copied()
                .filter(|&p| Self::dominates(&tree.idom, header, p))
                .collect();
            if tails.is_empty() {
                continue;
            }
            let mut inside = vec![false; n];
            inside[header] = true;
            let mut blocks = vec![header];
            let mut stack = tails;
            while let Some(b) = stack.pop() {
                if inside[b] {
                    continue;
                }
                inside[b] = true;
                blocks.push(b);
                stack.extend(tree.preds[b].iter().copied());
            }
            loops.push((blocks, inside));
        }
        if loops.is_empty() {
            return Vec::new();
        }
        // The loops each block is in.
        let mut member: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (l, (blocks, _)) in loops.iter().enumerate() {
            for &b in blocks {
                member[b].push(l);
            }
        }
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def_block[i as usize] = b;
            }
        }
        let mut escaping: Vec<Vec<u32>> = vec![Vec::new(); loops.len()];
        let mut read_at = |x: V, at: usize| {
            let V::Inst(x) = x else { return };
            let d = def_block[x as usize];
            if d == usize::MAX {
                return;
            }
            for &l in &member[d] {
                if !loops[l].1[at] {
                    escaping[l].push(x);
                }
            }
        };
        for &b in &tree.order {
            let blk = &self.blocks[b];
            for &p in &blk.phis {
                if let Op::Phi(incoming) = &self.insts[p as usize].op {
                    for &(x, from) in incoming {
                        if from < n {
                            read_at(x, from);
                        }
                    }
                }
            }
            for &i in &blk.body {
                for_each_operand(&self.insts[i as usize].op, |x| read_at(x, b));
            }
            if let Some(Term::CondBr(c, _, _)) = blk.term {
                read_at(c, b);
            }
        }
        for e in &mut escaping {
            e.sort_unstable();
            e.dedup();
        }
        loops
            .into_iter()
            .map(|(blocks, _)| blocks)
            .zip(escaping)
            .collect()
    }

    // cmac-key:sibling-begin
    /// The first-lane reads that make a heap index, by instruction: the index as `shader.rs`
    /// `heap_handle` makes it on an AMD host, the first-lane read, then a `UMin` with the
    /// heap's last slot (2026-12-22, for [`IDIOMS`]; [`WAVE_UNIFORM`]'s fold below marks the
    /// same ones itself, 2026-12-10).
    fn heap_first_lane_reads(&self) -> Vec<bool> {
        let mut keep = vec![false; self.insts.len()];
        let mut mark = |v: V| {
            if self.wave_rlf_arg(v).is_some()
                && let V::Inst(r) = v
                && let Some(slot) = keep.get_mut(r as usize)
            {
                *slot = true;
            }
        };
        for blk in &self.blocks {
            for &id in &blk.body {
                let Some(inst) = self.insts.get(id as usize) else { continue };
                if let Op::Call(f, args) = &inst.op
                    && self.funcs.get(*f as usize).is_some_and(|func| func.name == "dx.op.createHandleFromHeap")
                    && let Some(&index) = args.get(1)
                {
                    mark(index);
                    if let Some((a, b)) = self.op_of(index).and_then(|op| self.binary_i32_operands(op, 40)) {
                        mark(a);
                        mark(b);
                    }
                }
            }
        }
        keep
    }
    // cmac-key:sibling-end
    /// [`WAVE_UNIFORM`]: drops `dx.op.waveReadLaneFirst.*(v)` where `v` is provably
    /// wave-uniform, and clears `nonUniformIndex` on `dx.op.createHandleFromHeap` where its
    /// index is provably wave-uniform. From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae,
    /// with the `getDimensions` guard of 6afd6b4 (LarpCity #1723, AMD's `amdxc64`) and the
    /// live-block walk of 4cfce85, as they stand at v0.5.2 (2026-12-10).
    fn fold_uniform_wave_reads(&mut self) -> bool {
        self.fold_uniform_wave_reads_with(crate::emit::lower::heap_first_lane_enabled())
    }

    /// [`Self::fold_uniform_wave_reads`], with `heap_first_lane` as
    /// `lower::heap_first_lane_enabled` says (given, for the tests).
    ///
    /// Ours (2026-12-10): where the lowering reads a pixel program's heap index in the first
    /// lane on purpose (`heap_first_lane`: AMD's `amdxc64` miscompiles a handle made of a
    /// vector register without `NonUniformResourceIndex`, upstream #151 and #636, which
    /// vodka's tree does not have), that read stays even if the index is uniform, and no
    /// handle loses its `nonUniformIndex` (that would make the same shape again). Ours too:
    /// the module counts as changed only where a read was really replaced, so that a read
    /// left unused keeps no round going.
    fn fold_uniform_wave_reads_with(&mut self, heap_first_lane: bool) -> bool {
        let uni = self.wave_uniform_set();
        // Keep `nonUniformIndex = true` on handles that feed `dx.op.getDimensions`
        // (directly or via `annotateHandle`) to prevent AMD `amdxc64.dll+0x861b9f` crashes.
        let mut keep_nu = vec![false; self.insts.len()];
        // (ours, 2026-12-10: the first-lane reads made for a heap index, see above)
        let mut keep_rlf = vec![false; self.insts.len()];
        for blk in &self.blocks {
            for &id in &blk.body {
                let Some(inst) = self.insts.get(id as usize) else { continue };
                if let Op::Call(f, args) = &inst.op
                    && self.funcs.get(*f as usize).is_some_and(|func| func.name == "dx.op.getDimensions")
                    && let Some(&V::Inst(mut h)) = args.get(1)
                {
                    if let Some(slot) = keep_nu.get_mut(h as usize) {
                        *slot = true;
                    }
                    if let Some(h_inst) = self.insts.get(h as usize)
                        && let Op::Call(af, aargs) = &h_inst.op
                        && self.funcs.get(*af as usize).is_some_and(|func| func.name == "dx.op.annotateHandle")
                        && let Some(&V::Inst(inner)) = aargs.get(1)
                    {
                        h = inner;
                        if let Some(slot) = keep_nu.get_mut(h as usize) {
                            *slot = true;
                        }
                    }
                }
                if heap_first_lane
                    && let Op::Call(f, args) = &inst.op
                    && self.funcs[*f as usize].name == "dx.op.createHandleFromHeap"
                    && let Some(&index) = args.get(1)
                {
                    // the index as `shader.rs` `heap_handle` makes it: the first-lane read,
                    // then a `UMin` with the heap's last slot
                    let mut mark = |v: V| {
                        if self.wave_rlf_arg(v).is_some()
                            && let V::Inst(r) = v
                        {
                            keep_rlf[r as usize] = true;
                        }
                    };
                    mark(index);
                    if let Some((a, b)) = self.op_of(index).and_then(|op| self.binary_i32_operands(op, 40)) {
                        mark(a);
                        mark(b);
                    }
                }
            }
        }
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut clear_nu: Vec<usize> = Vec::new();
        let mut any_repl = false;
        let is_u = |v: V| match v {
            V::Const(_) | V::Global(_) | V::Func(_) => true,
            V::Inst(u) => uni[u as usize],
        };
        // (ours, 2026-12-10: the calls in a block only, as in `wave_uniform_set`)
        let live = self.blocks.iter().flat_map(|blk| blk.body.iter().map(|&i| i as usize));
        for id in live {
            if let Op::Call(f, args) = &self.insts[id].op {
                let name = self.funcs[*f as usize].name.as_str();
                if name.starts_with("dx.op.waveReadLaneFirst.")
                    && !keep_rlf[id]
                    && args
                        .first()
                        .is_some_and(|&op| self.int_k(op) == Some((32, 118)))
                    && let Some(&arg) = args.get(1)
                    && is_u(arg)
                {
                    repl[id] = Some(arg);
                    any_repl = true;
                } else if name == "dx.op.createHandleFromHeap"
                    && !heap_first_lane
                    && !keep_nu[id]
                    && let Some(&idx) = args.get(1)
                    && let Some(&nu) = args.get(3)
                    && self.int_k(nu) == Some((1, 1))
                    && is_u(idx)
                {
                    clear_nu.push(id);
                }
            }
        }
        if !any_repl && clear_nu.is_empty() {
            return false;
        }
        let mut changed = !clear_nu.is_empty();
        if !clear_nu.is_empty() {
            let f_false = self.bool(false);
            for id in clear_nu {
                if let Op::Call(_, ref mut args) = self.insts[id].op {
                    args[3] = f_false;
                }
            }
        }
        if any_repl {
            for inst in &mut self.insts {
                map_operands(&mut inst.op, |v| {
                    let r = resolve(&repl, v);
                    changed |= r != v;
                    r
                });
            }
            for blk in &mut self.blocks {
                if let Some(Term::CondBr(c, t, f)) = blk.term {
                    let r = resolve(&repl, c);
                    changed |= r != c;
                    blk.term = Some(Term::CondBr(r, t, f));
                }
            }
        }
        changed
    }

    /// The value a `dx.op.waveReadLaneFirst` (opcode 118) reads, if `v` is one. From vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, as at v0.5.2 (2026-12-10).
    fn wave_rlf_arg(&self, v: V) -> Option<V> {
        let V::Inst(id) = v else { return None };
        let Op::Call(f, args) = &self.insts[id as usize].op else {
            return None;
        };
        if self.funcs[*f as usize]
            .name
            .starts_with("dx.op.waveReadLaneFirst.")
            && args
                .first()
                .is_some_and(|&op| self.int_k(op) == Some((32, 118)))
        {
            args.get(1).copied()
        } else {
            None
        }
    }

    /// Checks that `rlf_v`, after replacing `dx.op.waveReadLaneFirst(118, arg)`
    /// calls inside `hdr` with `arg`, is structurally equal to loop-invariant `inv_v`.
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, as at v0.5.2 (2026-12-10).
    fn strip_rlf_eq(&self, in_hdr: &[bool], rlf_v: V, inv_v: V, depth: u8) -> bool {
        if depth > 16 {
            return false;
        }
        if let Some(arg) = self.wave_rlf_arg(rlf_v) {
            return self.strip_rlf_eq(in_hdr, arg, inv_v, depth + 1);
        }
        if let V::Inst(ri) = rlf_v
            && let Op::Select(_, t, f) = &self.insts[ri as usize].op
            && (self.wave_rlf_arg(*t) == Some(*f) || self.wave_rlf_arg(*f) == Some(*t))
        {
            let inner = if self.wave_rlf_arg(*t) == Some(*f) {
                *f
            } else {
                *t
            };
            return self.strip_rlf_eq(in_hdr, inner, inv_v, depth + 1);
        }
        if let (Some(ka), Some(kb)) = (self.int_k(rlf_v), self.int_k(inv_v)) {
            return ka == kb;
        }
        if let V::Inst(ri) = rlf_v
            && !in_hdr[ri as usize]
        {
            return rlf_v == inv_v;
        }
        let (V::Inst(ri), V::Inst(ii)) = (rlf_v, inv_v) else {
            return rlf_v == inv_v;
        };
        if in_hdr[ii as usize] {
            return false;
        }
        match (&self.insts[ri as usize].op, &self.insts[ii as usize].op) {
            (Op::Cast(ca, xa), Op::Cast(cb, xb)) => {
                ca == cb && self.strip_rlf_eq(in_hdr, *xa, *xb, depth + 1)
            }
            (Op::Extract(xa, ia), Op::Extract(xb, ib)) => {
                ia == ib && self.strip_rlf_eq(in_hdr, *xa, *xb, depth + 1)
            }
            (Op::Bin(oa, la, ra), Op::Bin(ob, lb, rb)) if oa == ob => {
                let direct = self.strip_rlf_eq(in_hdr, *la, *lb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *rb, depth + 1);
                if direct {
                    return true;
                }
                matches!(oa, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && self.strip_rlf_eq(in_hdr, *la, *rb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *lb, depth + 1)
            }
            (Op::Cmp(pa, la, ra), Op::Cmp(pb, lb, rb)) if pa == pb => {
                let direct = self.strip_rlf_eq(in_hdr, *la, *lb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *rb, depth + 1);
                if direct {
                    return true;
                }
                matches!(
                    *pa,
                    pred::EQ | pred::NE | pred::OEQ | pred::ONE | pred::UEQ | pred::UNE
                ) && self.strip_rlf_eq(in_hdr, *la, *rb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *lb, depth + 1)
            }
            (Op::Select(ca, ta, fa), Op::Select(cb, tb, fb)) => {
                self.strip_rlf_eq(in_hdr, *ca, *cb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ta, *tb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *fa, *fb, depth + 1)
            }
            _ => false,
        }
    }

    /// The terms of a tree of `and`s. From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae,
    /// as at v0.5.2 (2026-12-10).
    fn flatten_bool_and(&self, v: V, out: &mut Vec<V>, depth: u8) {
        if depth < 16
            && let V::Inst(id) = v
            && let Op::Bin(Bin::And, a, b) = self.insts[id as usize].op
        {
            self.flatten_bool_and(a, out, depth + 1);
            self.flatten_bool_and(b, out, depth + 1);
            return;
        }
        out.push(v);
    }

    /// The terms whose `and` `v` is the negation of (`!(a & b)`, `!a | !b`, and the selects
    /// the lowering makes of them), if it is one. From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) efcd2ae, as at v0.5.2 (2026-12-10).
    fn collect_negated_conjuncts(&self, v: V, out: &mut Vec<V>, depth: u8) -> bool {
        if depth > 16 {
            return false;
        }
        let V::Inst(id) = v else { return false };
        match self.insts[id as usize].op {
            Op::Bin(Bin::Xor, a, b) => {
                if self.int_k(b) == Some((1, 1)) {
                    self.flatten_bool_and(a, out, 0);
                    true
                } else if self.int_k(a) == Some((1, 1)) {
                    self.flatten_bool_and(b, out, 0);
                    true
                } else {
                    false
                }
            }
            Op::Select(cond, t, f) if self.int_k(f) == Some((1, 1)) => {
                self.flatten_bool_and(cond, out, 0);
                self.collect_negated_conjuncts(t, out, depth + 1)
            }
            Op::Select(cond, t, f) if self.int_k(t) == Some((1, 1)) => {
                let V::Inst(cid) = cond else { return false };
                let Op::Bin(Bin::Xor, a, b) = self.insts[cid as usize].op else {
                    return false;
                };
                if self.int_k(b) == Some((1, 1)) {
                    self.flatten_bool_and(a, out, 0);
                } else if self.int_k(a) == Some((1, 1)) {
                    self.flatten_bool_and(b, out, 0);
                } else {
                    return false;
                }
                self.collect_negated_conjuncts(f, out, depth + 1)
            }
            Op::Bin(Bin::Or, a, b) => {
                self.collect_negated_conjuncts(a, out, depth + 1)
                    && self.collect_negated_conjuncts(b, out, depth + 1)
            }
            _ => false,
        }
    }

    /// [`WAVE_UNIFORM`]: collapses single-block `dx.op.waveReadLaneFirst` waterfall
    /// self-loops whose match payload is loop-invariant (pure ALU / reads) and
    /// whose match condition compares `waveReadLaneFirst`-scalarized tuple words
    /// against the lane's own pre-loop tuple over `>= 64` iterations.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, as at v0.5.2 (2026-12-10). Why
    /// it holds: each round the first lane still in the loop matches itself, so within 64
    /// rounds (no host wave is wider) every lane has matched once and left with the payload,
    /// which reads nothing of the loop; so every lane leaves with the payload computed before
    /// the loop. Ours: a loop whose way out is its own preheader is left alone (the preheader
    /// would branch to itself).
    fn collapse_invariant_wave_waterfalls(&mut self) -> bool {
        let n_blocks = self.blocks.len();
        if n_blocks < 3 {
            return false;
        }
        let effects = self.effects();
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &s in successors(blk.term).iter() {
                preds[s].push(b);
            }
        }
        let mut uses = vec![0u32; self.insts.len()];
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                uses[c as usize] += 1;
            }
        }

        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut any = false;

        for hdr in 1..n_blocks {
            if preds[hdr].len() != 2 {
                continue;
            }
            let pre = if preds[hdr][0] == hdr && preds[hdr][1] != hdr {
                preds[hdr][1]
            } else if preds[hdr][1] == hdr && preds[hdr][0] != hdr {
                preds[hdr][0]
            } else {
                continue;
            };
            if !matches!(self.blocks[pre].term, Some(Term::Br(t)) if t == hdr) {
                continue;
            }
            let Some(Term::CondBr(cond_v, t_blk, f_blk)) = self.blocks[hdr].term else {
                continue;
            };
            let (cont_on_true, exit_b) = if t_blk == hdr && f_blk != hdr {
                (true, f_blk)
            } else if f_blk == hdr && t_blk != hdr {
                (false, t_blk)
            } else {
                continue;
            };
            // (ours, 2026-12-10: see above)
            if exit_b == pre {
                continue;
            }
            if self.blocks[hdr].phis.is_empty() {
                continue;
            }

            // Ensure no writes or unsupported wave/quad ops inside `hdr`.
            let effects_ok = self.blocks[hdr].body.iter().all(|&id| {
                match self.class(&effects, id) {
                    Effect::Pure | Effect::Reads => true,
                    Effect::Lanes => self.wave_rlf_arg(V::Inst(id)).is_some(),
                    Effect::Writes => false,
                }
            });
            if !effects_ok {
                continue;
            }

            let mut in_hdr = vec![false; self.insts.len()];
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                in_hdr[id as usize] = true;
            }

            let two_arm = |phi_id: u32| -> Option<(V, V)> {
                let Op::Phi(inc) = &self.insts[phi_id as usize].op else {
                    return None;
                };
                if inc.len() != 2 {
                    return None;
                }
                if inc[0].1 == pre && inc[1].1 == hdr {
                    Some((inc[0].0, inc[1].0))
                } else if inc[1].1 == pre && inc[0].1 == hdr {
                    Some((inc[1].0, inc[0].0))
                } else {
                    None
                }
            };

            let mut counter: Option<(u32, u32, u32)> = None;
            let mut acc_phis: Vec<(u32, u32)> = Vec::new();
            let mut match_cond: Option<V> = None;
            let mut phis_ok = true;
            for &phi_id in &self.blocks[hdr].phis {
                let Some((pre_v, back_v)) = two_arm(phi_id) else {
                    phis_ok = false;
                    break;
                };
                if let Some((w, 0)) = self.int_k(pre_v)
                    && let V::Inst(next_id) = back_v
                    && in_hdr[next_id as usize]
                    && let Op::Bin(Bin::Add, a, b) = self.insts[next_id as usize].op
                    && ((a == V::Inst(phi_id) && self.int_k(b) == Some((w, 1)))
                        || (b == V::Inst(phi_id) && self.int_k(a) == Some((w, 1))))
                {
                    if counter.is_some() {
                        phis_ok = false;
                        break;
                    }
                    counter = Some((phi_id, w, next_id));
                    continue;
                }
                let V::Inst(upd_id) = back_v else {
                    phis_ok = false;
                    break;
                };
                let Op::Select(sel_c, _, sel_f) = self.insts[upd_id as usize].op else {
                    phis_ok = false;
                    break;
                };
                if !in_hdr[upd_id as usize] || sel_f != V::Inst(phi_id) {
                    phis_ok = false;
                    break;
                }
                match match_cond {
                    None => match_cond = Some(sel_c),
                    Some(prev_c) if prev_c == sel_c => {}
                    Some(_) => {
                        phis_ok = false;
                        break;
                    }
                }
                acc_phis.push((phi_id, upd_id));
            }
            if !phis_ok {
                continue;
            }
            let Some((i_phi, cnt_w, i_next)) = counter else {
                continue;
            };
            if acc_phis.is_empty() != match_cond.is_none() {
                continue;
            }

            let V::Inst(cond_id) = cond_v else {
                continue;
            };
            let is_bound = |v: V| -> bool {
                let V::Inst(id) = v else { return false };
                let Op::Cmp(p, x, y) = self.insts[id as usize].op else {
                    return false;
                };
                let next_v = V::Inst(i_next);
                if cont_on_true {
                    match (p, x == next_v, y == next_v) {
                        (pred::IULT, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IULE, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        (pred::IUGT, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IUGE, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        _ => false,
                    }
                } else {
                    match (p, x == next_v, y == next_v) {
                        (pred::IUGE, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IUGT, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        (pred::IULE, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IULT, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        _ => false,
                    }
                }
            };
            let mut conjs = Vec::new();
            let mut branch_ok = false;
            match self.insts[cond_id as usize].op {
                Op::Bin(Bin::And, ca, cb) if cont_on_true => {
                    let no_match = if is_bound(cb) {
                        Some(ca)
                    } else if is_bound(ca) {
                        Some(cb)
                    } else {
                        None
                    };
                    if let (Some(no_match), Some(mc)) = (no_match, match_cond) {
                        self.flatten_bool_and(mc, &mut conjs, 0);
                        let mut neg_conjs = Vec::new();
                        if self.collect_negated_conjuncts(no_match, &mut neg_conjs, 0)
                            && conjs.len() == neg_conjs.len()
                            && conjs.iter().all(|c| neg_conjs.contains(c))
                            && neg_conjs.iter().all(|c| conjs.contains(c))
                        {
                            branch_ok = true;
                        }
                    }
                }
                Op::Bin(Bin::Or, ca, cb) if !cont_on_true => {
                    let pos_match = if is_bound(cb) {
                        Some(ca)
                    } else if is_bound(ca) {
                        Some(cb)
                    } else {
                        None
                    };
                    if let Some(pm) = pos_match {
                        self.flatten_bool_and(pm, &mut conjs, 0);
                        if let Some(mc) = match_cond {
                            let mut mc_conjs = Vec::new();
                            self.flatten_bool_and(mc, &mut mc_conjs, 0);
                            branch_ok = conjs.len() == mc_conjs.len()
                                && conjs.iter().all(|c| mc_conjs.contains(c))
                                && mc_conjs.iter().all(|c| conjs.contains(c));
                        } else {
                            branch_ok = !conjs.is_empty();
                        }
                    }
                }
                _ => {}
            }
            if !branch_ok {
                continue;
            }

            let conjuncts_ok = conjs.iter().all(|&c| {
                let V::Inst(cid) = c else { return false };
                let Op::Cmp(pred::EQ, lhs, rhs) = self.insts[cid as usize].op else {
                    return false;
                };
                let inv_lhs = !matches!(lhs, V::Inst(i) if in_hdr[i as usize]);
                let inv_rhs = !matches!(rhs, V::Inst(i) if in_hdr[i as usize]);
                (inv_rhs && self.strip_rlf_eq(&in_hdr, lhs, rhs, 0))
                    || (inv_lhs && self.strip_rlf_eq(&in_hdr, rhs, lhs, 0))
            });
            if !conjuncts_ok {
                continue;
            }

            if uses[i_phi as usize] != 1
                || acc_phis.iter().any(|&(acc, _)| uses[acc as usize] != 1)
            {
                continue;
            }

            let mut is_upd = vec![false; self.insts.len()];
            let mut roots = Vec::new();
            for &(_, upd_id) in &acc_phis {
                is_upd[upd_id as usize] = true;
                let Op::Select(_, val_m, _) = self.insts[upd_id as usize].op else {
                    unreachable!();
                };
                roots.push(val_m);
            }
            let mut ext_uses = vec![0u32; self.insts.len()];
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                ext_uses[id as usize] = uses[id as usize];
            }
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v
                        && in_hdr[u as usize]
                    {
                        ext_uses[u as usize] -= 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = self.blocks[hdr].term
                && in_hdr[c as usize]
            {
                ext_uses[c as usize] -= 1;
            }
            if ext_uses[i_phi as usize] != 0
                || ext_uses[i_next as usize] != 0
                || acc_phis
                    .iter()
                    .any(|&(acc, _)| ext_uses[acc as usize] != 0)
            {
                continue;
            }
            for &id in &self.blocks[hdr].body {
                if !is_upd[id as usize] && ext_uses[id as usize] > 0 {
                    roots.push(V::Inst(id));
                }
            }

            let mut hoist_mark = vec![false; self.insts.len()];
            let mut stack = roots;
            let mut payload_ok = true;
            while let Some(v) = stack.pop() {
                let V::Inst(id) = v else { continue };
                if !in_hdr[id as usize] || hoist_mark[id as usize] {
                    continue;
                }
                if matches!(self.insts[id as usize].op, Op::Phi(..))
                    || is_upd[id as usize]
                    || matches!(self.class(&effects, id), Effect::Lanes | Effect::Writes)
                {
                    payload_ok = false;
                    break;
                }
                hoist_mark[id as usize] = true;
                for_each_operand(&self.insts[id as usize].op, |op| stack.push(op));
            }
            if !payload_ok {
                continue;
            }

            let hoisted: Vec<u32> = self.blocks[hdr]
                .body
                .iter()
                .copied()
                .filter(|&id| hoist_mark[id as usize])
                .collect();
            self.blocks[pre].body.extend(hoisted);
            for &(_, upd_id) in &acc_phis {
                let Op::Select(_, val_m, _) = self.insts[upd_id as usize].op else {
                    unreachable!();
                };
                repl[upd_id as usize] = Some(val_m);
            }

            self.blocks[pre].term = Some(Term::Br(exit_b));
            for &phi_id in &self.blocks[exit_b].phis {
                if let Op::Phi(inc) = &mut self.insts[phi_id as usize].op {
                    for (_, b) in inc.iter_mut() {
                        if *b == hdr {
                            *b = pre;
                        }
                    }
                }
            }
            self.blocks[hdr].phis.clear();
            self.blocks[hdr].body.clear();
            self.blocks[hdr].term = Some(Term::Ret);
            preds[hdr].clear();
            preds[exit_b].retain(|&p| p != hdr);
            preds[exit_b].push(pre);
            any = true;
        }

        if !any {
            return false;
        }
        for inst in &mut self.insts {
            map_operands(&mut inst.op, |v| resolve(&repl, v));
        }
        for blk in &mut self.blocks {
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        true
    }

    /// [`SCAN`]: a loop in which each lane looks for the first of a list of 176-byte records
    /// whose interval `[start, start + len)` (the record's dwords at byte 64) holds the lane's
    /// own index becomes one that the lanes of a wave run together, each lane reading another
    /// record: the records any lane's index can lie in are taken one at a time, in order, and
    /// every lane still looking checks each. Every lane gets the record it got before, or -1.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) `rewrite_interval_scan_loops`, as at
    /// v0.5.2 (9ce1d887): its matcher (2026-12-10). Ours, so that every lane gets the same
    /// result on every input:
    /// - a lane reads the record at its place among the lanes that run (a prefix count), and
    ///   a round takes as many records as lanes run; the records with a hit are taken by
    ///   their least index (`WaveActiveMin`), and so are their bounds. Vodka took the lane's
    ///   index, 32 records a round and the ballot's first word, which skips records where a
    ///   wave runs fewer than 32 lanes (not full, or a host wave of 16).
    /// - the old loop tests at its bottom, so it reads one record when its count is 0: so
    ///   does the new one (vodka gave -1 there).
    /// - a lane keeps the place of its record and adds the base at the end, so a record at
    ///   index -1 ends its search as before.
    /// - both terms of an `or` that leaves the loop must be counts (vodka left a term of
    ///   another kind out), the loop must not write, and the load is the old one (its
    ///   alignment and element offset).
    /// - only a program with thread indices (compute, mesh, amplification): a pixel
    ///   program's helper lanes take no part in wave operations.
    fn rewrite_interval_scan_loops(&mut self) -> bool {
        if self.blocks.len() < 5
            || !self.funcs.iter().any(|f| f.name == "dx.op.rawBufferLoad.f32")
            || !self.funcs.iter().any(|f| {
                ["dx.op.threadId", "dx.op.groupId", "dx.op.flattenedThreadIdInGroup"]
                    .iter()
                    .any(|p| f.name.starts_with(p))
            })
        {
            return false;
        }
        let (i1t, i32t) = (self.int(1), self.int(32));
        let effects = self.effects();
        let uni = self.wave_uniform_set();
        let is_u = |v: V| match v {
            V::Const(_) | V::Global(_) | V::Func(_) => true,
            V::Inst(i) => uni[i as usize],
        };
        let tree = self.dominator_tree();
        let n = self.blocks.len();
        let mut uses = vec![0u32; self.insts.len()];
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                uses[c as usize] += 1;
            }
        }
        // (ours: a value metadata names is used too)
        for md in &self.mds {
            if let MdDef::Value(_, V::Inst(u)) = *md {
                uses[u as usize] += 1;
            }
        }

        let match_add_one = |insts: &[Inst], v: V| -> Option<u32> {
            let V::Inst(id) = v else { return None };
            let Op::Bin(Bin::Add, a, b) = insts[id as usize].op else {
                return None;
            };
            if self.int_k(b) == Some((32, 1))
                && let V::Inst(p) = a
            {
                Some(p)
            } else if self.int_k(a) == Some((32, 1))
                && let V::Inst(p) = b
            {
                Some(p)
            } else {
                None
            }
        };
        // `p + 1 >= limit`, as `(p, limit)`
        let match_exit_cmp = |insts: &[Inst], v: V| -> Option<(u32, V)> {
            let V::Inst(id) = v else { return None };
            let Op::Cmp(pred, a, b) = insts[id as usize].op else {
                return None;
            };
            match pred {
                pred::IUGE => Some((match_add_one(insts, a)?, b)),
                pred::IULE => Some((match_add_one(insts, b)?, a)),
                _ => None,
            }
        };
        // `v <= tid` (`true`) or `v > tid` (`false`), as `(which, v, tid)`
        let match_bound_cmp = |insts: &[Inst], v: V| -> Option<(bool, V, V)> {
            let V::Inst(id) = v else { return None };
            let Op::Cmp(pred, a, b) = insts[id as usize].op else {
                return None;
            };
            match pred {
                pred::IULE => Some((true, a, b)),
                pred::IUGE => Some((true, b, a)),
                pred::IUGT => Some((false, a, b)),
                pred::IULT => Some((false, b, a)),
                _ => None,
            }
        };

        struct Match {
            pre_blk: usize,
            hdr: usize,
            latch_blk: usize,
            found_blk: usize,
            miss_blk: usize,
            join_blk: usize,
            res_phi: u32,
            base: V,
            count: V,
            cap: Option<u32>,
            tid: V,
            load: u32,
            load_args: Vec<V>,
        }

        let mut matches = Vec::new();
        for hdr in 0..n {
            if tree.preds.get(hdr).is_none_or(|p| p.len() != 2) {
                continue;
            }
            let Some(Term::CondBr(V::Inst(hit_id), found_blk, latch_blk)) = self.blocks[hdr].term
            else {
                continue;
            };
            if found_blk >= n
                || latch_blk >= n
                || found_blk == hdr
                || latch_blk == hdr
                || found_blk == latch_blk
                || tree.preds[latch_blk] != [hdr]
            {
                continue;
            }
            let Some(Term::CondBr(V::Inst(exit_id), miss_blk, back)) =
                self.blocks[latch_blk].term
            else {
                continue;
            };
            if back != hdr || miss_blk >= n || miss_blk == hdr {
                continue;
            }
            // (2026-12-11) Each way out, the hit's from `hdr` and the miss's from the latch,
            // may go to the join through an empty block of its own, as vodka's loop has it, or
            // straight to the join: upstream LarpCity #5460's `simplify_cfg` threads an empty block
            // with one way in past itself into a join, and it runs in the rounds before this
            // pass. `(the block the join's value comes from, the join)`; the rewrite below empties
            // that block, which is the empty one or the loop's own.
            let way_out = |from: usize, to: usize| -> (usize, usize) {
                let blk = &self.blocks[to];
                if tree.preds[to] == [from]
                    && blk.body.is_empty()
                    && blk.phis.is_empty()
                    && let Some(Term::Br(j)) = blk.term
                {
                    (to, j)
                } else {
                    (from, to)
                }
            };
            let (found_from, j1) = way_out(hdr, found_blk);
            let (miss_from, j2) = way_out(latch_blk, miss_blk);
            if j1 != j2
                || j1 >= n
                || found_from == miss_from
                || (tree.preds[j1] != [found_from, miss_from]
                    && tree.preds[j1] != [miss_from, found_from])
            {
                continue;
            }
            let (found_blk, miss_blk) = (found_from, miss_from);
            let join_blk = j1;
            if self.blocks[join_blk].phis.len() != 1 {
                continue;
            }
            let res_phi = self.blocks[join_blk].phis[0];
            let Op::Phi(ref join_inc) = self.insts[res_phi as usize].op else {
                continue;
            };
            let mut found_v = None;
            let mut miss_is_neg1 = false;
            for &(v, b) in join_inc {
                if b == found_blk {
                    found_v = Some(v);
                } else if b == miss_blk {
                    miss_is_neg1 = self.int_k(v) == Some((32, 0xffff_ffff));
                }
            }
            let Some(V::Inst(match_id)) = found_v else {
                continue;
            };
            if !miss_is_neg1 {
                continue;
            }
            let pre_blk = if tree.preds[hdr][0] == latch_blk {
                tree.preds[hdr][1]
            } else {
                tree.preds[hdr][0]
            };
            if !matches!(self.blocks[pre_blk].term, Some(Term::Br(b)) if b == hdr) {
                continue;
            }

            let Op::Bin(Bin::Add, ma, mb) = self.insts[match_id as usize].op else {
                continue;
            };
            let is_zero_inc_phi = |p: u32| -> bool {
                if !self.blocks[hdr].phis.contains(&p) {
                    return false;
                }
                let Op::Phi(ref inc) = self.insts[p as usize].op else {
                    return false;
                };
                let mut z = false;
                let mut s = false;
                for &(v, b) in inc {
                    if b == pre_blk && self.int_k(v) == Some((32, 0)) {
                        z = true;
                    } else if b == latch_blk && match_add_one(&self.insts, v) == Some(p) {
                        s = true;
                    }
                }
                z && s
            };
            let (idx_phi, base) = if let V::Inst(pa) = ma
                && is_zero_inc_phi(pa)
            {
                (pa, mb)
            } else if let V::Inst(pb) = mb
                && is_zero_inc_phi(pb)
            {
                (pb, ma)
            } else {
                continue;
            };

            // (ours: an `or` with a term that is no count keeps the loop)
            let exit_terms = match self.insts[exit_id as usize].op {
                Op::Bin(Bin::Or, ea, eb) => {
                    let (Some(a), Some(b)) =
                        (match_exit_cmp(&self.insts, ea), match_exit_cmp(&self.insts, eb))
                    else {
                        continue;
                    };
                    vec![a, b]
                }
                _ => match match_exit_cmp(&self.insts, V::Inst(exit_id)) {
                    Some(t) => vec![t],
                    None => continue,
                },
            };
            let Some(&(_, count)) = exit_terms
                .iter()
                .find(|&&(p, lim)| p == idx_phi && self.int_k(lim).is_none())
            else {
                continue;
            };
            let cap = if exit_terms.len() == 2 {
                let other = exit_terms
                    .iter()
                    .find(|&&(p, lim)| is_zero_inc_phi(p) && self.int_k(lim).is_some());
                let Some(&(_, lim)) = other else { continue };
                let Some((32, cap_v)) = self.int_k(lim) else {
                    continue;
                };
                Some(cap_v as u32)
            } else {
                None
            };

            let Op::Bin(Bin::And, hc1, hc2) = self.insts[hit_id as usize].op else {
                continue;
            };
            let Some((b1_le, v1, tid1)) = match_bound_cmp(&self.insts, hc1) else {
                continue;
            };
            let Some((b2_le, v2, tid2)) = match_bound_cmp(&self.insts, hc2) else {
                continue;
            };
            if tid1 != tid2 || b1_le == b2_le {
                continue;
            }
            let tid = tid1;
            let (start_v, end_v) = if b1_le { (v1, v2) } else { (v2, v1) };
            let (V::Inst(start_cast), V::Inst(end_add)) = (start_v, end_v) else {
                continue;
            };
            let Op::Bin(Bin::Add, ea, eb) = self.insts[end_add as usize].op else {
                continue;
            };
            let len_v = if ea == start_v {
                eb
            } else if eb == start_v {
                ea
            } else {
                continue;
            };
            let V::Inst(len_cast) = len_v else { continue };
            let (Op::Cast(Cast::Bitcast, f_start), Op::Cast(Cast::Bitcast, f_len)) = (
                self.insts[start_cast as usize].op.clone(),
                self.insts[len_cast as usize].op.clone(),
            ) else {
                continue;
            };
            if self.insts[start_cast as usize].ty != i32t || self.insts[len_cast as usize].ty != i32t
            {
                continue;
            }
            let (V::Inst(ex0), V::Inst(ex1)) = (f_start, f_len) else {
                continue;
            };
            let (Op::Extract(raw0, 0), Op::Extract(raw1, 1)) = (
                self.insts[ex0 as usize].op.clone(),
                self.insts[ex1 as usize].op.clone(),
            ) else {
                continue;
            };
            if raw0 != raw1 {
                continue;
            }
            let V::Inst(raw_id) = raw0 else { continue };
            let Op::Call(raw_f, ref raw_args) = self.insts[raw_id as usize].op else {
                continue;
            };
            // (ours: the float form, whose two first dwords the casts take; all its arguments)
            if self.funcs[raw_f as usize].name != "dx.op.rawBufferLoad.f32"
                || raw_args.len() != 6
                || self.int_k(raw_args[4]) != Some((8, 3))
            {
                continue;
            }
            let handle = raw_args[1];
            let byte_off = raw_args[2];
            let V::Inst(off_add) = byte_off else {
                continue;
            };
            let Op::Bin(Bin::Add, oa, ob) = self.insts[off_add as usize].op else {
                continue;
            };
            let mul_v = if self.int_k(ob) == Some((32, 64)) {
                oa
            } else if self.int_k(oa) == Some((32, 64)) {
                ob
            } else {
                continue;
            };
            let V::Inst(mul_id) = mul_v else { continue };
            let Op::Bin(Bin::Mul, ma2, mb2) = self.insts[mul_id as usize].op else {
                continue;
            };
            let mul_ok = (ma2 == V::Inst(match_id) && self.int_k(mb2) == Some((32, 176)))
                || (mb2 == V::Inst(match_id) && self.int_k(ma2) == Some((32, 176)));
            if !mul_ok {
                continue;
            }

            if !is_u(handle) || !is_u(base) || !is_u(count) {
                continue;
            }
            let pre_uniform = {
                let mut ok = pre_blk == 0 || tree.idom[pre_blk] != usize::MAX;
                if ok && pre_blk != 0 {
                    let mut visited = vec![false; n];
                    let mut region = Vec::new();
                    let mut stack = vec![pre_blk];
                    visited[pre_blk] = true;
                    region.push(pre_blk);
                    while let Some(x) = stack.pop() {
                        if x == 0 {
                            continue;
                        }
                        for &p in &tree.preds[x] {
                            if !visited[p] {
                                visited[p] = true;
                                region.push(p);
                                stack.push(p);
                            }
                        }
                    }
                    if !visited[0] {
                        ok = false;
                    } else {
                        let mut can_escape = vec![false; n];
                        let mut changed_esc = true;
                        while changed_esc {
                            changed_esc = false;
                            for &u in &region {
                                if u == pre_blk || can_escape[u] {
                                    continue;
                                }
                                let escapes = successors(self.blocks[u].term).iter().any(|&s| {
                                    !visited[s] || (s != pre_blk && can_escape[s])
                                });
                                if escapes {
                                    can_escape[u] = true;
                                    changed_esc = true;
                                }
                            }
                        }
                        for &x in &region {
                            if x == pre_blk {
                                continue;
                            }
                            if let Some(Term::CondBr(c, t, f)) = self.blocks[x].term
                                && !is_u(c)
                                && (!visited[t] || !visited[f] || can_escape[t] || can_escape[f])
                            {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                ok
            };
            if !pre_uniform {
                continue;
            }
            let in_loop = |v: V| -> bool {
                let V::Inst(i) = v else { return false };
                self.blocks[hdr].phis.contains(&i)
                    || self.blocks[hdr].body.contains(&i)
                    || self.blocks[latch_blk].body.contains(&i)
            };
            if [handle, base, count, tid, raw_args[3], raw_args[5]].into_iter().any(in_loop) {
                continue;
            }
            // (ours: nothing in the loop writes, so leaving it out leaves out no effect)
            if [hdr, latch_blk].iter().any(|&b| {
                self.blocks[b]
                    .body
                    .iter()
                    .any(|&id| !matches!(self.class(&effects, id), Effect::Pure | Effect::Reads))
            }) {
                continue;
            }
            let mut internal_uses = vec![0u32; self.insts.len()];
            for b in [hdr, latch_blk] {
                for &id in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                    for_each_operand(&self.insts[id as usize].op, |v| {
                        if let V::Inst(u) = v {
                            internal_uses[u as usize] += 1;
                        }
                    });
                }
                if let Some(Term::CondBr(V::Inst(c), _, _)) = self.blocks[b].term {
                    internal_uses[c as usize] += 1;
                }
            }
            let leaks = [hdr, latch_blk].iter().any(|&b| {
                self.blocks[b].phis.iter().chain(&self.blocks[b].body).any(|&id| {
                    uses[id as usize] > internal_uses[id as usize] + u32::from(id == match_id)
                })
            });
            if leaks {
                continue;
            }
            matches.push(Match {
                pre_blk,
                hdr,
                latch_blk,
                found_blk,
                miss_blk,
                join_blk,
                res_phi,
                base,
                count,
                cap,
                tid,
                load: raw_f,
                load_args: raw_args.clone(),
            });
        }

        if matches.is_empty() {
            return false;
        }

        for m in matches {
            let (k0, k1, none) = (self.i32(0), self.i32(1), self.i32(u32::MAX));
            let (k64, k176) = (self.i32(64), self.i32(176));
            let (sum, min, max, unsigned) = (self.i8(0), self.i8(2), self.i8(3), self.i8(1));
            let pre = m.pre_blk;
            // the records the old loop reads: `count` (at most `cap`), and at least one
            let limit = match m.cap {
                Some(cap) => {
                    let cap = self.i32(cap);
                    self.emit_dx_op(pre, "binary.i32", Attr::ReadNone, i32t, 40, &[m.count, cap])
                }
                None => m.count,
            };
            let limit = self.emit_dx_op(pre, "binary.i32", Attr::ReadNone, i32t, 39, &[limit, k1]);
            let wave_op = |s: &mut Self, b: usize, x: V, op: V| {
                s.emit_dx_op(b, "waveActiveOp.i32", Attr::NoUnwind, i32t, 119, &[x, op, unsigned])
            };
            let place =
                self.emit_dx_op(pre, "wavePrefixOp.i32", Attr::NoUnwind, i32t, 121, &[k1, sum, unsigned]);
            let lanes = wave_op(self, pre, k1, sum);
            let lo_tid = wave_op(self, pre, m.tid, min);
            let hi_tid = wave_op(self, pre, m.tid, max);

            let round = self.new_block();
            let each = self.new_block();
            let rest = self.new_block();
            let done = self.new_block();
            self.terminate(pre, Term::Br(round));

            // a round: the lane reads record `from + place`
            let from = self.phi(round, i32t);
            let found = self.phi(round, i32t);
            let left = self.bin(round, Bin::Sub, limit, from);
            let in_range = self.cmp(round, pred::IULT, place, left);
            let mine = self.bin(round, Bin::Add, from, place);
            let at = self.select(round, in_range, mine, k0);
            let index = self.bin(round, Bin::Add, at, m.base);
            let scaled = self.bin(round, Bin::Mul, index, k176);
            let offset = self.bin(round, Bin::Add, scaled, k64);
            let mut args = m.load_args.clone();
            args[2] = offset;
            let raw = self.call(round, V::Func(m.load), args);
            let f_start = self.extract(round, raw, 0);
            let start = self.cast(round, Cast::Bitcast, f_start, i32t);
            let f_len = self.extract(round, raw, 1);
            let len = self.cast(round, Cast::Bitcast, f_len, i32t);
            let end = self.bin(round, Bin::Add, start, len);
            // whether some lane's index can lie in it: it starts at most at the greatest, ends
            // after the least, and is not empty
            let reach_lo = self.cmp(round, pred::IULE, start, hi_tid);
            let reach_hi = self.cmp(round, pred::IUGT, end, lo_tid);
            let filled = self.cmp(round, pred::NE, len, k0);
            let reach = self.bin(round, Bin::And, reach_lo, reach_hi);
            let reach = self.bin(round, Bin::And, filled, reach);
            let candidate = self.bin(round, Bin::And, in_range, reach);
            let key = self.select(round, candidate, mine, none);
            let first = wave_op(self, round, key, min);
            let any = self.cmp(round, pred::NE, first, none);
            self.terminate(round, Term::CondBr(any, each, rest));

            // each candidate in order: its bounds from the lane that read it, checked by
            // every lane still looking
            let at_rec = self.phi(each, i32t);
            let looking = self.phi(each, i32t);
            let holder = self.cmp(each, pred::EQ, key, at_rec);
            let held_start = self.select(each, holder, start, none);
            let s = wave_op(self, each, held_start, min);
            let held_end = self.select(each, holder, end, none);
            let e = wave_op(self, each, held_end, min);
            let unmatched = self.cmp(each, pred::EQ, looking, none);
            let ge_s = self.cmp(each, pred::IULE, s, m.tid);
            let lt_e = self.cmp(each, pred::IUGT, e, m.tid);
            let inside = self.bin(each, Bin::And, ge_s, lt_e);
            let hit = self.bin(each, Bin::And, unmatched, inside);
            let now = self.select(each, hit, at_rec, looking);
            let later = self.cmp(each, pred::IUGT, key, at_rec);
            let later_key = self.select(each, later, key, none);
            let after = wave_op(self, each, later_key, min);
            let more = self.cmp(each, pred::NE, after, none);
            let need = self.cmp(each, pred::EQ, now, none);
            let any_need = self.emit_dx_op(each, "waveAnyTrue", Attr::NoUnwind, i1t, 113, &[need]);
            let again = self.bin(each, Bin::And, more, any_need);
            self.terminate(each, Term::CondBr(again, each, rest));

            // the next round while records are left (`from + lanes < limit`) and a lane looks
            let got = self.phi(rest, i32t);
            let records_left = self.cmp(rest, pred::IULT, lanes, left);
            let still = self.cmp(rest, pred::EQ, got, none);
            let any_still = self.emit_dx_op(rest, "waveAnyTrue", Attr::NoUnwind, i1t, 113, &[still]);
            let go_on = self.bin(rest, Bin::And, records_left, any_still);
            let to = self.bin(rest, Bin::Add, from, lanes);
            self.terminate(rest, Term::CondBr(go_on, round, done));

            let missed = self.cmp(done, pred::EQ, got, none);
            let record = self.bin(done, Bin::Add, got, m.base);
            let result = self.select(done, missed, none, record);
            self.terminate(done, Term::Br(m.join_blk));

            self.set_phi(from, vec![(k0, pre), (to, rest)]);
            self.set_phi(found, vec![(none, pre), (got, rest)]);
            self.set_phi(at_rec, vec![(first, round), (after, each)]);
            self.set_phi(looking, vec![(found, round), (now, each)]);
            self.set_phi(got, vec![(found, round), (now, each)]);
            self.set_phi(V::Inst(m.res_phi), vec![(result, done)]);
            for old in [m.hdr, m.latch_blk, m.found_blk, m.miss_blk] {
                self.blocks[old].term = Some(Term::Ret);
                self.blocks[old].phis.clear();
                self.blocks[old].body.clear();
            }
        }
        true
    }

    /// For [`Self::fold_quad_derivatives`]: `v` as a float of a `quadReadLaneAt.i32(x, lane)`
    /// among `reads`, as `(x, lane)`. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de,
    /// as at v0.5.2 (2026-12-10).
    fn quad_float_read(&self, v: V, reads: &FxHashMap<V, ()>) -> Option<(V, u64)> {
        let &Op::Cast(Cast::Bitcast, read) = self.op_of(v)? else {
            return None;
        };
        if !reads.contains_key(&read) {
            return None;
        }
        let &[code, x, lane] = self.call_args(read, "dx.op.quadReadLaneAt.i32")? else {
            return None;
        };
        let (32, lane) = self.int_k(lane)? else {
            return None;
        };
        (self.int_value(code) == Some(122)).then_some((x, lane))
    }

    /// For [`Self::fold_quad_derivatives`]: float instruction `i` as the difference of two
    /// lanes of a quad that a fine derivative takes, as `(x, opcode, lane)`: `DerivFineX` (85)
    /// for lanes 1 - 0 and 3 - 2, `DerivFineY` (86) for 2 - 0 and 3 - 1, read in the lane
    /// subtracted. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as at v0.5.2
    /// (2026-12-10).
    fn quad_difference(&self, i: u32, reads: &FxHashMap<V, ()>) -> Option<(V, u32, u32)> {
        let inst = &self.insts[i as usize];
        let Op::Bin(Bin::Sub, a, b) = inst.op else {
            return None;
        };
        if self.types[inst.ty.0 as usize] != TypeDef::Float {
            return None;
        }
        let (x, a) = self.quad_float_read(a, reads)?;
        let (y, b) = self.quad_float_read(b, reads)?;
        if x != y {
            return None;
        }
        let opcode = match (a, b) {
            (1, 0) | (3, 2) => 85,
            (2, 0) | (3, 1) => 86,
            _ => return None,
        };
        Some((x, opcode, b as u32))
    }

    /// [`IDIOMS`]: in a block whose quads run whole ([`Module::whole_quad`], what the
    /// lowering marks), the difference of two quad reads of one value that a fine derivative
    /// takes becomes that derivative, read in the lane subtracted: one quad read fewer, the
    /// same bits (the derivative is that subtraction of those two lanes). A discard between
    /// the reads and the difference stops it.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as at v0.5.2 (2026-12-10).
    /// Ours: says whether it changed the module, and declares the functions it calls with
    /// [`Self::emit_dx_op`]'s pointer type, as everything else here does.
    fn fold_quad_derivatives(&mut self) -> bool {
        let mut changed = false;
        for block in 0..self.blocks.len() {
            if !self.whole_quad.contains(&block) {
                continue;
            }
            let mut reads = FxHashMap::default();
            let mut floats = FxHashMap::default();
            for i in std::mem::take(&mut self.blocks[block].body) {
                if let Some((x, opcode, lane)) = self.quad_difference(i, &reads) {
                    let float = self.float();
                    let input = match floats.get(&x) {
                        Some(&f) => f,
                        None => {
                            let f = if let Some(&Op::Cast(Cast::Bitcast, f)) = self.op_of(x)
                                && self.type_of(f) == float
                            {
                                f
                            } else {
                                self.cast(block, Cast::Bitcast, x, float)
                            };
                            floats.insert(x, f);
                            f
                        }
                    };
                    // DXIL coarse derivatives may choose either row or column.
                    // Compute the fine difference, then take it from the named pair.
                    let fine = self.emit_dx_op(block, "unary.f32", Attr::ReadNone, float, opcode, &[input]);
                    let i32t = self.int(32);
                    let ty = self.func_ty(float, vec![i32t, float, i32t]);
                    self.ptr(ty);
                    let V::Func(f) =
                        self.function("dx.op.quadReadLaneAt.f32", ty, Some(Attr::NoUnwind), false)
                    else {
                        unreachable!()
                    };
                    let code = self.i32(122);
                    let lane = self.i32(lane);
                    self.insts[i as usize].op = Op::Call(f, vec![code, fine, lane]);
                    changed = true;
                } else if let Op::Call(f, _) = self.insts[i as usize].op {
                    match self.funcs[f as usize].name.as_str() {
                        "dx.op.quadReadLaneAt.i32" => {
                            reads.insert(V::Inst(i), ());
                        }
                        "dx.op.discard" => reads.clear(),
                        _ => {}
                    }
                }
                self.blocks[block].body.push(i);
            }
        }
        changed
    }

    /// [`IDIOMS`]: VGPRs carry float bits through chains of selects and phis, including
    /// back edges. Retype a connected set of joins together when all of its inputs are float
    /// bits and its only external uses cast back to float.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as at v0.5.2 (2026-12-10). It
    /// takes what this tree's `retype_float_phis` leaves: selects, and joins of selects and
    /// phis. Ours: an input must be one [`Self::can_free_bitcast`] takes, so an integer
    /// constant with a signalling NaN's bits keeps its join an integer (a host may quiet such
    /// a float constant; vodka takes every constant), and it says whether it changed the
    /// module.
    fn retype_float_joins(&mut self) -> bool {
        let (float, i32t) = (self.float(), self.int(32));
        let instructions = || {
            self.blocks
                .iter()
                .flat_map(|b| b.phis.iter().chain(&b.body).copied())
        };
        let joins: Vec<_> = instructions()
            .filter(|&i| {
                let inst = &self.insts[i as usize];
                inst.ty == i32t && matches!(inst.op, Op::Phi(_) | Op::Select(..))
            })
            .collect();
        if joins.is_empty() {
            return false;
        }
        let mut index = vec![None; self.insts.len()];
        for (n, &i) in joins.iter().enumerate() {
            index[i as usize] = Some(n);
        }
        let join_index = |v: V| match v {
            V::Inst(i) => index[i as usize],
            _ => None,
        };
        let mut neighbors = vec![Vec::new(); joins.len()];
        let mut blocked = vec![false; joins.len()];
        for (n, &i) in joins.iter().enumerate() {
            let mut input = |v| {
                if let Some(m) = join_index(v) {
                    if n != m {
                        neighbors[n].push(m);
                        neighbors[m].push(n);
                    }
                } else if !self.can_free_bitcast(v, i32t, float) {
                    // (ours, 2026-12-10: see above)
                    blocked[n] = true;
                }
            };
            match &self.insts[i as usize].op {
                Op::Phi(incoming) => incoming.iter().for_each(|&(v, _)| input(v)),
                &Op::Select(_, a, b) => {
                    input(a);
                    input(b);
                }
                _ => unreachable!(),
            }
        }
        let mut casts = Vec::new();
        let mut block_use = |v| {
            if let Some(n) = join_index(v) {
                blocked[n] = true;
            }
        };
        for i in instructions() {
            let inst = &self.insts[i as usize];
            if let Op::Cast(Cast::Bitcast, v) = inst.op
                && inst.ty == float
                && let Some(n) = join_index(v)
            {
                casts.push((i, n));
            } else if index[i as usize].is_none() {
                for_each_operand(&inst.op, &mut block_use);
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, v) = *md {
                block_use(v);
            }
        }
        let mut seen = vec![false; joins.len()];
        let mut convert = vec![false; joins.len()];
        let mut repl = vec![None; self.insts.len()];
        for (cast, n) in casts {
            if !seen[n] {
                let mut component = vec![n];
                seen[n] = true;
                let mut cursor = 0;
                while let Some(&m) = component.get(cursor) {
                    cursor += 1;
                    for &next in &neighbors[m] {
                        if !seen[next] {
                            seen[next] = true;
                            component.push(next);
                        }
                    }
                }
                if component.iter().all(|&m| !blocked[m]) {
                    for m in component {
                        convert[m] = true;
                    }
                }
            }
            if convert[n] {
                repl[cast as usize] = Some(V::Inst(joins[n]));
            }
        }
        if !convert.contains(&true) {
            return false;
        }
        for (n, &i) in joins.iter().enumerate() {
            if !convert[n] {
                continue;
            }
            let mut op = self.insts[i as usize].op.clone();
            let mut input = |v: V| {
                if join_index(v).is_some() {
                    v
                } else {
                    // (ours: this tree's free reinterpretation, checked above)
                    self.free_bitcast(v, i32t, float).expect("proved float bits")
                }
            };
            match &mut op {
                Op::Phi(incoming) => incoming.iter_mut().for_each(|(v, _)| *v = input(*v)),
                Op::Select(_, a, b) => {
                    *a = input(*a);
                    *b = input(*b);
                }
                _ => unreachable!(),
            }
            self.insts[i as usize] = Inst { ty: float, op };
        }
        self.rewrite_values(&repl);
        true
    }

    /// `emit::FAST_FP` (off unless named): contracts a single-use, same-block `fmul` + `fadd`
    /// (and `fmul` + `fsub` with a finite constant) into `dx.op.tertiary.f32(FMad)`, only
    /// outside [`Module::strict_fp_insts`] (what feeds the position and the depth stays as
    /// it is). Not exact: the host may round the product before the sum or not.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) c3fd1d4 and f9586a2, as at v0.5.2
    /// (2026-12-10). Ours: it does nothing unless the module has fast maths and allows the
    /// contraction (vodka tests that where it calls it), and says whether it changed the
    /// module. 2026-12-16. COLOR_MAD additionally admits a product and
    /// sum used only by one final floating-point color store on NVIDIA.
    fn contract_non_strict_fmad(&mut self) -> bool {
        if !self.allow_fmad_contract {
            return false;
        }
        let strict_fp = self.strict_fp_insts();
        let reached = self.reached();
        let mut uses = vec![0u32; self.insts.len()];
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &p in &blk.phis {
                def_block[p as usize] = b;
            }
            for &id in &blk.body {
                def_block[id as usize] = b;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(u), _, _)) = blk.term {
                uses[u as usize] += 1;
            }
        }
        let mut changed = false;
        // 2026-12-16. With normal floating-point rules keep every
        // intermediate multiply intact. The sum must feed exactly one
        // storeOutput.f32, directly. In particular no alpha or depth test,
        // conversion, coordinate or branch may observe the rounded sum.
        let mut direct = Vec::new();
        if !self.fast_fp {
            direct.resize(self.insts.len(), false);
            for (b, block) in self.blocks.iter().enumerate() {
                if !reached[b] { continue; }
                for &id in &block.body {
                    if let Op::Call(f, args) = &self.insts[id as usize].op
                        && self.funcs[*f as usize].name == "dx.op.storeOutput.f32"
                        && let [_, _, _, _, V::Inst(sum)] = args.as_slice()
                        && uses[*sum as usize] == 1
                    {
                        direct[*sum as usize] = true;
                    }
                }
            }
        }
        let mut fmad_decl: Option<(u32, V)> = None;
        for b in 0..self.blocks.len() {
            if !reached[b] {
                continue;
            }
            for pos in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[pos];
                if (!self.fast_fp && !direct[i as usize]) || strict_fp[i as usize]
                    || !matches!(self.types[self.insts[i as usize].ty.0 as usize], TypeDef::Float)
                {
                    continue;
                }
                let single_mul = |v: V| -> Option<(V, V)> {
                    let V::Inst(mi) = v else { return None };
                    if uses[mi as usize] != 1 || def_block[mi as usize] != b || strict_fp[mi as usize]
                    {
                        return None;
                    }
                    match self.insts[mi as usize].op {
                        Op::Bin(Bin::Mul, x, y) => Some((x, y)),
                        _ => None,
                    }
                };
                let finite = |v: V| self.float_k(v).filter(|k| k.is_finite());
                let fmad_operands = match self.insts[i as usize].op {
                    Op::Bin(Bin::Add, a, b_op) => {
                        if let Some((x, y)) = single_mul(a) {
                            Some((x, y, b_op))
                        } else {
                            single_mul(b_op).map(|(x, y)| (x, y, a))
                        }
                    }
                    Op::Bin(Bin::Sub, a, b_op) => {
                        if let Some((x, y)) = single_mul(a)
                            && let Some(kb) = finite(b_op)
                        {
                            Some((x, y, self.f32((-kb).to_bits())))
                        } else if let Some((x, y)) = single_mul(b_op) {
                            if let Some(kx) = finite(x) {
                                Some((self.f32((-kx).to_bits()), y, a))
                            } else {
                                finite(y).map(|ky| (x, self.f32((-ky).to_bits()), a))
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some((x, y, z)) = fmad_operands {
                    let (fmad_fn, k46) = *fmad_decl.get_or_insert_with(|| {
                        let f32t = self.float();
                        let i32t = self.int(32);
                        let sig = self.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
                        // (ours: the pointer type every declaration here has, 2026-12-10)
                        self.ptr(sig);
                        let V::Func(f) =
                            self.function("dx.op.tertiary.f32", sig, Some(Attr::ReadNone), false)
                        else {
                            unreachable!()
                        };
                        (f, self.i32(46))
                    });
                    self.insts[i as usize].op = Op::Call(fmad_fn, vec![k46, x, y, z]);
                    changed = true;
                }
            }
        }
        changed
    }

    // ==== END OF SET B ====

    /// Whether instruction `i` must stay whatever reads it.
    fn has_effect(&self, effects: &[Effect], i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            // (2026-12-10) A function past the end of `effects` is read off the function
            // itself: the folds ported from vodka (skuza-oss/vodka, GPL-3.0-or-later; IDIOMS'
            // `fold_idiom`, the PEEPHOLES folds) make `dx.op` declarations during the walk,
            // after that round's effects were taken, and `optimise` drops what is dead with
            // them in the same round. Vodka takes `self.effects()` anew before its
            // `drop_dead`; every function already in the table reads as before.
            Op::Call(f, _) => {
                effects
                    .get(*f as usize)
                    .copied()
                    .unwrap_or_else(|| effect(&self.funcs[*f as usize]))
                    == Effect::Writes
            }
            _ => false,
        }
    }

    /// Keeps the instructions with an effect, the branch conditions, and what
    /// they read, transitively; empties unreachable blocks and returns
    /// reachability (leaving function/table cleanup to [`Self::optimise`]).
    fn drop_dead_insts(&mut self, effects: &[Effect]) -> Vec<bool> {
        let reached = self.reached();
        let mut live = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |live: &mut [bool], work: &mut Vec<u32>, v: V| {
            if let V::Inst(i) = v
                && !live[i as usize]
            {
                live[i as usize] = true;
                work.push(i);
            }
        };
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                if self.has_effect(effects, i) {
                    mark(&mut live, &mut work, V::Inst(i));
                }
            }
            if let Some(Term::CondBr(c, ..)) = blk.term {
                mark(&mut live, &mut work, c);
            }
        }
        while let Some(i) = work.pop() {
            for_each_operand(&self.insts[i as usize].op, |v| {
                mark(&mut live, &mut work, v)
            });
        }
        for (b, blk) in self.blocks.iter_mut().enumerate() {
            if reached[b] {
                blk.body.retain(|&i| live[i as usize]);
                blk.phis.retain(|&i| live[i as usize]);
            } else {
                blk.body.clear();
                blk.phis.clear();
            }
        }
        reached
    }

    /// Retypes `i32` PHI nodes whose only incoming edges and non-PHI uses are
    /// `bitcast f32 <-> i32` (or constant float bit patterns / peer candidates)
    /// directly to `f32`, eliminating loop-edge bitcasts.
    fn retype_float_phis(&mut self) -> bool {
        let Some(i32t) = self
            .types
            .iter()
            .position(|t| *t == TypeDef::Int(32))
            .map(|i| Ty(i as u32))
        else {
            return false;
        };
        let Some(f32t) = self
            .types
            .iter()
            .position(|t| *t == TypeDef::Float)
            .map(|i| Ty(i as u32))
        else {
            return false;
        };

        let n_insts = self.insts.len();
        let mut is_cand = vec![false; n_insts];
        let mut init_cands: Vec<u32> = Vec::new();
        for blk in &self.blocks {
            for &p in &blk.phis {
                if self.insts[p as usize].ty == i32t
                    && matches!(&self.insts[p as usize].op, Op::Phi(inc) if !inc.is_empty())
                {
                    is_cand[p as usize] = true;
                    init_cands.push(p);
                }
            }
        }
        if init_cands.is_empty() {
            return false;
        }

        let mut non_phi_users: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        let mut phi_consumers: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        let mut phi_inputs: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for blk in &self.blocks {
            for &p in &blk.phis {
                if let Op::Phi(inc) = &self.insts[p as usize].op {
                    for &(v, _) in inc {
                        if let V::Inst(src) = v
                            && is_cand[src as usize]
                        {
                            phi_consumers.entry(src).or_default().push(p);
                            if is_cand[p as usize] {
                                phi_inputs.entry(p).or_default().push(src);
                            }
                        }
                    }
                }
            }
            for &id in &blk.body {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v
                        && is_cand[src as usize]
                    {
                        non_phi_users.entry(src).or_default().push(id);
                    }
                });
            }
        }

        let is_bitcast_f32_to_i32 = |m: &Self, v: V| -> Option<V> {
            let V::Inst(src) = v else { return None };
            match m.insts[src as usize].op {
                Op::Cast(Cast::Bitcast, f_val) if m.type_of(f_val) == f32t => Some(f_val),
                _ => None,
            }
        };
        let is_bitcast_i32_to_f32 = |m: &Self, uid: u32, pid: u32| -> bool {
            matches!(
                m.insts[uid as usize].op,
                Op::Cast(Cast::Bitcast, V::Inst(src)) if src == pid && m.insts[uid as usize].ty == f32t
            )
        };

        for &p in &init_cands {
            let ok = non_phi_users
                .get(&p)
                .is_none_or(|us| us.iter().all(|&u| is_bitcast_i32_to_f32(self, u, p)));
            if !ok {
                is_cand[p as usize] = false;
            }
        }

        let prune = |m: &Self, is_cand: &mut [bool]| {
            let mut work = std::collections::VecDeque::new();
            let mut in_q = vec![false; n_insts];
            for &p in &init_cands {
                if is_cand[p as usize] {
                    work.push_back(p);
                    in_q[p as usize] = true;
                }
            }
            while let Some(p) = work.pop_front() {
                in_q[p as usize] = false;
                if !is_cand[p as usize] {
                    continue;
                }
                let consumers_ok = phi_consumers
                    .get(&p)
                    .is_none_or(|qs| qs.iter().all(|&q| is_cand[q as usize]));
                let inputs_ok = consumers_ok
                    && match &m.insts[p as usize].op {
                        Op::Phi(inc) => inc.iter().all(|&(v, _)| match v {
                            V::Inst(src) => is_cand[src as usize] || is_bitcast_f32_to_i32(m, v).is_some(),
                            V::Const(c) => match m.consts[c as usize].1 {
                                Const::Int(bits) => {
                                    let b32 = bits as u32;
                                    !((b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0)
                                }
                                Const::Undef => true,
                                _ => false,
                            },
                            _ => false,
                        }),
                        _ => false,
                    };
                if !inputs_ok {
                    is_cand[p as usize] = false;
                    for &q in phi_consumers.get(&p).into_iter().flatten() {
                        if is_cand[q as usize] && !in_q[q as usize] {
                            in_q[q as usize] = true;
                            work.push_back(q);
                        }
                    }
                    for &src in phi_inputs.get(&p).into_iter().flatten() {
                        if is_cand[src as usize] && !in_q[src as usize] {
                            in_q[src as usize] = true;
                            work.push_back(src);
                        }
                    }
                }
            }
        };
        prune(self, &mut is_cand);

        let mut reaches_bitcast = vec![false; n_insts];
        let mut rq = std::collections::VecDeque::new();
        for &p in &init_cands {
            if is_cand[p as usize] && !non_phi_users.get(&p).is_none_or(Vec::is_empty) {
                reaches_bitcast[p as usize] = true;
                rq.push_back(p);
            }
        }
        while let Some(q) = rq.pop_front() {
            for &src in phi_inputs.get(&q).into_iter().flatten() {
                if is_cand[src as usize] && !reaches_bitcast[src as usize] {
                    reaches_bitcast[src as usize] = true;
                    rq.push_back(src);
                }
            }
        }
        for &p in &init_cands {
            is_cand[p as usize] &= reaches_bitcast[p as usize];
        }
        prune(self, &mut is_cand);

        let mut cand_list: Vec<u32> = init_cands
            .iter()
            .copied()
            .filter(|&p| is_cand[p as usize])
            .collect();
        if cand_list.is_empty() {
            return false;
        }
        cand_list.sort_unstable();

        let mut repl: Vec<Option<V>> = vec![None; n_insts];
        for &p in &cand_list {
            if let Some(users) = non_phi_users.get(&p) {
                for &u in users {
                    repl[u as usize] = Some(V::Inst(p));
                }
            }
        }
        let mut new_phis: Vec<(u32, Vec<(V, usize)>)> = Vec::with_capacity(cand_list.len());
        for &p in &cand_list {
            let Op::Phi(inc) = self.insts[p as usize].op.clone() else {
                continue;
            };
            let mut next_inc = Vec::with_capacity(inc.len());
            for (v, pred_blk) in inc {
                let mapped = match v {
                    V::Inst(src) if is_cand[src as usize] => V::Inst(src),
                    V::Inst(src) => match self.insts[src as usize].op {
                        Op::Cast(Cast::Bitcast, f_val) => resolve(&repl, f_val),
                        _ => unreachable!(),
                    },
                    V::Const(c) => match self.consts[c as usize].1 {
                        Const::Int(bits) => self.f32(bits as u32),
                        Const::Undef => self.undef(f32t),
                        _ => unreachable!(),
                    },
                    _ => unreachable!(),
                };
                next_inc.push((mapped, pred_blk));
            }
            new_phis.push((p, next_inc));
        }
        for (p, next_inc) in new_phis {
            self.insts[p as usize].ty = f32t;
            self.insts[p as usize].op = Op::Phi(next_inc);
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&id| repl[id as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// See [`Usage`]: over the blocks reached from the entry.
    pub(crate) fn usage(&self) -> Usage {
        let mut u = Usage::default();
        let reached = self.reached();
        let wide = |ty: Ty| self.types[ty.0 as usize] == TypeDef::Int(64);
        let mut call_kind = Vec::with_capacity(self.funcs.len());
        let mut annotate_id = None;
        for (idx, f) in self.funcs.iter().enumerate() {
            let full = f.name.as_str();
            if full == "dx.op.annotateHandle" {
                annotate_id = Some(idx as u32);
            }
            let name = full.strip_prefix("dx.op.").unwrap_or(full);
            let kind = if name.starts_with("wave") || name.starts_with("quad") {
                UsageCall::Wave
            } else if name == "createHandleFromHeap" {
                UsageCall::Heap
            } else if name.starts_with("atomic") && name.ends_with(".i64") {
                UsageCall::Atomic64
            } else if name.starts_with("textureLoad") || name.starts_with("bufferLoad") {
                UsageCall::TypedLoad
            } else {
                UsageCall::Other
            };
            call_kind.push(kind);
        }
        // The first field of a handle's annotation: its kind, with the UAV
        // bit; the second: the component type and count.
        let annotation = |h: V| -> Option<(i64, i64)> {
            let target = annotate_id?;
            let V::Inst(a) = h else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            if *f != target {
                return None;
            }
            let V::Const(props) = *args.get(2)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return None;
            };
            match (
                &self.consts[fields[0] as usize].1,
                &self.consts[fields[1] as usize].1,
            ) {
                (Const::Int(kind), Const::Int(components)) => Some((*kind, *components)),
                _ => None,
            }
        };
        for (_, blk) in self.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &i in blk.phis.iter().chain(&blk.body) {
                let inst = &self.insts[i as usize];
                u.int64 |= wide(inst.ty);
                for_each_operand(&inst.op, |v| u.int64 |= wide(self.type_of(v)));
                let Op::Call(f, args) = &inst.op else {
                    continue;
                };
                match call_kind[*f as usize] {
                    UsageCall::Wave => u.wave_ops = true,
                    UsageCall::Heap => match args.get(2).and_then(|&s| self.int_k(s)) {
                        Some((_, 0)) => u.heap_views = true,
                        _ => u.heap_samplers = true,
                    },
                    UsageCall::Atomic64 => u.atomic64 = true,
                    UsageCall::TypedLoad => {
                        u.typed_uav_loads |= args.get(1).and_then(|&h| annotation(h)).is_none_or(
                            |(kind, components)| kind & 0x1000 != 0 && components >> 8 & 0xff > 1,
                        );
                    }
                    UsageCall::Other => {}
                }
            }
        }
        u
    }

    // 2026-12-16. Adapt the live-code test from skuza-oss/vodka v0.7.5
    // (GPL-3.0-or-later, Module::usage). Run only for eligible Rev 9 pixels.
    // A positive list also catches helpers, atomics, discarded fragments,
    // implicit gradients and future side effects without changing normal usage().
    pub(crate) fn color_only_for_early_depth(&self) -> bool {
        let reached = self.reached();
        let mut writes_color = false;
        for (_, block) in self.blocks.iter().enumerate().filter(|(i, _)| reached[*i]) {
            for &id in &block.body {
                let (f, args) = match &self.insts[id as usize].op {
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return false,
                    Op::Call(f, args) => (&self.funcs[*f as usize], args),
                    _ => continue,
                };
                let Some(code) = args.first().and_then(|&v| self.int_value(v)) else {
                    return false;
                };
                // Only storeOutput can write. The caller checks every output semantic.
                if code == 5 && f.name.starts_with("dx.op.storeOutput.") {
                    writes_color = true;
                    continue;
                }
                if !f.name.starts_with("dx.op.") || !matches!(effect(f), Effect::Pure | Effect::Reads) {
                    return false;
                }
                match code {
                    // loadInput, arithmetic, handles and CBVs. DXIL derivatives
                    // (83..86) share the unary overload with ordinary arithmetic.
                    4 | 6..=59 | 124..=134 | 217 | 218 => {}
                    // SampleLevel, SampleGrad (explicit gradients), texture/buffer
                    // reads, status, dimensions and raw loads. No comparison samplers.
                    62 | 63 | 66 | 68 | 71 | 72 | 139 => {}
                    // Reject UAV, ordered, coherent and comparison handles, even
                    // for a one-component load that needs no TypedUAVLoads flag.
                    216 => {
                        let Some(V::Const(props)) = args.get(2) else { return false };
                        let Const::Aggregate(fields) = &self.consts[*props as usize].1 else {
                            return false;
                        };
                        let Some(&first) = fields.first() else { return false };
                        if self.int_value(V::Const(first)).is_none_or(|kind| kind & 0xf000 != 0) {
                            return false;
                        }
                    }
                    _ => return false,
                }
            }
        }
        writes_color
    }

    /// A constant table no remaining load reads leaves the module (the
    /// validator refuses an internal declaration nothing uses). Shared
    /// memory stays declared whether it is read or not.
    fn drop_unused_tables(&mut self) {
        let mut used: Vec<bool> = self.globals.iter().map(|g| g.init.is_none()).collect();
        if used.iter().all(|&u| u) {
            return;
        }
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Global(g) = v {
                        used[g as usize] = true;
                    }
                });
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Global(g)) = md {
                used[*g as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.globals.retain(|_| {
            old += 1;
            used[old - 1]
        });
        let renumber = |v: V| match v {
            V::Global(g) if used[g as usize] => V::Global(new[g as usize]),
            v => v,
        };
        for inst in &mut self.insts {
            map_operands(&mut inst.op, renumber);
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, v) = md {
                *v = renumber(*v);
            }
        }
    }

    /// Declarations no remaining call names leave the module (the validator
    /// refuses an external function nothing uses); the others keep their
    /// order, so `main` stays function 0.
    fn drop_unused_functions(&mut self) {
        let mut used: Vec<bool> = self.funcs.iter().map(|f| f.body).collect();
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                if let Op::Call(f, _) = self.insts[i as usize].op {
                    used[f as usize] = true;
                }
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                used[*f as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.funcs.retain(|_| {
            old += 1;
            used[old - 1]
        });
        self.func_ids = self
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i as u32))
            .collect();
        // Instructions that left their block keep a stale number: nothing
        // reads them again.
        for inst in &mut self.insts {
            if let Op::Call(f, _) = &mut inst.op
                && used[*f as usize]
            {
                *f = new[*f as usize];
            }
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                *f = new[*f as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    enum RefKey {
        Bin(u8, V, V),
        Cast(u8, Ty, V),
        Cmp(u8, V, V),
        Select(V, V, V),
        Extract(V, u32),
        Call(u32, Vec<V>),
        Gep(Ty, V, Vec<V>),
        Load(V),
    }

    fn ref_key(insts: &[Inst], types: &[TypeDef], i: u32) -> Option<RefKey> {
        let inst = &insts[i as usize];
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && matches!(types[inst.ty.0 as usize], TypeDef::Int(_));
                let (a, b) = if commutes && b < a { (*b, *a) } else { (*a, *b) };
                RefKey::Bin(*op as u8, a, b)
            }
            Op::Cast(op, v) => RefKey::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => {
                let (p, a, b) = canonical_cmp(*p, *a, *b);
                RefKey::Cmp(p, a, b)
            }
            Op::Select(c, t, f) => RefKey::Select(*c, *t, *f),
            Op::Extract(a, n) => RefKey::Extract(*a, *n),
            Op::Call(f, args) => RefKey::Call(*f, args.clone()),
            Op::Gep(ty, p, idx) => RefKey::Gep(*ty, *p, idx.clone()),
            Op::Load(p) => RefKey::Load(*p),
            _ => return None,
        })
    }

    #[test]
    fn inst_set_backward_shift_matches_hashmap_across_stress_ops() {
        let types = vec![TypeDef::Int(32), TypeDef::Float, TypeDef::Int(1)];
        let (i32t, f32t, i1t) = (Ty(0), Ty(1), Ty(2));

        // Build a diverse pool of instructions covering all 8 keyable Op variants
        // (including commutative int vs non-commutative float Bin, duplicate Calls/Geps)
        // plus unkeyable Phi/Store.
        let mut insts = Vec::new();
        let vals = [V::Const(0), V::Const(1), V::Const(2), V::Const(3), V::Const(4), V::Const(5)];
        for round in 0..3 {
            for &a in &vals {
                for &b in &vals {
                    // Commutative int Add (reversed on round 1 -> must collide!)
                    let (x, y) = if round == 1 { (b, a) } else { (a, b) };
                    insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Add, x, y) });
                    // Non-commutative float Add (reversed -> must NOT collide when a != b!)
                    insts.push(Inst { ty: f32t, op: Op::Bin(Bin::Add, x, y) });
                    // Non-commutative int Sub
                    insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Sub, x, y) });
                }
            }
            for k in 0..16u32 {
                insts.push(Inst { ty: f32t, op: Op::Cast(Cast::Bitcast, vals[(k % 6) as usize]) });
                let a = vals[(k % 6) as usize];
                let b = vals[((k + 1) % 6) as usize];
                let (pred, x, y) = match k % 4 {
                    0 => (pred::EQ, b, a),
                    1 => (pred::IUGT, b, a),
                    2 => (pred::OGT, b, a),
                    _ => (pred::IULT, a, b),
                };
                insts.push(Inst { ty: i1t, op: Op::Cmp(pred, x, y) });
                insts.push(Inst { ty: i32t, op: Op::Select(vals[0], vals[(k % 6) as usize], vals[((k + 2) % 6) as usize]) });
                insts.push(Inst { ty: i32t, op: Op::Extract(vals[(k % 6) as usize], k % 4) });
                insts.push(Inst { ty: i32t, op: Op::Call(k % 3, vec![vals[0], vals[(k % 6) as usize], vals[((k + 3) % 6) as usize]]) });
                insts.push(Inst { ty: i32t, op: Op::Gep(i32t, V::Global(0), vec![vals[0], vals[(k % 6) as usize]]) });
                insts.push(Inst { ty: i32t, op: Op::Load(vals[(k % 6) as usize]) });
            }
            insts.push(Inst { ty: i32t, op: Op::Phi(vec![(vals[0], 0)]) });
            insts.push(Inst { ty: i32t, op: Op::Store(vals[0], vals[1]) });
        }

        let mut set = InstSet::default();
        let mut ref_map: HashMap<RefKey, V> = HashMap::new();
        let mut active: Vec<(u64, u32, RefKey)> = Vec::new();
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        for step in 0..2_000 {
            let action = next() % 10;
            if action == 0 && !active.is_empty() && step % 37 == 0 {
                set.clear();
                ref_map.clear();
                active.clear();
                assert_eq!(set.len, 0);
            } else if action < 4 && !active.is_empty() {
                // Remove from arbitrary position to exercise backward-shift across wrap boundaries.
                let pos = (next() as usize) % active.len();
                let (hash, idx, key) = active.swap_remove(pos);
                set.remove(hash, idx);
                let removed = ref_map.remove(&key);
                assert_eq!(removed, Some(V::Inst(idx)));
                assert_eq!(set.len, ref_map.len());
            } else {
                let idx = (next() as usize % insts.len()) as u32;
                let rk = ref_key(&insts, &types, idx);
                match (set.get_or_insert(&insts, &types, idx), rk) {
                    (Lookup::Unkeyable, None) => {}
                    (Lookup::Hit(got), Some(key)) => {
                        assert_eq!(ref_map.get(&key).copied(), Some(got));
                    }
                    (Lookup::Inserted(hash), Some(key)) => {
                        assert!(ref_map.insert(key.clone(), V::Inst(idx)).is_none());
                        active.push((hash, idx, key));
                    }
                    other => panic!("InstSet/HashMap divergence at step {step}: {other:?}"),
                }
                assert_eq!(set.len, ref_map.len());
            }
        }
        // Drain everything in reverse (LIFO dominator-tree pattern).
        while let Some((hash, idx, key)) = active.pop() {
            set.remove(hash, idx);
            assert_eq!(ref_map.remove(&key), Some(V::Inst(idx)));
        }
        assert_eq!(set.len, 0);
        assert!(ref_map.is_empty());
    }

    fn build_random_module(seed: u64) -> Module {
        let mut rng = seed ^ 0x517c_c1b7_2722_0a95;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let mut m = Module::default();
        let void = m.void();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let f32t = m.float();
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ptr_i8 = m.ptr(i8t);
        let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
        let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        let _main = m.function("main", main_ty, None, true);

        let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
        m.ptr(f_bind_ty);
        let f_bind = m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);

        let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
        m.ptr(f_ann_ty);
        let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);

        let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
        m.ptr(f_load_ty);
        let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);

        let f_store_ty = m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
        m.ptr(f_store_ty);
        let f_store = m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);

        let f_bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(f_bin_ty);
        let f_bin = m.function("dx.op.binary.i32", f_bin_ty, Some(Attr::ReadNone), false);

        let f_wave_ty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(f_wave_ty);
        let f_wave = m.function("dx.op.waveReadLaneFirst.i32", f_wave_ty, Some(Attr::ReadOnly), false);

        // Unused function + unused constant table to exercise DEAD cleanup.
        let f_dead_ty = m.func_ty(i32t, vec![i32t]);
        m.ptr(f_dead_ty);
        let _f_dead = m.function("dx.op.unusedHelper", f_dead_ty, Some(Attr::ReadNone), false);
        let arr_ty = m.array(4, i32t);
        let c0 = m.i32(0);
        let c1 = m.i32(1);
        let c2 = m.i32(2);
        let c3 = m.i32(3);
        let tbl_init = m.aggregate(arr_ty, &[c0, c1, c2, c3]);
        let live_tbl = m.constant_global("live_tbl", tbl_init);
        let _dead_tbl = m.constant_global("dead_tbl", tbl_init);
        let lds = m.global("lds", arr_ty, 3);

        let b_entry = m.new_block();
        let b_then = m.new_block();
        let b_else = m.new_block();
        let b_join = m.new_block();
        let b_loop = m.new_block();
        let b_exit = m.new_block();

        let slot = m.i32(u32::from(SLOT_TABLES));
        let space = m.i32(ROOT_CBV_SPACE);
        let srv_cls = m.i8(0);
        let uav_cls = m.i8(1);
        let bind_srv = m.aggregate(bind_ty, &[slot, slot, space, srv_cls]);
        let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
        let c11 = m.i32(11);
        let c16 = m.i32(16);
        let op_bind = m.i32(217);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let op_store = m.i32(140);
        let op_bin = m.i32(40);
        let op_wave = m.i32(118);
        let b_false = m.bool(false);
        let props = m.aggregate(props_ty, &[c11, c0]);
        let h_raw = m.call(b_entry, f_bind, vec![op_bind, bind_srv, slot, b_false]);
        let h_srv = m.call(b_entry, f_ann, vec![op_ann, h_raw, props]);
        let h_uav_raw = m.call(b_entry, f_bind, vec![op_bind, bind_uav, c1, b_false]);
        let h_uav = m.call(b_entry, f_ann, vec![op_ann, h_uav_raw, props]);

        let undef = m.undef(i32t);
        let mask15 = m.i8(15);
        let four = m.i32(4);
        let mut pool: Vec<V> = vec![c0, c1, c2, c3];

        // Entry: fixed loads, ALU, branch facts (And / Cmp).
        for k in 0..8 {
            let off = m.i32(((next() % 4) as u32) * 4);
            let r = m.call(b_entry, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
            let v = m.extract(b_entry, r, (k % 4) as u32);
            pool.push(v);
        }
        let cmp_a = m.cmp(b_entry, pred::IULT, pool[4], pool[5]);
        let cmp_b = m.cmp(b_entry, pred::NE, pool[6], c0);
        let cond = m.bin(b_entry, Bin::And, cmp_a, cmp_b);
        m.terminate(b_entry, Term::CondBr(cond, b_then, b_else));

        // Both branches emit redundant ALU, opposite compares, selects, casts, GEPs, loads, waves.
        let mut branch_out = [c0; 2];
        for (bi, &blk) in [b_then, b_else].iter().enumerate() {
            let mut local = pool.clone();
            for _ in 0..24 {
                let a = local[next() as usize % local.len()];
                let b = local[next() as usize % local.len()];
                let v = match next() % 8 {
                    0 => m.bin(blk, Bin::Add, a, b),
                    1 => m.bin(blk, Bin::Xor, a, b),
                    2 => m.bin(blk, Bin::And, a, b),
                    3 => {
                        let f = m.cast(blk, Cast::Bitcast, a, f32t);
                        m.cast(blk, Cast::Bitcast, f, i32t)
                    }
                    4 => {
                        let c = m.cmp(blk, pred::IUGE, pool[4], pool[5]);
                        m.select(blk, c, a, b)
                    }
                    5 => {
                        let off = m.i32(((next() % 4) as u32) * 4);
                        let r = m.call(blk, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
                        m.extract(blk, r, 0)
                    }
                    6 => m.call(blk, f_bin, vec![op_bin, a, b]),
                    _ => {
                        let p = m.element(blk, live_tbl, c1);
                        m.load(blk, p)
                    }
                };
                local.push(v);
            }
            let last_v = *local.last().unwrap();
            let w1 = m.call(blk, f_wave, vec![op_wave, last_v]);
            let w2 = m.call(blk, f_wave, vec![op_wave, last_v]);
            let sum = m.bin(blk, Bin::Add, w1, w2);
            if bi == 0 && seed.is_multiple_of(2) {
                let p = m.element(blk, lds, c0);
                m.store(blk, p, sum);
            }
            branch_out[bi] = sum;
            m.terminate(blk, Term::Br(b_join));
        }

        // Duplicate phis in join block -> REUSE deduplicates them.
        let p1 = m.phi(b_join, i32t);
        let p2 = m.phi(b_join, i32t);
        m.set_phi(p1, vec![(branch_out[0], b_then), (branch_out[1], b_else)]);
        m.set_phi(p2, vec![(branch_out[1], b_else), (branch_out[0], b_then)]);
        let joined = m.bin(b_join, Bin::Add, p1, p2);
        // Constant branch on some seeds to exercise prune().
        if seed.is_multiple_of(3) {
            let always = m.bool(true);
            m.terminate(b_join, Term::CondBr(always, b_loop, b_exit));
        } else {
            m.terminate(b_join, Term::Br(b_loop));
        }

        // Loop with induction phi + invariant table read.
        let l_phi = m.phi(b_loop, i32t);
        let inv_r = m.call(b_loop, f_load, vec![op_load, h_srv, c0, undef, mask15, four]);
        let inv_v = m.extract(b_loop, inv_r, 0);
        let l_next = m.bin(b_loop, Bin::Add, l_phi, inv_v);
        let l_cmp = m.cmp(b_loop, pred::IULT, l_next, c16);
        m.set_phi(l_phi, vec![(joined, b_join), (l_next, b_loop)]);
        m.terminate(b_loop, Term::CondBr(l_cmp, b_loop, b_exit));

        let exit_phi = m.phi(b_exit, i32t);
        if seed.is_multiple_of(3) {
            m.set_phi(exit_phi, vec![(joined, b_join), (l_next, b_loop)]);
        } else {
            m.set_phi(exit_phi, vec![(l_next, b_loop)]);
        }
        m.call(
            b_exit,
            f_store,
            vec![op_store, h_uav, c0, undef, exit_phi, exit_phi, exit_phi, exit_phi, mask15, four],
        );
        m.terminate(b_exit, Term::Ret);
        m
    }

    #[test]
    fn optimise_usage_and_write_are_deterministic_across_random_modules() {
        for seed in 0..50u64 {
            let mut m1 = build_random_module(seed);
            let mut m2 = build_random_module(seed);
            m1.optimise(ALL);
            m2.optimise(ALL);
            assert_eq!(m1.usage(), m2.usage());
            m1.single_latches();
            m2.single_latches();
            let b1 = m1.write();
            let b2 = m2.write();
            assert_eq!(b1, b2, "non-deterministic output on seed {seed}");
            assert!(b1.starts_with(b"BC\xC0\xDE"));
            // Unused helper function & unused constant table must be dropped.
            assert!(!m1.funcs.iter().any(|f| f.name == "dx.op.unusedHelper"));
            assert!(!m1.globals.iter().any(|g| g.name == "dead_tbl"));
        }
    }

    /// The dominator tree `optimise` keeps across `merge` rounds (until `prune` makes a branch
    /// go one way) writes the module a tree made anew for every round writes.
    #[test]
    fn a_tree_kept_across_rounds_writes_what_a_fresh_tree_writes() {
        // (2026-12-10) The rounds as they were when this test was written: the passes ported
        // from vodka since have their own calls in `optimise`, which the loop below does not
        // repeat. The tree is kept across the same rounds either way.
        const ROUNDS: u32 = DEAD | FOLD | REUSE | FACTS | LOADS | FIXED | FIRST;
        for seed in 0..60u64 {
            let mut kept = build_random_module(seed);
            kept.optimise(ROUNDS);
            let mut fresh = build_random_module(seed);
            let effects = fresh.effects();
            let mut dead_clean = false;
            // (The rounds as `optimise` has them since upstream LarpCity #5460, taken
            // 2026-12-10: eight, with `factor_select_i1` before the merge and
            // `coalesce_raw_loads` after it. 2026-12-11: kept with `ROUNDS` when the vodka
            // ports met upstream #5460; both of upstream's passes are among its bits.)
            for _ in 0..8 {
                fresh.nonfinite_cache = None;
                let mut changed = fresh.factor_select_i1();
                changed |= fresh.merge(ROUNDS, &effects, &mut None);
                changed |= fresh.coalesce_raw_loads(&effects);
                changed |= fresh.retype_float_phis();
                let pruned = fresh.prune();
                changed |= pruned;
                if changed {
                    dead_clean = false;
                }
                let reached = if !dead_clean {
                    dead_clean = true;
                    Some(fresh.drop_dead_insts(&effects))
                } else {
                    None
                };
                let simplified = fresh.simplify_cfg(reached);
                if simplified {
                    dead_clean = false;
                }
                changed |= simplified;
                if !changed {
                    break;
                }
            }
            if !dead_clean {
                fresh.drop_dead_insts(&effects);
            }
            fresh.drop_unused_functions();
            fresh.drop_unused_tables();
            kept.single_latches();
            fresh.single_latches();
            assert_eq!(kept.write(), fresh.write(), "seed {seed}");
        }
    }

    #[test]
    #[ignore = "release microbenchmark"]
    fn benchmark_bitcode_opt_and_write() {
        use std::hint::black_box;
        use std::time::Instant;

        // 1) Print combined digest of 50 seeded modules (for cross-branch bit-exact checks).
        let mut digest = blake3::Hasher::new();
        for seed in 0..50u64 {
            let mut m = build_random_module(seed);
            m.optimise(ALL);
            let u = m.usage();
            m.single_latches();
            let bytes = m.write();
            digest.update(&[
                u8::from(u.wave_ops),
                u8::from(u.int64),
                u8::from(u.typed_uav_loads),
                u8::from(u.heap_views),
                u8::from(u.heap_samplers),
                u8::from(u.atomic64),
            ]);
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(&bytes);
        }
        println!("50-module blake3={}", digest.finalize().to_hex());

        // 2) Benchmark building + optimising + writing 2,000 complex modules.
        let t0 = Instant::now();
        let mut total_bytes = 0usize;
        for seed in 0..2_000u64 {
            let mut m = build_random_module(seed);
            m.optimise(ALL);
            let _ = black_box(m.usage());
            m.single_latches();
            total_bytes += black_box(m.write()).len();
        }
        let elapsed_mod = t0.elapsed();

        // 3) Benchmark large single-shader lowering + opt + write (200 shaders × 400 loop steps).
        let mut big_digest = blake3::Hasher::new();
        let t1 = Instant::now();
        let mut big_bytes = 0usize;
        for k in 0..200u32 {
            let mut s = crate::emit::shader::Shader::new(false);
            s.threads = Some([64, 1, 1]);
            let b = s.entry;
            let h_srv = s.root_srv_handle(0);
            let h_uav = s.root_uav_handle(1);
            let undef = s.m.undef(s.t.i32);
            let mask = s.m.i8(15);
            let four = s.m.i32(4);
            let mut acc = s.m.i32(k);
            for step in 0..400u32 {
                let off = s.m.i32((step % 32) * 4);
                let r = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, s.t.res_ret, 139, &[h_srv, off, undef, mask, four]);
                let v0 = s.m.extract(b, r, 0);
                let v1 = s.m.extract(b, r, 1);
                let m0 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
                let m1 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
                let sum = s.m.bin(b, Bin::Add, m0, m1);
                acc = s.m.bin(b, Bin::Xor, acc, sum);
            }
            let out_off = s.m.i32(0);
            s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &[h_uav, out_off, undef, acc, acc, acc, acc, mask, four]);
            s.m.terminate(b, Term::Ret);
            let dxil = black_box(s.finish());
            if k < 4 {
                big_digest.update(&dxil);
            }
            big_bytes += dxil.len();
        }
        let elapsed_big = t1.elapsed();
        println!("large-shader blake3={}", big_digest.finalize().to_hex());

        println!(
            "2000 complex modules (build+opt+usage+write): {:.2}ms ({total_bytes} bytes)",
            elapsed_mod.as_secs_f64() * 1e3
        );
        println!(
            "200 large shaders (Shader::op+opt+write+md5): {:.2}ms ({big_bytes} bytes)",
            elapsed_big.as_secs_f64() * 1e3
        );
    }

    struct Kit {
        m: Module,
        b: usize,
        reads: V,
        writes: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            reads,
            writes,
        }
    }

    struct Diamond {
        k: Kit,
        x: V,
        y: V,
        then: usize,
        other: usize,
    }

    fn diamond() -> Diamond {
        let mut k = kit();
        let (one, two) = (k.m.i32(1), k.m.i32(2));
        let x = k.m.call(k.b, k.reads, vec![one, one]);
        let y = k.m.call(k.b, k.reads, vec![two, two]);
        let c = k.m.cmp(k.b, pred::IULT, x, y);
        let (then, other, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::CondBr(c, then, other));
        k.m.terminate(then, Term::Br(join));
        k.m.terminate(other, Term::Br(join));
        k.m.terminate(join, Term::Ret);
        Diamond {
            k,
            x,
            y,
            then,
            other,
        }
    }

    fn stores(m: &Module, b: usize) -> Vec<Vec<V>> {
        m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match &m.insts[i as usize].op {
                Op::Call(g, args) if m.funcs[*g as usize].name.contains("Store") => {
                    Some(args.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn simplify_cfg_coalesces_chains_dead_diamonds_and_unlocks_cross_block_loads() {
        // 1. Chain `entry -> b1 -> b2` with chained single-pred phis and duplicate
        //    shared loads after an LDS store: coalescing into `entry` unlocks
        //    within-block `LOADS` reuse across the former block boundary.
        let mut k = kit();
        let i32t = k.m.int(32);
        let arr = k.m.array(4, i32t);
        let lds = k.m.global("lds", arr, 3);
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let (b1, b2) = (k.m.new_block(), k.m.new_block());

        let ptr0 = k.m.element(k.b, lds, k0);
        let ld0 = k.m.load(k.b, ptr0);
        k.m.store(k.b, ptr0, ld0);
        k.m.terminate(k.b, Term::Br(b1));

        let p1 = k.m.phi(b1, i32t);
        k.m.set_phi(p1, vec![(ld0, k.b)]);
        let ld1 = k.m.load(b1, ptr0);
        k.m.terminate(b1, Term::Br(b2));

        let p2 = k.m.phi(b2, i32t);
        k.m.set_phi(p2, vec![(p1, b1)]);
        let ld2 = k.m.load(b2, ptr0);
        let sum = k.m.bin(b2, Bin::Add, p2, ld1);
        let sum2 = k.m.bin(b2, Bin::Add, sum, ld2);
        k.m.call(b2, k.writes, vec![sum2, k1]);
        k.m.terminate(b2, Term::Ret);

        k.m.optimise(FOLD | REUSE | LOADS | DEAD);
        let reached = k.m.reached();
        assert_eq!(reached.iter().filter(|&&r| r).count(), 1);
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
        let load_count = k.m.blocks[k.b]
            .body
            .iter()
            .filter(|&&id| matches!(k.m.insts[id as usize].op, Op::Load(_)))
            .count();
        assert_eq!(load_count, 2, "cross-block duplicate LDS load after store must reuse");
        k.m.write();

        // 2. Empty dead diamond collapses completely into a single straight-line block.
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let c = m.cmp(b, pred::IULT, x, y);
        let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(c, then, other));
        let _dead_then = m.bin(then, Bin::Add, x, y);
        let _dead_other = m.bin(other, Bin::Xor, x, y);
        m.terminate(then, Term::Br(join));
        m.terminate(other, Term::Br(join));
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(x, then), (x, other)]);
        m.call(join, writes, vec![p, y]);
        m.terminate(join, Term::Ret);
        m.optimise(ALL);
        assert_eq!(m.reached().iter().filter(|&&r| r).count(), 1);
        assert!(matches!(m.blocks[b].term, Some(Term::Ret)));
        assert_eq!(stores(&m, b), [[x, y]]);
        m.write();

        // 3. Negative controls: live loop header and degenerate dead phi cycle.
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
        let (head, pre, dead_cyc, exit) =
            (k.m.new_block(), k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::Br(head));
        let iv = k.m.phi(head, i32t);
        let next = k.m.bin(head, Bin::Add, iv, k1);
        let more = k.m.cmp(head, pred::IULT, next, k4);
        k.m.terminate(head, Term::CondBr(more, head, pre));
        k.m.set_phi(iv, vec![(k0, k.b), (next, head)]);
        k.m.call(pre, k.writes, vec![next, k0]);
        k.m.terminate(pre, Term::Br(dead_cyc));
        let ca = k.m.phi(dead_cyc, i32t);
        let cb = k.m.phi(dead_cyc, i32t);
        k.m.set_phi(ca, vec![(cb, pre)]);
        k.m.set_phi(cb, vec![(ca, pre)]);
        k.m.call(dead_cyc, k.writes, vec![next, k1]);
        k.m.terminate(dead_cyc, Term::Br(exit));
        k.m.terminate(exit, Term::Ret);
        // Without DEAD first, dead phi cycle prevents merging `dead_cyc` into `pre`.
        k.m.optimise(FOLD);
        assert!(matches!(k.m.blocks[pre].term, Some(Term::Br(t)) if t == dead_cyc));
        assert!(!k.m.blocks[dead_cyc].phis.is_empty());
        k.m.write();
        // With FULL passes, `drop_dead_insts` clears the dead cycle and coalesces cleanly.
        k.m.optimise(ALL);
        assert!(matches!(k.m.blocks[pre].term, Some(Term::Ret)));
        assert_eq!(stores(&k.m, pre), [[next, k0], [next, k1]]);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_resolves_descending_block_phi_chain() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (one, two) = (k.m.i32(1), k.m.i32(2));
        let x_val = k.m.call(k.b, k.reads, vec![one, one]);
        let y_val = k.m.call(k.b, k.reads, vec![two, two]);
        let cond = k.m.cmp(k.b, pred::IULT, x_val, y_val);
        // Blocks in non-topological index order: chain `x(3) -> a(1) -> b(2)`.
        let a = k.m.new_block(); // 1
        let b = k.m.new_block(); // 2
        let x = k.m.new_block(); // 3
        let alt = k.m.new_block(); // 4
        k.m.terminate(k.b, Term::CondBr(cond, x, alt));
        k.m.call(alt, k.writes, vec![y_val, one]);
        k.m.terminate(alt, Term::Ret);

        // Allocate `p_b` before `p_a` so `p_b < p_a` in `insts`.
        let p_b = k.m.phi(b, i32t);
        let p_a = k.m.phi(a, i32t);
        k.m.set_phi(p_a, vec![(x_val, x)]);
        k.m.set_phi(p_b, vec![(p_a, a)]);

        k.m.terminate(x, Term::Br(a));
        k.m.terminate(a, Term::Br(b));
        k.m.call(b, k.writes, vec![p_b, two]);
        k.m.terminate(b, Term::Ret);

        k.m.optimise(FOLD | DEAD);
        let reached = k.m.reached();
        assert!(!reached[a] && !reached[b], "a and b must coalesce into x");
        assert!(reached[x]);
        assert!(matches!(k.m.blocks[x].term, Some(Term::Ret)));
        assert_eq!(stores(&k.m, x), [[x_val, two]]);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_prune_then_coalesce_resolves_phi_via_repl() {
        // Exercises `prune()` -> `simplify_cfg` coalesce `repl` rewriting in one round.
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
        let v1 = k.m.call(k.b, k.reads, vec![k0, k0]);
        let v2 = k.m.call(k.b, k.reads, vec![k1, k1]);
        let true_k = k.m.bool(true);
        // Descending block indices: exit(3) -> alt(2) -> join `j`(1), dead `o`(4).
        let j = k.m.new_block(); // 1
        let alt = k.m.new_block(); // 2
        let exit = k.m.new_block(); // 3
        let o = k.m.new_block(); // 4
        k.m.terminate(k.b, Term::CondBr(true_k, j, o));
        k.m.terminate(o, Term::Br(j));

        let phi = k.m.phi(j, i32t);
        k.m.set_phi(phi, vec![(v1, k.b), (v2, o)]);
        let cond_in = k.m.call(k.b, k.reads, vec![k2, k2]);
        let c = k.m.cmp(j, pred::IULT, phi, cond_in);
        k.m.terminate(j, Term::CondBr(c, exit, alt));

        k.m.call(alt, k.writes, vec![phi, k2]);
        k.m.terminate(alt, Term::Br(exit));
        let succ_phi = k.m.phi(exit, i32t);
        k.m.set_phi(succ_phi, vec![(phi, j), (k0, alt)]);
        k.m.call(exit, k.writes, vec![succ_phi, k1]);
        k.m.terminate(exit, Term::Ret);

        // Run `prune` + `simplify_cfg` directly (no `merge` beforehand) so `repl` fires.
        assert!(k.m.prune());
        assert!(k.m.simplify_cfg(None));
        let reached = k.m.reached();
        assert!(!reached[j] && !reached[o], "j must coalesce into entry after prune");
        let Some(Term::CondBr(term_c, _, _)) = k.m.blocks[k.b].term else {
            panic!("expected CondBr in entry");
        };
        let &Op::Cmp(_, ca, _) = &k.m.insts[match term_c {
            V::Inst(id) => id as usize,
            _ => panic!("expected cmp inst as condition"),
        }]
        .op
        else {
            panic!("expected cmp op");
        };
        assert_eq!(ca, v1, "cmp operand must resolve through repl to v1");
        assert_eq!(stores(&k.m, alt), [[v1, k2]], "store operand must resolve to v1");
        let Op::Phi(inc) = &k.m.insts[match succ_phi {
            V::Inst(id) => id as usize,
            _ => panic!("expected phi inst"),
        }]
        .op
        else {
            panic!("expected phi");
        };
        assert_eq!(inc, &[(v1, k.b), (k0, alt)], "successor phi must rewrite operand and block");
        k.m.write();
    }

    #[test]
    fn simplify_cfg_condbr_same_target_agreeing_phis_folds() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::IULT, x, y);
        let b = k.m.new_block();
        let z = k.m.new_block();
        let t = k.m.new_block();
        let br_c = k.m.cmp(b, pred::IULT, y, k2);
        k.m.terminate(k.b, Term::CondBr(cond, b, z));
        k.m.terminate(b, Term::CondBr(br_c, t, t));
        k.m.terminate(z, Term::Br(t));
        let p = k.m.phi(t, i32t);
        k.m.set_phi(p, vec![(x, b), (x, b), (y, z)]);
        k.m.call(t, k.writes, vec![p, k0]);
        k.m.terminate(t, Term::Ret);

        assert!(k.m.simplify_cfg(None));
        assert!(matches!(k.m.blocks[b].term, Some(Term::Br(dst)) if dst == t));
        let Op::Phi(inc) = &k.m.insts[match p {
            V::Inst(id) => id as usize,
            _ => panic!("expected phi"),
        }]
        .op
        else {
            panic!("expected phi op");
        };
        // `z` is a single-predecessor empty trampoline to `t` and threads to `k.b -> t`.
        assert_eq!(inc, &[(x, b), (y, k.b)]);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_condbr_same_target_disagreeing_phis_kept() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::IULT, x, y);
        let b = k.m.new_block();
        let t = k.m.new_block();
        k.m.terminate(k.b, Term::Br(b));
        k.m.terminate(b, Term::CondBr(cond, t, t));
        let p = k.m.phi(t, i32t);
        k.m.set_phi(p, vec![(x, b), (y, b)]);
        k.m.call(t, k.writes, vec![p, k0]);
        k.m.terminate(t, Term::Ret);

        k.m.optimise(ALL);
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, c)) if a == t && c == t));
        let Op::Phi(inc) = &k.m.insts[match p {
            V::Inst(id) => id as usize,
            _ => panic!("expected phi"),
        }]
        .op
        else {
            panic!("expected phi op");
        };
        assert_eq!(inc.len(), 2);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_condbr_self_loop_same_target() {
        let mut k = kit();
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cond = k.m.cmp(k.b, pred::IULT, x, k1);
        let b = k.m.new_block();
        k.m.terminate(k.b, Term::Br(b));
        k.m.call(b, k.writes, vec![x, k0]);
        k.m.terminate(b, Term::CondBr(cond, b, b));

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(reached[k.b] && reached[b], "loop entry k.b and self-loop b remain distinct");
        assert!(matches!(k.m.blocks[b].term, Some(Term::Br(dst)) if dst == b));
        k.m.write();
    }

    #[test]
    fn simplify_cfg_thread_into_existing_pred_target_phi_free() {
        let mut k = kit();
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::IULT, x, y);
        let e = k.m.new_block();
        let t = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, e, t));
        k.m.terminate(e, Term::Br(t));
        k.m.call(t, k.writes, vec![x, k1]);
        k.m.terminate(t, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(!reached[e] && !reached[t]);
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
        assert_eq!(stores(&k.m, k.b), [[x, k1]]);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_no_thread_into_phi_target() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let v1 = k.m.call(k.b, k.reads, vec![k0, k0]);
        let v2 = k.m.call(k.b, k.reads, vec![k1, k1]);
        let cond = k.m.cmp(k.b, pred::IULT, v1, v2);
        let e = k.m.new_block();
        let t = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, e, t));
        k.m.terminate(e, Term::Br(t));
        let p = k.m.phi(t, i32t);
        k.m.set_phi(p, vec![(v1, e), (v2, k.b)]);
        k.m.call(t, k.writes, vec![p, k0]);
        k.m.terminate(t, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(reached[e] && reached[t], "empty edge block e must stay for t's phi");
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, b)) if a == e && b == t));
        let Op::Phi(inc) = &k.m.insts[match p {
            V::Inst(id) => id as usize,
            _ => panic!("expected phi"),
        }]
        .op
        else {
            panic!("expected phi op");
        };
        assert_eq!(inc, &[(v1, e), (v2, k.b)]);
        k.m.write();
    }

    #[test]
    fn simplify_cfg_trampoline_cycle_terminates() {
        let mut k = kit();
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cond = k.m.cmp(k.b, pred::IULT, x, k1);
        let e1 = k.m.new_block();
        let e2 = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, e1, exit));
        k.m.terminate(e1, Term::Br(e2));
        k.m.terminate(e2, Term::Br(e1));
        k.m.call(exit, k.writes, vec![x, k0]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        let live_empty: Vec<usize> = [e1, e2].into_iter().filter(|&b| reached[b]).collect();
        assert_eq!(live_empty.len(), 1, "cycle collapses to a single self-loop block");
        let rep = live_empty[0];
        assert!(matches!(k.m.blocks[rep].term, Some(Term::Br(dst)) if dst == rep));
        k.m.write();
    }

    #[test]
    fn simplify_cfg_trampoline_chain_descending_indices() {
        let mut k = kit();
        let (k0, k1, k2, k3, k4, k5) = (
            k.m.i32(0),
            k.m.i32(1),
            k.m.i32(2),
            k.m.i32(3),
            k.m.i32(4),
            k.m.i32(5),
        );
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let c0 = k.m.cmp(k.b, pred::IULT, x, k1);
        let c1 = k.m.cmp(k.b, pred::IULT, x, k2);
        let c2 = k.m.cmp(k.b, pred::IULT, x, k3);
        let c3 = k.m.cmp(k.b, pred::IULT, x, k4);
        let c4 = k.m.cmp(k.b, pred::IULT, x, k5);
        let e1 = k.m.new_block();
        let e2 = k.m.new_block();
        let e3 = k.m.new_block();
        let t = k.m.new_block();
        let p0 = k.m.new_block();
        let p1 = k.m.new_block();
        let p2 = k.m.new_block();
        let p3 = k.m.new_block();
        let p4 = k.m.new_block();
        // Every node in `e3 -> e2 -> e1 -> t` has `pred_count >= 2` (e3: 3, e2: 2, e1: 2, t: 2),
        // blocking Step 2 coalescing so Step 3 threads `p4`, folds `p0`/`p2`, and reaps `e3 -> e2 -> e1`.
        k.m.terminate(k.b, Term::CondBr(c0, p0, p1));
        k.m.call(p0, k.writes, vec![x, k0]);
        k.m.terminate(p0, Term::CondBr(c1, e3, e2));
        k.m.call(p1, k.writes, vec![x, k1]);
        k.m.terminate(p1, Term::CondBr(c2, p2, p3));
        k.m.call(p2, k.writes, vec![x, k2]);
        k.m.terminate(p2, Term::CondBr(c3, e3, e1));
        k.m.call(p3, k.writes, vec![x, k3]);
        k.m.terminate(p3, Term::CondBr(c4, p4, t));
        k.m.call(p4, k.writes, vec![x, k4]);
        k.m.terminate(p4, Term::Br(e3));
        k.m.terminate(e3, Term::Br(e2));
        k.m.terminate(e2, Term::Br(e1));
        k.m.terminate(e1, Term::Br(t));
        k.m.call(t, k.writes, vec![x, k0]);
        k.m.terminate(t, Term::Ret);

        assert!(k.m.simplify_cfg(None));
        let reached = k.m.reached();
        assert!(!reached[e3] && !reached[e2] && !reached[e1] && reached[t]);
        assert!(matches!(k.m.blocks[p0].term, Some(Term::Br(dst)) if dst == t));
        assert!(matches!(k.m.blocks[p2].term, Some(Term::Br(dst)) if dst == t));
        assert!(matches!(k.m.blocks[p4].term, Some(Term::Br(dst)) if dst == t));
        k.m.write();
    }

    #[test]
    fn simplify_cfg_coalesces_latch_into_header_self_loop() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
        let h = k.m.new_block();
        let l = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::Br(h));
        let iv = k.m.phi(h, i32t);
        k.m.terminate(h, Term::Br(l));
        let next = k.m.bin(l, Bin::Add, iv, k1);
        let c = k.m.cmp(l, pred::IULT, next, k4);
        k.m.terminate(l, Term::CondBr(c, h, exit));
        k.m.set_phi(iv, vec![(k0, k.b), (next, l)]);
        k.m.call(exit, k.writes, vec![next, k0]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(reached[h] && !reached[l], "latch l must coalesce into h");
        let Op::Phi(inc) = &k.m.insts[match iv {
            V::Inst(id) => id as usize,
            _ => panic!("expected phi"),
        }]
        .op
        else {
            panic!("expected phi op");
        };
        assert_eq!(inc, &[(k0, k.b), (next, h)]);
        k.m.single_latches();
        k.m.write();
    }

    #[test]
    fn simplify_cfg_ignores_unreachable_preds_fold_only_and_dead() {
        for passes in [FOLD, ALL] {
            let mut k = kit();
            let i32t = k.m.int(32);
            let (k0, k1) = (k.m.i32(0), k.m.i32(1));
            let x = k.m.call(k.b, k.reads, vec![k0, k0]);
            let c = k.m.cmp(k.b, pred::IULT, x, k1);
            let b = k.m.new_block();
            let u1 = k.m.new_block();
            let u2 = k.m.new_block();
            k.m.terminate(k.b, Term::Br(b));
            let p = k.m.phi(b, i32t);
            k.m.set_phi(p, vec![(x, k.b)]);
            k.m.call(b, k.writes, vec![p, k0]);
            k.m.terminate(b, Term::Ret);
            // Unreachable cycle referencing `p` and branching into `b`.
            let bt = k.m.bool(true);
            let uc = k.m.bin(u1, Bin::Xor, c, bt);
            let _ = k.m.bin(u1, Bin::Add, p, k1);
            k.m.terminate(u1, Term::CondBr(uc, u2, b));
            k.m.terminate(u2, Term::Br(u1));

            k.m.optimise(passes);
            k.m.write();
        }
    }

    #[test]
    fn simplify_cfg_preserves_dedicated_loop_exit() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
        let init_v = k.m.call(k.b, k.reads, vec![k0, k0]);
        let init_c = k.m.cmp(k.b, pred::IULT, init_v, k4);
        let h = k.m.new_block();
        let exit_edge = k.m.new_block();
        let other_arm = k.m.new_block();
        let multi_exit = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(init_c, h, other_arm));
        let iv = k.m.phi(h, i32t);
        let next = k.m.bin(h, Bin::Add, iv, k1);
        let cont = k.m.cmp(h, pred::IULT, next, k4);
        k.m.terminate(h, Term::CondBr(cont, h, exit_edge));
        k.m.set_phi(iv, vec![(k0, k.b), (next, h)]);
        k.m.terminate(exit_edge, Term::Br(multi_exit));
        k.m.call(other_arm, k.writes, vec![init_v, k1]);
        k.m.terminate(other_arm, Term::Br(multi_exit));
        k.m.call(multi_exit, k.writes, vec![init_v, k0]);
        k.m.terminate(multi_exit, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(reached[exit_edge], "dedicated loop exit edge must be preserved");
        assert!(matches!(k.m.blocks[h].term, Some(Term::CondBr(_, back, ex)) if back == h && ex == exit_edge));
        k.m.write();
    }

    #[test]
    fn simplify_cfg_no_shared_latch_created() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
        let h_out = k.m.new_block();
        let h_in = k.m.new_block();
        let l_out = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::Br(h_out));

        let iv_out = k.m.phi(h_out, i32t);
        let next_out = k.m.bin(h_out, Bin::Add, iv_out, k1);
        let cond_out = k.m.cmp(h_out, pred::IULT, next_out, k4);
        k.m.terminate(h_out, Term::CondBr(cond_out, h_in, exit));
        k.m.set_phi(iv_out, vec![(k0, k.b), (next_out, l_out)]);

        let iv_in = k.m.phi(h_in, i32t);
        let next_in = k.m.bin(h_in, Bin::Add, iv_in, k1);
        let cond_in = k.m.cmp(h_in, pred::IULT, next_in, k4);
        k.m.call(h_in, k.writes, vec![iv_in, iv_out]);
        k.m.terminate(h_in, Term::CondBr(cond_in, h_in, l_out));
        k.m.set_phi(iv_in, vec![(k0, h_out), (next_in, h_in)]);

        k.m.terminate(l_out, Term::Br(h_out));
        k.m.call(exit, k.writes, vec![next_out, k0]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(ALL);
        k.m.single_latches();
        let reached = k.m.reached();
        // Ensure no single block branches back to both h_out and h_in.
        for (b, blk) in k.m.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            if let Some(Term::CondBr(_, t, f)) = blk.term {
                assert!(
                    !((t == h_in && f == h_out) || (t == h_out && f == h_in)),
                    "block {b} must not share a latch for both loops"
                );
            }
        }
        k.m.write();
    }

    #[test]
    fn optimise_final_dce_runs_after_last_cfg_change() {
        let mut k = kit();
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let dead_arg = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cmp = k.m.cmp(k.b, pred::IULT, dead_arg, k1);
        let e1 = k.m.new_block();
        let e2 = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cmp, e1, e2));
        k.m.terminate(e1, Term::Br(exit));
        k.m.terminate(e2, Term::Br(exit));
        k.m.call(exit, k.writes, vec![k0, k1]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(ALL);
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
        assert_eq!(stores(&k.m, k.b), [[k0, k1]]);
        assert!(
            !k.m.funcs.iter().any(|f| f.name == "dx.op.bufferLoad.i32"),
            "now-unused ReadOnly declaration must be dropped after final DCE"
        );
        k.m.write();
    }

    #[test]
    fn optimise_single_pass_flags_do_not_panic() {
        for flag in [DEAD, FOLD, FIRST, 0] {
            let mut m = build_random_module(7);
            m.optimise(flag);
            m.write();
        }
    }

    #[test]
    fn optimise_is_idempotent_with_cfg_simplification() {
        // (2026-12-10) Every pass but [`NARROW`]: a wide raw load cut down to the components
        // that are read leaves room for the next run's joining of raw loads ([`WIDE`],
        // [`RAW_READS`]) to take one more in, so with it a second run may go on where the
        // first stopped. Vodka, whose order of passes this is, runs them once as well. With
        // it, a second run never leaves more instructions than the first did.
        for seed in 0..30u64 {
            let mut m = build_random_module(seed);
            m.optimise(ALL & !NARROW);
            let b1 = m.write();
            m.optimise(ALL & !NARROW);
            let b2 = m.write();
            assert_eq!(b1, b2, "optimise(ALL & !NARROW) not idempotent on seed {seed}");
            let count = |m: &Module| m.blocks.iter().map(|b| b.body.len() + b.phis.len()).sum::<usize>();
            let mut m = build_random_module(seed);
            m.optimise(ALL);
            let once = count(&m);
            m.optimise(ALL);
            m.write();
            assert!(count(&m) <= once, "a second optimise(ALL) grew seed {seed}");
        }
    }

    #[test]
    fn loads_lanes_reuse_after_coalesce_but_not_across_join() {
        let build_wave_kit = || {
            let mut k = kit();
            let i1 = k.m.int(1);
            let i32t = k.m.int(32);
            let wty = k.m.func_ty(i1, vec![i32t, i1]);
            k.m.ptr(wty);
            let wave = k.m.function("waveAnyTrue.i1", wty, Some(Attr::ReadOnly), false);
            (k, wave)
        };
        let wave_calls = |m: &Module| -> usize {
            let reached = m.reached();
            m.blocks
                .iter()
                .enumerate()
                .filter(|&(b, _)| reached[b])
                .flat_map(|(_, blk)| blk.body.iter())
                .filter(|&&i| matches!(&m.insts[i as usize].op, Op::Call(f, _) if m.funcs[*f as usize].name == "waveAnyTrue.i1"))
                .count()
        };

        // 1. Coalesced `b -> b1` allows identical wave ops to merge within the combined block.
        let (mut k, wave) = build_wave_kit();
        let (k0, k1, op101) = (k.m.i32(0), k.m.i32(1), k.m.i32(101));
        let cond_src = k.m.call(k.b, k.reads, vec![k0, k0]);
        let bcond = k.m.cmp(k.b, pred::IULT, cond_src, k1);
        let w1 = k.m.call(k.b, wave, vec![op101, bcond]);
        let b1 = k.m.new_block();
        k.m.terminate(k.b, Term::Br(b1));
        let w2 = k.m.call(b1, wave, vec![op101, bcond]);
        let s1 = k.m.select(b1, w1, k1, k0);
        let s2 = k.m.select(b1, w2, k1, k0);
        let sum = k.m.bin(b1, Bin::Add, s1, s2);
        k.m.call(b1, k.writes, vec![sum, k0]);
        k.m.terminate(b1, Term::Ret);
        k.m.optimise(ALL);
        assert_eq!(wave_calls(&k.m), 1, "wave ops must reuse once b -> b1 coalesces");
        k.m.write();

        // 2. Across a non-empty diamond join, `join` cannot reuse `b`'s wave op.
        let (mut k, wave) = build_wave_kit();
        let (k0, k1, k2, op101) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(101));
        let cond_src = k.m.call(k.b, k.reads, vec![k0, k0]);
        let bcond = k.m.cmp(k.b, pred::IULT, cond_src, k1);
        let w_pre = k.m.call(k.b, wave, vec![op101, bcond]);
        let (bt, bf, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::CondBr(bcond, bt, bf));
        k.m.call(bt, k.writes, vec![k1, k0]);
        k.m.terminate(bt, Term::Br(join));
        k.m.call(bf, k.writes, vec![k2, k0]);
        k.m.terminate(bf, Term::Br(join));
        let w_join = k.m.call(join, wave, vec![op101, bcond]);
        let s_pre = k.m.select(join, w_pre, k1, k0);
        let s_join = k.m.select(join, w_join, k1, k0);
        let sum = k.m.bin(join, Bin::Add, s_pre, s_join);
        k.m.call(join, k.writes, vec![sum, k1]);
        k.m.terminate(join, Term::Ret);
        k.m.optimise(ALL);
        assert_eq!(wave_calls(&k.m), 2, "wave op in join must not reuse pre-branch wave op");
        k.m.write();
    }

    #[test]
    fn retype_float_phis_eliminates_loop_bitcasts_preserves_bits_and_validates() {
        // 1. Unit IR: i32 PHI carrying Bitcast(f32 -> i32), -0.0, denormal, and qNaN retypes to f32.
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1, k_nzero, k_denorm, k_nan) = (
            k.m.i32(0),
            k.m.i32(1),
            k.m.i32(0x8000_0000),
            k.m.i32(0x0000_0001),
            k.m.i32(0x7fc0_0001),
        );
        let init_bits = k.m.call(k.b, k.reads, vec![k0, k0]);
        let pick_nan = k.m.cmp(k.b, pred::EQ, init_bits, k0);
        let pick_denorm = k.m.cmp(k.b, pred::EQ, init_bits, k1);
        let br_nan = k.m.new_block();
        let br_other = k.m.new_block();
        let br_denorm = k.m.new_block();
        let br_nzero = k.m.new_block();
        let head = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(pick_nan, br_nan, br_other));
        k.m.terminate(br_other, Term::CondBr(pick_denorm, br_denorm, br_nzero));
        k.m.terminate(br_nan, Term::Br(head));
        k.m.terminate(br_denorm, Term::Br(head));
        k.m.terminate(br_nzero, Term::Br(head));

        let idx = k.m.phi(head, i32t);
        let f_phi = k.m.phi(head, i32t);
        let f_val = k.m.cast(head, Cast::Bitcast, f_phi, f32t);
        let one_f = k.m.f32(1.0f32.to_bits());
        let f_next = k.m.bin(head, Bin::Add, f_val, one_f);
        let f_next_i = k.m.cast(head, Cast::Bitcast, f_next, i32t);
        let next_idx = k.m.bin(head, Bin::Add, idx, k1);
        let more = k.m.cmp(head, pred::IULT, next_idx, k1);
        k.m.terminate(head, Term::CondBr(more, head, exit));
        k.m.set_phi(
            idx,
            vec![(k0, br_nan), (k0, br_denorm), (k0, br_nzero), (next_idx, head)],
        );
        k.m.set_phi(
            f_phi,
            vec![
                (k_nan, br_nan),
                (k_denorm, br_denorm),
                (k_nzero, br_nzero),
                (f_next_i, head),
            ],
        );

        let f_exit = k.m.cast(exit, Cast::Bitcast, f_phi, f32t);
        let f_exit_scaled = k.m.bin(exit, Bin::Add, f_exit, one_f);
        let f_exit_int = k.m.cast(exit, Cast::FpToSi, f_exit_scaled, i32t);
        let out_mix = k.m.bin(exit, Bin::Add, f_exit_int, idx);
        k.m.call(exit, k.writes, vec![k0, out_mix]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(FOLD | DEAD);
        let V::Inst(idx_id) = idx else { unreachable!() };
        let V::Inst(f_phi_id) = f_phi else { unreachable!() };
        assert_eq!(k.m.insts[idx_id as usize].ty, i32t, "integer induction phi stays i32");
        assert_eq!(k.m.insts[f_phi_id as usize].ty, f32t, "float loop phi must retype to f32");
        let Op::Phi(inc) = &k.m.insts[f_phi_id as usize].op else {
            panic!()
        };
        let has_bits = |bits: u32| {
            inc.iter().any(|&(v, _)| match v {
                V::Const(c) => matches!(k.m.consts[c as usize].1, Const::Float(b) if b == bits),
                _ => false,
            })
        };
        assert!(has_bits(0x7fc0_0001), "qNaN payload bit pattern must be preserved");
        assert!(has_bits(0x0000_0001), "denormal bit pattern must be preserved");
        assert!(has_bits(0x8000_0000), "-0.0 bit pattern must be preserved");
        assert!(inc.iter().any(|&(v, _)| v == f_next), "backedge must take f_next directly");

        // 2. Real Shader container validated by dxil.dll.
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([1, 1, 1]);
        s.user_data = 1;
        let ud = s.user_data_handle();
        let (e, si32, sf32) = (s.entry, s.t.i32, s.t.f32);
        let cbuf_ret = s.m.named_struct("dx.types.CBufRet.f32", vec![sf32; 4]);
        let (sk0, sk1, sk4) = (s.m.i32(0), s.m.i32(1), s.m.i32(4));
        let seed_cb = s.op(e, "cbufferLoadLegacy.f32", Attr::ReadOnly, cbuf_ret, 59, &[ud, sk0]);
        let seed_f = s.m.extract(e, seed_cb, 0);
        let seed_f_i = s.m.cast(e, Cast::Bitcast, seed_f, si32);
        let head_b = s.m.new_block();
        let exit_b = s.m.new_block();
        s.m.terminate(e, Term::Br(head_b));
        let i_phi = s.m.phi(head_b, si32);
        let acc_i_phi = s.m.phi(head_b, si32);
        let acc_f = s.m.cast(head_b, Cast::Bitcast, acc_i_phi, sf32);
        let half_f = s.m.f32(0.5f32.to_bits());
        let acc_next_f = s.m.bin(head_b, Bin::Add, acc_f, half_f);
        let acc_next_i = s.m.cast(head_b, Cast::Bitcast, acc_next_f, si32);
        let i_next = s.m.bin(head_b, Bin::Add, i_phi, sk1);
        let cont = s.m.cmp(head_b, pred::IULT, i_next, sk4);
        s.m.terminate(head_b, Term::CondBr(cont, head_b, exit_b));
        s.m.set_phi(i_phi, vec![(sk0, e), (i_next, head_b)]);
        s.m.set_phi(acc_i_phi, vec![(seed_f_i, e), (acc_next_i, head_b)]);
        let final_f = s.m.cast(exit_b, Cast::Bitcast, acc_i_phi, sf32);
        let uav = s.heap_handle(exit_b, sk0, false, false, (11 | 0x1000, 0));
        let undef_f = s.m.undef(sf32);
        let undef = s.m.undef(si32);
        let mask1 = k_mask(&mut s.m);
        s.op(
            exit_b,
            "rawBufferStore.f32",
            Attr::NoUnwind,
            s.t.void,
            140,
            &[uav, sk0, undef, final_f, undef_f, undef_f, undef_f, mask1, sk4],
        );
        s.m.terminate(exit_b, Term::Ret);

        let V::Inst(acc_phi_id) = acc_i_phi else { unreachable!() };
        s.m.optimise(ALL);
        assert_eq!(s.m.insts[acc_phi_id as usize].ty, sf32);
        let mut dxil = s.finish();
        #[cfg(windows)]
        if let Some(path) = crate::emit::validator::Validator::default_path() {
            let mut v = crate::emit::validator::Validator::load(Some(&path))
                .expect("Windows SDK dxil.dll validator should load");
            v.validate(&mut dxil).unwrap();
        }
    }

    fn k_mask(m: &mut Module) -> V {
        m.i8(1)
    }

    #[test]
    fn retype_float_phis_rejects_signaling_nan_bits() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1, k_snan, k_inf) = (
            k.m.i32(0),
            k.m.i32(1),
            k.m.i32(0x7f80_0001),
            k.m.i32(0x7f80_0000),
        );
        let sel_in = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cond = k.m.cmp(k.b, pred::EQ, sel_in, k0);
        let (br_a, br_b, head, exit) = (
            k.m.new_block(),
            k.m.new_block(),
            k.m.new_block(),
            k.m.new_block(),
        );
        k.m.terminate(k.b, Term::CondBr(cond, br_a, br_b));
        k.m.terminate(br_a, Term::Br(head));
        k.m.terminate(br_b, Term::Br(head));

        let idx = k.m.phi(head, i32t);
        let snan_phi = k.m.phi(head, i32t);
        let inf_phi = k.m.phi(head, i32t);
        let one_f = k.m.f32(1.0f32.to_bits());
        let snan_f = k.m.cast(head, Cast::Bitcast, snan_phi, f32t);
        let snan_next = k.m.bin(head, Bin::Add, snan_f, one_f);
        let snan_next_i = k.m.cast(head, Cast::Bitcast, snan_next, i32t);
        let inf_f = k.m.cast(head, Cast::Bitcast, inf_phi, f32t);
        let inf_next = k.m.bin(head, Bin::Add, inf_f, one_f);
        let inf_next_i = k.m.cast(head, Cast::Bitcast, inf_next, i32t);
        let next_idx = k.m.bin(head, Bin::Add, idx, k1);
        let more = k.m.cmp(head, pred::IULT, next_idx, k1);
        k.m.terminate(head, Term::CondBr(more, head, exit));
        k.m.set_phi(idx, vec![(k0, br_a), (k0, br_b), (next_idx, head)]);
        k.m.set_phi(
            snan_phi,
            vec![(k_snan, br_a), (k_inf, br_b), (snan_next_i, head)],
        );
        k.m.set_phi(
            inf_phi,
            vec![(k_inf, br_a), (k_inf, br_b), (inf_next_i, head)],
        );

        let snan_out = k.m.cast(exit, Cast::Bitcast, snan_phi, f32t);
        let inf_out = k.m.cast(exit, Cast::Bitcast, inf_phi, f32t);
        let sum_f = k.m.bin(exit, Bin::Add, snan_out, inf_out);
        let sum_i = k.m.cast(exit, Cast::FpToUi, sum_f, i32t);
        k.m.call(exit, k.writes, vec![k0, sum_i]);
        k.m.terminate(exit, Term::Ret);

        k.m.optimise(FOLD | DEAD);
        let V::Inst(snan_id) = snan_phi else { unreachable!() };
        let V::Inst(inf_id) = inf_phi else { unreachable!() };
        assert_eq!(k.m.insts[snan_id as usize].ty, i32t, "sNaN incoming phi must remain i32");
        assert_eq!(k.m.insts[inf_id as usize].ty, f32t, "Inf incoming phi may retype to f32");
        k.m.write();
    }

    #[test]
    fn retype_float_phis_prunes_candidates_feeding_unretyped_cyclic_i32_phi() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let init_bits = k.m.call(k.b, k.reads, vec![k0, k0]);
        let init_f = k.m.cast(k.b, Cast::Bitcast, init_bits, f32t);
        let init_i = k.m.cast(k.b, Cast::Bitcast, init_f, i32t);

        let loop1 = k.m.new_block();
        let loop2 = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::Br(loop1));

        let idx = k.m.phi(loop1, i32t);
        let p = k.m.phi(loop1, i32t);
        let s = k.m.phi(loop1, i32t);
        let p_f = k.m.cast(loop1, Cast::Bitcast, p, f32t);
        let one_f = k.m.f32(1.0f32.to_bits());
        let p_next_f = k.m.bin(loop1, Bin::Add, p_f, one_f);
        let p_next_i = k.m.cast(loop1, Cast::Bitcast, p_next_f, i32t);
        let next_idx = k.m.bin(loop1, Bin::Add, idx, k1);
        let more1 = k.m.cmp(loop1, pred::IULT, next_idx, k1);
        k.m.terminate(loop1, Term::CondBr(more1, loop1, loop2));
        k.m.set_phi(idx, vec![(k0, k.b), (next_idx, loop1)]);
        k.m.set_phi(p, vec![(init_i, k.b), (p_next_i, loop1)]);
        k.m.set_phi(s, vec![(init_i, k.b), (p, loop1)]);

        // Cyclic `i32` consumer PHI `q` never reaches a bitcast user, so it stays `i32`.
        // `p` feeds `q`, and `s` consumes `p`; both must be pruned so no dangling `f32`
        // edge enters `q` and no unresolved `s` input remains.
        let q = k.m.phi(loop2, i32t);
        let more2 = k.m.cmp(loop2, pred::IULT, init_bits, k1);
        k.m.set_phi(q, vec![(p, loop1), (q, loop2)]);
        k.m.terminate(loop2, Term::CondBr(more2, loop2, exit));

        let p_out = k.m.cast(exit, Cast::Bitcast, p, f32t);
        let s_out = k.m.cast(exit, Cast::Bitcast, s, f32t);
        let sum_f = k.m.bin(exit, Bin::Add, p_out, s_out);
        let sum_i = k.m.cast(exit, Cast::FpToSi, sum_f, i32t);
        k.m.call(exit, k.writes, vec![k0, sum_i]);
        k.m.terminate(exit, Term::Ret);

        assert!(!k.m.retype_float_phis());
        for phi_v in [p, s, q] {
            let V::Inst(id) = phi_v else { unreachable!() };
            let phi_ty = k.m.insts[id as usize].ty;
            assert_eq!(phi_ty, i32t, "PHI {id} must stay i32");
            let Op::Phi(inc) = &k.m.insts[id as usize].op else {
                panic!()
            };
            for &(v, _) in inc {
                assert_eq!(
                    k.m.type_of(v),
                    phi_ty,
                    "PHI {id} incoming {v:?} must match PHI type"
                );
            }
        }
        k.m.write();
    }

    #[test]
    fn retype_float_phis_rejects_negative_and_max_payload_snan() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1, one_f) = (k.m.i32(0), k.m.i32(1), k.m.f32(1.0f32.to_bits()));
        let (k_nsnan, k_msnan, k_qnan, k_ninf, k_ndenorm) = (
            k.m.i32(0xff80_0001),
            k.m.i32(0x7fbf_ffff),
            k.m.i32(0xffc0_0001),
            k.m.i32(0xff80_0000),
            k.m.i32(0x8000_0001),
        );
        let sel = k.m.call(k.b, k.reads, vec![k0, k0]);
        let c1 = k.m.cmp(k.b, pred::EQ, sel, k0);
        let b1 = k.m.new_block();
        let b2 = k.m.new_block();
        let head = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(c1, b1, b2));
        k.m.terminate(b1, Term::Br(head));
        k.m.terminate(b2, Term::Br(head));

        let idx = k.m.phi(head, i32t);
        let next_idx = k.m.bin(head, Bin::Add, idx, k1);
        let more = k.m.cmp(head, pred::IULT, next_idx, k1);
        k.m.set_phi(idx, vec![(k0, b1), (k0, b2), (next_idx, head)]);

        let make_loop_phi = |m: &mut Module, init_a: V, init_b: V| {
            let p = m.phi(head, i32t);
            let pf = m.cast(head, Cast::Bitcast, p, f32t);
            let next_f = m.bin(head, Bin::Add, pf, one_f);
            let next_i = m.cast(head, Cast::Bitcast, next_f, i32t);
            m.set_phi(p, vec![(init_a, b1), (init_b, b2), (next_i, head)]);
            (p, m.cast(exit, Cast::Bitcast, p, f32t))
        };

        let (p_nsnan, u_nsnan) = make_loop_phi(&mut k.m, k_nsnan, k_ninf);
        let (p_msnan, u_msnan) = make_loop_phi(&mut k.m, k_msnan, k_ninf);
        let (p_ok, u_ok) = make_loop_phi(&mut k.m, k_qnan, k_ninf);
        let (p_nd, u_nd) = make_loop_phi(&mut k.m, k_ndenorm, k_qnan);
        k.m.terminate(head, Term::CondBr(more, head, exit));

        let s1 = k.m.bin(exit, Bin::Add, u_nsnan, u_msnan);
        let s2 = k.m.bin(exit, Bin::Add, u_ok, u_nd);
        let sum = k.m.bin(exit, Bin::Add, s1, s2);
        let out_i = k.m.cast(exit, Cast::Bitcast, sum, i32t);
        k.m.call(exit, k.writes, vec![k0, out_i]);
        k.m.terminate(exit, Term::Ret);

        assert!(k.m.retype_float_phis());
        let ty_of = |v: V| -> Ty { k.m.type_of(v) };
        assert_eq!(ty_of(p_nsnan), i32t, "negative sNaN 0xff80_0001 must stay i32");
        assert_eq!(ty_of(p_msnan), i32t, "max-payload sNaN 0x7fbf_ffff must stay i32");
        assert_eq!(ty_of(p_ok), f32t, "0xffc0_0001 / 0xff80_0000 must retype to f32");
        assert_eq!(ty_of(p_nd), f32t, "0x8000_0001 / 0xffc0_0001 must retype to f32");

        let float_bits_in_phi = |phi: V| -> Vec<u32> {
            let V::Inst(id) = phi else { unreachable!() };
            let Op::Phi(inc) = &k.m.insts[id as usize].op else {
                panic!()
            };
            inc.iter()
                .filter_map(|&(v, _)| match v {
                    V::Const(c) => match k.m.consts[c as usize].1 {
                        Const::Float(b) => Some(b),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        };
        assert_eq!(float_bits_in_phi(p_ok), vec![0xffc0_0001, 0xff80_0000]);
        assert_eq!(float_bits_in_phi(p_nd), vec![0x8000_0001, 0xffc0_0001]);
        k.m.write();
    }

    #[test]
    fn retype_float_phis_swapped_header_phis() {
        let mut results: Vec<[bool; 2]> = Vec::new();
        for p_first in [true, false] {
            let mut k = kit();
            let (i32t, f32t) = (k.m.int(32), k.m.float());
            let (k0, k1) = (k.m.i32(0), k.m.i32(1));
            let ra = k.m.call(k.b, k.reads, vec![k0, k0]);
            let rb = k.m.call(k.b, k.reads, vec![k0, k1]);
            let fa = k.m.cast(k.b, Cast::SiToFp, ra, f32t);
            let fb = k.m.cast(k.b, Cast::SiToFp, rb, f32t);
            let ba = k.m.cast(k.b, Cast::Bitcast, fa, i32t);
            let bb = k.m.cast(k.b, Cast::Bitcast, fb, i32t);
            let l = k.m.new_block();
            let exit = k.m.new_block();
            k.m.terminate(k.b, Term::Br(l));

            let (p, q) = if p_first {
                (k.m.phi(l, i32t), k.m.phi(l, i32t))
            } else {
                let q = k.m.phi(l, i32t);
                let p = k.m.phi(l, i32t);
                (p, q)
            };
            k.m.set_phi(p, vec![(ba, k.b), (q, l)]);
            k.m.set_phi(q, vec![(bb, k.b), (p, l)]);
            let pf = k.m.cast(l, Cast::Bitcast, p, f32t);
            let qf = k.m.cast(l, Cast::Bitcast, q, f32t);
            let cnt = k.m.call(l, k.reads, vec![k1, k0]);
            let cont = k.m.cmp(l, pred::NE, cnt, k0);
            k.m.terminate(l, Term::CondBr(cont, l, exit));
            let sum = k.m.bin(exit, Bin::Add, pf, qf);
            let sum_i = k.m.cast(exit, Cast::Bitcast, sum, i32t);
            k.m.call(exit, k.writes, vec![k0, sum_i]);
            k.m.terminate(exit, Term::Ret);

            assert!(k.m.retype_float_phis());
            for phi in [p, q] {
                let V::Inst(id) = phi else { unreachable!() };
                assert_eq!(k.m.insts[id as usize].ty, f32t);
                let Op::Phi(inc) = &k.m.insts[id as usize].op else {
                    panic!()
                };
                for &(v, _) in inc {
                    assert_eq!(k.m.type_of(v), f32t);
                }
            }
            k.m.write();
            results.push([k.m.type_of(p) == f32t, k.m.type_of(q) == f32t]);
        }
        assert_eq!(results[0], [true, true]);
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn retype_float_phis_duplicate_pred_entries_stay_identical() {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k_const, k_undef) = (k.m.i32(0), k.m.i32(0x3f80_0000), k.m.undef(i32t));
        let r = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cond = k.m.cmp(k.b, pred::NE, r, k0);
        let h = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, h, h));

        let p_const = k.m.phi(h, i32t);
        let p_undef = k.m.phi(h, i32t);
        k.m.set_phi(p_const, vec![(k_const, k.b), (k_const, k.b)]);
        k.m.set_phi(p_undef, vec![(k_undef, k.b), (k_undef, k.b)]);
        let f1 = k.m.cast(h, Cast::Bitcast, p_const, f32t);
        let f2 = k.m.cast(h, Cast::Bitcast, p_undef, f32t);
        let sum = k.m.bin(h, Bin::Add, f1, f2);
        let sum_i = k.m.cast(h, Cast::Bitcast, sum, i32t);
        k.m.call(h, k.writes, vec![k0, sum_i]);
        k.m.terminate(h, Term::Ret);

        assert!(k.m.retype_float_phis());
        for phi in [p_const, p_undef] {
            let V::Inst(id) = phi else { unreachable!() };
            assert_eq!(k.m.insts[id as usize].ty, f32t);
            let Op::Phi(inc) = &k.m.insts[id as usize].op else {
                panic!()
            };
            assert_eq!(inc.len(), 2);
            assert_eq!(inc[0], inc[1], "duplicate pred entries must stay identical V");
        }
        k.m.write();
    }

    #[test]
    fn retype_float_phis_idempotent_and_no_f32_type() {
        // 1. i32-only module (no float type registered) returns false cleanly.
        let mut k = kit();
        let i32t = k.m.int(32);
        let k0 = k.m.i32(0);
        let r = k.m.call(k.b, k.reads, vec![k0, k0]);
        let h = k.m.new_block();
        k.m.terminate(k.b, Term::Br(h));
        let p = k.m.phi(h, i32t);
        k.m.set_phi(p, vec![(r, k.b)]);
        k.m.call(h, k.writes, vec![k0, p]);
        k.m.terminate(h, Term::Ret);
        assert!(!k.m.retype_float_phis());
        k.m.write();

        // 2. Second call after retype returns false.
        let mut k2 = kit();
        let (i32t, f32t) = (k2.m.int(32), k2.m.float());
        let (k0, kf) = (k2.m.i32(0), k2.m.f32(1.0f32.to_bits()));
        let r = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
        let rf = k2.m.cast(k2.b, Cast::SiToFp, r, f32t);
        let rbi = k2.m.cast(k2.b, Cast::Bitcast, rf, i32t);
        let br_f = k2.m.cmp(k2.b, pred::NE, r, k0);
        let (b1, b2, j) = (k2.m.new_block(), k2.m.new_block(), k2.m.new_block());
        k2.m.terminate(k2.b, Term::CondBr(br_f, b1, b2));
        k2.m.terminate(b1, Term::Br(j));
        k2.m.terminate(b2, Term::Br(j));
        let phi = k2.m.phi(j, i32t);
        let one_bits = k2.m.i32(0x3f80_0000);
        k2.m.set_phi(phi, vec![(rbi, b1), (one_bits, b2)]);
        let used = k2.m.cast(j, Cast::Bitcast, phi, f32t);
        let sum = k2.m.bin(j, Bin::Add, used, kf);
        let sum_i = k2.m.cast(j, Cast::Bitcast, sum, i32t);
        k2.m.call(j, k2.writes, vec![k0, sum_i]);
        k2.m.terminate(j, Term::Ret);
        assert!(k2.m.retype_float_phis());
        assert!(!k2.m.retype_float_phis(), "second retype call must return false");
        k2.m.write();
    }

    #[test]
    fn bitcast_select_fold() {
        // 1. Fold `bitcast(select(c, bc(fa), undef_i)) -> select(c, fa, undef_f)`.
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let k0 = k.m.i32(0);
        let r = k.m.call(k.b, k.reads, vec![k0, k0]);
        let cond = k.m.cmp(k.b, pred::NE, r, k0);
        let fa = k.m.cast(k.b, Cast::SiToFp, r, f32t);
        let bc_fa = k.m.cast(k.b, Cast::Bitcast, fa, i32t);
        let undef_i = k.m.undef(i32t);
        let sel = k.m.select(k.b, cond, bc_fa, undef_i);
        let bc_sel = k.m.cast(k.b, Cast::Bitcast, sel, f32t);
        let out_i = k.m.cast(k.b, Cast::FpToSi, bc_sel, i32t);
        k.m.call(k.b, k.writes, vec![k0, out_i]);
        k.m.terminate(k.b, Term::Ret);

        let V::Inst(sel_id) = bc_sel else { unreachable!() };
        k.m.optimise(FOLD | DEAD);
        assert!(matches!(
            k.m.insts[sel_id as usize].op,
            Op::Select(c, a, b) if c == cond && a == fa && matches!(b, V::Const(ci) if k.m.consts[ci as usize] == (f32t, Const::Undef))
        ));
        k.m.write();

        // 2. sNaN on second arm must refuse the fold WITHOUT leaking constants into `m.consts` from the first arm.
        let mut k2 = kit();
        let (i32t, f32t) = (k2.m.int(32), k2.m.float());
        let (k0, k_one_bits, k_snan) = (k2.m.i32(0), k2.m.i32(0x3f80_0000), k2.m.i32(0x7f80_0001));
        let r = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
        let cond = k2.m.cmp(k2.b, pred::NE, r, k0);
        let sel = k2.m.select(k2.b, cond, k_one_bits, k_snan);
        let bc_sel = k2.m.cast(k2.b, Cast::Bitcast, sel, f32t);
        let out_i = k2.m.cast(k2.b, Cast::FpToSi, bc_sel, i32t);
        k2.m.call(k2.b, k2.writes, vec![k0, out_i]);
        k2.m.terminate(k2.b, Term::Ret);

        let consts_before = k2.m.consts.len();
        let mut changed = false;
        let V::Inst(bc_id) = bc_sel else { unreachable!() };
        assert_eq!(k2.m.simplify(bc_id, &mut changed), None);
        assert!(!changed, "sNaN second arm must not fold");
        assert_eq!(
            k2.m.consts.len(),
            consts_before,
            "failed select-bitcast fold must not leak first-arm f32 constant"
        );
    }

    #[test]
    fn umin_folding_and_blackwell_hang_guard_safety() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let umin_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
        k.m.ptr(umin_ty);
        let umin_fn = k.m.function("dx.op.binary.i32", umin_ty, Some(Attr::ReadNone), false);
        let op40 = k.m.i32(40);
        let k0 = k.m.i32(0);
        let k1 = k.m.i32(1);
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k0, k1]);

        let umin = |m: &mut Module, a: V, b: V| m.call(k.b, umin_fn, vec![op40, a, b]);

        // 1. UMin(const_a, const_b) -> min(a, b)
        let k500 = k.m.i32(500);
        let k100 = k.m.i32(100);
        let c_fold = umin(&mut k.m, k500, k100);

        // 2. UMin(UMin(x, 606782), 999999) -> UMin(x, 606782)
        let k606 = k.m.i32(606_782);
        let k999 = k.m.i32(999_999);
        let u1 = umin(&mut k.m, x, k606);
        let u1_outer = umin(&mut k.m, u1, k999);

        // 3. UMin(UMin(y, 999999), 606782) -> UMin(y, 606782) (inner dropped)
        let u2 = umin(&mut k.m, y, k999);
        let u2_outer = umin(&mut k.m, u2, k606);

        // 4. Provably in-range t252 offset: UMin((x >> 5) << 2, 0x7fffffc0) -> (x >> 5) << 2
        let guard = k.m.i32(0x7fff_ffc0);
        let k5 = k.m.i32(5);
        let k2 = k.m.i32(2);
        let sh5 = k.m.bin(k.b, Bin::LShr, x, k5);
        let t252_byte = k.m.bin(k.b, Bin::Shl, sh5, k2);
        let t252_clamped = umin(&mut k.m, t252_byte, guard);

        // 5. Provably in-range t253 offset: UMin(UMin(x, 2097151) << 2, 0x7fffffc0) -> UMin(x, 2097151) << 2
        let k2m = k.m.i32(2_097_151);
        let slot = umin(&mut k.m, x, k2m);
        let t253_byte = k.m.bin(k.b, Bin::Shl, slot, k2);
        let t253_clamped = umin(&mut k.m, t253_byte, guard);

        // 6. ZExt(i1) and Select of masked values <= guard
        let cmp = k.m.cmp(k.b, pred::NE, x, k0);
        let zx = k.m.cast(k.b, Cast::ZExt, cmp, i32t);
        let k32 = k.m.i32(32);
        let zx_clamped = umin(&mut k.m, zx, k32);

        // 7. NEGATIVE / BLACKWELL HANG-GUARD TESTS: MUST NOT BE REMOVED!
        let k4 = k.m.i32(4);
        // 7a. Unproven dynamic x
        let keep_dyn = umin(&mut k.m, x, guard);
        // 7b. `in_heap` `entry << 4` (unbounded shift)
        let sh4 = k.m.bin(k.b, Bin::Shl, x, k4);
        let keep_sh4 = umin(&mut k.m, sh4, guard);
        // 7c. `(x & 0x07FF_FFFF) << 4`: max is 0x7FFF_FFF0 > 0x7FFF_FFC0!
        let m27 = k.m.i32(0x07ff_ffff);
        let masked27 = k.m.bin(k.b, Bin::And, x, m27);
        let sh4_27 = k.m.bin(k.b, Bin::Shl, masked27, k4);
        let keep_27 = umin(&mut k.m, sh4_27, guard);
        // 7d. `x + 4` (can wrap past 2^32!)
        let add4 = k.m.bin(k.b, Bin::Add, x, k4);
        let keep_add4 = umin(&mut k.m, add4, guard);

        // Keep all results live via writes.
        let mut sink = c_fold;
        for v in [
            u1_outer,
            u2_outer,
            t252_clamped,
            t253_clamped,
            zx_clamped,
            keep_dyn,
            keep_sh4,
            keep_27,
            keep_add4,
        ] {
            sink = k.m.bin(k.b, Bin::Add, sink, v);
        }
        k.m.call(k.b, k.writes, vec![k0, sink]);
        k.m.terminate(k.b, Term::Ret);

        k.m.optimise(FOLD | REUSE | DEAD);

        // Count remaining UMin calls:
        // Kept: u1 (x, 606782), u2_outer (y, 606782), slot (x, 2097151),
        //       keep_dyn, keep_sh4, keep_27, keep_add4 = 7 UMin calls total!
        // Folded away: c_fold, u1_outer, u2 (inner), t252_clamped, t253_clamped, zx_clamped = 6 removed!
        let umin_calls: Vec<(V, V)> = k.m.blocks[k.b]
            .body
            .iter()
            .filter_map(|&id| match &k.m.insts[id as usize].op {
                Op::Call(f, args) => k.m.umin_args(*f, args),
                _ => None,
            })
            .collect();
        assert_eq!(
            umin_calls.len(),
            7,
            "expected exactly 7 remaining UMin calls (3 inner clamps + 4 hang guards), got {umin_calls:?}"
        );
        // Confirm all 4 Blackwell 0x7fffffc0 hang guards on unproven offsets survived!
        let guard_calls = umin_calls
            .iter()
            .filter(|&&(_, b)| k.m.int_k(b) == Some((32, 0x7fff_ffc0)))
            .count();
        assert_eq!(
            guard_calls, 4,
            "all 4 unproven 0x7fffffc0 hang guards must be preserved, got {umin_calls:?}"
        );
        // Confirm no 999_999 clamp survived.
        assert!(
            !umin_calls
                .iter()
                .any(|&(_, b)| k.m.int_k(b) == Some((32, 999_999))),
            "outer redundant 999999 clamp must be folded away"
        );
        k.m.write();
    }

    #[test]
    fn s1b_slot_memory_fixed_cse_across_store() {
        let mut m = Module::default();
        let void = m.void();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ptr_i8 = m.ptr(i8t);
        let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
        let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);

        let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
        m.ptr(f_bind_ty);
        let f_bind =
            m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);
        let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
        m.ptr(f_ann_ty);
        let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);
        let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
        m.ptr(f_load_ty);
        let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);
        let f_store_ty =
            m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
        m.ptr(f_store_ty);
        let f_store =
            m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);

        let b = m.new_block();
        let slot_mem = m.i32(u32::from(SLOT_MEMORY));
        let space = m.i32(ROOT_CBV_SPACE);
        let srv_cls = m.i8(0);
        let uav_cls = m.i8(1);
        let c0 = m.i32(0);
        let c1 = m.i32(1);
        let c4 = m.i32(4);
        let c11 = m.i32(11);
        let bind_mem = m.aggregate(bind_ty, &[slot_mem, slot_mem, space, srv_cls]);
        let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
        let props = m.aggregate(props_ty, &[c11, c0]);
        let b_false = m.bool(false);
        let op_bind = m.i32(217);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let op_store = m.i32(140);
        let undef = m.undef(i32t);
        let mask15 = m.i8(15);

        let h_mem_raw = m.call(b, f_bind, vec![op_bind, bind_mem, slot_mem, b_false]);
        let h_mem = m.call(b, f_ann, vec![op_ann, h_mem_raw, props]);
        let h_uav_raw = m.call(b, f_bind, vec![op_bind, bind_uav, c1, b_false]);
        let h_uav = m.call(b, f_ann, vec![op_ann, h_uav_raw, props]);

        let r1 = m.call(b, f_load, vec![op_load, h_mem, c0, undef, mask15, c4]);
        let v1 = m.extract(b, r1, 0);
        m.call(b, f_store, vec![op_store, h_uav, c0, undef, v1, v1, v1, v1, mask15, c4]);
        let r2 = m.call(b, f_load, vec![op_load, h_mem, c0, undef, mask15, c4]);
        let v2 = m.extract(b, r2, 0);
        let sum = m.bin(b, Bin::Add, v1, v2);
        m.call(b, f_store, vec![op_store, h_uav, c4, undef, sum, sum, sum, sum, mask15, c4]);
        m.terminate(b, Term::Ret);

        m.optimise(FIXED | REUSE | DEAD);
        let mem_loads = m.blocks[b]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == "dx.op.rawBufferLoad.i32"))
            .count();
        assert_eq!(mem_loads, 1, "SLOT_MEMORY (t254) loads must CSE across buffer stores under FIXED");
        m.write();
    }

    #[test]
    fn s2_select_i1_collapse_algebra_and_learn_select() {
        // 1. select i1 collapse, CondBr inversion, xor/and/or identities, pow2 udiv/urem.
        let mut k = kit();
        let i1t = k.m.int(1);
        let (k0, k1, k2, k8, k16) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(8), k.m.i32(16));
        let (bt, bf, bu) = (k.m.bool(true), k.m.bool(false), k.m.undef(i1t));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k0, k1]);
        let z = k.m.call(k.b, k.reads, vec![k1, k0]);
        let c = k.m.cmp(k.b, pred::NE, x, k0);
        let t = k.m.cmp(k.b, pred::NE, y, k0);
        let f = k.m.cmp(k.b, pred::NE, z, k0);

        let s_not = k.m.select(k.b, c, bf, bt);
        let s_and = k.m.select(k.b, c, t, bf);
        let s_or = k.m.select(k.b, c, bt, f);
        let s_undef = k.m.select(k.b, c, bu, bf);
        let s_inv = k.m.select(k.b, s_not, x, y);
        let x_dbl = k.m.bin(k.b, Bin::Xor, s_not, bt);
        let a_abs = k.m.bin(k.b, Bin::And, c, s_and);
        let a_comp = k.m.bin(k.b, Bin::And, c, s_not);
        let udiv8 = k.m.bin(k.b, Bin::UDiv, x, k8);
        let urem16 = k.m.bin(k.b, Bin::URem, x, k16);

        let pick_dbl = k.m.select(k.b, x_dbl, k1, k0);
        let pick_abs = k.m.select(k.b, a_abs, k1, k0);
        let pick_comp = k.m.select(k.b, a_comp, k1, k2);
        let pick_or = k.m.select(k.b, s_or, k1, k0);
        let pick_undef = k.m.select(k.b, s_undef, k1, k0);
        k.m.call(k.b, k.writes, vec![s_inv, udiv8]);
        k.m.call(k.b, k.writes, vec![urem16, pick_dbl]);
        k.m.call(k.b, k.writes, vec![pick_abs, pick_comp]);
        k.m.call(k.b, k.writes, vec![pick_or, pick_undef]);

        let b_then = k.m.new_block();
        let b_else = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(s_not, b_then, b_else));
        k.m.call(b_then, k.writes, vec![k1, k0]);
        k.m.terminate(b_then, Term::Ret);
        k.m.call(b_else, k.writes, vec![k2, k0]);
        k.m.terminate(b_else, Term::Ret);

        k.m.optimise(FOLD | REUSE | FACTS | DEAD);

        let inst_op = |v: V| -> &Op {
            let V::Inst(id) = v else { panic!("expected inst") };
            &k.m.insts[id as usize].op
        };
        assert!(matches!(inst_op(s_and), Op::Bin(Bin::And, a, b) if *a == c && *b == t));
        assert!(matches!(inst_op(s_or), Op::Bin(Bin::Or, a, b) if *a == c && *b == f));
        assert!(
            matches!(inst_op(s_undef), Op::Select(cond, a, b) if *cond == c && *a == bu && *b == bf),
            "select(c, undef, false) must NOT be rewritten to and"
        );
        assert!(
            matches!(inst_op(s_inv), Op::Select(cond, a, b) if *cond == c && *a == y && *b == x),
            "select(xor(c, true), x, y) must invert to select(c, y, x)"
        );
        assert!(
            matches!(inst_op(udiv8), Op::Bin(Bin::LShr, a, s) if *a == x && k.m.int_k(*s) == Some((32, 3))),
            "udiv by 8 must fold to lshr by 3"
        );
        assert!(
            matches!(inst_op(urem16), Op::Bin(Bin::And, a, m) if *a == x && k.m.int_k(*m) == Some((32, 15))),
            "urem by 16 must fold to and with 15"
        );
        assert!(
            matches!(inst_op(pick_dbl), Op::Select(cond, ..) if *cond == c),
            "xor(xor(c, true), true) must collapse to c"
        );
        assert!(
            matches!(inst_op(pick_abs), Op::Select(cond, ..) if *cond == s_and),
            "and(c, and(c, t)) must collapse to inner and"
        );
        assert_eq!(stores(&k.m, k.b)[2][1], k2, "and(c, xor(c, true)) must fold to false -> k2");
        assert!(
            matches!(k.m.blocks[k.b].term, Some(Term::CondBr(cond, a, b)) if cond == c && a == b_else && b == b_then),
            "CondBr(xor(c, true), t, f) must invert to CondBr(c, f, t)"
        );
        k.m.write();

        // 2. learn(Op::Select) with FACTS only (no FOLD rewriting Select -> And/Or).
        let mut k2_kit = kit();
        let (z0, z1, z2) = (k2_kit.m.i32(0), k2_kit.m.i32(1), k2_kit.m.i32(2));
        let (y_true, y_false) = (k2_kit.m.bool(true), k2_kit.m.bool(false));
        let a = k2_kit.m.call(k2_kit.b, k2_kit.reads, vec![z0, z0]);
        let b_val = k2_kit.m.call(k2_kit.b, k2_kit.reads, vec![z0, z1]);
        let c1 = k2_kit.m.cmp(k2_kit.b, pred::NE, a, z0);
        let t1 = k2_kit.m.cmp(k2_kit.b, pred::NE, b_val, z0);
        // select(c1, t1, false): holds == true forces c1 = true and t1 = true;
        // holds == false forces NEITHER.
        let sel_and = k2_kit.m.select(k2_kit.b, c1, t1, y_false);
        let b_true = k2_kit.m.new_block();
        let b_false = k2_kit.m.new_block();
        k2_kit.m.terminate(k2_kit.b, Term::CondBr(sel_and, b_true, b_false));

        let use_c_in_true = k2_kit.m.select(b_true, c1, z1, z0);
        let use_t_in_true = k2_kit.m.select(b_true, t1, z2, z0);
        k2_kit.m.call(b_true, k2_kit.writes, vec![use_c_in_true, use_t_in_true]);
        k2_kit.m.terminate(b_true, Term::Ret);

        let use_c_in_false = k2_kit.m.select(b_false, c1, z1, z0);
        // Also test holds == false on select(c1, true, t1) -> forces c1 = false and t1 = false.
        let sel_or = k2_kit.m.select(b_false, c1, y_true, t1);
        let b_or_t = k2_kit.m.new_block();
        let b_or_f = k2_kit.m.new_block();
        k2_kit.m.call(b_false, k2_kit.writes, vec![use_c_in_false, z0]);
        k2_kit.m.terminate(b_false, Term::CondBr(sel_or, b_or_t, b_or_f));

        let use_c_or_t = k2_kit.m.select(b_or_t, c1, z1, z0);
        k2_kit.m.call(b_or_t, k2_kit.writes, vec![use_c_or_t, z1]);
        k2_kit.m.terminate(b_or_t, Term::Ret);

        let use_c_or_f = k2_kit.m.select(b_or_f, c1, z1, z0);
        let use_t_or_f = k2_kit.m.select(b_or_f, t1, z2, z0);
        k2_kit.m.call(b_or_f, k2_kit.writes, vec![use_c_or_f, use_t_or_f]);
        k2_kit.m.terminate(b_or_f, Term::Ret);

        k2_kit.m.optimise(FACTS | DEAD);
        let sel_cond = |v: V| -> V {
            let V::Inst(id) = v else { unreachable!() };
            match k2_kit.m.insts[id as usize].op {
                Op::Select(cond, ..) => cond,
                _ => panic!("expected select"),
            }
        };
        assert_eq!(sel_cond(use_c_in_true), y_true, "select(c, t, false)==true learns c=true");
        assert_eq!(sel_cond(use_t_in_true), y_true, "select(c, t, false)==true learns t=true");
        assert_eq!(sel_cond(use_c_in_false), c1, "select(c, t, false)==false must not learn c");
        assert_eq!(sel_cond(use_c_or_t), c1, "select(c, true, t)==true must not learn c");
        assert_eq!(sel_cond(use_c_or_f), y_false, "select(c, true, t)==false learns c=false");
        assert_eq!(sel_cond(use_t_or_f), y_false, "select(c, true, t)==false learns t=false");
        k2_kit.m.write();
    }

    #[test]
    fn s4_threads_single_pred_phi_trampoline_and_preserves_invariants() {
        // 1. Safe 1-pred empty trampoline into PHI join threads and rewrites PHI incoming block.
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k0, k1]);
        let cond = k.m.cmp(k.b, pred::IULT, x, y);
        let e = k.m.new_block();
        let other = k.m.new_block();
        let join = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, e, other));
        k.m.terminate(e, Term::Br(join));
        k.m.call(other, k.writes, vec![y, k1]);
        k.m.terminate(other, Term::Br(join));
        let phi = k.m.phi(join, i32t);
        k.m.set_phi(phi, vec![(x, e), (y, other)]);
        k.m.call(join, k.writes, vec![phi, k0]);
        k.m.terminate(join, Term::Ret);

        k.m.optimise(ALL);
        let reached = k.m.reached();
        assert!(!reached[e], "safe 1-pred empty trampoline e into PHI block must thread");
        assert!(reached[k.b] && reached[other] && reached[join]);
        assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, b)) if a == join && b == other));
        let Op::Phi(inc) = &k.m.insts[match phi {
            V::Inst(id) => id as usize,
            _ => unreachable!(),
        }]
        .op
        else {
            panic!("expected phi");
        };
        assert_eq!(inc, &[(x, k.b), (y, other)]);
        k.m.write();

        // 2. Double trampoline `p -> (e1, e2) -> join` threads at most ONE arm so `p` is not duplicated.
        let mut k2 = kit();
        let i32t = k2.m.int(32);
        let (k0, k1) = (k2.m.i32(0), k2.m.i32(1));
        let x = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
        let y = k2.m.call(k2.b, k2.reads, vec![k0, k1]);
        let cond = k2.m.cmp(k2.b, pred::IULT, x, y);
        let (e1, e2, join) = (k2.m.new_block(), k2.m.new_block(), k2.m.new_block());
        k2.m.terminate(k2.b, Term::CondBr(cond, e1, e2));
        k2.m.terminate(e1, Term::Br(join));
        k2.m.terminate(e2, Term::Br(join));
        let phi = k2.m.phi(join, i32t);
        k2.m.set_phi(phi, vec![(x, e1), (y, e2)]);
        k2.m.call(join, k2.writes, vec![phi, k0]);
        k2.m.terminate(join, Term::Ret);

        k2.m.optimise(ALL);
        let r2 = k2.m.reached();
        assert_eq!(
            usize::from(r2[e1]) + usize::from(r2[e2]),
            1,
            "exactly one of the two trampolines must survive to avoid duplicate pred in PHI"
        );
        k2.m.write();

        // 3. Dedicated loop exit into a multi-pred PHI target MUST NOT be threaded.
        let mut k3 = kit();
        let i32t = k3.m.int(32);
        let (k0, k1, k4) = (k3.m.i32(0), k3.m.i32(1), k3.m.i32(4));
        let init_v = k3.m.call(k3.b, k3.reads, vec![k0, k0]);
        let init_c = k3.m.cmp(k3.b, pred::IULT, init_v, k4);
        let h = k3.m.new_block();
        let exit_edge = k3.m.new_block();
        let other_arm = k3.m.new_block();
        let multi_exit = k3.m.new_block();
        k3.m.terminate(k3.b, Term::CondBr(init_c, h, other_arm));
        let iv = k3.m.phi(h, i32t);
        let next = k3.m.bin(h, Bin::Add, iv, k1);
        let cont = k3.m.cmp(h, pred::IULT, next, k4);
        k3.m.terminate(h, Term::CondBr(cont, h, exit_edge));
        k3.m.set_phi(iv, vec![(k0, k3.b), (next, h)]);
        k3.m.terminate(exit_edge, Term::Br(multi_exit));
        k3.m.call(other_arm, k3.writes, vec![init_v, k1]);
        k3.m.terminate(other_arm, Term::Br(multi_exit));
        let exit_phi = k3.m.phi(multi_exit, i32t);
        k3.m.set_phi(exit_phi, vec![(next, exit_edge), (init_v, other_arm)]);
        k3.m.call(multi_exit, k3.writes, vec![exit_phi, k0]);
        k3.m.terminate(multi_exit, Term::Ret);

        k3.m.optimise(ALL);
        let r3 = k3.m.reached();
        assert!(r3[exit_edge], "dedicated loop exit into multi-pred PHI block must be preserved");
        assert!(matches!(k3.m.blocks[h].term, Some(Term::CondBr(_, back, ex)) if back == h && ex == exit_edge));
        k3.m.write();
    }

    #[test]
    fn known_u32_max_and_f32_finiteness_bounds() {
        let mut k = kit();
        let (i1t, i8t, i32t, f32t) = (k.m.int(1), k.m.int(8), k.m.int(32), k.m.float());
        let (k0, k1, k2, k4, k5) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(4), k.m.i32(5));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k0, k1]);
        let cond = k.m.cmp(k.b, pred::NE, x, k0);

        // DXIL intrinsic helpers for known_u32_max.
        let bin_i32_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
        k.m.ptr(bin_i32_ty);
        let bin_i32 = k.m.function("dx.op.binary.i32", bin_i32_ty, Some(Attr::ReadNone), false);
        let unary_bits_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
        k.m.ptr(unary_bits_ty);
        let unary_bits =
            k.m.function("dx.op.unaryBits.i32", unary_bits_ty, Some(Attr::ReadNone), false);
        let id0_ty = k.m.func_ty(i32t, vec![i32t]);
        k.m.ptr(id0_ty);
        let flat_tid = k.m.function(
            "dx.op.flattenedThreadIdInGroup.i32",
            id0_ty,
            Some(Attr::ReadNone),
            false,
        );
        let lane_fn = k.m.function("dx.op.waveGetLaneIndex", id0_ty, Some(Attr::ReadOnly), false);
        let tid_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
        k.m.ptr(tid_ty);
        let tid_fn = k.m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);

        let op96 = k.m.i32(96);
        let op95 = k.m.i32(95);
        let op111 = k.m.i32(111);
        let op31 = k.m.i32(31);
        let op32 = k.m.i32(32);
        let op39 = k.m.i32(39);
        let op40 = k.m.i32(40);
        let bt = k.m.bool(true);

        let v_flat = k.m.call(k.b, flat_tid, vec![op96]);
        let v_tid = k.m.call(k.b, tid_fn, vec![op95, k0]);
        let v_lane = k.m.call(k.b, lane_fn, vec![op111]);
        let v_cnt = k.m.call(k.b, unary_bits, vec![op31, x]);
        let v_fblo = k.m.call(k.b, unary_bits, vec![op32, x]);
        let v_umax = k.m.call(k.b, bin_i32, vec![op39, v_lane, v_cnt]);
        let v_umin = k.m.call(k.b, bin_i32, vec![op40, x, k4]);
        let v_or44 = k.m.bin(k.b, Bin::Or, v_umin, v_umin);
        let v_lshr_dyn = k.m.bin(k.b, Bin::LShr, v_lane, x);
        let v_mul_ok = k.m.bin(k.b, Bin::Mul, v_flat, k4);
        let v_mul_ovf = k.m.bin(k.b, Bin::Mul, x, k4);
        let v_zext_i1 = k.m.cast(k.b, Cast::ZExt, cond, i32t);
        let v_i8_k = k.m.i8(255);
        let v_zext_i8 = k.m.cast(k.b, Cast::ZExt, v_i8_k, i32t);
        let v_urem = k.m.bin(k.b, Bin::URem, x, k5);
        let v_udiv = k.m.bin(k.b, Bin::UDiv, v_flat, k2);
        let v_add_ok = k.m.bin(k.b, Bin::Add, v_lane, v_cnt);

        assert_eq!(k.m.known_u32_max(bt, 8), 1);
        assert_eq!(k.m.known_u32_max(v_i8_k, 8), 255);
        assert_eq!(k.m.known_u32_max(v_zext_i1, 8), 1);
        assert_eq!(k.m.known_u32_max(v_zext_i8, 8), 255);
        assert_eq!(k.m.known_u32_max(v_flat, 8), 1023);
        assert_eq!(k.m.known_u32_max(v_tid, 8), 1023);
        assert_eq!(k.m.known_u32_max(v_lane, 8), 127);
        assert_eq!(k.m.known_u32_max(v_cnt, 8), 32);
        assert_eq!(k.m.known_u32_max(v_fblo, 8), u32::MAX);
        assert_eq!(k.m.known_u32_max(v_umax, 8), 127);
        assert_eq!(k.m.known_u32_max(v_umin, 8), 4);
        // Critical soundness check: max(a)=4, max(b)=4 -> a|b can be 3|4 = 7, NOT 4!
        assert_eq!(k.m.known_u32_max(v_or44, 8), 7);
        assert_eq!(k.m.known_u32_max(v_lshr_dyn, 8), 127);
        assert_eq!(k.m.known_u32_max(v_mul_ok, 8), 1023 * 4);
        assert_eq!(k.m.known_u32_max(v_mul_ovf, 8), u32::MAX);
        assert_eq!(k.m.known_u32_max(v_urem, 8), 4);
        assert_eq!(k.m.known_u32_max(v_udiv, 8), 1023 / 2);
        assert_eq!(k.m.known_u32_max(v_add_ok, 8), 159);
        assert_eq!(k.m.known_u32_max(v_flat, 0), u32::MAX);

        // S5: f32 nonzero-finite & max_abs_f32 / is_provably_finite_f32 checks.
        let unary_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t]);
        k.m.ptr(unary_f32_ty);
        let unary_f32 = k.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
        let bin_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        k.m.ptr(bin_f32_ty);
        let bin_f32 = k.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
        let ter_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
        k.m.ptr(ter_f32_ty);
        let ter_f32 = k.m.function("dx.op.tertiary.f32", ter_f32_ty, Some(Attr::ReadNone), false);

        let f0 = k.m.f32(0.0f32.to_bits());
        let f1 = k.m.f32(1.0f32.to_bits());
        let f1_5 = k.m.f32(1.5f32.to_bits());
        let fn2 = k.m.f32((-2.0f32).to_bits());
        let f_sub = k.m.f32(1);
        let f_huge = k.m.f32(1.0e20f32.to_bits());
        let f_unk = k.m.cast(k.b, Cast::Bitcast, y, f32t);
        let op6 = k.m.i32(6);
        let op7 = k.m.i32(7);
        let op13 = k.m.i32(13);
        let op35 = k.m.i32(35);
        let op36 = k.m.i32(36);
        let op46 = k.m.i32(46);

        let nz_sel_ok = k.m.select(k.b, cond, f1_5, fn2);
        let nz_sel_bad = k.m.select(k.b, cond, f1_5, f0);
        let nz_neg = k.m.bin(k.b, Bin::Sub, f0, f1_5);
        let nz_fabs = k.m.call(k.b, unary_f32, vec![op6, fn2]);
        let nz_fabs_zero = k.m.call(k.b, unary_f32, vec![op6, f0]);

        assert!(k.m.is_provably_nonzero_finite_f32(f1_5));
        assert!(!k.m.is_provably_nonzero_finite_f32(f0));
        assert!(!k.m.is_provably_nonzero_finite_f32(f_sub));
        assert!(k.m.is_provably_nonzero_finite_f32(nz_sel_ok));
        assert!(!k.m.is_provably_nonzero_finite_f32(nz_sel_bad));
        assert!(k.m.is_provably_nonzero_finite_f32(nz_neg));
        assert!(k.m.is_provably_nonzero_finite_f32(nz_fabs));
        assert!(!k.m.is_provably_nonzero_finite_f32(nz_fabs_zero));

        let f_ui = k.m.cast(k.b, Cast::UiToFp, x, f32t);
        let f_sat = k.m.call(k.b, unary_f32, vec![op7, f_unk]);
        let f_sin_ok = k.m.call(k.b, unary_f32, vec![op13, f_sat]);
        let f_sin_bad = k.m.call(k.b, unary_f32, vec![op13, f_unk]);
        let f_add = k.m.bin(k.b, Bin::Add, f_sat, f1_5);
        let f_mul_ok = k.m.bin(k.b, Bin::Mul, f_sat, fn2);
        let f_mul_ovf = k.m.bin(k.b, Bin::Mul, f_huge, f_huge);
        let f_mad_ok = k.m.call(k.b, ter_f32, vec![op46, f_sat, fn2, f1_5]);
        let f_clamp = {
            let lo = k.m.call(k.b, bin_f32, vec![op35, f_unk, f0]);
            k.m.call(k.b, bin_f32, vec![op36, lo, f1])
        };

        // Acyclic diamond PHI vs cyclic loop PHI.
        let b_l = k.m.new_block();
        let b_r = k.m.new_block();
        let b_j = k.m.new_block();
        let b_loop = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, b_l, b_r));
        k.m.terminate(b_l, Term::Br(b_j));
        k.m.terminate(b_r, Term::Br(b_j));
        let phi_acyc = k.m.phi(b_j, f32t);
        k.m.set_phi(phi_acyc, vec![(f_sat, b_l), (f1_5, b_r)]);
        k.m.terminate(b_j, Term::Br(b_loop));
        let phi_cyc = k.m.phi(b_loop, f32t);
        let cyc_next = k.m.bin(b_loop, Bin::Add, phi_cyc, f1);
        k.m.set_phi(phi_cyc, vec![(f0, b_j), (cyc_next, b_loop)]);
        k.m.terminate(b_loop, Term::Ret);

        let _ = (i1t, i8t);
        assert!(k.m.is_provably_finite_f32(f_ui, 6));
        assert!(k.m.is_provably_finite_f32(f_sat, 6));
        assert!(k.m.is_provably_finite_f32(f_sin_ok, 6));
        assert!(!k.m.is_provably_finite_f32(f_sin_bad, 6));
        assert!(k.m.is_provably_finite_f32(f_add, 6));
        assert!(k.m.is_provably_finite_f32(f_mul_ok, 6));
        assert!(!k.m.is_provably_finite_f32(f_mul_ovf, 6), "1e20 * 1e20 exceeds finite bound");
        assert!(k.m.is_provably_finite_f32(f_mad_ok, 6));
        assert!(k.m.is_provably_finite_f32(f_clamp, 6));
        assert!(k.m.is_provably_finite_f32(phi_acyc, 6), "acyclic finite PHI must be finite");
        assert!(!k.m.is_provably_finite_f32(phi_cyc, 6), "cyclic loop PHI must be rejected");
    }

    #[test]
    fn p3c2_wider_mask_narrowing_cse_and_post_clamp_s3c_coalescing() {
        let mut m = Module::default();
        let void = m.void();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ptr_i8 = m.ptr(i8t);
        let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
        let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);

        let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
        m.ptr(f_bind_ty);
        let f_bind =
            m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);
        let f_heap_ty = m.func_ty(handle_ty, vec![i32t, i32t, i1t, i1t]);
        m.ptr(f_heap_ty);
        let f_heap =
            m.function("dx.op.createHandleFromHeap", f_heap_ty, Some(Attr::ReadNone), false);
        let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
        m.ptr(f_ann_ty);
        let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);
        let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
        m.ptr(f_load_ty);
        let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);
        let f_store_ty =
            m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
        m.ptr(f_store_ty);
        let f_store =
            m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);
        let f_bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(f_bin_ty);
        let f_bin = m.function("dx.op.binary.i32", f_bin_ty, Some(Attr::ReadNone), false);

        let b = m.new_block();
        let slot_tbl = m.i32(u32::from(SLOT_TABLES));
        let space = m.i32(ROOT_CBV_SPACE);
        let srv_cls = m.i8(0);
        let uav_cls = m.i8(1);
        let c0 = m.i32(0);
        let c1 = m.i32(1);
        let c4 = m.i32(4);
        let c8 = m.i32(8);
        let c11 = m.i32(11);
        let c12 = m.i32(12);
        let c16 = m.i32(16);
        let c255 = m.i32(255);
        let guard = m.i32(0x7fff_ffc0);
        let bind_tbl = m.aggregate(bind_ty, &[slot_tbl, slot_tbl, space, srv_cls]);
        let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
        let props_srv = m.aggregate(props_ty, &[c11, c0]);
        let b_false = m.bool(false);
        let op_bind = m.i32(217);
        let op_heap = m.i32(218);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let op_store = m.i32(140);
        let op_umin = m.i32(40);
        let undef = m.undef(i32t);
        let mask1 = m.i8(1);
        let mask3 = m.i8(3);
        let mask15 = m.i8(15);

        let h_tbl_raw = m.call(b, f_bind, vec![op_bind, bind_tbl, slot_tbl, b_false]);
        let h_tbl = m.call(b, f_ann, vec![op_ann, h_tbl_raw, props_srv]);
        let h_uav_raw = m.call(b, f_bind, vec![op_bind, bind_uav, c1, b_false]);
        let h_uav = m.call(b, f_ann, vec![op_ann, h_uav_raw, props_srv]);

        // 1. Wider-mask narrowing CSE: mask=15 followed by mask=1 and mask=3 (no status extract).
        let r_wide = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask15, c4]);
        let v_w0 = m.extract(b, r_wide, 0);
        let r_n1 = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask1, c4]);
        let v_n1 = m.extract(b, r_n1, 0);
        let r_n3 = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask3, c4]);
        let v_n3 = m.extract(b, r_n3, 1);
        // Negative: mask=1 WITH status extract (lane 4) must NOT narrow to mask=15!
        let r_status = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask1, c4]);
        let v_st0 = m.extract(b, r_status, 0);
        let v_st4 = m.extract(b, r_status, 4);

        // 2. Post-clamp S3c coalescing on SLOT_TABLES (16B-aligned base -> mask=15, align=16).
        let dyn_idx = m.bin(b, Bin::And, v_w0, c255);
        let base16 = m.bin(b, Bin::Shl, dyn_idx, c4);
        let off_4 = m.bin(b, Bin::Add, base16, c4);
        let off_8 = m.bin(b, Bin::Or, base16, c8);
        let off_12 = m.bin(b, Bin::Add, base16, c12);
        let c_l0 = m.call(b, f_load, vec![op_load, h_tbl, base16, undef, mask1, c4]);
        let c_l1 = m.call(b, f_load, vec![op_load, h_tbl, off_4, undef, mask1, c4]);
        let c_l2 = m.call(b, f_load, vec![op_load, h_tbl, off_8, undef, mask1, c4]);
        let c_l3 = m.call(b, f_load, vec![op_load, h_tbl, off_12, undef, mask1, c4]);
        let cv0 = m.extract(b, c_l0, 0);
        let cv1 = m.extract(b, c_l1, 0);
        let cv2 = m.extract(b, c_l2, 0);
        let cv3 = m.extract(b, c_l3, 0);

        // 3a. POSITIVE: Post-clamp S3c coalescing on direct `heap_view_slot()` handle (2 dwords -> mask=3, align=16).
        let heap_slot = m.i32(heap_view_slot());
        let h_heap_raw = m.call(b, f_heap, vec![op_heap, heap_slot, b_false, b_false]);
        let h_heap = m.call(b, f_ann, vec![op_ann, h_heap_raw, props_srv]);
        let hd0 = m.call(b, f_load, vec![op_load, h_heap, base16, undef, mask1, c4]);
        let hd1 = m.call(b, f_load, vec![op_load, h_heap, off_4, undef, mask1, c4]);
        let hdv0 = m.extract(b, hd0, 0);
        let hdv1 = m.extract(b, hd1, 0);

        // 3b. NEGATIVE: `Op::Select(in_heap, heap_slot, dyn_idx)` MUST NOT coalesce
        //     (when `in_heap == false`, `dyn_idx` is an arbitrary title raw SRV whose
        //     byte length is not guaranteed 16B-aligned).
        let in_heap = m.cmp(b, pred::SLT, v_w0, c0);
        let slot_sel = m.select(b, in_heap, heap_slot, dyn_idx);
        let at_sel = m.select(b, in_heap, base16, c0);
        let h_const_raw = m.call(b, f_heap, vec![op_heap, slot_sel, b_false, b_false]);
        let h_const = m.call(b, f_ann, vec![op_ann, h_const_raw, props_srv]);
        let at_p4 = m.bin(b, Bin::Add, at_sel, c4);
        let tc0 = m.call(b, f_load, vec![op_load, h_const, at_sel, undef, mask1, c4]);
        let tc1 = m.call(b, f_load, vec![op_load, h_const, at_p4, undef, mask1, c4]);
        let tcv0 = m.extract(b, tc0, 0);
        let tcv1 = m.extract(b, tc1, 0);

        // 4. NEGATIVE: separately clamped UMin(x, 0x7fff_ffc0) and UMin(x + 4, 0x7fff_ffc0) MUST NOT coalesce!
        let x_plus4 = m.bin(b, Bin::Add, v_st0, c4);
        let cl0 = m.call(b, f_bin, vec![op_umin, v_st0, guard]);
        let cl1 = m.call(b, f_bin, vec![op_umin, x_plus4, guard]);
        let u_l0 = m.call(b, f_load, vec![op_load, h_tbl, cl0, undef, mask1, c4]);
        let u_l1 = m.call(b, f_load, vec![op_load, h_tbl, cl1, undef, mask1, c4]);
        let uv0 = m.extract(b, u_l0, 0);
        let uv1 = m.extract(b, u_l1, 0);

        // 5. NEGATIVE: reverse order in BB (off+4 before off+0) MUST NOT coalesce (dominance safety).
        let c32 = m.i32(32);
        let c36 = m.i32(36);
        let rev1 = m.call(b, f_load, vec![op_load, h_tbl, c36, undef, mask1, c4]);
        let rev0 = m.call(b, f_load, vec![op_load, h_tbl, c32, undef, mask1, c4]);
        let rv1 = m.extract(b, rev1, 0);
        let rv0 = m.extract(b, rev0, 0);

        // 6. NEGATIVE: adjacent SLOT_TABLES loads separated by > 24 body instructions MUST NOT coalesce!
        let c64 = m.i32(64);
        let c68 = m.i32(68);
        let far0 = m.call(b, f_load, vec![op_load, h_tbl, c64, undef, mask1, c4]);
        let fv0 = m.extract(b, far0, 0);
        let mut pad = fv0;
        for step in 0..26u32 {
            let (op, rhs) = if step.is_multiple_of(2) {
                (Bin::Add, v_w0)
            } else {
                (Bin::Xor, v_st0)
            };
            pad = m.bin(b, op, pad, rhs);
        }
        let far1 = m.call(b, f_load, vec![op_load, h_tbl, c68, undef, mask1, c4]);
        let fv1 = m.extract(b, far1, 0);

        // 7. NEGATIVE: UAV narrowing works before store, NOT across store.
        let uav_w = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask15, c4]);
        let uav_n_before = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask1, c4]);
        let uav_v0 = m.extract(b, uav_w, 0);
        let uav_v1 = m.extract(b, uav_n_before, 0);
        let mut acc = v_w0;
        for v in [
            v_n1, v_n3, v_st0, v_st4, cv0, cv1, cv2, cv3, hdv0, hdv1, tcv0, tcv1, uv0, uv1, rv0,
            rv1, pad, fv1, uav_v0, uav_v1,
        ] {
            acc = m.bin(b, Bin::Add, acc, v);
        }
        m.call(b, f_store, vec![op_store, h_uav, c16, undef, acc, acc, acc, acc, mask15, c4]);
        let uav_n_after = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask1, c4]);
        let uav_v2 = m.extract(b, uav_n_after, 0);
        m.call(
            b,
            f_store,
            vec![op_store, h_uav, c0, undef, uav_v2, uav_v2, uav_v2, uav_v2, mask15, c4],
        );
        m.terminate(b, Term::Ret);

        // (2026-12-11) Upstream LarpCity #5460's passes without the raw-load passes ported from vodka
        // (skuza-oss/vodka, GPL-3.0-or-later): this test is about upstream's `LOADS`. With them
        // (`ALL`), vodka's `WIDE` also joins cases 3b, 5 and 6 below (it takes any raw SRV, in
        // either order, at any distance in a run with no write between) and `NARROW` cuts the
        // wide loads of 1 and 7 to the lanes read; the two separately clamped loads of 4 stay
        // apart either way. `WIDE`'s and `NARROW`'s own tests are in `set1_tests`.
        m.optimise(ALL & !(WIDE | RAW_READS | NARROW));

        let raw_loads: Vec<(V, V, u8, u32)> = m.blocks[b]
            .body
            .iter()
            .filter_map(|&id| match &m.insts[id as usize].op {
                Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.rawBufferLoad.i32" => {
                    Some((
                        args[1],
                        args[2],
                        m.int_k(args[4]).unwrap().1 as u8,
                        m.int_k(args[5]).unwrap().1 as u32,
                    ))
                }
                _ => None,
            })
            .collect();

        // Expected surviving rawBufferLoad.i32 calls (14 total):
        //  1) h_tbl @ c0 mask=15 (r_wide; r_n1 & r_n3 narrowed into it!)
        //  2) h_tbl @ c0 mask=1  (r_status; kept because lane 4 status is extracted!)
        //  3) h_tbl @ base16 mask=15 align=16 (4 scalar loads coalesced into 1!)
        //  4) h_heap @ base16 mask=3 align=16 (2 direct heap_view_slot scalar loads coalesced!)
        //  5-6) h_const @ at_sel mask=1 AND h_const @ at_p4 mask=1 (Select handle NOT coalesced!)
        //  7-8) h_tbl @ cl0 mask=1 AND h_tbl @ cl1 mask=1 (separately clamped UMin NOT coalesced!)
        //  9-10) h_tbl @ c36 mask=1 AND h_tbl @ c32 mask=1 (reverse order NOT coalesced!)
        // 11-12) h_tbl @ c64 mask=1 AND h_tbl @ c68 mask=1 (distance > 24 NOT coalesced!)
        // 13) h_uav @ c0 mask=15 (uav_n_before narrowed into it!)
        // 14) h_uav @ c0 mask=1  (after store, NOT narrowed across store!)
        assert_eq!(
            raw_loads.len(),
            14,
            "unexpected rawBufferLoad.i32 count: {raw_loads:?}"
        );
        assert!(
            raw_loads.iter().any(|&(h, off, mk, al)| h == h_tbl && off == base16 && mk == 15 && al == 16),
            "4 adjacent SLOT_TABLES scalar loads must coalesce to mask=15, align=16: {raw_loads:?}"
        );
        assert!(
            raw_loads.iter().any(|&(h, off, mk, al)| h == h_heap && off == base16 && mk == 3 && al == 16),
            "2 adjacent direct heap_view_slot scalar loads must coalesce to mask=3, align=16: {raw_loads:?}"
        );
        assert_eq!(
            raw_loads.iter().filter(|&&(h, _, mk, _)| h == h_const && mk == 1).count(),
            2,
            "Select-wrapped heap handle must NOT coalesce: {raw_loads:?}"
        );
        assert_eq!(
            raw_loads.iter().filter(|&&(h, off, _, _)| h == h_tbl && (off == cl0 || off == cl1)).count(),
            2,
            "separately clamped UMin offsets must NOT coalesce: {raw_loads:?}"
        );
        assert_eq!(
            raw_loads.iter().filter(|&&(h, off, mk, _)| h == h_tbl && (off == c64 || off == c68) && mk == 1).count(),
            2,
            "loads separated by > 24 body instructions must NOT coalesce: {raw_loads:?}"
        );
        assert_eq!(
            raw_loads.iter().filter(|&&(h, ..)| h == h_uav).count(),
            2,
            "UAV load before store narrows, load after store stays separate: {raw_loads:?}"
        );
        m.write();
    }

    #[test]
    fn p4_3_select_i1_absorption_and_learn_common_conjunct() {
        // 1. learn(Op::Select) common-conjunct & common-disjunct (FACTS | DEAD only, no FOLD).
        let mut k1 = kit();
        let (z0, z1, z2, z3) = (k1.m.i32(0), k1.m.i32(1), k1.m.i32(2), k1.m.i32(3));
        let (bt, bf) = (k1.m.bool(true), k1.m.bool(false));
        let r0 = k1.m.call(k1.b, k1.reads, vec![z0, z0]);
        let r1 = k1.m.call(k1.b, k1.reads, vec![z0, z1]);
        let r2 = k1.m.call(k1.b, k1.reads, vec![z0, z2]);
        let r3 = k1.m.call(k1.b, k1.reads, vec![z0, z3]);
        let a = k1.m.cmp(k1.b, pred::NE, r0, z0);
        let b = k1.m.cmp(k1.b, pred::NE, r1, z0);
        let c = k1.m.cmp(k1.b, pred::NE, r2, z0);
        let d = k1.m.cmp(k1.b, pred::NE, r3, z0);

        // 1a: select(c, a, and(a, b)) -> holds=true learns a=true (not b/c); holds=false learns nothing.
        let ab_and = k1.m.bin(k1.b, Bin::And, a, b);
        let sel_cc1 = k1.m.select(k1.b, c, a, ab_and);
        let b1_t = k1.m.new_block();
        let b1_f = k1.m.new_block();
        k1.m.terminate(k1.b, Term::CondBr(sel_cc1, b1_t, b1_f));

        let t1_a = k1.m.select(b1_t, a, z1, z0);
        let t1_b = k1.m.select(b1_t, b, z1, z0);
        let t1_c = k1.m.select(b1_t, c, z1, z0);
        k1.m.call(b1_t, k1.writes, vec![t1_a, t1_b]);
        k1.m.call(b1_t, k1.writes, vec![t1_c, z0]);
        k1.m.terminate(b1_t, Term::Ret);

        // 1b: inside b1_f (where a is NOT learned), test select(c, and(a, d), and(b, a)).
        let f1_a = k1.m.select(b1_f, a, z1, z0);
        k1.m.call(b1_f, k1.writes, vec![f1_a, z0]);
        let ad_and = k1.m.bin(b1_f, Bin::And, a, d);
        let ba_and = k1.m.bin(b1_f, Bin::And, b, a);
        let sel_cc2 = k1.m.select(b1_f, c, ad_and, ba_and);
        let b2_t = k1.m.new_block();
        let b2_f = k1.m.new_block();
        k1.m.terminate(b1_f, Term::CondBr(sel_cc2, b2_t, b2_f));

        let t2_a = k1.m.select(b2_t, a, z1, z0);
        let t2_d = k1.m.select(b2_t, d, z1, z0);
        k1.m.call(b2_t, k1.writes, vec![t2_a, t2_d]);
        k1.m.terminate(b2_t, Term::Ret);

        // 1c: inside b2_f, test common disjunct select(c, a, or(a, b)) -> holds=false learns a=false.
        let ab_or = k1.m.bin(b2_f, Bin::Or, a, b);
        let sel_cd1 = k1.m.select(b2_f, c, a, ab_or);
        let b3_t = k1.m.new_block();
        let b3_f = k1.m.new_block();
        k1.m.terminate(b2_f, Term::CondBr(sel_cd1, b3_t, b3_f));

        let t3_a = k1.m.select(b3_t, a, z1, z0);
        k1.m.call(b3_t, k1.writes, vec![t3_a, z0]);
        // 1d: inside b3_t (where a is NOT learned), test select(c, or(d, a), or(a, b)).
        let da_or = k1.m.bin(b3_t, Bin::Or, d, a);
        let sel_cd2 = k1.m.select(b3_t, c, da_or, ab_or);
        let b4_t = k1.m.new_block();
        let b4_f = k1.m.new_block();
        k1.m.terminate(b3_t, Term::CondBr(sel_cd2, b4_t, b4_f));

        k1.m.call(b4_t, k1.writes, vec![z1, z0]);
        k1.m.terminate(b4_t, Term::Ret);

        let f4_a = k1.m.select(b4_f, a, z1, z0);
        let f4_d = k1.m.select(b4_f, d, z1, z0);
        k1.m.call(b4_f, k1.writes, vec![f4_a, f4_d]);
        k1.m.terminate(b4_f, Term::Ret);

        let f3_a = k1.m.select(b3_f, a, z1, z0);
        let f3_b = k1.m.select(b3_f, b, z1, z0);
        k1.m.call(b3_f, k1.writes, vec![f3_a, f3_b]);
        k1.m.terminate(b3_f, Term::Ret);

        k1.m.optimise(FACTS | DEAD);
        let sel_cond = |m: &Module, v: V| -> V {
            let V::Inst(id) = v else { unreachable!() };
            match m.insts[id as usize].op {
                Op::Select(cond, ..) => cond,
                _ => panic!("expected select"),
            }
        };
        assert_eq!(sel_cond(&k1.m, t1_a), bt, "select(c, a, a&b)==true must learn a=true");
        assert_eq!(sel_cond(&k1.m, t1_b), b, "select(c, a, a&b)==true must not learn b");
        assert_eq!(sel_cond(&k1.m, t1_c), c, "select(c, a, a&b)==true must not learn c");
        assert_eq!(sel_cond(&k1.m, f1_a), a, "select(c, a, a&b)==false must not learn a");
        assert_eq!(sel_cond(&k1.m, t2_a), bt, "select(c, a&d, b&a)==true must learn a=true");
        assert_eq!(sel_cond(&k1.m, t2_d), d, "select(c, a&d, b&a)==true must not learn d");
        assert_eq!(sel_cond(&k1.m, t3_a), a, "select(c, a, a|b)==true must not learn a");
        assert_eq!(sel_cond(&k1.m, f3_a), bf, "select(c, a, a|b)==false must learn a=false");
        assert_eq!(sel_cond(&k1.m, f3_b), b, "select(c, a, a|b)==false must not learn b");
        assert_eq!(sel_cond(&k1.m, f4_a), bf, "select(c, d|a, a|b)==false must learn a=false");
        assert_eq!(sel_cond(&k1.m, f4_d), d, "select(c, d|a, a|b)==false must not learn d");
        k1.m.write();

        // 2. Zero-alloc simplify() select i1 rules (FOLD | DEAD, zero new inst allocations).
        let mut k2 = kit();
        let i1t = k2.m.int(1);
        let (q0, q1, q2, q3) = (k2.m.i32(0), k2.m.i32(1), k2.m.i32(2), k2.m.i32(3));
        let (qt, qu) = (k2.m.bool(true), k2.m.undef(i1t));
        let v0 = k2.m.call(k2.b, k2.reads, vec![q0, q0]);
        let v1 = k2.m.call(k2.b, k2.reads, vec![q0, q1]);
        let v2 = k2.m.call(k2.b, k2.reads, vec![q0, q2]);
        let v3 = k2.m.call(k2.b, k2.reads, vec![q0, q3]);
        let sc = k2.m.cmp(k2.b, pred::NE, v0, q0);
        let sa = k2.m.cmp(k2.b, pred::NE, v1, q0);
        let sb = k2.m.cmp(k2.b, pred::NE, v2, q0);
        let sx = k2.m.cmp(k2.b, pred::NE, v3, q0);
        let not_sc = k2.m.bin(k2.b, Bin::Xor, sc, qt);

        let and_cx = k2.m.bin(k2.b, Bin::And, sc, sx);
        let or_cx = k2.m.bin(k2.b, Bin::Or, sc, sx);
        let and_a_notc = k2.m.bin(k2.b, Bin::And, sa, not_sc);
        let or_a_c = k2.m.bin(k2.b, Bin::Or, sa, sc);
        let and_a_c = k2.m.bin(k2.b, Bin::And, sa, sc);

        let s_ccf = k2.m.select(k2.b, sc, sc, sb);
        let s_ctc = k2.m.select(k2.b, sc, sa, sc);
        let s_and_f = k2.m.select(k2.b, sc, sa, and_cx);
        let s_or_t = k2.m.select(k2.b, sc, or_cx, sb);
        let s_peel_t = k2.m.select(k2.b, sc, and_cx, sb);
        let s_peel_f = k2.m.select(k2.b, sc, sa, or_cx);
        let s_id_notc = k2.m.select(k2.b, sc, sa, and_a_notc);
        let s_id_orc = k2.m.select(k2.b, sc, sa, or_a_c);
        let s_id_andc = k2.m.select(k2.b, sc, and_a_c, sa);
        let s_undef_f = k2.m.select(k2.b, sc, sc, qu);
        let s_undef_t = k2.m.select(k2.b, sc, qu, and_cx);

        // Keep `and_a_notc` multi-use so `simplify()` (not `factor_select_i1`) collapses `s_id_notc`.
        let p_multi_notc = k2.m.select(k2.b, and_a_notc, q1, q0);
        let p_id_notc = k2.m.select(k2.b, s_id_notc, q1, q0);
        let p_id_orc = k2.m.select(k2.b, s_id_orc, q1, q0);
        let p_id_andc = k2.m.select(k2.b, s_id_andc, q1, q0);
        for v in [
            s_ccf,
            s_ctc,
            s_and_f,
            s_or_t,
            s_peel_t,
            s_peel_f,
            s_undef_f,
            s_undef_t,
        ] {
            let w = k2.m.select(k2.b, v, q1, q0);
            k2.m.call(k2.b, k2.writes, vec![w, q0]);
        }
        k2.m.call(k2.b, k2.writes, vec![p_multi_notc, p_id_notc]);
        k2.m.call(k2.b, k2.writes, vec![p_id_orc, p_id_andc]);
        k2.m.terminate(k2.b, Term::Ret);

        let insts_before = k2.m.insts.len();
        k2.m.optimise(FOLD | DEAD);
        assert_eq!(k2.m.insts.len(), insts_before, "simplify() must allocate zero instructions");

        // (Lifetime elided for the code checker, 2026-12-10; upstream LarpCity #5460.)
        fn op_of(m: &Module, v: V) -> &Op {
            let V::Inst(id) = v else { panic!("expected inst") };
            &m.insts[id as usize].op
        }
        assert!(matches!(op_of(&k2.m, s_ccf), Op::Bin(Bin::Or, x, y) if *x == sc && *y == sb));
        assert!(matches!(op_of(&k2.m, s_ctc), Op::Bin(Bin::And, x, y) if *x == sc && *y == sa));
        assert!(matches!(op_of(&k2.m, s_and_f), Op::Bin(Bin::And, x, y) if *x == sc && *y == sa));
        assert!(matches!(op_of(&k2.m, s_or_t), Op::Bin(Bin::Or, x, y) if *x == sc && *y == sb));
        assert!(matches!(
            op_of(&k2.m, s_peel_t),
            Op::Select(cc, tt, ff) if *cc == sc && *tt == sx && *ff == sb
        ));
        assert!(matches!(
            op_of(&k2.m, s_peel_f),
            Op::Select(cc, tt, ff) if *cc == sc && *tt == sa && *ff == sx
        ));
        assert_eq!(sel_cond(&k2.m, p_id_notc), sa, "select(c, a, a & !c) must collapse to a");
        assert_eq!(sel_cond(&k2.m, p_id_orc), sa, "select(c, a, a | c) must collapse to a");
        assert_eq!(sel_cond(&k2.m, p_id_andc), sa, "select(c, a & c, a) must collapse to a");
        assert!(
            matches!(op_of(&k2.m, s_undef_f), Op::Select(_, _, ff) if *ff == qu),
            "select(c, c, undef) must not rewrite to or"
        );
        assert!(
            matches!(op_of(&k2.m, s_undef_t), Op::Select(_, tt, _) if *tt == qu),
            "select(c, undef, and(c, x)) must not rewrite to and"
        );
        k2.m.write();

        // 3. factor_select_i1() single-use in-place rewrite + multi-use & dominance guards.
        let mut k3 = kit();
        let (p0, p1, p2, p3) = (k3.m.i32(0), k3.m.i32(1), k3.m.i32(2), k3.m.i32(3));
        let m0 = k3.m.call(k3.b, k3.reads, vec![p0, p0]);
        let m1 = k3.m.call(k3.b, k3.reads, vec![p0, p1]);
        let m2 = k3.m.call(k3.b, k3.reads, vec![p0, p2]);
        let m3 = k3.m.call(k3.b, k3.reads, vec![p0, p3]);
        let fa = k3.m.cmp(k3.b, pred::NE, m0, p0);
        let fb = k3.m.cmp(k3.b, pred::NE, m1, p0);
        let fc_early = k3.m.cmp(k3.b, pred::NE, m2, p0);

        // 3a. Single-use `and(a, b)` with dominating `c_early`: rewrites in place to `and(a, or(c, b))`.
        let u_and = k3.m.bin(k3.b, Bin::And, fa, fb);
        let sel_and = k3.m.select(k3.b, fc_early, fa, u_and);

        // 3b. Multi-use `and(a, b)`: MUST NOT rewrite!
        let u_multi = k3.m.bin(k3.b, Bin::And, fa, fb);
        let sel_multi = k3.m.select(k3.b, fc_early, fa, u_multi);

        // 3c. Single-use `and(a, b)` where `c_late` is defined AFTER `u_late`: MUST NOT rewrite!
        let u_late = k3.m.bin(k3.b, Bin::And, fa, fb);
        let fc_late = k3.m.cmp(k3.b, pred::NE, m3, p0);
        let sel_late = k3.m.select(k3.b, fc_late, fa, u_late);

        let w_u_multi = k3.m.select(k3.b, u_multi, p1, p0);
        let w_sel_multi = k3.m.select(k3.b, sel_multi, p1, p0);
        let w_sel_late = k3.m.select(k3.b, sel_late, p1, p0);
        k3.m.call(k3.b, k3.writes, vec![w_u_multi, w_sel_multi]);
        k3.m.call(k3.b, k3.writes, vec![w_sel_late, p0]);

        let bf_t = k3.m.new_block();
        let bf_f = k3.m.new_block();
        let bf2_t = k3.m.new_block();
        let bf2_f = k3.m.new_block();
        k3.m.terminate(k3.b, Term::CondBr(sel_and, bf_t, bf_f));

        let check_a_t = k3.m.select(bf_t, fa, p1, p0);
        k3.m.call(bf_t, k3.writes, vec![check_a_t, p0]);
        k3.m.terminate(bf_t, Term::Ret);

        // 3d. Dual single-use `or(a, b)` with cross-block dominating `c_early`: rewrites to `or(a, and(c, b))`.
        let u_or = k3.m.bin(bf_f, Bin::Or, fa, fb);
        let sel_or = k3.m.select(bf_f, fc_early, u_or, fa);
        k3.m.terminate(bf_f, Term::CondBr(sel_or, bf2_t, bf2_f));

        k3.m.call(bf2_t, k3.writes, vec![p1, p0]);
        k3.m.terminate(bf2_t, Term::Ret);

        let check_a_f = k3.m.select(bf2_f, fa, p1, p2);
        k3.m.call(bf2_f, k3.writes, vec![check_a_f, p0]);
        k3.m.terminate(bf2_f, Term::Ret);

        let k3_insts_before = k3.m.insts.len();
        k3.m.optimise(FOLD | FACTS | DEAD);
        assert_eq!(k3.m.insts.len(), k3_insts_before, "factor_select_i1 must allocate zero instructions");

        assert!(matches!(op_of(&k3.m, u_and), Op::Bin(Bin::Or, x, y) if *x == fc_early && *y == fb));
        assert!(matches!(op_of(&k3.m, sel_and), Op::Bin(Bin::And, x, y) if *x == fa && *y == u_and));
        assert_eq!(stores(&k3.m, bf_t), [[p1, p0]], "factored And unlocks learn(a=true)");

        assert!(matches!(op_of(&k3.m, u_or), Op::Bin(Bin::And, x, y) if *x == fc_early && *y == fb));
        assert!(matches!(op_of(&k3.m, sel_or), Op::Bin(Bin::Or, x, y) if *x == fa && *y == u_or));
        assert_eq!(stores(&k3.m, bf2_f), [[p2, p0]], "factored Or unlocks learn(a=false)");

        assert!(
            matches!(op_of(&k3.m, u_multi), Op::Bin(Bin::And, x, y) if *x == fa && *y == fb),
            "multi-use and(a, b) must NOT be mutated in place"
        );
        assert!(
            matches!(op_of(&k3.m, sel_multi), Op::Select(cc, tt, ff) if *cc == fc_early && *tt == fa && *ff == u_multi),
            "select of multi-use and(a, b) must remain Select"
        );
        assert!(
            matches!(op_of(&k3.m, u_late), Op::Bin(Bin::And, x, y) if *x == fa && *y == fb),
            "u_late must NOT be mutated when c_late does not dominate it"
        );
        assert!(
            matches!(op_of(&k3.m, sel_late), Op::Select(cc, tt, ff) if *cc == fc_late && *tt == fa && *ff == u_late),
            "select with non-dominating c_late must remain Select"
        );
        k3.m.write();
    }

    /// The legacy-multiply selects keep their compares for finite factors of unknown
    /// sign with every `CMAC_HOST_FLOAT` bit: `select(b == 0, 0, a * b)` and
    /// `select(a == 0 || b == 0, 0, a * b)` give +0 for `a = -3, b = 0`, the plain
    /// product -0.
    #[test]
    fn legacy_mul_selects_of_signed_finite_factors_stay() {
        struct FloatBitsGuard(Option<u32>);
        impl Drop for FloatBitsGuard {
            fn drop(&mut self) {
                crate::emit::lower::set_test_host_float_bits(self.0);
            }
        }
        let _guard = FloatBitsGuard(crate::emit::lower::set_test_host_float_bits(Some(0)));
        for bits in [0, 2, 7] {
            crate::emit::lower::set_test_host_float_bits(Some(bits));
            let mut k = kit();
            let (i32t, f32t) = (k.m.int(32), k.m.float());
            let (z0, z1) = (k.m.i32(0), k.m.i32(1));
            let a_i = k.m.call(k.b, k.reads, vec![z0, z0]);
            let b_i = k.m.call(k.b, k.reads, vec![z0, z1]);
            // Finite (|x| <= 2^31) and of either sign.
            let a = k.m.cast(k.b, Cast::SiToFp, a_i, f32t);
            let b = k.m.cast(k.b, Cast::SiToFp, b_i, f32t);
            let f0 = k.m.f32(0.0f32.to_bits());
            let m_half = k.m.bin(k.b, Bin::Mul, a, b);
            let b_zero = k.m.cmp(k.b, pred::OEQ, b, f0);
            let half = k.m.select(k.b, b_zero, f0, m_half);
            let m_full = k.m.bin(k.b, Bin::Mul, a, b);
            let a_zero = k.m.cmp(k.b, pred::OEQ, a, f0);
            let b_zero2 = k.m.cmp(k.b, pred::OEQ, b, f0);
            let either = k.m.bin(k.b, Bin::Or, a_zero, b_zero2);
            let full = k.m.select(k.b, either, f0, m_full);
            let out0 = k.m.cast(k.b, Cast::Bitcast, half, i32t);
            let out1 = k.m.cast(k.b, Cast::Bitcast, full, i32t);
            k.m.call(k.b, k.writes, vec![out0, out1]);
            k.m.terminate(k.b, Term::Ret);
            k.m.optimise(ALL);
            let body = &k.m.blocks[k.b].body;
            let count = |f: fn(&Op) -> bool| body.iter().filter(|&&id| f(&k.m.insts[id as usize].op)).count();
            // (the two products and the zero compares of `b` may merge; each select stays)
            assert_eq!(count(|op| matches!(op, Op::Select(..))), 2, "bits={bits}: both selects must stay");
            assert!(count(|op| matches!(op, Op::Cmp(..))) >= 2, "bits={bits}: compares of a and b must stay");
            k.m.write();
        }
    }

    #[test]
    fn p3c3a_rsqrt_fmax_samplecmp_finiteness_and_post_fold_legacy_mul() {
        struct FloatBitsGuard(Option<u32>);
        impl Drop for FloatBitsGuard {
            fn drop(&mut self) {
                crate::emit::lower::set_test_host_float_bits(self.0);
            }
        }
        let _guard = FloatBitsGuard(crate::emit::lower::set_test_host_float_bits(Some(0)));

        // 1. Extended known_u32_max (Phi, Ubfe, Shl+LShr) & f32 finiteness/nonzero bounds.
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1, k4, k6, k10, k24, k25, k255) = (
            k.m.i32(0),
            k.m.i32(1),
            k.m.i32(4),
            k.m.i32(6),
            k.m.i32(10),
            k.m.i32(24),
            k.m.i32(25),
            k.m.i32(255),
        );
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let y = k.m.call(k.b, k.reads, vec![k0, k1]);
        let cond = k.m.cmp(k.b, pred::NE, x, k0);

        let ter_i32_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t, i32t]);
        k.m.ptr(ter_i32_ty);
        let ter_i32 = k.m.function("dx.op.tertiary.i32", ter_i32_ty, Some(Attr::ReadNone), false);
        let op51 = k.m.i32(51);
        let ubfe6 = k.m.call(k.b, ter_i32, vec![op51, k6, k4, x]);
        let ubfe0 = k.m.call(k.b, ter_i32, vec![op51, k0, k4, x]);
        let shl24 = k.m.bin(k.b, Bin::Shl, x, k24);
        let shl_lshr = k.m.bin(k.b, Bin::LShr, shl24, k24);
        assert_eq!(k.m.known_u32_max(ubfe6, 12), 63);
        assert_eq!(k.m.known_u32_max(ubfe0, 12), 0);
        assert_eq!(k.m.known_u32_max(shl_lshr, 12), 255);

        // Acyclic vs cyclic integer PHI in known_u32_max.
        let b_a = k.m.new_block();
        let b_b = k.m.new_block();
        let b_j = k.m.new_block();
        let b_lp = k.m.new_block();
        k.m.terminate(k.b, Term::CondBr(cond, b_a, b_b));
        k.m.terminate(b_a, Term::Br(b_j));
        k.m.terminate(b_b, Term::Br(b_j));
        let iphi_acyc = k.m.phi(b_j, i32t);
        k.m.set_phi(iphi_acyc, vec![(k10, b_a), (k25, b_b)]);
        k.m.terminate(b_j, Term::Br(b_lp));
        let iphi_cyc = k.m.phi(b_lp, i32t);
        let iphi_next = k.m.bin(b_lp, Bin::Add, iphi_cyc, k1);
        k.m.set_phi(iphi_cyc, vec![(k0, b_j), (iphi_next, b_lp)]);
        k.m.terminate(b_lp, Term::Ret);
        assert_eq!(k.m.known_u32_max(iphi_acyc, 12), 25);
        assert_eq!(k.m.known_u32_max(iphi_cyc, 12), u32::MAX);

        // Float bounds: Rsqrt, FDiv, Sqrt, Exp, Log, Dot3, SampleCmp, UiToFp tightening.
        let unary_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t]);
        k.m.ptr(unary_f32_ty);
        let unary_f32 = k.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
        let bin_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        k.m.ptr(bin_f32_ty);
        let bin_f32 = k.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
        let dot3_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t, f32t, f32t, f32t, f32t]);
        k.m.ptr(dot3_ty);
        let dot3_fn = k.m.function("dx.op.dot3.f32", dot3_ty, Some(Attr::ReadNone), false);
        let res_ret_f32 = k.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
        let scmp_ty = k.m.func_ty(res_ret_f32, vec![i32t, f32t]);
        k.m.ptr(scmp_ty);
        let scmp_fn =
            k.m.function("dx.op.sampleCmpLevelZero.f32", scmp_ty, Some(Attr::ReadOnly), false);

        let f0 = k.m.f32(0.0f32.to_bits());
        let feps = k.m.f32(1e-6f32.to_bits());
        let f1 = k.m.f32(1.0f32.to_bits());
        let f10 = k.m.f32(10.0f32.to_bits());
        let f_unk = k.m.cast(k.b, Cast::Bitcast, x, f32t);
        let f_unk2 = k.m.cast(k.b, Cast::Bitcast, y, f32t);
        let (op7, op21, op23, op24, op25, op35, op36, op55, op65) = (
            k.m.i32(7),
            k.m.i32(21),
            k.m.i32(23),
            k.m.i32(24),
            k.m.i32(25),
            k.m.i32(35),
            k.m.i32(36),
            k.m.i32(55),
            k.m.i32(65),
        );

        let f_sat = k.m.call(k.b, unary_f32, vec![op7, f_unk]);
        let f_fmax_eps = k.m.call(k.b, bin_f32, vec![op35, f_unk, feps]);
        let f_fmax_zero = k.m.call(k.b, bin_f32, vec![op35, f_unk, f0]);
        let f_clamp_pos = k.m.call(k.b, bin_f32, vec![op36, f_fmax_eps, f1]);
        let f_rsqrt_ok = k.m.call(k.b, unary_f32, vec![op25, f_fmax_eps]);
        let f_rsqrt_bad = k.m.call(k.b, unary_f32, vec![op25, f_fmax_zero]);
        let f_div_ok = k.m.bin(k.b, Bin::SDiv, f_sat, f_fmax_eps);
        let f_sqrt_ok = k.m.call(k.b, unary_f32, vec![op24, f_clamp_pos]);
        let f_sqrt_bad = k.m.call(k.b, unary_f32, vec![op24, f_unk]);
        let f_fmin10 = k.m.call(k.b, bin_f32, vec![op36, f_unk, f10]);
        let f_exp_ok = k.m.call(k.b, unary_f32, vec![op21, f_fmin10]);
        let f_exp_bad = k.m.call(k.b, unary_f32, vec![op21, f_unk]);
        let f_log_ok = k.m.call(k.b, unary_f32, vec![op23, f_clamp_pos]);
        let f_dot3 = k.m.call(k.b, dot3_fn, vec![op55, f_sat, f_sat, f_sat, f1, f1, f1]);
        let scmp_ret = k.m.call(k.b, scmp_fn, vec![op65, f_unk]);
        let f_scmp = k.m.extract(k.b, scmp_ret, 0);
        let f_one_plus_sat = k.m.bin(k.b, Bin::Add, f1, f_sat);
        let u8_v = k.m.bin(k.b, Bin::And, x, k255);
        let f_ui_tight = k.m.cast(k.b, Cast::UiToFp, u8_v, f32t);

        assert!(k.m.is_provably_finite_f32(f_rsqrt_ok, 6));
        assert!(!k.m.is_provably_finite_f32(f_rsqrt_bad, 6));
        assert!(k.m.is_provably_finite_f32(f_div_ok, 6));
        assert!(k.m.is_provably_finite_f32(f_sqrt_ok, 6));
        assert!(!k.m.is_provably_finite_f32(f_sqrt_bad, 6));
        assert!(k.m.is_provably_finite_f32(f_exp_ok, 6));
        assert!(!k.m.is_provably_finite_f32(f_exp_bad, 6));
        assert!(k.m.is_provably_finite_f32(f_log_ok, 6));
        assert!(k.m.is_provably_finite_f32(f_dot3, 6));
        assert!(k.m.is_provably_finite_f32(f_scmp, 6));
        assert_eq!(k.m.max_abs_f32(f_ui_tight, 4, &mut Vec::new()), Some(255.0));
        assert!(k.m.is_provably_nonzero_finite_f32(f_clamp_pos));
        assert!(k.m.is_provably_nonzero_finite_f32(f_one_plus_sat));
        assert!(
            !k.m.is_provably_nonzero_finite_f32(f_fmax_eps),
            "unbounded FMax(x, eps) can be +Inf and must not be nonzero-finite"
        );

        // 2. Post-fold legacy_mul cleanup in opt.rs simplify():
        let build_legacy_mul_case = |bits: u32| -> (Module, usize, usize) {
            crate::emit::lower::set_test_host_float_bits(Some(bits));
            let mut k2 = kit();
            let (i32t, f32t) = (k2.m.int(32), k2.m.float());
            let (z0, z1) = (k2.m.i32(0), k2.m.i32(1));
            let a_i = k2.m.call(k2.b, k2.reads, vec![z0, z0]);
            let b_i = k2.m.call(k2.b, k2.reads, vec![z0, z1]);
            let fa = k2.m.cast(k2.b, Cast::Bitcast, a_i, f32t);
            let fb = k2.m.cast(k2.b, Cast::Bitcast, b_i, f32t);

            let unary_f32_ty = k2.m.func_ty(f32t, vec![i32t, f32t]);
            k2.m.ptr(unary_f32_ty);
            let unary_f32 =
                k2.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
            let bin_f32_ty = k2.m.func_ty(f32t, vec![i32t, f32t, f32t]);
            k2.m.ptr(bin_f32_ty);
            let bin_f32 =
                k2.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
            let res_ret_f32 =
                k2.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
            let scmp_ty = k2.m.func_ty(res_ret_f32, vec![i32t, f32t]);
            k2.m.ptr(scmp_ty);
            let scmp_fn = k2.m.function(
                "dx.op.sampleCmpLevelZero.f32",
                scmp_ty,
                Some(Attr::ReadOnly),
                false,
            );

            let f0 = k2.m.f32(0.0f32.to_bits());
            let feps = k2.m.f32(1e-6f32.to_bits());
            let f1 = k2.m.f32(1.0f32.to_bits());
            let (op25, op35, op36, op65) =
                (k2.m.i32(25), k2.m.i32(35), k2.m.i32(36), k2.m.i32(65));

            // Half-finite legacy_mul with provably nonzero-finite factor `clamp(fa, 1e-6, 1.0)`:
            let cl_lo = k2.m.call(k2.b, bin_f32, vec![op35, fa, feps]);
            let cl = k2.m.call(k2.b, bin_f32, vec![op36, cl_lo, f1]);
            let m_half = k2.m.bin(k2.b, Bin::Mul, cl, fb);
            let c_half = k2.m.cmp(k2.b, pred::OEQ, cl, f0);
            let sel_half = k2.m.select(k2.b, c_half, f0, m_half);

            // Full legacy_mul with `rsqrt(FMax(fa, 1e-6))` * `sampleCmp`: both finite!
            let rsq = k2.m.call(k2.b, unary_f32, vec![op25, cl_lo]);
            let scmp_r = k2.m.call(k2.b, scmp_fn, vec![op65, fb]);
            let scmp = k2.m.extract(k2.b, scmp_r, 0);
            let m_full = k2.m.bin(k2.b, Bin::Mul, rsq, scmp);
            let c_a = k2.m.cmp(k2.b, pred::OEQ, rsq, f0);
            let c_b = k2.m.cmp(k2.b, pred::OEQ, scmp, f0);
            let c_or = k2.m.bin(k2.b, Bin::Or, c_a, c_b);
            let sel_full = k2.m.select(k2.b, c_or, f0, m_full);

            let out0 = k2.m.cast(k2.b, Cast::Bitcast, sel_half, i32t);
            let out1 = k2.m.cast(k2.b, Cast::Bitcast, sel_full, i32t);
            k2.m.call(k2.b, k2.writes, vec![out0, out1]);
            k2.m.terminate(k2.b, Term::Ret);
            k2.m.optimise(ALL);
            let selects = k2.m.blocks[k2.b]
                .body
                .iter()
                .filter(|&&id| matches!(k2.m.insts[id as usize].op, Op::Select(..)))
                .count();
            let cmps = k2.m.blocks[k2.b]
                .body
                .iter()
                .filter(|&&id| matches!(k2.m.insts[id as usize].op, Op::Cmp(..)))
                .count();
            k2.m.write();
            (k2.m, selects, cmps)
        };

        // At bits=0: half-finite nonzero-finite folds unconditionally (0 selects for it),
        // while finite*finite (rsqrt * sampleCmp) keeps its 1 select + 2 cmps.
        let (_, sel0, cmp0) = build_legacy_mul_case(0);
        assert_eq!(sel0, 1, "at bits=0, nonzero-finite half-finite folds, finite*finite stays guarded");
        assert_eq!(cmp0, 2);

        // At bits=2 the same: finite factors of unknown sign keep both compares, as
        // `-3 * 0` would be -0 where the select gives +0.
        let (_, sel2, cmp2) = build_legacy_mul_case(2);
        assert_eq!(sel2, 1, "at bits=2, finite*finite of unknown sign must stay guarded");
        assert_eq!(cmp2, 2);
        let _ = f_unk2;
    }

    #[test]
    fn canonical_facts_propagate_flipped_comparisons() {
        let Diamond {
            k: Kit { mut m, writes, .. },
            x,
            y,
            then,
            other,
        } = diamond();
        // Entry branches on `x <u y`.
        // In `then`: `y >u x` is true, `y <=u x` is false.
        let flipped_true = m.cmp(then, pred::IUGT, y, x);
        let flipped_false = m.cmp(then, pred::IULE, y, x);
        let s1 = m.select(then, flipped_true, x, y);
        let s2 = m.select(then, flipped_false, x, y);
        m.call(then, writes, vec![s1, s2]);
        // In `other`: `y <=u x` is true, `y >u x` is false.
        let o1 = m.cmp(other, pred::IULE, y, x);
        let o2 = m.cmp(other, pred::IUGT, y, x);
        let s3 = m.select(other, o1, x, y);
        let s4 = m.select(other, o2, x, y);
        m.call(other, writes, vec![s3, s4]);
        m.optimise(FOLD | FACTS | DEAD);
        assert_eq!(stores(&m, then), [[x, y]]);
        assert_eq!(stores(&m, other), [[x, y]]);
        m.write();
    }

    #[test]
    fn canonical_reuse_dedups_flipped_int_and_float_compares() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);

        let ci1 = m.cmp(b, pred::IULT, x, y);
        let ci2 = m.cmp(b, pred::IUGT, y, x);
        let eq1 = m.cmp(b, pred::EQ, x, y);
        let eq2 = m.cmp(b, pred::EQ, y, x);
        let cf1 = m.cmp(b, pred::OLT, fx, fy);
        let cf2 = m.cmp(b, pred::OGT, fy, fx);
        let uf1 = m.cmp(b, pred::ULT, fx, fy);
        let uf2 = m.cmp(b, pred::UGT, fy, fx);

        let s_int = m.select(b, ci2, x, y);
        let s_eq = m.select(b, eq2, x, y);
        let s_ord = m.select(b, cf2, x, y);
        let s_unord = m.select(b, uf2, x, y);
        m.call(b, writes, vec![s_int, s_eq]);
        m.call(b, writes, vec![s_ord, s_unord]);
        m.terminate(b, Term::Ret);

        m.optimise(REUSE | DEAD);
        let body = &m.blocks[b].body;
        assert_eq!(body.iter().filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..))).count(), 4);
        let cmp_conds: Vec<V> = body
            .iter()
            .filter_map(|&id| match m.insts[id as usize].op {
                Op::Select(c, _, _) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(cmp_conds, vec![ci1, eq1, cf1, uf1]);
        m.write();
    }

    fn eval_float_cmp(p: u8, x_bits: u32, y_bits: u32) -> bool {
        let a = f32::from_bits(x_bits);
        let b = f32::from_bits(y_bits);
        if a.is_nan() || b.is_nan() {
            (p & 8) != 0
        } else {
            (p & 1 != 0 && a == b) || (p & 2 != 0 && a > b) || (p & 4 != 0 && a < b)
        }
    }

    fn eval_int_cmp(p: u8, x: u32, y: u32) -> bool {
        match p {
            pred::EQ => x == y,
            pred::NE => x != y,
            pred::IUGT => x > y,
            pred::IUGE => x >= y,
            pred::IULT => x < y,
            pred::IULE => x <= y,
            pred::SGT => (x as i32) > (y as i32),
            pred::SGE => (x as i32) >= (y as i32),
            pred::SLT => (x as i32) < (y as i32),
            pred::SLE => (x as i32) <= (y as i32),
            _ => panic!("unexpected integer predicate {p}"),
        }
    }

    #[test]
    fn canonical_cmp_preserves_semantics_exhaustively() {
        let float_vals: [u32; 10] = [
            0x7fc0_0001, // +qNaN
            0xffc0_0001, // -qNaN
            0xff80_0000, // -inf
            (-1.0f32).to_bits(),
            0x8000_0000, // -0.0
            0x0000_0000, // +0.0
            0x8000_0001, // -denorm
            0x0000_0001, // +denorm
            1.0f32.to_bits(),
            0x7f80_0000, // +inf
        ];
        for p in 1..=14u8 {
            for (vx, vy) in [(V::Inst(0), V::Inst(1)), (V::Inst(1), V::Inst(0))] {
                let (cp, cx, cy) = canonical_cmp(p, vx, vy);
                let (cp2, cx2, cy2) = canonical_cmp(cp, cx, cy);
                assert_eq!((cp, cx, cy), (cp2, cx2, cy2), "idempotence failed for fcmp {p}");
                for &x in &float_vals {
                    for &y in &float_vals {
                        let (rx, ry) = if vx == V::Inst(0) { (x, y) } else { (y, x) };
                        let (cx_bits, cy_bits) = if cx == vx { (rx, ry) } else { (ry, rx) };
                        assert_eq!(
                            eval_float_cmp(p, rx, ry),
                            eval_float_cmp(cp, cx_bits, cy_bits),
                            "fcmp {p} -> {cp} mismatch on ({x:#x}, {y:#x})"
                        );
                    }
                }
            }
        }
        let int_vals: [u32; 5] = [0, 1, i32::MAX as u32, i32::MIN as u32, u32::MAX];
        for p in pred::EQ..=pred::SLE {
            for (vx, vy) in [(V::Inst(0), V::Inst(1)), (V::Inst(1), V::Inst(0))] {
                let (cp, cx, cy) = canonical_cmp(p, vx, vy);
                let (cp2, cx2, cy2) = canonical_cmp(cp, cx, cy);
                assert_eq!((cp, cx, cy), (cp2, cx2, cy2), "idempotence failed for icmp {p}");
                for &x in &int_vals {
                    for &y in &int_vals {
                        let (rx, ry) = if vx == V::Inst(0) { (x, y) } else { (y, x) };
                        let (cx_bits, cy_bits) = if cx == vx { (rx, ry) } else { (ry, rx) };
                        assert_eq!(
                            eval_int_cmp(p, rx, ry),
                            eval_int_cmp(cp, cx_bits, cy_bits),
                            "icmp {p} -> {cp} mismatch on ({x:#x}, {y:#x})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn opposite_is_exact_negation() {
        let float_vals: [u32; 8] = [
            0x7fc0_0001,
            0xffc0_0000,
            0xff80_0000,
            0x8000_0000,
            0x0000_0000,
            0x8000_0001,
            1.0f32.to_bits(),
            0x7f80_0000,
        ];
        for p in 1..=14u8 {
            let opp = opposite(p);
            for &x in &float_vals {
                for &y in &float_vals {
                    assert_eq!(
                        eval_float_cmp(opp, x, y),
                        !eval_float_cmp(p, x, y),
                        "opposite({p})={opp} failed on ({x:#x}, {y:#x})"
                    );
                }
            }
        }
        let int_vals: [u32; 5] = [0, 1, i32::MAX as u32, i32::MIN as u32, u32::MAX];
        for p in pred::EQ..=pred::SLE {
            let opp = opposite(p);
            for &x in &int_vals {
                for &y in &int_vals {
                    assert_eq!(
                        eval_int_cmp(opp, x, y),
                        !eval_int_cmp(p, x, y),
                        "opposite({p})={opp} failed on ({x:#x}, {y:#x})"
                    );
                }
            }
        }
    }

    #[test]
    fn inst_key_hash_eq_contract_all_cmp_preds() {
        let Kit { mut m, b, reads, .. } = kit();
        let (one, two) = (m.i32(1), m.i32(2));
        let a = m.call(b, reads, vec![one, one]);
        let c = m.call(b, reads, vec![two, two]);
        let preds: Vec<u8> = (1..=14).chain(pred::EQ..=pred::SLE).collect();
        let mut ids = Vec::new();
        for &p in &preds {
            for (x, y) in [(a, c), (c, a), (a, a)] {
                let V::Inst(id) = m.cmp(b, p, x, y) else { unreachable!() };
                ids.push(id);
            }
        }
        let hashes: Vec<u64> = ids
            .iter()
            .map(|&id| inst_key_hash(&m.insts, &m.types, id).expect("cmp keyable"))
            .collect();
        for (i_idx, &id1) in ids.iter().enumerate() {
            for (j_idx, &id2) in ids.iter().enumerate() {
                if inst_key_eq(&m.insts, &m.types, id1, id2) {
                    assert_eq!(
                        hashes[i_idx], hashes[j_idx],
                        "hash mismatch for equal cmp instructions {id1} and {id2}"
                    );
                }
            }
        }
    }

    #[test]
    fn facts_float_else_arm_keeps_ordered_ge() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);
        let cond = m.cmp(b, pred::OLT, fx, fy);
        let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, then, other));
        m.terminate(join, Term::Ret);

        // `then`: `fx <o fy` holds -> `fy >o fx` is true, `fx >=u fy` is false.
        let t_ogt = m.cmp(then, pred::OGT, fy, fx);
        let t_uge = m.cmp(then, pred::UGE, fx, fy);
        let s_t1 = m.select(then, t_ogt, x, y);
        let s_t2 = m.select(then, t_uge, x, y);
        m.call(then, writes, vec![s_t1, s_t2]);
        m.terminate(then, Term::Br(join));

        // `other`: `!(fx <o fy)` does NOT imply `fx >=o fy` (both false on NaN!),
        // so `OGE(fx, fy)` MUST remain; `UGE(fx, fy)` and `ULE(fy, fx)` fold true,
        // `OGT(fy, fx)` folds false.
        let o_oge = m.cmp(other, pred::OGE, fx, fy);
        let o_uge = m.cmp(other, pred::UGE, fx, fy);
        let o_ule = m.cmp(other, pred::ULE, fy, fx);
        let o_ogt = m.cmp(other, pred::OGT, fy, fx);
        let s_keep = m.select(other, o_oge, x, y);
        let s_uge = m.select(other, o_uge, x, y);
        let s_ule = m.select(other, o_ule, x, y);
        let s_ogt = m.select(other, o_ogt, x, y);
        m.call(other, writes, vec![s_keep, s_uge]);
        m.call(other, writes, vec![s_ule, s_ogt]);
        m.terminate(other, Term::Br(join));

        m.optimise(FOLD | FACTS | DEAD);
        assert_eq!(stores(&m, then), [[x, y]]);
        assert_eq!(stores(&m, other), [[s_keep, x], [x, y]]);
        let V::Inst(oge_id) = o_oge else { unreachable!() };
        assert!(m.blocks[other].body.contains(&oge_id));
        m.write();
    }

    #[test]
    fn facts_symmetric_eq_ord_flipped() {
        // Integer `EQ` / `NE` and float `OEQ` / `UNE` plus `ORD` / `UNO`.
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);

        let ceq = m.cmp(b, pred::EQ, x, y);
        let (t1, e1, mid) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(ceq, t1, e1));
        let t_eq = m.cmp(t1, pred::EQ, y, x);
        let t_ne = m.cmp(t1, pred::NE, y, x);
        let s1 = m.select(t1, t_eq, x, y);
        let s2 = m.select(t1, t_ne, x, y);
        m.call(t1, writes, vec![s1, s2]);
        m.terminate(t1, Term::Br(mid));
        let e_ne = m.cmp(e1, pred::NE, y, x);
        let e_eq = m.cmp(e1, pred::EQ, y, x);
        let s3 = m.select(e1, e_ne, x, y);
        let s4 = m.select(e1, e_eq, x, y);
        m.call(e1, writes, vec![s3, s4]);
        m.terminate(e1, Term::Br(mid));

        let foeq = m.cmp(mid, pred::OEQ, fx, fy);
        let (t2, e2, mid2) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(mid, Term::CondBr(foeq, t2, e2));
        let ft_eq = m.cmp(t2, pred::OEQ, fy, fx);
        let ft_une = m.cmp(t2, pred::UNE, fy, fx);
        let fs1 = m.select(t2, ft_eq, x, y);
        let fs2 = m.select(t2, ft_une, x, y);
        m.call(t2, writes, vec![fs1, fs2]);
        m.terminate(t2, Term::Br(mid2));
        let fe_une = m.cmp(e2, pred::UNE, fy, fx);
        let fe_oeq = m.cmp(e2, pred::OEQ, fy, fx);
        let fs3 = m.select(e2, fe_une, x, y);
        let fs4 = m.select(e2, fe_oeq, x, y);
        m.call(e2, writes, vec![fs3, fs4]);
        m.terminate(e2, Term::Br(mid2));

        let cord = m.cmp(mid2, pred::ORD, fx, fy);
        let (t3, e3, exit) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(mid2, Term::CondBr(cord, t3, e3));
        let t_ord = m.cmp(t3, pred::ORD, fy, fx);
        let t_uno = m.cmp(t3, pred::UNO, fy, fx);
        let os1 = m.select(t3, t_ord, x, y);
        let os2 = m.select(t3, t_uno, x, y);
        m.call(t3, writes, vec![os1, os2]);
        m.terminate(t3, Term::Br(exit));
        let e_uno = m.cmp(e3, pred::UNO, fy, fx);
        let e_ord = m.cmp(e3, pred::ORD, fy, fx);
        let os3 = m.select(e3, e_uno, x, y);
        let os4 = m.select(e3, e_ord, x, y);
        m.call(e3, writes, vec![os3, os4]);
        m.terminate(e3, Term::Br(exit));
        m.terminate(exit, Term::Ret);

        m.optimise(FOLD | FACTS | DEAD);
        for blk in [t1, e1, t2, e2, t3, e3] {
            assert_eq!(stores(&m, blk), [[x, y]], "block {blk} failed symmetric facts");
        }
        m.write();
    }

    #[test]
    fn facts_signed_unsigned_not_conflated() {
        let Diamond { k: Kit { mut m, writes, .. }, x, y, then, other } = diamond();
        let sgt = m.cmp(then, pred::SGT, y, x);
        let s = m.select(then, sgt, x, y);
        m.call(then, writes, vec![s, x]);
        m.optimise(FOLD | FACTS | DEAD);
        assert_eq!(stores(&m, then), [[s, x]], "unsigned branch must not fold signed SGT");
        let _ = other;
        m.write();
    }

    #[test]
    fn facts_through_and_or_xor_flipped() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);
        let tr = m.bool(true);

        let ci = m.cmp(b, pred::IULT, x, y);
        let cf = m.cmp(b, pred::OLT, fx, fy);
        let conj = m.bin(b, Bin::And, ci, cf);
        let (then_and, next1, join1) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(conj, then_and, next1));
        let ci_flip = m.cmp(then_and, pred::IUGT, y, x);
        let cf_flip = m.cmp(then_and, pred::OGT, fy, fx);
        let ci_neg = m.cmp(then_and, pred::IULE, y, x);
        let cf_neg = m.cmp(then_and, pred::ULE, fy, fx);
        let sa1 = m.select(then_and, ci_flip, x, y);
        let sa2 = m.select(then_and, cf_flip, x, y);
        let sa3 = m.select(then_and, ci_neg, x, y);
        let sa4 = m.select(then_and, cf_neg, x, y);
        m.call(then_and, writes, vec![sa1, sa2]);
        m.call(then_and, writes, vec![sa3, sa4]);
        m.terminate(then_and, Term::Br(join1));

        let disj = m.bin(next1, Bin::Or, ci, cf);
        let (then_or, else_or) = (m.new_block(), m.new_block());
        m.terminate(next1, Term::CondBr(disj, then_or, else_or));
        m.terminate(then_or, Term::Br(join1));
        let ci_le = m.cmp(else_or, pred::IULE, y, x);
        let cf_ule = m.cmp(else_or, pred::ULE, fy, fx);
        let ci_pos = m.cmp(else_or, pred::IUGT, y, x);
        let cf_pos = m.cmp(else_or, pred::OGT, fy, fx);
        let so1 = m.select(else_or, ci_le, x, y);
        let so2 = m.select(else_or, cf_ule, x, y);
        let so3 = m.select(else_or, ci_pos, x, y);
        let so4 = m.select(else_or, cf_pos, x, y);
        m.call(else_or, writes, vec![so1, so2]);
        m.call(else_or, writes, vec![so3, so4]);
        m.terminate(else_or, Term::Br(join1));

        let inv = m.bin(join1, Bin::Xor, ci, tr);
        let (t_xor, e_xor, exit) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(join1, Term::CondBr(inv, t_xor, e_xor));
        let x_le = m.cmp(t_xor, pred::IULE, y, x);
        let x_gt = m.cmp(t_xor, pred::IUGT, y, x);
        let stx1 = m.select(t_xor, x_le, x, y);
        let stx2 = m.select(t_xor, x_gt, x, y);
        m.call(t_xor, writes, vec![stx1, stx2]);
        m.terminate(t_xor, Term::Br(exit));
        let e_gt = m.cmp(e_xor, pred::IUGT, y, x);
        let e_le = m.cmp(e_xor, pred::IULE, y, x);
        let sex1 = m.select(e_xor, e_gt, x, y);
        let sex2 = m.select(e_xor, e_le, x, y);
        m.call(e_xor, writes, vec![sex1, sex2]);
        m.terminate(e_xor, Term::Br(exit));
        m.terminate(exit, Term::Ret);

        m.optimise(FOLD | FACTS | DEAD);
        assert_eq!(stores(&m, then_and), [[x, x], [y, y]]);
        assert_eq!(stores(&m, else_or), [[x, x], [y, y]]);
        assert_eq!(stores(&m, t_xor), [[x, y]]);
        assert_eq!(stores(&m, e_xor), [[x, y]]);
        m.write();
    }

    #[test]
    fn facts_learn_resolves_replaced_operands() {
        let Kit { mut m, b, reads, writes } = kit();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let x_dup = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let c = m.cmp(b, pred::IULT, x_dup, y);
        let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(c, then, other));
        let t_cmp = m.cmp(then, pred::IUGT, y, x);
        let s_then = m.select(then, t_cmp, x, y);
        m.call(then, writes, vec![s_then, x]);
        m.terminate(then, Term::Br(join));
        let o_cmp = m.cmp(other, pred::IULE, y, x);
        let s_other = m.select(other, o_cmp, x, y);
        m.call(other, writes, vec![s_other, x]);
        m.terminate(other, Term::Br(join));
        m.terminate(join, Term::Ret);

        m.optimise(FOLD | LOADS | FACTS | DEAD);
        assert_eq!(stores(&m, then), [[x, x]]);
        assert_eq!(stores(&m, other), [[x, x]]);
        m.write();
    }

    #[test]
    fn reuse_rejects_wrong_flips() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let x = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);

        let c_ogt = m.cmp(b, pred::OGT, fx, fy);
        let c_ult = m.cmp(b, pred::ULT, fy, fx);
        let c_olt = m.cmp(b, pred::OLT, fx, fy);
        let c_iugt = m.cmp(b, pred::IUGT, x, y);
        let c_sgt = m.cmp(b, pred::SGT, x, y);
        let s1 = m.select(b, c_ogt, x, y);
        let s2 = m.select(b, c_ult, x, y);
        let s3 = m.select(b, c_olt, x, y);
        let s4 = m.select(b, c_iugt, x, y);
        let s5 = m.select(b, c_sgt, x, y);
        m.call(b, writes, vec![s1, s2]);
        m.call(b, writes, vec![s3, s4]);
        m.call(b, writes, vec![s5, x]);
        m.terminate(b, Term::Ret);

        m.optimise(REUSE | DEAD);
        let cmp_count = m.blocks[b]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
            .count();
        assert_eq!(cmp_count, 5, "distinct compare variants must not merge");
        m.write();
    }

    #[test]
    fn reuse_symmetric_const_operand_order() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let one = m.i32(1);
        let k42 = m.i32(42);
        let fk42 = m.f32(42.0f32.to_bits());
        let x = m.call(b, reads, vec![one, one]);
        let fx = m.cast(b, Cast::Bitcast, x, f32t);

        let e1 = m.cmp(b, pred::EQ, k42, x);
        let e2 = m.cmp(b, pred::EQ, x, k42);
        let fe1 = m.cmp(b, pred::OEQ, fk42, fx);
        let fe2 = m.cmp(b, pred::OEQ, fx, fk42);
        let s1 = m.select(b, e1, x, one);
        let s2 = m.select(b, e2, x, one);
        let s3 = m.select(b, fe1, x, one);
        let s4 = m.select(b, fe2, x, one);
        m.call(b, writes, vec![s1, s2]);
        m.call(b, writes, vec![s3, s4]);
        m.terminate(b, Term::Ret);

        m.optimise(REUSE | DEAD);
        let cmp_count = m.blocks[b]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
            .count();
        assert_eq!(cmp_count, 2, "symmetric const/inst EQ and OEQ pairs must merge");
        m.write();
    }

    #[test]
    fn fold_float_self_cmp_untouched() {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let a = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fa = m.cast(b, Cast::Bitcast, a, f32t);

        let i_self = m.cmp(b, pred::EQ, a, a);
        let f_oeq = m.cmp(b, pred::OEQ, fa, fa);
        let f_olt = m.cmp(b, pred::OLT, fa, fa);
        let s_i = m.select(b, i_self, a, y);
        let s_oeq = m.select(b, f_oeq, a, y);
        let s_olt = m.select(b, f_olt, a, y);
        m.call(b, writes, vec![s_i, s_oeq]);
        m.call(b, writes, vec![s_olt, y]);
        m.terminate(b, Term::Ret);

        m.optimise(FOLD | DEAD);
        assert_eq!(stores(&m, b), [[a, s_oeq], [s_olt, y]]);
        m.write();
    }

    #[test]
    fn canonical_reuse_ab_reduces_live_flipped_compares_and_inst_count() {
        let build = || {
            let Kit { mut m, b, reads, writes } = kit();
            let f32t = m.float();
            let (one, two) = (m.i32(1), m.i32(2));
            let a = m.call(b, reads, vec![one, one]);
            let y = m.call(b, reads, vec![two, two]);
            let fa = m.cast(b, Cast::Bitcast, a, f32t);
            let fy = m.cast(b, Cast::Bitcast, y, f32t);

            // Both sides of each equivalent reversed pair (`a < b` vs `b > a`)
            // are consumed by distinct live selects so `DEAD` alone keeps all 8.
            let pairs = [
                (m.cmp(b, pred::SLT, a, y), m.cmp(b, pred::SGT, y, a)),
                (m.cmp(b, pred::IULE, a, y), m.cmp(b, pred::IUGE, y, a)),
                (m.cmp(b, pred::OLT, fa, fy), m.cmp(b, pred::OGT, fy, fa)),
                (m.cmp(b, pred::ULE, fa, fy), m.cmp(b, pred::UGE, fy, fa)),
            ];
            let mut kept = Vec::with_capacity(pairs.len());
            for (c1, c2) in pairs {
                let s1 = m.select(b, c1, a, y);
                let s2 = m.select(b, c2, y, a);
                m.call(b, writes, vec![s1, s2]);
                kept.push(c1);
            }
            m.terminate(b, Term::Ret);
            (m, b, kept)
        };

        let cmp_count = |m: &Module, b: usize| {
            m.blocks[b]
                .body
                .iter()
                .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
                .count()
        };

        let (mut baseline, b_base, _) = build();
        baseline.optimise(DEAD);
        let base_cmps = cmp_count(&baseline, b_base);
        let base_insts = baseline.blocks[b_base].body.len();
        let base_bytes = baseline.write().len();

        let (mut optimized, b_opt, kept) = build();
        optimized.optimise(REUSE | DEAD);
        let opt_cmps = cmp_count(&optimized, b_opt);
        let opt_insts = optimized.blocks[b_opt].body.len();
        let opt_bytes = optimized.write().len();

        assert_eq!(base_cmps, 8);
        assert_eq!(opt_cmps, 4, "all 4 reversed live compare pairs must deduplicate");
        assert_eq!(
            opt_insts,
            base_insts - 4,
            "deduplicating 4 live reversed compares must remove 4 instructions"
        );
        assert!(
            opt_bytes < base_bytes,
            "deduplicated bitcode ({opt_bytes} B) must be smaller than baseline ({base_bytes} B)"
        );

        let select_conds: Vec<V> = optimized.blocks[b_opt]
            .body
            .iter()
            .filter_map(|&id| match optimized.insts[id as usize].op {
                Op::Select(c, _, _) => Some(c),
                _ => None,
            })
            .collect();
        let expected: Vec<V> = kept.into_iter().flat_map(|c| [c, c]).collect();
        assert_eq!(select_conds, expected);
    }
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 175d868 (sprint 5), unchanged: a raw read as
// `Module::coalesce_raw_reads` joins them (SET 1; 2026-12-10).
struct RawRead {
    inst: u32,
    func: u32,
    handle: V,
    align: V,
    terms: Vec<V>,
    offset: u32,
    width: u32,
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"), unchanged: a value
// number for a draw-invariant expression (`Module::place_descriptors`; SET 1; 2026-12-10).
struct DescriptorValue {
    inst: u32,
    common: usize,
    move_to: Option<usize>,
    across_blocks: bool,
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"): vodka's `Key` less its
// `BufferRead` arm (which only vodka's `merge` uses), under its own name: what
// `Module::descriptor_key` gives (SET 1; 2026-12-10).
#[derive(Clone, PartialEq, Eq, Hash)]
enum DescriptorKey {
    Bin(u8, V, V),
    Cast(u8, Ty, V),
    Cmp(u8, V, V),
    Select(V, V, V),
    Extract(V, u32),
    Call(u32, Vec<V>),
    Gep(Ty, V, Vec<V>),
    Load(V),
}

// ==== SHARED HELPERS of the passes ported from vodka (skuza-oss/vodka, GPL-3.0-or-later;
// ==== 513dffb, 175d868, efcd2ae and later, as they stand at v0.5.2): small readers of the
// ==== module that more than one set of passes needs. Unchanged from vodka. Put in ahead of
// ==== the passes so that the sets can be ported side by side: do not edit this block, and add
// ==== no pass here. `allow(dead_code)` goes when the last set is in (2026-12-10).
#[allow(dead_code)]
impl Module {
    fn binary_i32_operands(&self, op: &Op, opcode: i64) -> Option<(V, V)> {
        let Op::Call(f, args) = op else { return None };
        let [code, a, b] = args[..] else {
            return None;
        };
        (self.int_value(code) == Some(opcode) && self.funcs[*f as usize].name == "dx.op.binary.i32")
            .then_some((a, b))
    }

    /// The unsigned input and limit of a DXIL UMin with at least one constant operand.
    fn umin_limit(&self, op: &Op) -> Option<(V, u64)> {
        let (a, b) = self.binary_i32_operands(op, 40)?;
        self.int_k(b)
            .map(|(_, limit)| (a, limit))
            .or_else(|| self.int_k(a).map(|(_, limit)| (b, limit)))
    }

    fn and_mask(&self, v: V, k: u32) -> Option<V> {
        let &Op::Bin(Bin::And, a, b) = self.op_of(v)? else {
            return None;
        };
        [(a, b), (b, a)]
            .into_iter()
            .find_map(|(a, b)| (self.int_k(b) == Some((32, k.into()))).then_some(a))
    }

    fn unary_arg(&self, v: V, name: &str, opcode: i64) -> Option<V> {
        let &[code, x] = self.call_args(v, name)? else {
            return None;
        };
        (self.int_value(code) == Some(opcode)).then_some(x)
    }

    /// A conservative bound for integer address expressions. Stop at unknown
    /// producers and at arithmetic that could wrap at the operand's width.
    fn unsigned_max(&self, v: V, bits: u32, depth: u32) -> u64 {
        if let Some((_, k)) = self.int_k(v) {
            return k;
        }
        let full = mask(bits);
        let V::Inst(i) = v else { return full };
        if depth == 0 {
            return full;
        }
        let bound = |x| self.unsigned_max(x, bits, depth - 1);
        let constant = |x| self.int_k(x).map(|(_, k)| k);
        let op = &self.insts[i as usize].op;
        match *op {
            Op::Bin(Bin::And, a, b) => {
                let a = bound(a);
                if a == 0 { 0 } else { a.min(bound(b)) }
            }
            Op::Bin(Bin::Or | Bin::Xor, a, b) => {
                // The numeric maximum is not itself a mask of possible bits.
                let possible = |x| {
                    constant(x).unwrap_or_else(|| {
                        u64::MAX.checked_shr(bound(x).leading_zeros()).unwrap_or(0)
                    })
                };
                let a = possible(a);
                if a == full { full } else { a | possible(b) }
            }
            Op::Bin(Bin::Add, a, b) => bound(a).saturating_add(bound(b)).min(full),
            Op::Bin(Bin::Mul, a, b) => bound(a).saturating_mul(bound(b)).min(full),
            Op::Bin(Bin::LShr | Bin::Shl, a, b) => {
                let Some(n) = constant(b).filter(|&n| n < u64::from(bits)) else {
                    return full;
                };
                let max = bound(a);
                if matches!(op, Op::Bin(Bin::LShr, ..)) {
                    max >> n
                } else if max <= full >> n {
                    max << n
                } else {
                    full & (full << n)
                }
            }
            Op::Cast(Cast::ZExt, x) => {
                let from = self.int_bits(self.type_of(x)).expect("integer extension");
                self.unsigned_max(x, from, depth - 1)
            }
            Op::Select(c, a, b) => {
                let a_max = if bits == 32 && self.is_heap_view_offset(c, a) {
                    CONSTANTS_REACH
                } else {
                    bound(a)
                };
                if a_max == full {
                    full
                } else {
                    a_max.max(bound(b))
                }
            }
            Op::Phi(ref incoming) if !incoming.is_empty() => {
                // A cycle reaches the depth limit and contributes the full
                // range, unless a mask or clamp on the back edge bounds it.
                let mut max = 0;
                for &(x, _) in incoming {
                    max = max.max(bound(x));
                    if max == full {
                        break;
                    }
                }
                max
            }
            Op::Extract(..) | Op::Cast(Cast::Bitcast, _)
                if self.int_bits(self.type_of(v)) == Some(32)
                    && self.host_table_dword(v) == Some(SLOT_SHIFTS) =>
            {
                12
            }
            Op::Call(f, ref args) => {
                let name = self.funcs[f as usize].name.as_str();
                if name == "dx.op.legacyF32ToF16"
                    && args.first().and_then(|&op| self.int_value(op)) == Some(130)
                {
                    0xFFFF
                } else if name == "dx.op.tertiary.i32"
                    && args.len() == 4
                    && self.int_value(args[0]) == Some(52)
                    && let Some((_, w)) = self.int_k(args[1])
                {
                    let w = (w as u32) & 31;
                    (1u64 << w) - 1
                } else if name == "dx.op.tertiary.i32"
                    && let &[opcode, a, b, c] = args.as_slice()
                    && self.int_value(opcode) == Some(49)
                {
                    bound(a)
                        .saturating_mul(bound(b))
                        .saturating_add(bound(c))
                        .min(full)
                } else if let Some((a, b)) = self.binary_i32_operands(op, 40) {
                    bound(a).min(bound(b))
                } else if let Some((a, b)) = self.binary_i32_operands(op, 39) {
                    bound(a).max(bound(b))
                } else {
                    full
                }
            }
            _ => full,
        }
    }

    fn add_cannot_wrap(&self, a: V, b: V, bits: u32, depth: u32) -> bool {
        self.unsigned_max(a, bits, depth)
            .checked_add(self.unsigned_max(b, bits, depth))
            .is_some_and(|max| max <= mask(bits))
    }

    fn low_bits_zero(&self, v: V, count: u32, depth: u32) -> bool {
        if count == 0 {
            return true;
        }
        if let Some((_, k)) = self.int_k(v) {
            return k.trailing_zeros() >= count;
        }
        if depth == 0 {
            return false;
        }
        let aligned = |x| self.low_bits_zero(x, count, depth - 1);
        match self.op_of(v) {
            Some(&Op::Bin(Bin::Shl, x, s)) => self.int_k(s).is_some_and(|(bits, s)| {
                s < u64::from(bits)
                    && self.low_bits_zero(x, count.saturating_sub(s as u32), depth - 1)
            }),
            Some(&Op::Bin(Bin::Add | Bin::Sub | Bin::Or | Bin::Xor, a, b))
            | Some(&Op::Select(_, a, b)) => aligned(a) && aligned(b),
            Some(&Op::Bin(Bin::And, a, b)) => aligned(a) || aligned(b),
            _ => false,
        }
    }

    fn call_args(&self, v: V, name: &str) -> Option<&[V]> {
        let V::Inst(i) = v else { return None };
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        (self.funcs[*f as usize].name == name).then_some(&args[..])
    }

    /// First register, last register, space and class of an annotated
    /// bound handle. A singleton with its literal index cannot alias a
    /// different binding.
    fn singleton_binding(&self, handle: V) -> Option<(u64, u64, u64)> {
        let [_, bound, _] = self.call_args(handle, "dx.op.annotateHandle")? else {
            return None;
        };
        let [_, V::Const(bind), index, nonuniform] =
            self.call_args(*bound, "dx.op.createHandleFromBinding")?
        else {
            return None;
        };
        let Const::Aggregate(fields) = &self.consts[*bind as usize].1 else {
            return None;
        };
        let reg = |i: usize| self.int_k(V::Const(fields[i])).map(|(_, k)| k);
        if fields.len() != 4
            || self.int_k(*nonuniform) != Some((1, 0))
            || reg(0)? != reg(1)?
            || self.int_k(*index)?.1 != reg(0)?
        {
            return None;
        }
        Some((reg(0)?, reg(2)?, reg(3)?))
    }

    fn host_table_slot(&self, handle: V) -> Option<u8> {
        let (reg, space, class) = self.singleton_binding(handle)?;
        let reg = u8::try_from(reg).ok()?;
        (matches!(reg, SLOT_TABLES | SLOT_SHIFTS | SLOT_MEMORY | SLOT_STRIDES)
            && space == u64::from(ROOT_CBV_SPACE)
            && class == 0)
            .then_some(reg)
    }

    /// For a raw-buffer SRV `dx.op.rawBufferLoad.*` (`ResourceProperties` kind
    /// `11`), returns `(func, args, source_handle)` from `annotateHandle`.
    fn raw_srv_load(&self, i: u32) -> Option<(u32, &[V], V)> {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        if !self.funcs[*f as usize]
            .name
            .starts_with("dx.op.rawBufferLoad.")
        {
            return None;
        }
        let V::Inst(handle) = *args.get(1)? else {
            return None;
        };
        let Op::Call(annotate, a) = &self.insts[handle as usize].op else {
            return None;
        };
        if self.funcs[*annotate as usize].name != "dx.op.annotateHandle" {
            return None;
        }
        let V::Const(props) = *a.get(2)? else {
            return None;
        };
        let Const::Aggregate(words) = &self.consts[props as usize].1 else {
            return None;
        };
        // RawBuffer SRV, no UAV/coherent/ROV flags.
        let src = *a.get(1)?;
        (self.int_k(V::Const(*words.first()?)) == Some((32, 11)))
            .then_some((*f, args.as_slice(), src))
    }

    /// Host-populated read-only root SRV tables (`SLOT_TABLES`, `SLOT_SHIFTS`,
    /// `SLOT_MEMORY`, `SLOT_STRIDES`) in [`ROOT_CBV_SPACE`] are never
    /// written or aliased by shaders, so reads from them are pure.
    fn is_host_table_read(&self, i: u32) -> bool {
        let Some((_, _, V::Inst(create))) = self.raw_srv_load(i) else {
            return false;
        };
        let Op::Call(f, args) = &self.insts[create as usize].op else {
            return false;
        };
        if self.funcs[*f as usize].name != "dx.op.createHandleFromBinding" {
            return false;
        }
        let Some(V::Const(bind)) = args.get(1) else {
            return false;
        };
        let Const::Aggregate(fields) = &self.consts[*bind as usize].1 else {
            return false;
        };
        let [lower, upper, space, kind] = fields.as_slice() else {
            return false;
        };
        let Some((32, slot)) = self.int_k(V::Const(*lower)) else {
            return false;
        };
        let Ok(slot_u8) = u8::try_from(slot) else {
            return false;
        };
        self.int_k(V::Const(*upper)) == Some((32, slot))
            && self.int_k(V::Const(*space)) == Some((32, u64::from(ROOT_CBV_SPACE)))
            && self.int_k(V::Const(*kind)) == Some((8, 0))
            && matches!(
                slot_u8,
                SLOT_TABLES | SLOT_SHIFTS | SLOT_MEMORY | SLOT_STRIDES
            )
    }

    // A block inherits its predecessors' last memory definition only when
    // they all agree. An unvisited back edge starts a new region at the
    // header. A write anywhere on a branch (including a barrier or atomic)
    // therefore cuts reuse through the join. Block and instruction IDs use
    // disjoint ranges.
    fn memory_regions(&self, tree: &Tree, effects: &[Effect]) -> Vec<usize> {
        let n = self.blocks.len();
        let mut entry: Vec<_> = (0..n).collect();
        let mut exit = vec![None; n];
        for &b in &tree.order {
            if let Some((&p, rest)) = tree.preds[b].split_first()
                && let Some(region) = exit[p]
                && rest.iter().all(|&p| exit[p] == Some(region))
            {
                entry[b] = region;
            }
            exit[b] = Some(
                self.blocks[b]
                    .body
                    .iter()
                    .rev()
                    .find(|&&i| self.class(effects, i) == Effect::Writes)
                    .map_or(entry[b], |&i| n + i as usize),
            );
        }
        entry
    }

    fn op_of(&self, v: V) -> Option<&Op> {
        let V::Inst(i) = v else { return None };
        Some(&self.insts[i as usize].op)
    }

    /// The two host tables store dwords, which lowering may read as float
    /// bits. Check the component was enabled and is not the load status.
    fn host_table_dword(&self, mut v: V) -> Option<u8> {
        if let Some(&Op::Cast(Cast::Bitcast, bits)) = self.op_of(v) {
            v = bits;
        }
        let &Op::Extract(load, lane @ 0..=3) = self.op_of(v)? else {
            return None;
        };
        let [_, handle, _, unused, mask, _] = self
            .call_args(load, "dx.op.rawBufferLoad.f32")
            .or_else(|| self.call_args(load, "dx.op.rawBufferLoad.i32"))?
        else {
            return None;
        };
        if !self.undef_value(*unused) || self.int_k(*mask)?.1 & (1 << lane) == 0 {
            return None;
        }
        self.host_table_slot(*handle)
    }

    /// `lower::in_heap` multiplies a tagged table entry by 16 to use its
    /// low 28 bits as a byte offset. The host only sets the tag for bytes
    /// inside its heap view, which is capped at CONSTANTS_REACH.
    fn is_heap_view_offset(&self, condition: V, offset: V) -> bool {
        let word = match self.op_of(condition) {
            Some(&Op::Cmp(pred::SLT, word, zero)) if self.int_k(zero) == Some((32, 0)) => word,
            Some(&Op::Cmp(pred::NE, tag, zero)) if self.int_k(zero) == Some((32, 0)) => {
                let Some(&Op::Bin(Bin::LShr, word, top)) = self.op_of(tag) else {
                    return false;
                };
                if self.int_k(top) != Some((32, 31)) {
                    return false;
                }
                word
            }
            _ => return false,
        };
        let Some(&Op::Bin(Bin::Shl, entry, four)) = self.op_of(offset) else {
            return false;
        };
        word == entry && self.int_k(four) == Some((32, 4)) && self.is_table_entry(word, 4)
    }

    fn is_table_entry(&self, v: V, depth: u32) -> bool {
        if self.host_table_dword(v) == Some(SLOT_TABLES)
            || self
                .int_k(v)
                .is_some_and(|(bits, value)| bits == 32 && value >> 31 == 0)
        {
            return true;
        }
        if depth == 0 {
            return false;
        }
        match self.op_of(v) {
            Some(&Op::Select(_, a, b)) => {
                self.is_table_entry(a, depth - 1) && self.is_table_entry(b, depth - 1)
            }
            Some(Op::Phi(incoming)) => {
                !incoming.is_empty()
                    && incoming
                        .iter()
                        .all(|&(x, _)| self.is_table_entry(x, depth - 1))
            }
            _ => false,
        }
    }

    fn userdata_row(&self, v: V) -> bool {
        matches!(self.call_args(v, "dx.op.cbufferLoadLegacy.i32"), Some([_, h, row])
            if self.singleton_binding(*h) == Some((0, u64::from(USER_DATA_SPACE), 2))
                && self.int_k(*row).is_some())
    }

    /// A literal slot of a table whose start the host supplied in b0.
    /// The host populates these slots for the draw, including slots used
    /// only on one side of a branch. Arbitrary computed indices can rely
    /// on an in-bounds check in the original control flow.
    fn fixed_table_offset(&self, mut at: V) -> bool {
        if let Some((input, limit)) = self.op_of(at).and_then(|op| self.umin_limit(op))
            && self.unsigned_max(input, 32, 6) <= limit
        {
            at = input;
        }
        // Lowering commonly emits `((userdata >> 5) << 2) + 4 * entry` (addition after shift)
        // as well as `((userdata + 32 * entry) >> 5) << 2`.
        if let Some(&Op::Bin(Bin::Add, a, b)) = self.op_of(at) {
            at = if let Some((32, k)) = self.int_k(a)
                && k % 4 == 0
                && k < 0x10_0000
            {
                b
            } else if let Some((32, k)) = self.int_k(b)
                && k % 4 == 0
                && k < 0x10_0000
            {
                a
            } else {
                return false;
            };
        }
        let Some(&Op::Bin(Bin::Shl, index, two)) = self.op_of(at) else {
            return false;
        };
        let Some(&Op::Bin(Bin::LShr, mut byte, five)) = self.op_of(index) else {
            return false;
        };
        if self.int_k(two) != Some((32, 2)) || self.int_k(five) != Some((32, 5)) {
            return false;
        }
        if let Some(&Op::Bin(Bin::Add, a, b)) = self.op_of(byte) {
            byte = if self.int_k(a).is_some() {
                b
            } else if self.int_k(b).is_some() {
                a
            } else {
                return false;
            };
        }
        matches!(self.op_of(byte), Some(&Op::Extract(row, _)) if self.userdata_row(row))
    }

    fn undef_value(&self, v: V) -> bool {
        matches!(v, V::Const(i) if self.consts[i as usize].1 == Const::Undef)
    }

    fn dominates(idom: &[usize], a: usize, mut b: usize) -> bool {
        loop {
            if b == a {
                return true;
            }
            let p = idom[b];
            if p == b || p == usize::MAX {
                return false;
            }
            b = p;
        }
    }

    fn emit_dx_op(
        &mut self,
        block: usize,
        suffix: &str,
        attr: Attr,
        ret: Ty,
        opcode: u32,
        args: &[V],
    ) -> V {
        let i32t = self.int(32);
        let mut params = Vec::with_capacity(args.len() + 1);
        params.push(i32t);
        for &a in args {
            params.push(self.type_of(a));
        }
        let fty = self.func_ty(ret, params);
        self.ptr(fty);
        let fn_v = self.function(&format!("dx.op.{suffix}"), fty, Some(attr), false);
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(self.i32(opcode));
        call_args.extend_from_slice(args);
        self.call(block, fn_v, call_args)
    }


}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, its "pr3145_tests" (larpcity/larp #3145 as vodka
// holds it): the tests of the passes this tree already had, and an interpreter that runs random
// programs before and after every set of passes and compares what they store. The tests of each
// pass ported from vodka join them here with the pass (2026-12-10).
#[cfg(test)]
mod pr3145_tests {
    use super::*;
    use crate::emit::shader::Shader;

    /// `main` with one block and a function of each kind of effect.
    /// (`pub(super)`, as the helpers below: the test modules of the three sets of passes
    /// being ported share them; 2026-12-10.)
    pub(super) struct Kit {
        pub(super) m: Module,
        pub(super) b: usize,
        pub(super) pure: V,
        pub(super) reads: V,
        pub(super) writes: V,
    }

    pub(super) fn kit() -> Kit {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let pure = m.function("dx.op.binary.i32", fty, Some(Attr::ReadNone), false);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            pure,
            reads,
            writes,
        }
    }

    pub(super) fn body(m: &Module, b: usize) -> usize {
        m.blocks[b].body.len()
    }

    #[test]
    fn unread_results_without_effect_are_dropped() {
        let Kit {
            mut m,
            b,
            pure,
            reads,
            writes,
        } = kit();
        let (one, two) = (m.i32(1), m.i32(2));
        let used = m.call(b, reads, vec![one, two]);
        let dead = m.call(b, reads, vec![two, one]);
        let chain = m.bin(b, Bin::Add, dead, one);
        let _unread = m.call(b, pure, vec![chain, two]);
        // A store's result is unread and stays, with what it reads.
        let kept = m.bin(b, Bin::Add, used, two);
        m.call(b, writes, vec![kept, one]);
        m.terminate(b, Term::Ret);
        m.optimise(DEAD);
        assert_eq!(body(&m, b), 3, "the load, the add and the store");
        m.write();
    }

    #[test]
    fn branch_conditions_and_phi_cycles() {
        let Kit {
            mut m,
            b,
            reads,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let (zero, one) = (m.i32(0), m.i32(1));
        let (head, exit) = (m.new_block(), m.new_block());
        m.terminate(b, Term::Br(head));
        // A counter that decides the branch, and a register that only
        // feeds itself round the loop.
        let count = m.phi(head, i32t);
        let idle = m.phi(head, i32t);
        let next = m.bin(head, Bin::Add, count, one);
        let idle_next = m.call(head, reads, vec![idle, one]);
        let more = m.cmp(head, pred::IULT, next, one);
        m.terminate(head, Term::CondBr(more, head, exit));
        m.set_phi(count, vec![(zero, b), (next, head)]);
        m.set_phi(idle, vec![(zero, b), (idle_next, head)]);
        m.call(exit, writes, vec![zero, one]);
        m.terminate(exit, Term::Ret);
        m.optimise(DEAD);
        assert_eq!(m.blocks[head].phis.len(), 1, "the counter");
        assert_eq!(body(&m, head), 2, "the step and the test");
        assert_eq!(body(&m, exit), 1);
        m.write();
    }

    #[test]
    fn wave_operations_have_no_effect_of_their_own() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let first = k.m.function(
            "dx.op.waveReadLaneFirst.i32",
            fty,
            Some(Attr::NoUnwind),
            false,
        );
        let barrier =
            k.m.function("dx.op.barrier", fty, Some(Attr::NoDuplicate), false);
        let one = k.m.i32(1);
        k.m.call(k.b, first, vec![one, one]);
        k.m.call(k.b, barrier, vec![one, one]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(DEAD);
        assert_eq!(body(&k.m, k.b), 1, "the barrier");
        // The declarations nothing calls any more are gone, and the call
        // that stayed names its function by the new number.
        let names: Vec<&str> = k.m.funcs.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["main", "dx.op.barrier"]);
        let Op::Call(f, _) = k.m.insts[k.m.blocks[k.b].body[0] as usize].op else {
            panic!("a call");
        };
        assert_eq!(k.m.funcs[f as usize].name, "dx.op.barrier");
        k.m.write();
    }

    /// The operands of each store left in block `b`.
    pub(super) fn stores(m: &Module, b: usize) -> Vec<Vec<V>> {
        m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match &m.insts[i as usize].op {
                Op::Call(g, args) if m.funcs[*g as usize].name.contains("Store") => {
                    Some(args.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn constants_and_identities_fold() {
        let Kit {
            mut m,
            b,
            reads,
            writes,
            ..
        } = kit();
        let (i32t, f32t) = (m.int(32), m.float());
        let (zero, one, all) = (m.i32(0), m.i32(1), m.i32(u32::MAX));
        let x = m.call(b, reads, vec![one, one]);
        // x + 0, -1 & x, x >> 0, x * 1, x | x: all x.
        let a = m.bin(b, Bin::Add, x, zero);
        let a = m.bin(b, Bin::And, all, a);
        let a = m.bin(b, Bin::LShr, a, zero);
        let a = m.bin(b, Bin::Mul, a, one);
        let a = m.bin(b, Bin::Or, a, a);
        // There and back.
        let f = m.cast(b, Cast::Bitcast, a, f32t);
        let a = m.cast(b, Cast::Bitcast, f, i32t);
        // Constants: (262168 >> 16) & 127 = 4, 7 & 31 = 7, -8 >>s 1 = -4.
        let k = m.i32(262168);
        let sixteen = m.i32(16);
        let k = m.bin(b, Bin::LShr, k, sixteen);
        let k127 = m.i32(127);
        let k = m.bin(b, Bin::And, k, k127);
        let minus8 = m.i32(-8i32 as u32);
        let s = m.bin(b, Bin::AShr, minus8, one);
        // A shift by the width is left alone.
        let k32 = m.i32(32);
        let wide = m.bin(b, Bin::Shl, one, k32);
        // A select between a value and itself, and on a constant.
        let c = m.cmp(b, pred::IULT, zero, one);
        let sel = m.select(b, c, a, wide);
        let same = m.select(b, c, sel, sel);
        m.call(b, writes, vec![same, k]);
        m.call(b, writes, vec![s, wide]);
        m.terminate(b, Term::Ret);
        m.optimise(FOLD | DEAD);
        assert_eq!(body(&m, b), 4, "the read, the wide shift and two stores");
        let four = m.i32(4);
        let minus4 = m.i32(-4i32 as u32);
        let stores = stores(&m, b);
        assert_eq!(stores, [vec![x, four], vec![minus4, wide]]);
        m.write();
    }

    #[test]
    fn float_arithmetic_is_not_folded() {
        let Kit {
            mut m, b, writes, ..
        } = kit();
        let f32t = m.float();
        let fty = m.func_ty(f32t, vec![f32t, f32t]);
        let input = m.function("dx.op.loadInput.f32", fty, Some(Attr::ReadNone), false);
        let (zero, one, two) = (m.f32(0), m.f32(1.0f32.to_bits()), m.f32(2.0f32.to_bits()));
        let x = m.call(b, input, vec![zero, zero]);
        let y = m.call(b, input, vec![one, one]);
        let a = m.bin(b, Bin::Add, x, zero);
        let p = m.bin(b, Bin::Mul, a, one);
        // The same sum the other way round is another instruction.
        let xy = m.bin(b, Bin::Add, x, y);
        let yx = m.bin(b, Bin::Add, y, x);
        // Constants compare here: 1 < 2, and nothing equals a NaN.
        let nan = m.f32(f32::NAN.to_bits());
        let lt = m.cmp(b, pred::OLT, one, two);
        let eq = m.cmp(b, pred::OEQ, nan, nan);
        let une = m.cmp(b, pred::UNE, nan, one);
        let sel = m.select(b, lt, xy, yx);
        let sel = m.select(b, eq, p, sel);
        let sel = m.select(b, une, sel, p);
        m.call(b, writes, vec![sel, p]);
        m.terminate(b, Term::Ret);
        m.optimise(ALL);
        // Two inputs, x + 0.0, * 1.0, x + y and the store: y + x and the
        // selects are gone.
        assert_eq!(body(&m, b), 6);
        assert_eq!(stores(&m, b), [[xy, p]]);
        m.write();
    }

    /// entry: `c = x < y`, branch to `then` or `other`, which join.
    /// (`pub(super)`, as the kit: the sets' test modules share it; 2026-12-10.)
    pub(super) struct Diamond {
        pub(super) k: Kit,
        pub(super) x: V,
        pub(super) y: V,
        pub(super) c: V,
        pub(super) then: usize,
        pub(super) other: usize,
        pub(super) join: usize,
    }

    pub(super) fn diamond() -> Diamond {
        let mut k = kit();
        let (one, two) = (k.m.i32(1), k.m.i32(2));
        let x = k.m.call(k.b, k.reads, vec![one, one]);
        let y = k.m.call(k.b, k.reads, vec![two, two]);
        let c = k.m.cmp(k.b, pred::IULT, x, y);
        let (then, other, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::CondBr(c, then, other));
        k.m.terminate(then, Term::Br(join));
        k.m.terminate(other, Term::Br(join));
        k.m.terminate(join, Term::Ret);
        Diamond {
            k,
            x,
            y,
            c,
            then,
            other,
            join,
        }
    }

    #[test]
    fn a_value_is_reused_below_its_block_and_not_beside_it() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    pure,
                    writes,
                    ..
                },
            x,
            y,
            then,
            other,
            join,
            ..
        } = diamond();
        // The entry's value again in a branch; a branch's value again in
        // the other branch and in the join (neither is on every path).
        let top = m.call(b, pure, vec![x, y]);
        m.call(b, writes, vec![top, top]);
        let again = m.call(then, pure, vec![x, y]);
        let side = m.bin(then, Bin::Add, y, x);
        m.call(then, writes, vec![again, side]);
        let beside = m.bin(other, Bin::Add, x, y);
        m.call(other, writes, vec![beside, beside]);
        let after = m.bin(join, Bin::Add, x, y);
        m.call(join, writes, vec![after, after]);
        m.optimise(REUSE);
        assert_eq!(stores(&m, then), [[top, side]]);
        assert_eq!(body(&m, then), 2);
        assert_eq!(body(&m, other), 2);
        assert_eq!(body(&m, join), 2);
        m.write();
    }

    #[test]
    fn a_branch_taken_says_what_its_condition_is() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            c,
            then,
            other,
            join,
        } = diamond();
        let three = m.i32(3);
        let d = m.call(b, reads, vec![three, three]);
        let d = m.cmp(b, pred::NE, d, three);
        let both = m.bin(b, Bin::And, c, d);
        // Behind the branch: the condition again (a guard), its opposite
        // comparison, and a guarded write.
        let guard = m.bin(then, Bin::And, c, d);
        let old = m.select(then, guard, x, y);
        let not = m.cmp(then, pred::IUGE, x, y);
        let new = m.select(then, not, y, old);
        m.call(then, writes, vec![new, new]);
        let kept = m.select(other, c, x, y);
        m.call(other, writes, vec![kept, kept]);
        // After the join nothing is known.
        let open = m.select(join, c, x, y);
        m.call(join, writes, vec![open, open]);
        m.optimise(FOLD | FACTS);
        // then: select(d, x, y) and the store; other: y is stored.
        assert_eq!(body(&m, then), 2);
        let V::Inst(sel) = stores(&m, then)[0][0] else {
            panic!()
        };
        assert!(matches!(m.insts[sel as usize].op, Op::Select(g, a, z) if (g, a, z) == (d, x, y)));
        assert_eq!(stores(&m, other), [[y, y]]);
        assert_eq!(body(&m, join), 2);
        let _ = both;
        m.write();

        // Both terms of an `and` that held hold behind it.
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            c,
            ..
        } = diamond();
        let three = m.i32(3);
        let d = m.call(b, reads, vec![three, three]);
        let d = m.cmp(b, pred::NE, d, three);
        let both = m.bin(b, Bin::And, c, d);
        let (inner, out) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(both, inner, out));
        let a = m.select(inner, c, x, y);
        let z = m.select(inner, d, a, y);
        m.call(inner, writes, vec![z, z]);
        m.terminate(inner, Term::Br(out));
        // Where the `and` did not hold either term may.
        let w = m.select(out, d, x, y);
        m.call(out, writes, vec![w, w]);
        m.terminate(out, Term::Ret);
        m.optimise(FOLD | FACTS);
        assert_eq!(stores(&m, inner), [[x, x]]);
        assert_eq!(body(&m, out), 2);
        m.write();
    }

    #[test]
    fn a_branch_on_a_constant_goes_one_way() {
        let Diamond {
            k: Kit {
                mut m, b, writes, ..
            },
            x,
            y,
            c,
            then,
            other,
            join,
        } = diamond();
        let i32t = m.int(32);
        // Behind the branch the same test again: its other side is never
        // run, and the join behind it has one value.
        let (deep, never, meet) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(then, Term::CondBr(c, deep, never));
        m.terminate(deep, Term::Br(meet));
        m.call(never, writes, vec![y, y]);
        m.terminate(never, Term::Br(meet));
        let p = m.phi(meet, i32t);
        m.set_phi(p, vec![(x, deep), (y, never)]);
        m.call(meet, writes, vec![p, p]);
        m.terminate(meet, Term::Br(join));
        let q = m.phi(join, i32t);
        m.set_phi(q, vec![(p, meet), (y, other)]);
        m.call(join, writes, vec![q, q]);
        m.optimise(ALL);
        // `then -> deep -> meet` collapses into `then` after `never` is pruned and
        // `simplify_cfg` coalesces the single-predecessor chain straight to `join`.
        assert!(matches!(m.blocks[then].term, Some(Term::Br(t)) if t == join));
        assert_eq!(stores(&m, then), [[x, x]]);
        assert!(m.blocks[meet].phis.is_empty());
        assert_eq!(body(&m, never), 0, "emptied: nothing reaches it");
        let Op::Phi(incoming) = &m.insts[m.blocks[join].phis[0] as usize].op else {
            panic!()
        };
        // (2026-12-11) `other` is empty and has one way in, so upstream LarpCity #5460's
        // `simplify_cfg` (its step 4, single-predecessor empty trampolines into a join) threads
        // the entry's edge straight to `join`: `y` now comes from the entry `b`, not from
        // `other`. Vodka's form of this test (efcd2ae, #3145) was written before that step.
        assert_eq!(incoming, &vec![(x, then), (y, b)]);
        assert!(!m.reached()[other], "the empty `other` is threaded past");
        m.write();
    }

    #[test]
    fn a_read_is_reused_within_its_block_until_a_store() {
        let Diamond {
            k:
                Kit {
                    mut m,
                    b,
                    reads,
                    writes,
                    ..
                },
            x,
            y,
            then,
            ..
        } = diamond();
        let i32t = m.int(32);
        // The entry reads (1, 1) for x: again in the entry it is x; in the
        // next block it is read again.
        let one = m.i32(1);
        let again = m.call(b, reads, vec![one, one]);
        m.call(b, writes, vec![again, y]);
        let after = m.call(b, reads, vec![one, one]);
        let twice = m.call(b, reads, vec![one, one]);
        let sum = m.bin(b, Bin::Add, after, twice);
        m.call(b, writes, vec![sum, sum]);
        let below = m.call(then, reads, vec![one, one]);
        m.call(then, writes, vec![below, below]);
        // A constant buffer cannot change: one load for the function.
        let cfty = m.func_ty(i32t, vec![i32t, i32t]);
        let cb = m.function(
            "dx.op.cbufferLoadLegacy.i32",
            cfty,
            Some(Attr::ReadOnly),
            false,
        );
        let top = m.call(b, cb, vec![one, one]);
        m.call(b, writes, vec![top, top]);
        let under = m.call(then, cb, vec![one, one]);
        m.call(then, writes, vec![under, under]);
        m.optimise(REUSE | LOADS);
        let stores = stores(&m, b);
        assert_eq!(stores[0], [x, y], "the second read is the first");
        let V::Inst(sum) = stores[1][0] else { panic!() };
        assert!(
            matches!(m.insts[sum as usize].op, Op::Bin(Bin::Add, a, z) if a == after && z == after),
            "read again after the store, once"
        );
        assert_eq!(stores[2], [top, top]);
        assert_eq!(
            self::stores(&m, then),
            [vec![below, below], vec![top, top]]
        );
        m.write();
    }

    #[test]

    fn a_join_of_one_value_and_two_equal_joins() {
        let Diamond {
            k: Kit { mut m, writes, .. },
            x,
            y,
            then,
            other,
            join,
            ..
        } = diamond();
        let i32t = m.int(32);
        let one = m.phi(join, i32t);
        m.set_phi(one, vec![(x, then), (x, other)]);
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(x, then), (y, other)]);
        let q = m.phi(join, i32t);
        m.set_phi(q, vec![(y, other), (x, then)]);
        m.call(join, writes, vec![one, p]);
        let sum = m.bin(join, Bin::Add, p, q);
        m.call(join, writes, vec![sum, q]);
        m.optimise(FOLD | REUSE);
        assert_eq!(
            m.blocks[join].phis,
            [match p {
                V::Inst(i) => i,
                _ => unreachable!(),
            }]
        );
        let stores = stores(&m, join);
        assert_eq!(stores[0], [x, p]);
        assert_eq!(stores[1][1], p);
        m.write();
    }

    // ---- the passes against an interpreter, on random programs ----

    /// Runs `m` on `inputs`: the stores it makes, in order (and how it
    /// ended). Reads a value before its definition ran: a panic.
    pub(super) fn run(m: &Module, inputs: &[u32]) -> Vec<(String, Vec<u64>)> {
        let mut vals: Vec<Option<u64>> = vec![None; m.insts.len()];
        let mut memory = [0u64; 16];
        let mut trace = Vec::new();
        let eval = |vals: &[Option<u64>], v: V| -> u64 {
            match v {
                V::Inst(i) => vals[i as usize].expect("a value defined before its use"),
                V::Const(c) => {
                    match (&m.consts[c as usize].1, m.int_bits(m.consts[c as usize].0)) {
                        (Const::Int(x), Some(bits)) => *x as u64 & mask(bits),
                        (Const::Float(bits), _) => u64::from(*bits),
                        _ => 0,
                    }
                }
                _ => panic!("a global or function as a value"),
            }
        };
        let (mut b, mut from) = (0usize, usize::MAX);
        for _ in 0..4000 {
            let blk = &m.blocks[b];
            // Joins take their values together, before any is assigned.
            let joined: Vec<(u32, u64)> = blk
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(incoming) = &m.insts[p as usize].op else {
                        panic!("a join")
                    };
                    let v = incoming
                        .iter()
                        .find(|x| x.1 == from)
                        .expect("a value for the edge taken");
                    (p, eval(&vals, v.0))
                })
                .collect();
            for (p, x) in joined {
                vals[p as usize] = Some(x);
            }
            for &i in &blk.body {
                let inst = &m.insts[i as usize];
                let bits = m.int_bits(inst.ty);
                let float = |x: u64| f32::from_bits(x as u32);
                let r = match &inst.op {
                    Op::Bin(op, x, y) => {
                        let (x, y) = (eval(&vals, *x), eval(&vals, *y));
                        match bits {
                            Some(bits) => {
                                let r = match op {
                                    Bin::Add => x.wrapping_add(y),
                                    Bin::Sub => x.wrapping_sub(y),
                                    Bin::Mul => x.wrapping_mul(y),
                                    Bin::And => x & y,
                                    Bin::Or => x | y,
                                    Bin::Xor => x ^ y,
                                    Bin::Shl => x << y,
                                    Bin::LShr => x >> y,
                                    Bin::AShr => (signed(bits, x) >> y) as u64,
                                    _ => panic!("no divisions here"),
                                };
                                r & mask(bits)
                            }
                            None => {
                                let (x, y) = (float(x), float(y));
                                let r = match op {
                                    Bin::Add => x + y,
                                    Bin::Sub => x - y,
                                    _ => x * y,
                                };
                                u64::from(r.to_bits())
                            }
                        }
                    }
                    Op::Cmp(p, x, y) => {
                        let wide = m.int_bits(m.type_of(*x));
                        let (x, y) = (eval(&vals, *x), eval(&vals, *y));
                        let holds = match wide {
                            Some(bits) => {
                                let (sx, sy) = (signed(bits, x), signed(bits, y));
                                match *p {
                                    pred::EQ => x == y,
                                    pred::NE => x != y,
                                    pred::IUGT => x > y,
                                    pred::IUGE => x >= y,
                                    pred::IULT => x < y,
                                    pred::IULE => x <= y,
                                    pred::SGT => sx > sy,
                                    pred::SGE => sx >= sy,
                                    pred::SLT => sx < sy,
                                    _ => sx <= sy,
                                }
                            }
                            None => {
                                let (x, y) = (float(x), float(y));
                                if x.is_nan() || y.is_nan() {
                                    p & 8 != 0
                                } else {
                                    (p & 1 != 0 && x == y)
                                        || (p & 2 != 0 && x > y)
                                        || (p & 4 != 0 && x < y)
                                }
                            }
                        };
                        u64::from(holds)
                    }
                    Op::Select(c, t, f) => {
                        if eval(&vals, *c) != 0 {
                            eval(&vals, *t)
                        } else {
                            eval(&vals, *f)
                        }
                    }
                    Op::Cast(op, x) => {
                        let from_bits = m.int_bits(m.type_of(*x));
                        let x = eval(&vals, *x);
                        match (op, from_bits, bits) {
                            (Cast::Bitcast, _, _) => x,
                            (Cast::ZExt, _, _) => x,
                            (Cast::SExt, Some(f), Some(t)) => signed(f, x) as u64 & mask(t),
                            (Cast::Trunc, _, Some(t)) => x & mask(t),
                            _ => panic!("a cast the generator does not make"),
                        }
                    }
                    Op::Call(f, args) => {
                        let a: Vec<u64> = args.iter().map(|&v| eval(&vals, v)).collect();
                        let name = m.funcs[*f as usize].name.as_str();
                        match name {
                            "dx.op.loadInput.i32" => {
                                u64::from(inputs[(a[0] ^ a[1]) as usize % inputs.len()])
                            }
                            "dx.op.unaryBits.i32" if a[0] == 31 => {
                                u64::from((a[1] as u32).count_ones())
                            }
                            "dx.op.tertiary.i32" if matches!(a[0], 51 | 52) => {
                                let width = (a[1] as u32) & 31;
                                let offset = (a[2] as u32) & 31;
                                let val = a[3] as u32;
                                let res = if width == 0 {
                                    0
                                } else if width + offset < 32 {
                                    let shl = val << (32 - width - offset);
                                    if a[0] == 51 {
                                        ((shl as i32) >> (32 - width)) as u32
                                    } else {
                                        shl >> (32 - width)
                                    }
                                } else if a[0] == 51 {
                                    ((val as i32) >> offset) as u32
                                } else {
                                    val >> offset
                                };
                                u64::from(res)
                            }
                            "dx.op.binary.i32" => a[0].min(a[1]),
                            "dx.op.cbufferLoadLegacy.i32" => u64::from(
                                inputs[a[0] as usize % inputs.len()].rotate_left(a[1] as u32 & 31),
                            ),
                            "dx.op.bufferLoad.i32" => memory[(a[0] ^ a[1]) as usize % 16],
                            "dx.op.waveReadLaneFirst.i32" => a[0] ^ a[1],
                            _ => {
                                memory[a[0] as usize % 16] = a[1];
                                trace.push((name.to_owned(), a));
                                0
                            }
                        }
                    }
                    _ => panic!("an instruction the generator does not make"),
                };
                vals[i as usize] = Some(r);
            }
            from = b;
            b = match blk.term.expect("a terminator") {
                Term::Ret => {
                    trace.push(("ret".into(), Vec::new()));
                    return trace;
                }
                Term::Br(t) => t,
                Term::CondBr(c, t, f) => {
                    if eval(&vals, c) != 0 {
                        t
                    } else {
                        f
                    }
                }
            };
        }
        trace.push(("still running".into(), Vec::new()));
        trace
    }

    /// A random structured program over a few registers, as the lowering
    /// makes them: every register joined at every join, conditions tested
    /// again behind their branch, values computed again.
    struct Gen {
        k: Kit,
        rng: u64,
        regs: Vec<V>,
        conds: Vec<V>,
        cur: usize,
        input: V,
        table: V,
        wave: V,
        /// The operands of the block's last read (to read the place again,
        /// and to store to it).
        last: Option<(V, V)>,
    }

    impl Gen {
        fn next(&mut self, n: u64) -> u64 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            (self.rng >> 11) % n
        }

        fn reg(&mut self) -> V {
            let n = self.next(self.regs.len() as u64) as usize;
            self.regs[n]
        }

        /// A register or a small constant.
        fn value(&mut self) -> V {
            match self.next(4) {
                0 => {
                    let k = [0u32, 1, 2, 31, u32::MAX, 0x8000_0000, 7][self.next(7) as usize];
                    self.k.m.i32(k)
                }
                _ => self.reg(),
            }
        }

        fn cond(&mut self) -> V {
            let c = self.cur;
            let made = match self.next(6) {
                0 if !self.conds.is_empty() => {
                    let n = self.next(self.conds.len() as u64) as usize;
                    return self.conds[n];
                }
                1 if self.conds.len() > 1 => {
                    let (a, b) = (
                        self.next(self.conds.len() as u64),
                        self.next(self.conds.len() as u64),
                    );
                    let op = [Bin::And, Bin::Or, Bin::Xor][self.next(3) as usize];
                    self.k
                        .m
                        .bin(c, op, self.conds[a as usize], self.conds[b as usize])
                }
                2 if !self.conds.is_empty() => {
                    let n = self.next(self.conds.len() as u64) as usize;
                    let t = self.k.m.bool(true);
                    self.k.m.bin(c, Bin::Xor, self.conds[n], t)
                }
                _ => {
                    let p = pred::EQ + self.next(10) as u8;
                    let (x, y) = (self.reg(), self.value());
                    self.k.m.cmp(c, p, x, y)
                }
            };
            self.conds.push(made);
            made
        }

        fn statement(&mut self) {
            let c = self.cur;
            let d = self.next(self.regs.len() as u64) as usize;
            let i32t = self.k.m.int(32);
            let f32t = self.k.m.float();
            let r = match self.next(14) {
                0..=3 => {
                    let op = [Bin::Add, Bin::Sub, Bin::Mul, Bin::And, Bin::Or, Bin::Xor]
                        [self.next(6) as usize];
                    let (x, y) = (self.value(), self.value());
                    self.k.m.bin(c, op, x, y)
                }
                4 => {
                    let op = [Bin::Shl, Bin::LShr, Bin::AShr][self.next(3) as usize];
                    let x = self.value();
                    let by = self.next(32) as u32;
                    let by = self.k.m.i32(by);
                    self.k.m.bin(c, op, x, by)
                }
                5 | 6 => {
                    // A guarded write: the old value where the guard fails.
                    let g = self.cond();
                    let x = self.value();
                    self.k.m.select(self.cur, g, x, self.regs[d])
                }
                7 => {
                    let (x, y) = (self.value(), self.value());
                    let f = [self.k.pure, self.input, self.table, self.wave][self.next(4) as usize];
                    self.k.m.call(c, f, vec![x, y])
                }
                8 | 9 => {
                    let again = self.next(2) == 0;
                    let (x, y) = match self.last {
                        Some(last) if again => last,
                        _ => (self.value(), self.value()),
                    };
                    self.last = Some((x, y));
                    self.k.m.call(c, self.k.reads, vec![x, y])
                }
                10 => {
                    // A store, half the time to the place read last.
                    let (mut x, y) = (self.value(), self.value());
                    let there = self.next(2) == 0;
                    if let Some((a, b)) = self.last
                        && there
                    {
                        x = self.k.m.bin(c, Bin::Xor, a, b);
                    }
                    self.k.m.call(c, self.k.writes, vec![x, y]);
                    return;
                }
                11 => {
                    // Float arithmetic, read back as bits.
                    let (x, y) = (self.value(), self.value());
                    let (x, y) = (
                        self.k.m.cast(c, Cast::Bitcast, x, f32t),
                        self.k.m.cast(c, Cast::Bitcast, y, f32t),
                    );
                    let op = [Bin::Add, Bin::Sub, Bin::Mul][self.next(3) as usize];
                    let f = self.k.m.bin(c, op, x, y);
                    if self.next(2) == 0 {
                        let p = self.next(16) as u8;
                        let t = self.k.m.cmp(c, p, f, y);
                        self.conds.push(t);
                    }
                    self.k.m.cast(c, Cast::Bitcast, f, i32t)
                }
                12 => {
                    let g = self.cond();
                    self.k.m.cast(self.cur, Cast::ZExt, g, i32t)
                }
                _ => {
                    let x = self.value();
                    let f = self.k.m.cast(c, Cast::Bitcast, x, f32t);
                    self.k.m.cast(c, Cast::Bitcast, f, i32t)
                }
            };
            self.regs[d] = r;
        }

        fn code(&mut self, depth: u32) {
            for _ in 0..1 + self.next(6) {
                match self.next(8) {
                    0 | 1 if depth > 0 => self.branch(depth - 1),
                    2 if depth > 0 => self.repeat(depth - 1),
                    _ => self.statement(),
                }
            }
        }

        /// if / else, every register joined.
        fn branch(&mut self, depth: u32) {
            let c = self.cond();
            let i32t = self.k.m.int(32);
            let (then, other, join) = (
                self.k.m.new_block(),
                self.k.m.new_block(),
                self.k.m.new_block(),
            );
            self.k.m.terminate(self.cur, Term::CondBr(c, then, other));
            let (before, known) = (self.regs.clone(), self.conds.len());
            self.cur = then;
            self.last = None;
            self.code(depth);
            let (then_regs, then_end) = (std::mem::replace(&mut self.regs, before), self.cur);
            self.k.m.terminate(then_end, Term::Br(join));
            self.conds.truncate(known);
            self.cur = other;
            self.last = None;
            if self.next(3) != 0 {
                self.code(depth);
            }
            let other_end = self.cur;
            self.k.m.terminate(other_end, Term::Br(join));
            self.conds.truncate(known);
            for (r, &t) in then_regs.iter().enumerate() {
                let p = self.k.m.phi(join, i32t);
                self.k
                    .m
                    .set_phi(p, vec![(t, then_end), (self.regs[r], other_end)]);
                self.regs[r] = p;
            }
            self.cur = join;
            self.last = None;
        }

        /// A loop that runs at most a few times, every register joined at
        /// its head.
        fn repeat(&mut self, depth: u32) {
            let i32t = self.k.m.int(32);
            let (head, exit) = (self.k.m.new_block(), self.k.m.new_block());
            let before = self.cur;
            self.k.m.terminate(before, Term::Br(head));
            let entering = self.regs.clone();
            let joins: Vec<V> = (0..self.regs.len())
                .map(|_| self.k.m.phi(head, i32t))
                .collect();
            let count = self.k.m.phi(head, i32t);
            self.regs = joins.clone();
            let known = self.conds.len();
            self.cur = head;
            self.last = None;
            self.code(depth);
            let one = self.k.m.i32(1);
            let next = self.k.m.bin(self.cur, Bin::Add, count, one);
            let limit = 1 + self.next(3) as u32;
            let limit = self.k.m.i32(limit);
            let mut more = self.k.m.cmp(self.cur, pred::IULT, next, limit);
            if self.next(2) == 0 {
                let c = self.cond();
                more = self.k.m.bin(self.cur, Bin::And, more, c);
            }
            let latch = self.cur;
            self.k.m.terminate(latch, Term::CondBr(more, head, exit));
            for (r, &p) in joins.iter().enumerate() {
                self.k
                    .m
                    .set_phi(p, vec![(entering[r], before), (self.regs[r], latch)]);
            }
            let zero = self.k.m.i32(0);
            self.k.m.set_phi(count, vec![(zero, before), (next, latch)]);
            self.conds.truncate(known);
            self.cur = exit;
            self.last = None;
        }
    }

    pub(super) fn random_program(seed: u64) -> Module {
        let mut k = kit();
        let i32t = k.m.int(32);
        let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
        let input =
            k.m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
        let table = k.m.function(
            "dx.op.cbufferLoadLegacy.i32",
            fty,
            Some(Attr::ReadOnly),
            false,
        );
        let wave = k.m.function(
            "dx.op.waveReadLaneFirst.i32",
            fty,
            Some(Attr::NoUnwind),
            false,
        );
        let b = k.b;
        let mut g = Gen {
            k,
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            regs: Vec::new(),
            conds: Vec::new(),
            cur: b,
            input,
            table,
            wave,
            last: None,
        };
        for r in 0..5 {
            let (x, y) = (g.k.m.i32(r), g.k.m.i32(r * 3));
            let v = g.k.m.call(b, input, vec![x, y]);
            g.regs.push(v);
        }
        g.code(3);
        g.code(2);
        // Every register is read at the end.
        for r in 0..g.regs.len() {
            let at = g.k.m.i32(r as u32);
            g.k.m.call(g.cur, g.k.writes, vec![at, g.regs[r]]);
        }
        g.k.m.terminate(g.cur, Term::Ret);
        g.k.m
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) c89b114 (sprint 8), its tests of [`GUARDS`]
    // with their helpers (2026-12-10).
    pub(super) fn instruction(m: &Module, v: V) -> &Op {
        let V::Inst(i) = v else {
            panic!("expected an instruction")
        };
        &m.insts[i as usize].op
    }

    #[test]
    fn guarded_selects_fold_through_shared_arithmetic_in_either_arm() {
        for holds in [true, false] {
            let mut m = Module::default();
            let (entry, left, right) = (m.new_block(), m.new_block(), m.new_block());
            let i32t = m.int(32);
            let ptr = m.global("varying", i32t, 3);
            let x = m.load(entry, ptr);
            let zero = m.i32(0);
            let one = m.i32(1);
            let two = m.i32(2);
            let guard = m.cmp(entry, pred::NE, x, zero);
            let choose_path = m.cmp(entry, pred::IUGT, x, two);
            let inner = m.select(entry, guard, x, one);
            let sum = m.bin(entry, Bin::Add, inner, two);
            m.terminate(entry, Term::CondBr(choose_path, left, right));
            let mut results = Vec::new();
            for (b, op) in [(left, Bin::Mul), (right, Bin::Sub)] {
                let v = m.bin(b, op, sum, x);
                let (yes, no) = if holds { (v, x) } else { (x, v) };
                let result = m.select(b, guard, yes, no);
                m.store(b, ptr, result);
                m.terminate(b, Term::Ret);
                results.push(result);
            }
            let values = [0, 1, 2, 3, 0x8000_0000, u32::MAX];
            let evaluate = |m: &Module| {
                values.map(|x| {
                    results
                        .iter()
                        .map(|&v| eval_integer(m, v, x))
                        .collect::<Vec<_>>()
                })
            };
            let expected = evaluate(&m);
            m.optimise(GUARDS | DEAD);

            let chosen = if holds { x } else { one };
            assert!(matches!(instruction(&m, sum), Op::Bin(Bin::Add, v, _) if *v == chosen));
            assert!(matches!(inner, V::Inst(i) if !m.blocks[entry].body.contains(&i)));
            assert_eq!(evaluate(&m), expected);
        }
    }

    #[test]
    fn guarded_selects_preserve_different_demands_effects_and_loop_edges() {
        for consumer in 0..6 {
            let mut s = Shader::new(false);
            let entry = s.entry;
            let ptr = s.m.global("varying", s.t.i32, 3);
            let x = s.m.load(entry, ptr);
            let zero = s.m.i32(0);
            let one = s.m.i32(1);
            let guard = s.m.cmp(entry, pred::NE, x, zero);
            let other_guard = s.m.cmp(entry, pred::SGT, x, one);
            let inner = s.m.select(entry, guard, x, one);
            let sum = s.m.bin(entry, Bin::Add, inner, one);
            let result = s.m.select(entry, guard, sum, x);
            s.m.store(entry, ptr, result);
            let end = match consumer {
                0 => {
                    let result = s.m.select(entry, guard, x, sum);
                    s.m.store(entry, ptr, result);
                    entry
                }
                1 => {
                    let result = s.m.select(entry, other_guard, sum, x);
                    s.m.store(entry, ptr, result);
                    entry
                }
                2 => {
                    s.m.store(entry, ptr, sum);
                    entry
                }
                3 => {
                    let lane = s.op(
                        entry,
                        "waveReadLaneAt.i32",
                        Attr::NoUnwind,
                        s.t.i32,
                        117,
                        &[sum, zero],
                    );
                    let result = s.m.select(entry, guard, lane, x);
                    s.m.store(entry, ptr, result);
                    entry
                }
                4 => {
                    let float = s.m.cast(entry, Cast::Bitcast, sum, s.t.f32);
                    let deriv = s.op(entry, "unary.f32", Attr::ReadNone, s.t.f32, 83, &[float]);
                    let bits = s.m.cast(entry, Cast::Bitcast, deriv, s.t.i32);
                    let result = s.m.select(entry, guard, bits, x);
                    s.m.store(entry, ptr, result);
                    entry
                }
                _ => {
                    let (header, exit) = (s.m.new_block(), s.m.new_block());
                    s.m.terminate(entry, Term::Br(header));
                    let p = s.m.phi(header, s.t.i32);
                    let next = s.m.select(header, guard, sum, p);
                    s.m.set_phi(p, vec![(sum, entry), (next, header)]);
                    s.m.terminate(header, Term::CondBr(other_guard, header, exit));
                    s.m.store(exit, ptr, p);
                    exit
                }
            };
            s.m.terminate(end, Term::Ret);
            s.m.optimise(GUARDS | DEAD);
            assert!(matches!(instruction(&s.m, sum), Op::Bin(Bin::Add, v, _) if *v == inner));
            assert!(matches!(inner, V::Inst(i) if s.m.blocks[entry].body.contains(&i)));
        }
    }

    // Evaluate the small integer graphs emitted by the classification and
    // lane-count tests. A load represents the varying input value.
    pub(super) fn eval_integer(m: &Module, v: V, input: u32) -> u32 {
        if let Some((_, k)) = m.int_k(v) {
            return k as u32;
        }
        let eval = |v| eval_integer(m, v, input);
        match instruction(m, v) {
            Op::Load(_) => input,
            &Op::Cast(Cast::Bitcast, x) => eval(x),
            &Op::Bin(op, a, b) => {
                let (a, b) = (eval(a), eval(b));
                match op {
                    Bin::Add => a.wrapping_add(b),
                    Bin::Sub => a.wrapping_sub(b),
                    Bin::Mul => a.wrapping_mul(b),
                    Bin::And => a & b,
                    Bin::Or => a | b,
                    Bin::Xor => a ^ b,
                    Bin::LShr => a >> b,
                    Bin::AShr => ((a as i32) >> b) as u32,
                    Bin::Shl => a << b,
                    _ => panic!("unexpected binary operation {op:?}"),
                }
            }
            &Op::Cmp(p, a, b) => {
                let (a, b) = (eval(a), eval(b));
                u32::from(match p {
                    pred::EQ => a == b,
                    pred::NE => a != b,
                    pred::IUGE => a >= b,
                    pred::IULT => a < b,
                    _ => panic!("unexpected comparison {p}"),
                })
            }
            &Op::Select(c, a, b) => eval(if eval(c) != 0 { a } else { b }),
            Op::Call(_, args) => match eval(args[0]) {
                code @ 8..=11 => {
                    let f = f32::from_bits(eval(args[1]));
                    u32::from(match code {
                        8 => f.is_nan(),
                        9 => f.is_infinite(),
                        10 => f.is_finite(),
                        11 => f.is_normal(),
                        _ => unreachable!(),
                    })
                }
                31 => eval(args[1]).count_ones(),
                40 => eval(args[1]).min(eval(args[2])),
                op @ (51 | 52) => {
                    let offset = eval(args[2]) & 31;
                    let width = (eval(args[1]) & 31).min(32 - offset);
                    if width == 0 {
                        0
                    } else {
                        let mask = (1u32 << width) - 1;
                        let field = (eval(args[3]) >> offset) & mask;
                        if op == 51 && field >> (width - 1) != 0 {
                            field | !mask
                        } else {
                            field
                        }
                    }
                }
                code => panic!("unexpected DXIL opcode {code}"),
            },
            op => panic!("unexpected instruction {op:?}"),
        }
    }

    // From vodka efcd2ae (#3145): [`GUARDS`] together with the folds of selects under bit
    // casts (2026-12-10).
    #[test]
    fn bitcast_select_and_guarded_select_chains_collapse() {
        let Kit {
            mut m,
            b: entry,
            pure: _,
            reads,
            writes,
        } = kit();
        let f32t = m.float();
        let i32t = m.int(32);
        let zero_i = m.i32(0);
        let one_i = m.i32(1);
        let half_f = m.f32(0.5f32.to_bits());
        let scale_f = m.f32(2.0f32.to_bits());

        let raw_a = m.call(entry, reads, vec![zero_i, zero_i]);
        let raw_b = m.call(entry, reads, vec![one_i, one_i]);
        let cond = m.cmp(entry, pred::NE, raw_a, zero_i);
        let a_f = m.cast(entry, Cast::Bitcast, raw_a, f32t);
        let sel1_i = m.select(entry, cond, raw_a, zero_i);
        let sel1_f = m.cast(entry, Cast::Bitcast, sel1_i, f32t);
        let sum_f = m.bin(entry, Bin::Add, sel1_f, half_f);
        let sum_i = m.cast(entry, Cast::Bitcast, sum_f, i32t);
        let sel2_i = m.select(entry, cond, sum_i, raw_b);
        let sel2_f = m.cast(entry, Cast::Bitcast, sel2_i, f32t);
        let prod_f = m.bin(entry, Bin::Mul, scale_f, sel2_f);
        let prod_i = m.cast(entry, Cast::Bitcast, prod_f, i32t);
        let final_i = m.select(entry, cond, prod_i, zero_i);
        let _ = a_f;
        m.call(entry, writes, vec![final_i, zero_i]);
        m.terminate(entry, Term::Ret);

        let expected: Vec<_> = [(0u32, 7u32), (1065353216, 99)]
            .into_iter()
            .map(|(a, b)| run(&m, &[a, b])[0].1[0])
            .collect();
        m.optimise(ALL);
        let selects = m.blocks[entry]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Select(..)))
            .count();
        assert_eq!(selects, 1, "expected intermediate guarded selects to collapse");
        for ((a, b), want) in [(0u32, 7u32), (1065353216, 99)].into_iter().zip(expected) {
            assert_eq!(run(&m, &[a, b])[0].1[0], want);
        }
    }

    // From vodka efcd2ae (#3145): [`SELECTS`], here with its own bit (2026-12-10).
    #[test]
    fn select_trees_collapse_and_factor_common_guards() {
        let mut m = Module::default();
        let b = m.new_block();
        let i1t = m.int(1);
        let ptr = m.global("in", i1t, 3);
        let [c1, c2, c3, d, x, y] = std::array::from_fn(|_| m.load(b, ptr));
        let fls = m.bool(false);

        // Two branches with duplicated 2-step `select(c2, select(c1, false, v), v)` guards
        let a1 = m.select(b, c1, fls, x);
        let a2 = m.select(b, c2, a1, x);
        let a3 = m.select(b, c3, a2, x);
        let b1 = m.select(b, c1, fls, y);
        let b2 = m.select(b, c2, b1, y);
        let b3 = m.select(b, c3, b2, y);
        let out = m.select(b, d, a3, b3);
        m.store(b, ptr, out);
        m.terminate(b, Term::Ret);

        m.optimise(DEAD | FOLD | REUSE | SELECTS);

        let select_count = m.blocks[b]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Select(..)))
            .count();
        // Original had 7 selects; collapsing + factoring leaves only 2 selects:
        // `select(c3 & c2 & c1, false, select(d, x, y))`!
        assert_eq!(select_count, 2, "7 nested duplicated selects should collapse to 2");
    }

    // From vodka efcd2ae (#3145), with the pass's own bit and the bit left out (2026-12-10).
    // 2026-12-15. A kill affects later stores in its own block only.
    #[test]
    fn discarded_lanes_keep_their_select_for_other_readers() {
        let mut k = kit();
        let m = &mut k.m;
        let b = k.b;
        let word = m.int(32);
        let bit = m.int(1);
        let void = m.void();
        let ft = m.func_ty(void, vec![word, bit]);
        m.ptr(ft);
        let discard = m.function("dx.op.discard", ft, Some(Attr::NoUnwind), false);
        let ft = m.func_ty(void, vec![word; 5]);
        m.ptr(ft);
        let store = m.function("dx.op.storeOutput.i32", ft, Some(Attr::NoUnwind), false);
        let zero = m.i32(0);
        let one = m.i32(1);
        let op = m.i32(82);
        let op_out = m.i32(5);
        let off = m.bool(false);
        let on = m.bool(true);
        let input = m.call(b, k.reads, vec![zero, zero]);
        let cond = m.cmp(b, pred::EQ, input, zero);
        let inv = m.bin(b, Bin::Xor, cond, on);
        let a = m.select(b, cond, one, zero);
        let c = m.select(b, inv, one, zero);
        let output = |m: &mut Module, block, value| m.call(block, store, vec![op_out, zero, zero, zero, value]);
        let pre = output(m, b, a);
        m.call(b, discard, vec![op, off]);
        m.call(b, discard, vec![op, cond]);
        m.call(b, discard, vec![op, cond]);
        let post = output(m, b, a);
        let neg = output(m, b, c);
        let side = m.call(b, k.writes, vec![zero, a]);
        let next = m.new_block();
        let other = output(m, next, a);
        assert!(m.simplify_discarded_outputs());
        assert!(!m.simplify_discarded_outputs());
        let arg = |v: V, n: usize| {
            let Some(Op::Call(_, args)) = m.op_of(v) else { panic!("call") };
            args[n]
        };
        assert_eq!((arg(pre, 4), arg(post, 4), arg(neg, 4)), (a, zero, one));
        assert_eq!((arg(side, 1), arg(other, 4)), (a, a));
        assert_eq!(m.blocks[b].body.iter().filter(|&&id|
            matches!(m.op_of(V::Inst(id)), Some(Op::Call(f, _)) if m.funcs[*f as usize].name == "dx.op.discard")).count(), 1);
    }

    #[test]
    fn redundant_barriers_collapse_unless_separated_by_memory_ops() {
        let build = || {
            let mut k = kit();
            let i32t = k.m.int(32);
            let void = k.m.void();
            let fty = k.m.func_ty(void, vec![i32t, i32t]);
            k.m.ptr(fty);
            let barrier = k
                .m
                .function("dx.op.barrier", fty, Some(Attr::NoDuplicate), false);
            let op80 = k.m.i32(80);
            let m9 = k.m.i32(9);
            let m1 = k.m.i32(1);
            let zero = k.m.i32(0);
            k.m.call(k.b, barrier, vec![op80, m1]);
            k.m.call(k.b, barrier, vec![op80, m9]);
            k.m.call(k.b, barrier, vec![op80, m9]);
            k.m.call(k.b, k.writes, vec![zero, zero]);
            k.m.call(k.b, barrier, vec![op80, m9]);
            k.m.terminate(k.b, Term::Ret);
            k
        };
        let barriers = |k: &Kit| -> Vec<u32> {
            k.m.blocks[k.b]
                .body
                .iter()
                .filter_map(|&idx| k.m.barrier_mode(idx))
                .collect()
        };
        let mut k = build();
        k.m.optimise(DEAD | BARRIERS);
        assert_eq!(barriers(&k), vec![9, 9]);
        k.m.write();
        // (ours) Without the bit every barrier stays.
        let mut k = build();
        k.m.optimise(ALL & !BARRIERS);
        assert_eq!(barriers(&k), vec![1, 9, 9, 9]);
        k.m.write();
    }

    #[test]
    fn every_pass_leaves_what_random_programs_store() {
        let removed = random_programs_keep_their_stores(&[
            DEAD,
            FOLD,
            REUSE,
            FACTS,
            LOADS,
            FIXED,
            // (2026-12-10: the passes ported from vodka so far, each with its bit)
            BARRIERS,
            GUARDS | DEAD,
            GUARDS | DEAD | FOLD | REUSE,
            SELECTS,
            SELECTS | DEAD | FOLD | REUSE,
            FOLD | FACTS,
            FOLD | REUSE | DEAD,
            // (2026-12-10: the passes this tree had before the ports, together)
            DEAD | FOLD | REUSE | FACTS | LOADS | FIXED,
            ALL,
        ]);
        // The programs are of the wasteful kind: the passes find work.
        assert!(removed > 4000, "{removed} instructions removed");
    }

    /// Runs 400 random programs on six inputs as they are and after each set of passes in
    /// `sets`, and checks that every run stores the same; the instructions [`ALL`] removed,
    /// if it is among the sets. (Vodka's test as a function, so that each set of ported
    /// passes can run it over its own bits from its own test module; 2026-12-10.)
    pub(super) fn random_programs_keep_their_stores(sets: &[u32]) -> usize {
        let mut removed = 0;
        for seed in 1..=400u64 {
            let plain = random_program(seed);
            let inputs: Vec<Vec<u32>> = (0..6u32)
                .map(|n| {
                    (0..7u32)
                        .map(|i| match n {
                            0 => 0,
                            1 => i,
                            2 => u32::MAX - i,
                            _ => {
                                (seed as u32 ^ n)
                                    .wrapping_mul(0x9E37_79B9)
                                    .rotate_left(i * 5)
                                    ^ (i << 28)
                            }
                        })
                        .collect()
                })
                .collect();
            let expected: Vec<_> = inputs.iter().map(|i| run(&plain, i)).collect();
            let written: usize = plain
                .blocks
                .iter()
                .map(|b| b.body.len() + b.phis.len())
                .sum();
            for &passes in sets {
                let mut m = random_program(seed);
                m.optimise(passes);
                for (i, want) in inputs.iter().zip(&expected) {
                    assert_eq!(&run(&m, i), want, "seed {seed}, passes {passes}");
                }
                if passes == ALL {
                    let left: usize = m.blocks.iter().map(|b| b.body.len() + b.phis.len()).sum();
                    removed += written - left;
                }
                m.write();
            }
        }
        removed
    }

    /// Vodka's regression test for its fix of `narrow_guarded_selects` (skuza-oss/vodka,
    /// GPL-3.0-or-later, 8c65543, v0.5.5, its #222; ported 2026-12-11 with the fix, for the
    /// user's stretched clothing): when `outer = select(c, mid, 0)` narrows the inner
    /// `mid = select(c, v + 1.5, v)` away, `mid` is dead and `v`'s only live use is the
    /// true arm's add. Visiting the dead `mid` used to rewrite `v = bitcast(select(c, new,
    /// old))` to the false arm's `old`, so the live add read the wrong value.
    #[test]
    fn narrow_guarded_selects_skips_dead_select_sharing_operand_with_live_arm() {
        let Kit {
            mut m,
            b: entry,
            pure: _,
            reads: _,
            writes,
        } = kit();
        let f32t = m.float();
        let i32t = m.int(32);
        let zero_i = m.i32(0);
        let one_i = m.i32(1);
        let two_i = m.i32(2);
        let add_f = m.f32(1.5f32.to_bits());
        // (Ours, 2026-12-11: the cases' values come in through `loadInput`, which `run` reads
        // from its inputs; vodka's reads were buffer loads, which `run` answers from its
        // memory, all zeros before a store, so every case had been the same.)
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);

        let cond_src = m.call(entry, input, vec![zero_i, zero_i]);
        let new_val = m.call(entry, input, vec![one_i, zero_i]);
        let old_val = m.call(entry, input, vec![two_i, zero_i]);
        let cond = m.cmp(entry, pred::NE, cond_src, zero_i);

        let sel1_i = m.select(entry, cond, new_val, old_val);
        let v_f = m.cast(entry, Cast::Bitcast, sel1_i, f32t);
        let updated_f = m.bin(entry, Bin::Add, v_f, add_f);
        let mid_f = m.select(entry, cond, updated_f, v_f);
        let mid_i = m.cast(entry, Cast::Bitcast, mid_f, i32t);
        let outer_i = m.select(entry, cond, mid_i, zero_i);
        m.call(entry, writes, vec![outer_i, zero_i]);
        m.terminate(entry, Term::Ret);

        let cases = [
            [0u32, 2.0f32.to_bits(), 100.0f32.to_bits()],
            [1u32, 2.0f32.to_bits(), 100.0f32.to_bits()],
            [1u32, 0.25f32.to_bits(), 50.0f32.to_bits()],
        ];
        let expected: Vec<_> = cases.iter().map(|c| run(&m, c)[0].1[0]).collect();

        // (Here the pass runs under `SELECTS`, vodka's under `FOLD`: both bits, 2026-12-11.)
        m.optimise(DEAD | FOLD | REUSE | SELECTS);

        for (case, want) in cases.iter().zip(expected) {
            assert_eq!(
                run(&m, case)[0].1[0],
                want,
                "dead inner select must not rewrite shared bitcast operand to false arm"
            );
        }
    }

    /// Ours (2026-12-11), the same fault met here directly. Vodka's case above passes in this
    /// tree even without the fix, as `simplify_select_trees` and this pass's walk reach the
    /// shared value through the live arm first. Here the shared `v` is also read by code no
    /// select guards (a store of its own): `outer` narrows `mid` to its true arm `x`, `mid`
    /// dies, and `v`'s one live use is that store. Visiting the dead `mid` took `v` as read
    /// by its false arm only and rewrote `v = bitcast(select(c, new, old))` to `old`, so the
    /// store wrote `old` where `c` holds. Fails without the fix.
    #[test]
    fn narrow_guarded_selects_leaves_a_value_read_outside_the_dead_select() {
        let Kit {
            mut m,
            b: entry,
            pure: _,
            reads: _,
            writes,
        } = kit();
        let f32t = m.float();
        let i32t = m.int(32);
        let [k0, k1, k2, k3] = [0, 1, 2, 3].map(|k| m.i32(k));
        // (The values come in through `loadInput`, which `run` reads from the case.)
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);

        let cond_src = m.call(entry, input, vec![k0, k0]);
        let new_val = m.call(entry, input, vec![k1, k0]);
        let old_val = m.call(entry, input, vec![k2, k0]);
        let other = m.call(entry, input, vec![k3, k0]);
        let cond = m.cmp(entry, pred::NE, cond_src, k0);

        let sel1 = m.select(entry, cond, new_val, old_val);
        let v_f = m.cast(entry, Cast::Bitcast, sel1, f32t);
        let x_f = m.cast(entry, Cast::Bitcast, other, f32t);
        let mid_f = m.select(entry, cond, x_f, v_f);
        let mid_i = m.cast(entry, Cast::Bitcast, mid_f, i32t);
        let outer = m.select(entry, cond, mid_i, k0);
        m.call(entry, writes, vec![outer, k0]);
        let v_i = m.cast(entry, Cast::Bitcast, v_f, i32t);
        m.call(entry, writes, vec![v_i, k1]);
        m.terminate(entry, Term::Ret);

        let cases = [[0u32, 7, 9, 11], [1, 7, 9, 11], [1, 3, 5, 6]];
        let expected: Vec<_> = cases.iter().map(|c| run(&m, c)).collect();

        // The pass must narrow `outer` (so the case is met), and change nothing the stores see.
        assert!(m.narrow_guarded_selects(), "outer narrows mid to its true arm");

        for (case, want) in cases.iter().zip(expected) {
            assert_eq!(run(&m, case), want, "a value read outside the dead select keeps its arms");
        }
    }
}

// The tests of the three sets of passes being ported from vodka, a module each so that nobody
// meets in one place: each takes vodka's tests of its passes, and runs
// `random_programs_keep_their_stores` over its own bits (2026-12-10).

/// SET 1 (memory and descriptors): WIDE, RAW_READS, NARROW, PLACE, FOUR_LANE, HOIST, DIAMONDS.
#[cfg(test)]
mod set1_tests {
    // (what set 1's tests use, now that every pass of the set is in: the `allow(unused_imports)`
    // of the stubs' time gone, 2026-12-10)
    use super::pr3145_tests::{Kit, instruction, kit, random_program, random_programs_keep_their_stores, run};
    use super::*;
    use super::pr3145_tests::{Diamond, diamond};
    use crate::emit::shader::{SLOT_STRIDES_COUNT, Shader};

    /// The calls of `name` in block `b`, in order. (Vodka's test helper, unchanged; 2026-12-10.)
    fn calls(m: &Module, b: usize, name: &str) -> Vec<V> {
        m.blocks[b]
            .body
            .iter()
            .copied()
            .map(V::Inst)
            .filter(|&v| m.call_args(v, name).is_some())
            .collect()
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later), its tests of the raw load passes (sprints 5
    // and 7, #3145, and PR #142's), with this tree's bits in their calls (2026-12-10).
    fn raw(s: &mut Shader, b: usize, handle: V, address: V, float: bool) -> V {
        let unused = s.m.undef(s.t.i32);
        let one = s.m.i8(1);
        let four = s.m.i32(4);
        let (name, ret) = if float {
            ("rawBufferLoad.f32", s.t.res_ret)
        } else {
            (
                "rawBufferLoad.i32",
                s.m.ty(TypeDef::Struct(
                    Some("dx.types.ResRet.i32".into()),
                    vec![s.t.i32; 5],
                )),
            )
        };
        s.op(
            b,
            name,
            Attr::ReadOnly,
            ret,
            139,
            &[handle, address, unused, one, four],
        )
    }

    #[test]
    fn coalesces_two_three_and_four_raw_dwords_with_original_extracts() {
        for float in [false, true] {
            for width in 2..=4 {
                let mut s = Shader::new(false);
                let b = s.entry;
                let handle = s.root_srv_handle(3);
                let ptr = s.m.global("offset", s.t.i32, 3);
                let at = s.m.load(b, ptr);
                let bound = s.m.i32(0xfffc);
                let base = s.m.bin(b, Bin::And, at, bound);
                let mut reads = Vec::new();
                let mut extracts = Vec::new();
                for n in 0..width {
                    let delta = s.m.i32(4 * n);
                    let at = if n == 0 {
                        base
                    } else {
                        s.m.bin(b, Bin::Add, base, delta)
                    };
                    let read = raw(&mut s, b, handle, at, float);
                    reads.push(read);
                    extracts.push(s.m.extract(b, read, 0));
                }
                s.m.terminate(b, Term::Ret);

                s.m.optimise(LOADS | RAW_READS);

                let name = if float {
                    "dx.op.rawBufferLoad.f32"
                } else {
                    "dx.op.rawBufferLoad.i32"
                };
                assert_eq!(calls(&s.m, b, name), [reads[0]]);
                let mask = s.m.call_args(reads[0], name).unwrap()[4];
                assert_eq!(s.m.int_k(mask), Some((8, (1 << width) - 1)));
                for (n, v) in extracts.into_iter().enumerate() {
                    assert!(matches!(instruction(&s.m, v), Op::Extract(r, lane)
                        if *r == reads[0] && *lane == n as u32));
                }
            }
        }
    }

    #[test]
    fn raw_widening_accepts_or_offsets_only_when_they_cannot_overlap() {
        for aligned in [false, true] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let handle = s.root_srv_handle(3);
            let ptr = s.m.global("offset", s.t.i32, 3);
            let at = s.m.load(b, ptr);
            let bound = s.m.i32(if aligned { 0xfff0 } else { 0xfff8 });
            let base = s.m.bin(b, Bin::And, at, bound);
            let four = s.m.i32(4);
            let eight = s.m.i32(8);
            let twelve = s.m.i32(12);
            let b4 = s.m.bin(b, Bin::Add, base, four);
            let b8 = s.m.bin(b, Bin::Or, eight, base);
            let b12 = s.m.bin(b, Bin::Or, base, twelve);
            let first = raw(&mut s, b, handle, base, false);
            let second = raw(&mut s, b, handle, b4, false);
            let third = raw(&mut s, b, handle, b8, false);
            let fourth = raw(&mut s, b, handle, b12, false);
            let value = s.m.extract(b, fourth, 0);
            s.m.terminate(b, Term::Ret);

            s.m.optimise(LOADS | RAW_READS);

            let name = "dx.op.rawBufferLoad.i32";
            let (remaining, mask, read, lane) = if aligned {
                (vec![first], 15, first, 3)
            } else {
                (vec![first, third, fourth], 3, fourth, 0)
            };
            assert!(!remaining.contains(&second));
            assert_eq!(calls(&s.m, b, name), remaining);
            assert_eq!(
                s.m.int_k(s.m.call_args(first, name).unwrap()[4]),
                Some((8, mask))
            );
            assert!(
                matches!(instruction(&s.m, value), Op::Extract(r, n) if (*r, *n) == (read, lane))
            );
        }
    }

    #[test]
    fn raw_widening_can_continue_through_a_linear_edge_until_a_barrier() {
        for barrier in [false, true] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let next = s.m.new_block();
            let handle = s.root_srv_handle(3);
            let zero = s.m.i32(0);
            let four = s.m.i32(4);
            let first = raw(&mut s, b, handle, zero, false);
            s.m.terminate(b, Term::Br(next));
            if barrier {
                s.op(next, "barrier", Attr::NoDuplicate, s.t.void, 80, &[four]);
            }
            let second = raw(&mut s, next, handle, four, false);
            let a = s.m.extract(next, first, 0);
            let z = s.m.extract(next, second, 0);
            let sum = s.m.bin(next, Bin::Add, a, z);
            let ptr = s.m.global("output", s.t.i32, 3);
            s.m.store(next, ptr, sum);
            s.m.terminate(next, Term::Ret);

            s.m.optimise(FOLD | DEAD | LOADS | RAW_READS);

            assert!(!s.m.reached()[next]);
            let expected = if barrier { vec![first, second] } else { vec![first] };
            assert_eq!(calls(&s.m, b, "dx.op.rawBufferLoad.i32"), expected);
            let component = if barrier { (second, 0) } else { (first, 1) };
            assert!(matches!(instruction(&s.m, z), Op::Extract(r, n) if (*r, *n) == component));
        }
    }

    #[test]
    fn joins_adjacent_masked_reads_and_offsets_each_extract() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let handle = s.root_srv_handle(3);
        let zero = s.m.i32(0);
        let eight = s.m.i32(8);
        let mask2 = s.m.i8(3);
        let reads = [
            raw(&mut s, b, handle, zero, false),
            raw(&mut s, b, handle, eight, false),
        ];
        let mut extracts = Vec::new();
        for read in reads {
            let V::Inst(i) = read else { unreachable!() };
            let Op::Call(_, args) = &mut s.m.insts[i as usize].op else {
                unreachable!()
            };
            args[4] = mask2;
            extracts.push(s.m.extract(b, read, 0));
            extracts.push(s.m.extract(b, read, 1));
        }
        s.m.terminate(b, Term::Ret);

        s.m.optimise(LOADS | RAW_READS);

        let name = "dx.op.rawBufferLoad.i32";
        assert_eq!(calls(&s.m, b, name), [reads[0]]);
        assert_eq!(
            s.m.int_k(s.m.call_args(reads[0], name).unwrap()[4]),
            Some((8, 15))
        );
        for (lane, v) in extracts.into_iter().enumerate() {
            assert!(matches!(instruction(&s.m, v), Op::Extract(r, n)
                if *r == reads[0] && *n == lane as u32));
        }
    }

    #[test]
    fn raw_coalescing_respects_stores_atomics_barriers_and_status() {
        for hazard in 0..5 {
            let mut s = Shader::new(false);
            let b = s.entry;
            let index = s.m.i32(0);
            let four = s.m.i32(4);
            let handle = s.heap_handle(b, index, false, false, (11 | 0x1000, 0));
            let first = raw(&mut s, b, handle, index, true);
            s.m.extract(b, first, 0);
            let ptr = s.m.global("may_alias", s.t.i32, 3);
            match hazard {
                0 => s.m.store(b, ptr, four),
                1 => {
                    s.m.atomic(b, super::super::Rmw::Add, ptr, four);
                }
                2 => {
                    s.op(b, "barrier", Attr::NoDuplicate, s.t.void, 80, &[four]);
                }
                3 => {
                    s.m.extract(b, first, 4);
                }
                _ => {
                    s.m.extract(b, first, 1);
                }
            }
            let second = raw(&mut s, b, handle, four, true);
            s.m.extract(b, second, 0);
            s.m.terminate(b, Term::Ret);

            s.m.optimise(LOADS | RAW_READS);

            assert_eq!(calls(&s.m, b, "dx.op.rawBufferLoad.f32"), [first, second]);
        }
    }

    #[test]
    fn raw_coalescing_does_not_assume_wrapping_or_saturating_adds_are_affine() {
        for bound in [u32::MAX - 3, 0x7fff_fffc] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let handle = s.root_srv_handle(3);
            let ptr = s.m.global("offset", s.t.i32, 3);
            let at = s.m.load(b, ptr);
            let bound = s.m.i32(bound);
            let base = s.m.bin(b, Bin::And, at, bound);
            let four = s.m.i32(4);
            let address = s.m.bin(b, Bin::Add, base, four);
            let a = raw(&mut s, b, handle, base, true);
            let c = raw(&mut s, b, handle, address, true);
            s.m.terminate(b, Term::Ret);

            s.m.optimise(LOADS | RAW_READS);

            assert_eq!(calls(&s.m, b, "dx.op.rawBufferLoad.f32"), [a, c]);
        }
    }

    #[test]
    fn coalesces_guarded_offsets_from_tagged_heap_entries_and_view_shifts() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let table = s.root_srv_handle(SLOT_TABLES);
        let shifts = s.root_srv_handle(SLOT_SHIFTS);
        let zero = s.m.i32(0);
        let two = s.m.i32(2);
        let four = s.m.i32(4);
        let top = s.m.i32(31);
        let last = s.m.i32(SLOT_STRIDES_COUNT - 1);
        let read = raw(&mut s, b, table, zero, true);
        let word = s.m.extract(b, read, 0);
        let word = s.m.cast(b, Cast::Bitcast, word, s.t.i32);
        let tag = s.m.bin(b, Bin::LShr, word, top);
        let in_heap = s.m.cmp(b, pred::NE, tag, zero);
        let heap_offset = s.m.bin(b, Bin::Shl, word, four);
        let index = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[word, last]);
        let address = s.m.bin(b, Bin::Shl, index, two);
        let shift = raw(&mut s, b, shifts, address, true);
        let bias = s.m.extract(b, shift, 0);
        let bias = s.m.cast(b, Cast::Bitcast, bias, s.t.i32);
        let base = s.m.select(b, in_heap, heap_offset, bias);
        let handle = s.heap_handle(b, word, false, false, (11, 0));
        let ptr = s.m.global("offset", s.t.i32, 3);
        let dynamic = s.m.load(b, ptr);
        let mask = s.m.i32(0x7ffc);
        let dynamic = s.m.bin(b, Bin::And, dynamic, mask);
        let mut loads = Vec::new();
        for k in [4, 8, 12, 16] {
            let delta = s.m.i32(k);
            let off = s.m.bin(b, Bin::Add, dynamic, delta);
            let sum = if k == 8 {
                s.m.bin(b, Bin::Add, off, base)
            } else {
                s.m.bin(b, Bin::Add, base, off)
            };
            let wrapped = s.m.cmp(b, pred::IULT, sum, base);
            let guarded = s.m.select(b, wrapped, off, sum);
            let load = raw(&mut s, b, handle, guarded, true);
            loads.push(load);
            s.m.extract(b, load, 0);
        }
        s.m.terminate(b, Term::Ret);

        s.m.optimise(LOADS | RAW_READS);

        let name = "dx.op.rawBufferLoad.f32";
        assert_eq!(calls(&s.m, b, name), [read, shift, loads[0]]);
        assert_eq!(
            s.m.int_k(s.m.call_args(loads[0], name).unwrap()[4]),
            Some((8, 15))
        );
    }

    #[test]
    fn contiguous_scalar_raw_srv_loads_coalesce_unless_separated_by_write() {
        let Diamond {
            k: Kit {
                mut m, b, writes, ..
            },
            x,
            y,
            ..
        } = diamond();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let f32t = m.float();
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ret_ty = m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
        let create_ty = m.func_ty(i32t, vec![i32t, bind_ty, i32t, i1t]);
        let create = m.function(
            "dx.op.createHandleFromBinding",
            create_ty,
            Some(Attr::ReadNone),
            false,
        );
        let ann_ty = m.func_ty(i32t, vec![i32t, i32t, props_ty]);
        let annotate = m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
        let load_ty = m.func_ty(ret_ty, vec![i32t, i32t, i32t, i32t, i8t, i32t]);
        let load = m.function("dx.op.rawBufferLoad.f32", load_ty, Some(Attr::ReadOnly), false);

        let zero = m.i32(0);
        let srv_kind = m.i8(0);
        let bind = m.aggregate(bind_ty, &[zero, zero, zero, srv_kind]);
        let eleven = m.i32(11);
        let props = m.aggregate(props_ty, &[eleven, zero]);
        let op_create = m.i32(217);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let undef = m.undef(i32t);
        let mask1 = m.i8(1);
        let align4 = m.i32(4);
        let non_unif = m.bool(false);
        let raw_h = m.call(b, create, vec![op_create, bind, zero, non_unif]);
        let h = m.call(b, annotate, vec![op_ann, raw_h, props]);

        // Out-of-order base offsets (x + 12, x + 0, x + 8, x + 4) coalesce to one mask=15 load.
        let o12 = m.i32(12);
        let o8 = m.i32(8);
        let o4 = m.i32(4);
        let a12 = m.bin(b, Bin::Add, x, o12);
        let l12 = m.call(b, load, vec![op_load, h, a12, undef, mask1, align4]);
        let l0 = m.call(b, load, vec![op_load, h, x, undef, mask1, align4]);
        let a8 = m.bin(b, Bin::Add, x, o8);
        let l8 = m.call(b, load, vec![op_load, h, a8, undef, mask1, align4]);
        let a4 = m.bin(b, Bin::Add, x, o4);
        let l4 = m.call(b, load, vec![op_load, h, a4, undef, mask1, align4]);
        let e12 = m.extract(b, l12, 0);
        let e0 = m.extract(b, l0, 0);
        let e8 = m.extract(b, l8, 0);
        let e4 = m.extract(b, l4, 0);
        let v12 = m.cast(b, Cast::Bitcast, e12, i32t);
        let v0 = m.cast(b, Cast::Bitcast, e0, i32t);
        let v8 = m.cast(b, Cast::Bitcast, e8, i32t);
        let v4 = m.cast(b, Cast::Bitcast, e4, i32t);
        m.call(b, writes, vec![v0, v4]);
        m.call(b, writes, vec![v8, v12]);

        // Constant offsets separated by a write stay two separate loads.
        let c0 = m.i32(64);
        let c4 = m.i32(68);
        let lc0 = m.call(b, load, vec![op_load, h, c0, undef, mask1, align4]);
        m.call(b, writes, vec![x, y]);
        let lc4 = m.call(b, load, vec![op_load, h, c4, undef, mask1, align4]);
        let ec0 = m.extract(b, lc0, 0);
        let ec4 = m.extract(b, lc4, 0);
        let vc0 = m.cast(b, Cast::Bitcast, ec0, i32t);
        let vc4 = m.cast(b, Cast::Bitcast, ec4, i32t);
        m.call(b, writes, vec![vc0, vc4]);

        // Loads separated by a 1-dword gap (y + 16, y + 24) merge into mask=7 (lanes 0 and 2).
        let o16 = m.i32(16);
        let o24 = m.i32(24);
        let g16 = m.bin(b, Bin::Add, y, o16);
        let g24 = m.bin(b, Bin::Add, y, o24);
        let lg16 = m.call(b, load, vec![op_load, h, g16, undef, mask1, align4]);
        let lg24 = m.call(b, load, vec![op_load, h, g24, undef, mask1, align4]);
        let eg16 = m.extract(b, lg16, 0);
        let eg24 = m.extract(b, lg24, 0);
        let vg16 = m.cast(b, Cast::Bitcast, eg16, i32t);
        let vg24 = m.cast(b, Cast::Bitcast, eg24, i32t);
        m.call(b, writes, vec![vg16, vg24]);

        m.optimise(WIDE | DEAD | FOLD | REUSE);

        let raw_loads: Vec<_> = m.blocks[b]
            .body
            .iter()
            .filter_map(|&id| match &m.insts[id as usize].op {
                Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.rawBufferLoad.f32" => {
                    Some((args[2], m.int_k(args[4]).unwrap().1))
                }
                _ => None,
            })
            .collect();
        assert_eq!(raw_loads, vec![(x, 15), (c0, 1), (c4, 1), (g16, 7)]);
        let lanes: Vec<_> = m.blocks[b]
            .body
            .iter()
            .filter_map(|&id| match m.insts[id as usize].op {
                Op::Extract(V::Inst(_), lane) => Some(lane),
                _ => None,
            })
            .collect();
        assert_eq!(lanes, vec![3, 0, 2, 1, 0, 0, 0, 2]);
    }

    #[test]
    fn raw_load_mask_narrows_trailing_lanes_and_keeps_leading_ones() {
        let mut s = crate::emit::shader::Shader::new(false);
        let b = s.entry;
        let h = s.root_srv_handle(3);
        let undef = s.m.undef(s.t.i32);
        let k4 = s.m.i32(4);
        let k32 = s.m.i32(32);
        let k64 = s.m.i32(64);
        let m15 = s.m.i8(15);

        // Load 1: mask=15 at 32, only lane 0 extracted -> narrows to mask=1 at 32.
        let l0 = s.op(b, "rawBufferLoad.f32", Attr::ReadOnly, s.t.res_ret, 139, &[h, k32, undef, m15, k4]);
        let e0 = s.m.extract(b, l0, 0);

        // Load 2: mask=15 at 64, only lane 2 extracted -> mask=7, still at 64 and still lane 2:
        // the load is not moved forward to 72.
        let l1 = s.op(b, "rawBufferLoad.f32", Attr::ReadOnly, s.t.res_ret, 139, &[h, k64, undef, m15, k4]);
        let e1 = s.m.extract(b, l1, 2);

        let ptr = s.m.global("out", s.t.f32, 3);
        s.m.store(b, ptr, e0);
        s.m.store(b, ptr, e1);
        s.m.terminate(b, Term::Ret);

        // (2026-12-10) This tree's `Shader::op` keeps a raw load's address below 2 GiB with a
        // `UMin`, which nothing folds yet for a literal: the address is that call, not the
        // literal 64 vodka's test reads. What the test is for is that it stays the value it was.
        let at1 = s.m.call_args(l1, "dx.op.rawBufferLoad.f32").unwrap()[2];
        let literal = |m: &Module, at: V| match m.op_of(at).and_then(|op| m.umin_limit(op)) {
            Some((x, _)) => m.int_k(x),
            None => m.int_k(at),
        };
        assert_eq!(literal(&s.m, at1), Some((32, 64)));

        s.m.optimise(DEAD | FOLD | LOADS | RAW_READS | NARROW);

        let args0 = s.m.call_args(l0, "dx.op.rawBufferLoad.f32").unwrap();
        assert_eq!(s.m.int_k(args0[4]), Some((8, 1)));
        let args1 = s.m.call_args(l1, "dx.op.rawBufferLoad.f32").unwrap();
        // (2026-12-11) Upstream LarpCity #5460's walk folds the `UMin` of a literal below the
        // limit to the literal, so the address after `optimise` is the constant 64 itself, no
        // longer the call `at1`: what holds either way is that it still reads 64.
        assert!(args1[2] == at1 || s.m.int_k(args1[2]) == Some((32, 64)), "{:?}", args1[2]);
        assert_eq!(literal(&s.m, args1[2]), Some((32, 64)));
        assert_eq!(s.m.int_k(args1[4]), Some((8, 7)));
        assert!(matches!(s.m.op_of(e1), Some(Op::Extract(src, 2)) if *src == l1));
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"): [`PLACE`] (vodka
    // runs it with `FIXED` alone; here with its own bit). Unchanged otherwise (2026-12-10).
    #[test]
    fn hoists_shared_table_reads_and_uniform_heap_handles_out_of_a_loop() {
        let mut s = Shader::new(false);
        let entry = s.entry;
        let preheader = s.m.new_block();
        let header = s.m.new_block();
        let left = s.m.new_block();
        let right = s.m.new_block();
        let latch = s.m.new_block();
        let exit = s.m.new_block();
        let zero = s.m.i32(0);
        let one = s.m.i32(1);
        let two = s.m.i32(2);
        let five = s.m.i32(5);
        let offset = s.m.i32(64);
        let last = s.m.i32(SLOT_STRIDES_COUNT - 1);
        let udata = s.user_data_handle();
        let table = s.root_srv_handle(SLOT_TABLES);
        let shifts = s.root_srv_handle(SLOT_SHIFTS);
        let i = s.m.phi(header, s.t.i32);
        let condition = s.m.cmp(header, pred::IULT, i, two);
        let next = s.m.bin(latch, Bin::Add, i, one);
        s.m.set_phi(i, vec![(zero, preheader), (next, latch)]);
        s.m.terminate(entry, Term::Br(preheader));
        s.m.terminate(preheader, Term::Br(header));
        s.m.terminate(header, Term::CondBr(condition, left, right));
        s.m.terminate(left, Term::Br(latch));
        s.m.terminate(right, Term::Br(latch));
        let repeat = s.m.cmp(latch, pred::IULT, next, five);
        s.m.terminate(latch, Term::CondBr(repeat, header, exit));
        s.m.terminate(exit, Term::Ret);

        let mut reads = Vec::new();
        for b in [left, right] {
            let row = s.op(
                b,
                "cbufferLoadLegacy.i32",
                Attr::ReadOnly,
                s.t.cbuf_ret,
                59,
                &[udata, zero],
            );
            let base = s.m.extract(b, row, 1);
            let at = s.m.bin(b, Bin::Add, base, offset);
            let slot = s.m.bin(b, Bin::LShr, at, five);
            let address = s.m.bin(b, Bin::Shl, slot, two);
            let slot = raw(&mut s, b, table, address, true);
            let word = s.m.extract(b, slot, 0);
            let index = s.m.cast(b, Cast::Bitcast, word, s.t.i32);
            let clamped = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[index, last]);
            let shift_address = s.m.bin(b, Bin::Shl, clamped, two);
            let shift = raw(&mut s, b, shifts, shift_address, true);
            let shift = s.m.extract(b, shift, 0);
            let shift = s.m.cast(b, Cast::Bitcast, shift, s.t.i32);
            let handle = s.heap_handle(b, index, false, false, (11, 0));
            reads.push(raw(&mut s, b, handle, shift, true));
            let varying = s.m.bin(b, Bin::Add, address, i);
            raw(&mut s, b, table, varying, true);
            s.heap_handle(b, i, false, false, (11, 0));
            s.heap_handle(b, index, false, true, (11, 0));
        }

        s.m.optimise(FIXED | PLACE);

        let m = &s.m;
        assert_eq!(calls(m, preheader, "dx.op.cbufferLoadLegacy.i32").len(), 1);
        assert_eq!(calls(m, preheader, "dx.op.rawBufferLoad.f32").len(), 2);
        let heaps = calls(m, preheader, "dx.op.createHandleFromHeap");
        assert_eq!(heaps.len(), 1);
        let annotations = calls(m, preheader, "dx.op.annotateHandle");
        let annotations: Vec<_> = annotations
            .into_iter()
            .filter(|&a| m.call_args(a, "dx.op.annotateHandle").unwrap()[1] == heaps[0])
            .collect();
        assert_eq!(annotations.len(), 1);
        let first_read = m.call_args(reads[0], "dx.op.rawBufferLoad.f32").unwrap();
        let second_read = m.call_args(reads[1], "dx.op.rawBufferLoad.f32").unwrap();
        assert_eq!(first_read[1], annotations[0]);
        assert_eq!(second_read[1], annotations[0]);
        let shift_load = |args: &[V]| {
            let (address, _) = m.umin_limit(instruction(m, args[2])).unwrap();
            let Op::Cast(Cast::Bitcast, shift) = *instruction(m, address) else {
                panic!("expected a bitcast from the shift table");
            };
            let Op::Extract(load, 0) = *instruction(m, shift) else {
                panic!("expected the shift table's first component");
            };
            load
        };
        assert_eq!(shift_load(first_read), shift_load(second_read));
        for b in [left, right] {
            assert_eq!(calls(m, b, "dx.op.rawBufferLoad.f32").len(), 2);
            assert_eq!(calls(m, b, "dx.op.createHandleFromHeap").len(), 2);
        }
    }

    // cmac-key:sibling-begin
    // cmac-key:new-work-begin tune
    /// 2026-12-25 (the cut plan's X5): a pixel program's loop whose two arms each make a heap handle
    /// of a draw-invariant table word through the AMD host's first-lane read (`shader.rs`
    /// `heap_handle`), as the TL family's light loop does; `PLACE` run inside a tuned scope of the
    /// place knob `place` on an AMD host. The preheader, the two arms, and their buffer reads.
    fn first_lane_loop(place: crate::emit::TunePlace) -> (Module, usize, [usize; 2], Vec<V>) {
        let mut s = Shader::new(true);
        let entry = s.entry;
        let preheader = s.m.new_block();
        let header = s.m.new_block();
        let left = s.m.new_block();
        let right = s.m.new_block();
        let latch = s.m.new_block();
        let exit = s.m.new_block();
        let zero = s.m.i32(0);
        let one = s.m.i32(1);
        let two = s.m.i32(2);
        let five = s.m.i32(5);
        let offset = s.m.i32(64);
        let udata = s.user_data_handle();
        let table = s.root_srv_handle(SLOT_TABLES);
        let i = s.m.phi(header, s.t.i32);
        let condition = s.m.cmp(header, pred::IULT, i, two);
        let next = s.m.bin(latch, Bin::Add, i, one);
        s.m.set_phi(i, vec![(zero, preheader), (next, latch)]);
        s.m.terminate(entry, Term::Br(preheader));
        s.m.terminate(preheader, Term::Br(header));
        s.m.terminate(header, Term::CondBr(condition, left, right));
        s.m.terminate(left, Term::Br(latch));
        s.m.terminate(right, Term::Br(latch));
        let repeat = s.m.cmp(latch, pred::IULT, next, five);
        s.m.terminate(latch, Term::CondBr(repeat, header, exit));
        s.m.terminate(exit, Term::Ret);
        let mut reads = Vec::new();
        for b in [left, right] {
            let row = s.op(b, "cbufferLoadLegacy.i32", Attr::ReadOnly, s.t.cbuf_ret, 59, &[udata, zero]);
            let base = s.m.extract(b, row, 1);
            let at = s.m.bin(b, Bin::Add, base, offset);
            let slot = s.m.bin(b, Bin::LShr, at, five);
            let address = s.m.bin(b, Bin::Shl, slot, two);
            let word = raw(&mut s, b, table, address, true);
            let word = s.m.extract(b, word, 0);
            let index = s.m.cast(b, Cast::Bitcast, word, s.t.i32);
            // (the read `heap_handle` puts there on an AMD host, by hand: the tests' host is not AMD's)
            let first = s.op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, s.t.i32, 118, &[index]);
            let handle = s.heap_handle(b, first, false, false, (11, 0));
            reads.push(raw(&mut s, b, handle, zero, true));
        }
        let knobs = crate::emit::AmdKnobs {
            passes: crate::emit::PassKnobs { place: Some(place), ..crate::emit::PassKnobs::NONE },
            ..crate::emit::AmdKnobs::default()
        };
        // (no DEAD: the reads are not used, as in the test above)
        let passes = FIXED | PLACE;
        crate::emit::tune::test_host(true, true, || crate::emit::tune::with_scope(7, knobs, || s.m.optimise(passes)));
        (s.m, preheader, [left, right], reads)
    }

    /// X5: with place's first-lane form the whole chain (table word, first-lane read, handle) goes
    /// before the loop once, both arms' reads use the one handle, and the first-lane read is kept;
    /// with the one-dword form (what PLACE did before) the first-lane read stops the chain, so each
    /// arm keeps its own read and handle, as without any knob.
    #[test]
    fn the_first_lane_form_moves_a_first_lane_heap_chain_out_of_a_loop_and_keeps_the_read() {
        use crate::emit::TunePlace;
        let rlf = "dx.op.waveReadLaneFirst.i32";
        let heap = "dx.op.createHandleFromHeap";
        let (m, pre, arms, reads) = first_lane_loop(TunePlace::FirstLane);
        assert_eq!(calls(&m, pre, rlf).len(), 1, "one first-lane read, before the loop");
        assert_eq!(calls(&m, pre, heap).len(), 1, "one handle, before the loop");
        for b in arms {
            assert!(calls(&m, b, rlf).is_empty() && calls(&m, b, heap).is_empty());
        }
        let handle = |r: V| m.call_args(r, "dx.op.rawBufferLoad.f32").unwrap()[1];
        assert_eq!(handle(reads[0]), handle(reads[1]), "both arms read through the one handle");
        // The handle's index is still the first-lane read's value (through the heap clamp, if any).
        let index = m.call_args(calls(&m, pre, heap)[0], heap).unwrap()[1];
        let index = m.op_of(index).and_then(|op| m.binary_i32_operands(op, 40)).map_or(index, |(a, _)| a);
        assert!(m.wave_rlf_arg(index).is_some(), "the handle is made of the first-lane read");
        // The black box's counts (the tests' programs have no hash: 0): one placed, one merged into it.
        let note = crate::emit::tune_first_lane_note(0).unwrap();
        assert_eq!((note.placed, note.merged, note.left), (1, 1, 0));

        let (m, pre, arms, _) = first_lane_loop(TunePlace::OneDword);
        assert!(calls(&m, pre, rlf).is_empty() && calls(&m, pre, heap).is_empty());
        for b in arms {
            assert_eq!(calls(&m, b, rlf).len(), 1);
            assert_eq!(calls(&m, b, heap).len(), 1);
        }
    }

    /// 2026-12-25 (the cut plan's PO-K1 step 3): the bilateral grid's loop in small. A texel read of
    /// a view made before the loop, at literal coordinates, in the bounds-guarded block of a loop
    /// that adds into group memory, and arithmetic made of it. `form`: the view's properties, and
    /// what else the guarded block does (0 nothing, 1 a texture store, 2 the read's coordinate is
    /// the loop's counter). Run inside a tuned scope of `hoist` on an AMD host; the preheader's
    /// and the guarded block's texel reads and products after the clean-up.
    fn view_read_loop(hoist: crate::emit::TuneHoist, props: (u32, u32), form: u8) -> [usize; 4] {
        let mut s = Shader::new(false);
        let entry = s.entry;
        let preheader = s.m.new_block();
        let header = s.m.new_block();
        let guarded = s.m.new_block();
        let latch = s.m.new_block();
        let exit = s.m.new_block();
        let (zero, one, two, eight) = (s.m.i32(0), s.m.i32(1), s.m.i32(2), s.m.i32(8));
        let undef = s.m.undef(s.t.i32);
        let lds = s.m.global("lds", s.t.i32, 3);
        let index = s.op(entry, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[zero]);
        let view = s.heap_handle(entry, index, false, false, props);
        let bound = s.op(entry, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[one]);
        let scale = s.m.cast(entry, Cast::Bitcast, bound, s.t.f32);
        s.m.terminate(entry, Term::Br(preheader));
        s.m.terminate(preheader, Term::Br(header));
        let i = s.m.phi(header, s.t.i32);
        let inside = s.m.cmp(header, pred::IULT, i, bound);
        s.m.terminate(header, Term::CondBr(inside, guarded, latch));
        let at = if form == 2 { i } else { two };
        let texel = s.op(guarded, "textureLoad.f32", Attr::ReadOnly, s.t.res_ret, 66, &[view, zero, at, zero, undef, undef, undef, undef]);
        let x = s.m.extract(guarded, texel, 0);
        let product = s.m.bin(guarded, Bin::Mul, x, scale);
        let bits = s.m.cast(guarded, Cast::Bitcast, product, s.t.i32);
        s.m.atomic(guarded, super::super::Rmw::Add, lds, bits);
        if form == 1 {
            let out = s.heap_handle(entry, one, false, false, (2 | 0x1000, 0));
            let void = s.m.void();
            s.op(guarded, "textureStore.f32", Attr::NoUnwind, void, 67, &[out, zero, zero, undef, product, product, product, product]);
        }
        s.m.terminate(guarded, Term::Br(latch));
        let next = s.m.bin(latch, Bin::Add, i, one);
        s.m.set_phi(i, vec![(zero, preheader), (next, latch)]);
        let repeat = s.m.cmp(latch, pred::IULT, next, eight);
        s.m.terminate(latch, Term::CondBr(repeat, header, exit));
        s.m.terminate(exit, Term::Ret);
        let knobs = crate::emit::AmdKnobs {
            passes: crate::emit::PassKnobs { hoist: Some(hoist), ..crate::emit::PassKnobs::NONE },
            ..crate::emit::AmdKnobs::default()
        };
        crate::emit::tune::test_host(true, true, || crate::emit::tune::with_scope(7, knobs, || s.m.optimise(REUSE | HOIST)));
        let m = &s.m;
        let muls = |b: usize| m.blocks[b].body.iter().filter(|&&id| matches!(m.insts[id as usize].op, Op::Bin(Bin::Mul, ..))).count();
        let load = "dx.op.textureLoad.f32";
        [calls(m, preheader, load).len(), calls(m, guarded, load).len(), muls(preheader), muls(guarded)]
    }

    /// PO-K1 step 3: with hoist's view-read form the read of a shader-resource texture goes
    /// before the loop with what is made of it; plain HOIST keeps it in the guarded block (a read
    /// moves only from the header there, and a texel read is not pure to it), and so does the
    /// view-read form where the loop writes a texture, where the view is an unordered-access one,
    /// or where the coordinate changes from pass to pass.
    #[test]
    fn the_view_read_form_moves_a_shader_resource_texel_read_out_of_a_loop() {
        use crate::emit::TuneHoist;
        let srv = (2, 0);
        assert_eq!(view_read_loop(TuneHoist::AllViews, srv, 0), [1, 0, 1, 0], "the read and its product before the loop");
        let note = crate::emit::tune_view_read_note(0).unwrap();
        assert_eq!((note.reads, note.moves), (1, 1));
        assert_eq!(view_read_loop(TuneHoist::All, srv, 0), [0, 1, 0, 1], "plain hoist: no texel read moves");
        assert_eq!(view_read_loop(TuneHoist::AllViews, srv, 1), [0, 1, 0, 1], "the loop writes a texture");
        assert_eq!(view_read_loop(TuneHoist::AllViews, (2 | 0x1000, 0), 0), [0, 1, 0, 1], "an unordered-access view");
        assert_eq!(view_read_loop(TuneHoist::AllViews, (11, 0), 0), [0, 1, 0, 1], "a raw buffer is not a texture");
        assert_eq!(view_read_loop(TuneHoist::AllViews, srv, 2), [0, 1, 0, 1], "a coordinate made in the loop");
    }

    /// 2026-12-25 (the cut plan's PO-K8): CS_ReconstructSurfaces' splat in small. Two umax sites of
    /// one value, each behind its own branch: `T` at `(umin(x, C), y)` in the first diamond, `S` at
    /// `(umin(x + 1, C), y)` in the second, `x + 1` and `S`'s guard made in the first join.
    /// `form`: 0 as such, 1 `S` on another view, 2 `S` two columns on, 3 `S` of another value, 4
    /// `S`'s block returns (the other way empty blocks to a return).
    /// Run in a tuned scope of `knobs` on a host of `amd`; what the module then holds: the
    /// entry's cross-lane reads, whether `T`'s value is a select, whether `S`'s branch changed.
    fn splat(knobs: crate::emit::AmdKnobs, amd: bool, form: u8) -> (usize, bool, bool) {
        let mut s = Shader::new(false);
        let entry = s.entry;
        let (a1, skip1, j1, a2, skip2, j2) =
            (s.m.new_block(), s.m.new_block(), s.m.new_block(), s.m.new_block(), s.m.new_block(), s.m.new_block());
        let (zero, one, two, seven) = (s.m.i32(0), s.m.i32(1), s.m.i32(2), s.m.i32(7));
        let clamp = s.m.i32(2_147_483_584);
        let undef = s.m.undef(s.t.i32);
        let x = s.op(entry, "threadId.i32", Attr::ReadNone, s.t.i32, 93, &[zero]);
        let y = s.op(entry, "threadId.i32", Attr::ReadNone, s.t.i32, 93, &[one]);
        let v = s.op(entry, "threadId.i32", Attr::ReadNone, s.t.i32, 93, &[two]);
        let w = s.m.bin(entry, Bin::Xor, v, seven);
        let index = s.op(entry, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[zero]);
        let other = s.m.bin(entry, Bin::Add, index, one);
        let c1 = s.m.cmp(entry, pred::SLT, x, y);
        s.m.terminate(entry, Term::CondBr(c1, skip1, a1));
        let uav = (4098, 261);
        let h1 = s.heap_handle(a1, index, false, false, uav);
        let col = s.op(a1, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[x, clamp]);
        s.op(a1, "atomicBinOp.i32", Attr::NoUnwind, s.t.i32, 78, &[h1, seven, col, y, undef, v]);
        s.m.terminate(a1, Term::Br(j1));
        s.m.terminate(skip1, Term::Br(j1));
        let x1 = s.m.bin(j1, Bin::Add, one, x);
        let c2 = s.m.cmp(j1, pred::SLT, x1, v);
        s.m.terminate(j1, Term::CondBr(c2, skip2, a2));
        let h2 = s.heap_handle(a2, if form == 1 { other } else { index }, false, false, uav);
        let at = if form == 2 { s.m.bin(a2, Bin::Add, x1, one) } else { x1 };
        let col2 = s.op(a2, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[at, clamp]);
        let value = if form == 3 { w } else { v };
        s.op(a2, "atomicBinOp.i32", Attr::NoUnwind, s.t.i32, 78, &[h2, seven, col2, y, undef, value]);
        // (form 4: the last site ends the program, as 11bb's does)
        s.m.terminate(a2, if form == 4 { Term::Ret } else { Term::Br(j2) });
        s.m.terminate(skip2, Term::Br(j2));
        s.m.terminate(j2, Term::Ret);
        crate::emit::tune::test_host(amd, true, || crate::emit::tune::with_scope(7, knobs, || s.m.optimise(DEAD)));
        let m = &s.m;
        let reads = calls(m, entry, "dx.op.waveReadLaneAt.i32").len();
        let atomic = calls(m, a1, "dx.op.atomicBinOp.i32");
        let selected = match atomic.as_slice() {
            [V::Inst(i)] => match &m.insts[*i as usize].op {
                Op::Call(_, args) => matches!(m.op_of(args[6]), Some(Op::Select(..))),
                _ => false,
            },
            _ => false,
        };
        let changed = !matches!(m.blocks[j1].term, Some(Term::CondBr(c, ..)) if c == c2);
        (reads, selected, changed)
    }

    /// PO-K8: with the place knob's atomic merge the splat's two sites pair (the right-hand one's
    /// column, row, guard, value, and the merge bits back: five reads); not without the merge, not
    /// on an NVIDIA host, nor where the sites are on two views, two columns apart or of two values.
    #[test]
    fn the_atomic_merge_pairs_a_splat_s_neighbouring_sites() {
        use crate::emit::{AmdKnobs, PassKnobs, TunePlace};
        let merge = AmdKnobs {
            passes: PassKnobs { place: Some(TunePlace::OneDword), merge_atomics: true, ..PassKnobs::NONE },
            ..AmdKnobs::default()
        };
        let place = AmdKnobs { passes: PassKnobs { place: Some(TunePlace::OneDword), ..PassKnobs::NONE }, ..AmdKnobs::default() };
        assert_eq!(splat(merge, true, 0), (5, true, true), "merged");
        let note = crate::emit::tune_atomic_merge_note(0).unwrap();
        assert_eq!((note.pairs, note.sites, note.reads), (1, 2, 5));
        assert_eq!(splat(merge, true, 4), (5, true, true), "the last site returns");
        assert_eq!(splat(place, true, 0), (0, false, false), "the place knob alone");
        assert_eq!(splat(merge, false, 0), (0, false, false), "an NVIDIA host");
        assert_eq!(splat(merge, true, 1), (0, false, false), "two views");
        assert_eq!(splat(merge, true, 2), (0, false, false), "two columns on");
        assert_eq!(splat(merge, true, 3), (0, false, false), "two values");
    }

    /// PO-K8: the merge's protocol, lane by lane, as `merge_neighbour_atomics` emits it, against
    /// the stock atomics, over random splats of 64-lane and 32-lane waves with lanes out of `D`:
    /// the same umax at every address. (Each lane reads lane `(i + 63) & 63` and `(i + 1) & 63`,
    /// and a lane past the wave or out of `D` has a 0 ballot bit.)
    #[test]
    fn the_atomic_merge_writes_what_the_stock_atomics_write() {
        use std::collections::BTreeMap;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..4000 {
            let width = if round % 3 == 0 { 32 } else { 64 };
            // per lane: in D, (x, y), value, guards of T (x, y) and S (x + 1, y)
            let lanes: Vec<(bool, i32, i32, u32, bool, bool)> = (0..width)
                .map(|i| {
                    let r = next();
                    let smooth = r & 3 != 0;
                    let x = if smooth { i as i32 % 8 + (r >> 8 & 1) as i32 } else { (r >> 8 & 7) as i32 };
                    let y = if smooth { i as i32 / 8 } else { (r >> 12 & 7) as i32 };
                    (r >> 16 & 7 != 0, x, y, (r >> 20 & 0xff) as u32, r >> 30 & 3 != 0, r >> 33 & 3 != 0)
                })
                .collect();
            let lane = |j: usize| (j < width).then(|| lanes[j]);
            let ballot = |j: usize| lane(j).is_some_and(|l| l.0);
            let mut stock: BTreeMap<(i32, i32), u32> = BTreeMap::new();
            let mut merged: BTreeMap<(i32, i32), u32> = BTreeMap::new();
            let put = |m: &mut BTreeMap<(i32, i32), u32>, at: (i32, i32), v: u32| {
                let e = m.entry(at).or_insert(0);
                *e = (*e).max(v);
            };
            for (i, &(inside, x, y, v, gt, gs)) in lanes.iter().enumerate() {
                if !inside {
                    continue;
                }
                if gt {
                    put(&mut stock, (x, y), v);
                }
                if gs {
                    put(&mut stock, (x + 1, y), v);
                }
                // T: from the lane before
                let l = (i + 63) & 63;
                let m = ballot(l) && {
                    let (_, lx, ly, _, _, lgs) = lane(l).expect("in the ballot");
                    gt && lgs && lx + 1 == x && ly == y
                };
                if gt {
                    let lv = lane(l).map_or(0, |o| o.3);
                    put(&mut merged, (x, y), if m { v.max(lv) } else { v });
                }
                // S: unless the lane after took it
                let r = (i + 1) & 63;
                let given = ballot(r) && {
                    let (_, rx, ry, _, rgt, _) = lane(r).expect("in the ballot");
                    // (lane r's own M, made of what it read of this lane)
                    rgt && gs && x + 1 == rx && y == ry
                };
                if gs && !given {
                    put(&mut merged, (x + 1, y), v);
                }
            }
            assert_eq!(stock, merged, "round {round}");
        }
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    /// The same table read on both sides of a branch, of `mask`'s dwords: how many reads are
    /// left once `passes` ran. (After vodka's test below, 6d08b4d; 2026-12-10.)
    fn table_reads_left(mask: u8, passes: u32) -> usize {
        let mut s = crate::emit::shader::Shader::new(false);
        let entry = s.entry;
        let left = s.m.new_block();
        let right = s.m.new_block();
        let join = s.m.new_block();

        let i32t = s.t.i32;
        let ud_h = s.user_data_handle();
        let k0 = s.m.i32(0);
        let k2 = s.m.i32(2);
        let k4 = s.m.i32(4);
        let k5 = s.m.i32(5);
        let k20 = s.m.i32(20);
        let m1 = s.m.i8(mask);
        let undef = s.m.undef(i32t);
        let cbuf = s.op(entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, s.t.cbuf_ret, 59, &[ud_h, k0]);
        let tbl_base = s.m.extract(entry, cbuf, 0);
        let cond = s.m.cmp(entry, pred::NE, tbl_base, k0);
        let t252 = s.root_srv_handle(SLOT_TABLES);
        s.m.terminate(entry, Term::CondBr(cond, left, right));

        let emit_t252_load = |s: &mut crate::emit::shader::Shader, blk: usize| -> V {
            let shr = s.m.bin(blk, Bin::LShr, tbl_base, k5);
            let shl = s.m.bin(blk, Bin::Shl, shr, k2);
            let off = s.m.bin(blk, Bin::Add, shl, k20);
            let ld = s.op(blk, "rawBufferLoad.i32", Attr::ReadOnly, s.t.res_ret, 139, &[t252, off, undef, m1, k4]);
            s.m.extract(blk, ld, 0)
        };
        let v_left = emit_t252_load(&mut s, left);
        s.m.terminate(left, Term::Br(join));
        let v_right = emit_t252_load(&mut s, right);
        s.m.terminate(right, Term::Br(join));

        let phi = s.m.phi(join, i32t);
        s.m.set_phi(phi, vec![(v_left, left), (v_right, right)]);
        let ptr = s.m.global("out", i32t, 3);
        s.m.store(join, ptr, phi);
        s.m.terminate(join, Term::Ret);

        s.m.optimise(passes);

        s.m.blocks
            .iter()
            .flat_map(|blk| blk.body.iter())
            .filter(|&&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, _) if s.m.funcs[*f as usize].name == "dx.op.rawBufferLoad.i32"))
            .count()
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae (#3145's tests): [`PLACE`]
    // merges the same literal table slot read on two sides of a branch into one read before
    // it. Vodka's body is `table_reads_left` above (2026-12-10).
    #[test]
    fn post_shift_fixed_table_offset_hoists_duplicate_t252_loads() {
        assert_eq!(table_reads_left(1, ALL), 1, "duplicate post-shift t252 loads must hoist and deduplicate to 1");
    }

    /// [`FOUR_LANE`] (vodka 6d08b4d, OceanDrive): a table read of up to four dwords moves as one
    /// of one dword does, and only with the bit; without [`PLACE`] nothing moves. `HOIST` is
    /// left out, which may join such reads too (2026-12-10).
    #[test]
    fn four_lane_table_reads_move_only_with_their_bit() {
        let passes = ALL & !HOIST;
        for mask in [3, 7, 15] {
            assert_eq!(table_reads_left(mask, passes), 1, "mask {mask}");
            assert_eq!(table_reads_left(mask, passes & !FOUR_LANE), 2, "mask {mask}");
        }
        assert_eq!(table_reads_left(1, passes & !FOUR_LANE), 1);
        assert_eq!(table_reads_left(1, passes & !PLACE), 2);
        // Not a run of dwords from the first: never.
        assert_eq!(table_reads_left(5, passes), 2);
    }

    /// Vodka's loop for [`HOIST`] (below): the preheader and the header, built by `kit`. A
    /// table handle, an annotation, a host table read at an index made before the loop, a
    /// uniform heap handle of what it read and its annotation all go before the loop; a read
    /// at the loop's counter and a non-uniform heap handle stay. (Vodka's test body as a
    /// function, so that the bit can be tried off too; 2026-12-10.)
    fn hoist_loop_program() -> (Module, usize, usize) {
        let Kit { mut m, b: pre, writes, .. } = kit();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let create_ty = m.func_ty(i32t, vec![i32t, bind_ty, i32t, i1t]);
        let create = m.function(
            "dx.op.createHandleFromBinding",
            create_ty,
            Some(Attr::ReadNone),
            false,
        );
        let heap_ty = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
        let create_heap = m.function(
            "dx.op.createHandleFromHeap",
            heap_ty,
            Some(Attr::ReadNone),
            false,
        );
        let ann_ty = m.func_ty(i32t, vec![i32t, i32t, props_ty]);
        let annotate = m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
        let load_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        let load = m.function("dx.op.rawBufferLoad.i32", load_ty, Some(Attr::ReadOnly), false);

        let slot_c = m.i32(u32::from(SLOT_MEMORY));
        let space_c = m.i32(ROOT_CBV_SPACE);
        let srv_kind = m.i8(0);
        let bind = m.aggregate(bind_ty, &[slot_c, slot_c, space_c, srv_kind]);
        let zero = m.i32(0);
        let one = m.i32(1);
        let limit = m.i32(4);
        let eleven = m.i32(11);
        let props = m.aggregate(props_ty, &[eleven, zero]);
        let op_create = m.i32(217);
        let op_heap = m.i32(218);
        let op_ann = m.i32(216);
        let op_load = m.i32(139);
        let f_false = m.bool(false);
        let f_true = m.bool(true);

        let hdr = m.new_block();
        let exit = m.new_block();
        let gid_ty = m.func_ty(i32t, vec![i32t]);
        let gid_fn = m.function("dx.op.groupId.i32", gid_ty, Some(Attr::ReadNone), false);
        let idx = m.call(pre, gid_fn, vec![zero]);
        m.terminate(pre, Term::Br(hdr));

        let iv = m.phi(hdr, i32t);
        let raw_tbl = m.call(hdr, create, vec![op_create, bind, slot_c, f_false]);
        let tbl = m.call(hdr, annotate, vec![op_ann, raw_tbl, props]);
        let inv_read = m.call(hdr, load, vec![op_load, tbl, idx]);
        let var_read = m.call(hdr, load, vec![op_load, tbl, iv]);
        let raw_heap = m.call(hdr, create_heap, vec![op_heap, inv_read, f_false, f_false]);
        let h_heap = m.call(hdr, annotate, vec![op_ann, raw_heap, props]);
        m.call(hdr, writes, vec![h_heap, var_read]);
        // Non-uniform heap handle with variant index must stay in the loop.
        let raw_nu = m.call(hdr, create_heap, vec![op_heap, idx, f_false, f_true]);
        m.call(hdr, writes, vec![raw_nu, var_read]);
        let next_iv = m.bin(hdr, Bin::Add, iv, one);
        m.set_phi(iv, vec![(zero, pre), (next_iv, hdr)]);
        let cond = m.cmp(hdr, pred::IULT, next_iv, limit);
        m.terminate(hdr, Term::CondBr(cond, hdr, exit));
        m.terminate(exit, Term::Ret);
        (m, pre, hdr)
    }

    /// The names of the calls in block `b`, in order.
    fn call_names(m: &Module, b: usize) -> Vec<&str> {
        m.blocks[b]
            .body
            .iter()
            .filter_map(|&id| match &m.insts[id as usize].op {
                Op::Call(f, _) => Some(m.funcs[*f as usize].name.as_str()),
                _ => None,
            })
            .collect()
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"), its test of
    // `hoist_loop_invariant`, with [`HOIST`] in the call (vodka runs it with `REUSE`); without
    // the bit nothing moves (ours) (2026-12-10).
    #[test]
    fn loop_invariant_handles_and_host_table_reads_hoist_to_preheader() {
        let (mut m, pre, hdr) = hoist_loop_program();
        m.optimise(REUSE | HOIST);

        let pre_calls = call_names(&m, pre);
        assert!(pre_calls.contains(&"dx.op.createHandleFromBinding"));
        assert!(pre_calls.contains(&"dx.op.rawBufferLoad.i32"));
        assert!(pre_calls.contains(&"dx.op.createHandleFromHeap"));
        assert_eq!(
            pre_calls.iter().filter(|&&n| n == "dx.op.annotateHandle").count(),
            2
        );
        // Only the variant table read and non-uniform handle call remain in hdr.
        let hdr_loads = m.blocks[hdr]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == "dx.op.rawBufferLoad.i32"))
            .count();
        assert_eq!(hdr_loads, 1);
        let hdr_calls = call_names(&m, hdr);
        assert_eq!(
            hdr_calls.iter().filter(|&&n| n == "dx.op.createHandleFromHeap").count(),
            1,
            "{hdr_calls:?}"
        );
        m.write();

        let (mut m, pre, _) = hoist_loop_program();
        m.optimise(REUSE);
        assert_eq!(call_names(&m, pre), ["dx.op.groupId.i32"]);
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 513dffb (sprint 3, "S3"), its test of
    // `hoist_heap_handles`, unchanged; without [`HOIST`] the handles stay in their branches
    // (ours) (2026-12-10).
    #[test]
    fn shared_sibling_heap_handles_hoist_to_lca() {
        for passes in [ALL, ALL & !HOIST] {
            let Diamond {
                k: Kit {
                    mut m,
                    b: entry,
                    pure,
                    reads: _,
                    writes,
                },
                x: base,
                y: _,
                c: _,
                then: left,
                other: right,
                join: _,
            } = diamond();
            let i1t = m.int(1);
            let i32t = m.int(32);
            let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
            let heap_ty = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
            let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
            let ann_ty = m.func_ty(i32t, vec![i32t, i32t, props_ty]);
            let ann = m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
            let (k11, k0, k448, k5, k40, k999999, k218, k216) = (
                m.i32(11),
                m.i32(0),
                m.i32(448),
                m.i32(5),
                m.i32(40),
                m.i32(999999),
                m.i32(218),
                m.i32(216),
            );
            let f_false = m.bool(false);
            let props = m.aggregate(props_ty, &[k11, k0]);

            for b in [left, right] {
                let sum = m.bin(b, Bin::Add, base, k448);
                let idx = m.bin(b, Bin::LShr, sum, k5);
                let clamped = m.call(b, pure, vec![k40, idx, k999999]);
                let h = m.call(b, heap, vec![k218, clamped, f_false, f_false]);
                let ah = m.call(b, ann, vec![k216, h, props]);
                let bk = m.i32(b as u32);
                m.call(b, writes, vec![ah, bk]);
            }

            m.optimise(passes);
            let count_in = |blk: usize, op_name: &str| {
                m.blocks[blk]
                    .body
                    .iter()
                    .filter(|&&id| match &m.insts[id as usize].op {
                        Op::Call(f, _) => m.funcs[*f as usize].name == op_name,
                        _ => false,
                    })
                    .count()
            };
            if passes & HOIST != 0 {
                assert_eq!(count_in(entry, "dx.op.createHandleFromHeap"), 1);
                assert_eq!(count_in(entry, "dx.op.annotateHandle"), 1);
                assert_eq!(count_in(left, "dx.op.createHandleFromHeap"), 0);
                assert_eq!(count_in(right, "dx.op.createHandleFromHeap"), 0);
            } else {
                assert_eq!(count_in(entry, "dx.op.createHandleFromHeap"), 0);
                assert_eq!(count_in(left, "dx.op.createHandleFromHeap"), 1);
                assert_eq!(count_in(right, "dx.op.createHandleFromHeap"), 1);
            }
            m.write();
        }
    }

    /// [`HOIST`] as adapted here (ours): a constant buffer's row read before a loop's branch
    /// moves out of the loop; the same kind of read on one side of the branch stays, as does
    /// a division there (vodka's rule); plain arithmetic of values made before the loop moves
    /// from either (2026-12-10).
    #[test]
    fn a_loop_moves_reads_out_only_from_its_header() {
        let Kit { mut m, b: pre, writes, .. } = kit();
        let i32t = m.int(32);
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
        let row = m.function("dx.op.cbufferLoadLegacy.i32", fty, Some(Attr::ReadOnly), false);
        let (zero, one, two, four) = (m.i32(0), m.i32(1), m.i32(2), m.i32(4));
        let (hdr, side, latch, exit) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let x = m.call(pre, input, vec![zero, one]);
        let y = m.call(pre, input, vec![one, two]);
        m.terminate(pre, Term::Br(hdr));
        let iv = m.phi(hdr, i32t);
        let in_header = m.call(hdr, row, vec![zero, x]);
        let c = m.cmp(hdr, pred::IULT, iv, two);
        m.terminate(hdr, Term::CondBr(c, side, latch));
        let on_side = m.call(side, row, vec![one, y]);
        let quotient = m.bin(side, Bin::UDiv, x, y);
        let sum = m.bin(side, Bin::Add, x, y);
        m.call(side, writes, vec![on_side, quotient]);
        m.call(side, writes, vec![in_header, sum]);
        m.terminate(side, Term::Br(latch));
        let next = m.bin(latch, Bin::Add, iv, one);
        m.set_phi(iv, vec![(zero, pre), (next, latch)]);
        let more = m.cmp(latch, pred::IULT, next, four);
        m.terminate(latch, Term::CondBr(more, hdr, exit));
        m.terminate(exit, Term::Ret);

        m.optimise(HOIST);
        let at = |v: V| {
            let V::Inst(i) = v else { unreachable!() };
            (0..m.blocks.len()).find(|&b| m.blocks[b].body.contains(&i))
        };
        assert_eq!(at(in_header), Some(pre));
        assert_eq!(at(sum), Some(pre));
        assert_eq!(at(on_side), Some(side));
        assert_eq!(at(quotient), Some(side));
        m.write();
    }

    /// [`HOIST`]'s sibling heap handles as adapted here (ours): an index divided by a literal
    /// that cannot fault moves with its handle; divided by a value, or signed by -1, it stays,
    /// and so does its handle (2026-12-10).
    #[test]
    fn sibling_heap_handles_move_past_a_division_only_when_it_cannot_fault() {
        for (divide, by_value, moves) in [
            (Bin::UDiv, None, true),
            (Bin::URem, None, true),
            (Bin::SDiv, None, true),
            (Bin::UDiv, Some(false), false),
            (Bin::SDiv, Some(true), false),
        ] {
            let Diamond {
                k: Kit { mut m, b: entry, writes, .. },
                x: base,
                y,
                then: left,
                other: right,
                ..
            } = diamond();
            let i1t = m.int(1);
            let i32t = m.int(32);
            let heap_ty = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
            let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
            let (k16, k218, minus_one) = (m.i32(16), m.i32(218), m.i32(u32::MAX));
            let f_false = m.bool(false);
            let by = match by_value {
                None => k16,
                Some(false) => y,
                Some(true) => minus_one,
            };
            for b in [left, right] {
                let idx = m.bin(b, divide, base, by);
                let h = m.call(b, heap, vec![k218, idx, f_false, f_false]);
                let bk = m.i32(b as u32);
                m.call(b, writes, vec![h, bk]);
            }
            m.optimise(HOIST);
            let handles = |blk: usize| calls(&m, blk, "dx.op.createHandleFromHeap").len();
            let case = format!("{divide:?} by {by_value:?}");
            assert_eq!(handles(entry), usize::from(moves), "{case}");
            assert_eq!(handles(left), usize::from(!moves), "{case}");
            assert_eq!(handles(right), usize::from(!moves), "{case}");
            m.write();
        }
    }

    /// The interpreter's random programs hold loops with code that is the same on every pass:
    /// [`HOIST`] finds some in them and they store what they stored (so the interpreter test
    /// below is a test of the pass, not of nothing; 2026-12-10).
    #[test]
    fn random_programs_have_loop_invariant_code_that_hoists_exactly() {
        let mut moved = 0;
        for seed in 1..=400u64 {
            let mut m = random_program(seed);
            if !m.hoist_loop_invariant() {
                continue;
            }
            moved += 1;
            let plain = random_program(seed);
            for inputs in [[0u32; 7], [1, 2, 3, 4, 5, 6, 7], [u32::MAX, 9, 0x8000_0000, 31, 7, 0, 2]] {
                assert_eq!(run(&m, &inputs), run(&plain, &inputs), "seed {seed}");
            }
        }
        assert!(moved > 10, "{moved} programs");
    }

    // ---- [`DIAMONDS`]: vodka has no test of `fold_simple_diamonds`; these are ours ----

    /// A diamond on `x < 0` (signed; `x` the interpreter's second input, `y` its fourth) whose
    /// arms compute `then` and `other` from `x` and `y`, joined by a phi of the two and a phi
    /// of `y` from both, both stored. The blocks (entry, then, other, join) and the kit's
    /// `pure` and `writes`. (`Module` is not `Clone`: a test builds one twice to compare.)
    /// Ours, for [`DIAMONDS`] (2026-12-10).
    fn sign_diamond(then: &[Bin], other: &[Bin]) -> (Module, [usize; 4], [V; 2]) {
        let Kit { mut m, b: entry, pure, writes, .. } = kit();
        let i32t = m.int(32);
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
        let (zero, one, two) = (m.i32(0), m.i32(1), m.i32(2));
        let x = m.call(entry, input, vec![zero, one]);
        let y = m.call(entry, input, vec![one, two]);
        let c = m.cmp(entry, pred::SLT, x, zero);
        let (t, f, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(entry, Term::CondBr(c, t, f));
        let arm = |m: &mut Module, b: usize, ops: &[Bin]| {
            let mut v = x;
            for &op in ops {
                v = m.bin(b, op, v, y);
            }
            m.terminate(b, Term::Br(join));
            v
        };
        let vt = arm(&mut m, t, then);
        let vf = arm(&mut m, f, other);
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(vt, t), (vf, f)]);
        let q = m.phi(join, i32t);
        m.set_phi(q, vec![(y, t), (y, f)]);
        m.call(join, writes, vec![zero, p]);
        m.call(join, writes, vec![one, q]);
        m.terminate(join, Term::Ret);
        (m, [entry, t, f, join], [pure, writes])
    }

    /// Inputs for [`sign_diamond`]'s programs: `x` (the second input) negative, zero and
    /// positive, at the edges of the range too; `y` (the fourth) below 32, a shift's range.
    const SIGN_INPUTS: [[u32; 4]; 6] = [
        [0, 0, 0, 0],
        [7, u32::MAX, 3, 9],
        [7, 5, 3, 9],
        [1, 0x8000_0000, 0x7FFF_FFFF, 2],
        [2, 0x7FFF_FFFF, 0x8000_0000, 4],
        [9, 0xFFFF_FFF0, 17, 1],
    ];

    /// Whether some reached block still ends in a two-way branch.
    fn branches(m: &Module) -> bool {
        let reached = m.reached();
        m.blocks
            .iter()
            .enumerate()
            .any(|(b, blk)| reached[b] && matches!(blk.term, Some(Term::CondBr(..))))
    }

    /// [`DIAMONDS`] (ours): a diamond on a sign test with arithmetic in its arms becomes
    /// selects in one block, and the program stores what it stored for every input; a phi with
    /// the same value from both arms takes it without a select (2026-12-10).
    #[test]
    fn a_sign_test_diamond_of_arithmetic_becomes_selects() {
        let (mut m, [entry, ..], _) = sign_diamond(&[Bin::Add, Bin::Shl], &[Bin::Xor]);
        let (plain, ..) = sign_diamond(&[Bin::Add, Bin::Shl], &[Bin::Xor]);
        assert!(m.fold_simple_diamonds());
        assert!(!branches(&m));
        let selects = m.blocks[entry]
            .body
            .iter()
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
            .count();
        assert_eq!(selects, 1);
        assert!(m.blocks[entry].phis.is_empty());
        for inputs in SIGN_INPUTS {
            assert_eq!(run(&m, &inputs), run(&plain, &inputs), "{inputs:?}");
        }
        m.write();
    }

    /// [`DIAMONDS`] (ours): what the pass leaves alone. An arm with a division, a call or a
    /// store; more than four instructions in the arms; an arm with a second way in; a
    /// condition that is not a sign test with no extract in an arm (2026-12-10).
    #[test]
    fn diamonds_with_more_than_plain_arithmetic_stay_branches() {
        // A division (it could fault where the program did not divide).
        let (mut m, ..) = sign_diamond(&[Bin::UDiv], &[Bin::Add]);
        assert!(!m.fold_simple_diamonds());
        assert!(branches(&m));
        // Five instructions between the arms.
        let (mut m, ..) = sign_diamond(&[Bin::Add, Bin::Sub, Bin::Mul], &[Bin::And, Bin::Or]);
        assert!(!m.fold_simple_diamonds());
        // Four are folded.
        let (mut m, ..) = sign_diamond(&[Bin::Add, Bin::Sub, Bin::Mul], &[Bin::And]);
        assert!(m.fold_simple_diamonds());
        // A call, and a store.
        for store in [false, true] {
            let (mut m, [_, t, ..], [pure, writes]) = sign_diamond(&[Bin::Add], &[Bin::Sub]);
            let (one, two) = (m.i32(1), m.i32(2));
            m.call(t, if store { writes } else { pure }, vec![one, two]);
            assert!(!m.fold_simple_diamonds(), "store {store}");
        }
        // A second way into an arm.
        let (mut m, [entry, t, f, _], _) = sign_diamond(&[Bin::Add], &[Bin::Sub]);
        let extra = m.new_block();
        let Some(Term::CondBr(c, ..)) = m.blocks[entry].term else { unreachable!() };
        m.terminate(entry, Term::CondBr(c, t, extra));
        m.terminate(extra, Term::CondBr(c, t, f));
        assert!(!m.fold_simple_diamonds());
        // Not a sign test (an unsigned compare, or a compare with 1), no extract.
        let Diamond { k: Kit { mut m, writes, .. }, x, y, then, other, join, .. } = diamond();
        let i32t = m.int(32);
        let a = m.bin(then, Bin::Add, x, y);
        let s = m.bin(other, Bin::Sub, x, y);
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(a, then), (s, other)]);
        m.call(join, writes, vec![x, p]);
        assert!(!m.fold_simple_diamonds());
        let (mut m, [entry, ..], _) = sign_diamond(&[Bin::Add], &[Bin::Sub]);
        let one = m.i32(1);
        let Some(Term::CondBr(c, ..)) = m.blocks[entry].term else { unreachable!() };
        let V::Inst(ci) = c else { unreachable!() };
        let Op::Cmp(_, cx, _) = m.insts[ci as usize].op else { unreachable!() };
        m.insts[ci as usize].op = Op::Cmp(pred::SLT, cx, one);
        assert!(!m.fold_simple_diamonds());
    }

    /// [`DIAMONDS`] (ours): a diamond on any condition whose arms take apart a value made
    /// before them (vodka's `extractvalue` joins) becomes a select (2026-12-10).
    #[test]
    fn a_diamond_taking_apart_a_value_becomes_a_select() {
        let Diamond { k: Kit { mut m, b: entry, writes, .. }, x, then, other, join, .. } =
            diamond();
        let i32t = m.int(32);
        let pair = m.named_struct("dx.types.splitdouble", vec![i32t, i32t]);
        let fty = m.func_ty(pair, vec![i32t, i32t]);
        let split = m.function("dx.op.splitDouble.f64", fty, Some(Attr::ReadNone), false);
        let k102 = m.i32(102);
        let both = m.call(entry, split, vec![k102, x]);
        let lo = m.extract(then, both, 0);
        let hi = m.extract(other, both, 1);
        let p = m.phi(join, i32t);
        m.set_phi(p, vec![(lo, then), (hi, other)]);
        m.call(join, writes, vec![x, p]);
        assert!(m.fold_simple_diamonds());
        assert!(!branches(&m));
        let V::Inst(lo_i) = lo else { unreachable!() };
        assert!(m.blocks[entry].body.contains(&lo_i));
        m.write();
    }

    /// [`DIAMONDS`] (ours): a diamond whose join is a loop's latch folds and the loop stores
    /// what it stored; with the bit off, `optimise` leaves the branch (2026-12-10).
    #[test]
    fn a_diamond_in_a_loop_folds_and_the_loop_stores_the_same() {
        let build = || {
            let Kit { mut m, b: pre, writes, .. } = kit();
            let i32t = m.int(32);
            let fty = m.func_ty(i32t, vec![i32t, i32t]);
            let input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
            let (zero, one, three, four, five) =
                (m.i32(0), m.i32(1), m.i32(3), m.i32(4), m.i32(5));
            let (hdr, t, f, latch, exit) =
                (m.new_block(), m.new_block(), m.new_block(), m.new_block(), m.new_block());
            let x = m.call(pre, input, vec![zero, one]);
            m.terminate(pre, Term::Br(hdr));
            let iv = m.phi(hdr, i32t);
            let d = m.bin(hdr, Bin::Sub, x, iv);
            let c = m.cmp(hdr, pred::SLT, d, zero);
            m.terminate(hdr, Term::CondBr(c, t, f));
            let a = m.bin(t, Bin::Add, d, three);
            m.terminate(t, Term::Br(latch));
            let b = m.bin(f, Bin::Xor, d, five);
            m.terminate(f, Term::Br(latch));
            let p = m.phi(latch, i32t);
            m.set_phi(p, vec![(a, t), (b, f)]);
            m.call(latch, writes, vec![iv, p]);
            let next = m.bin(latch, Bin::Add, iv, one);
            m.set_phi(iv, vec![(zero, pre), (next, latch)]);
            let more = m.cmp(latch, pred::IULT, next, four);
            m.terminate(latch, Term::CondBr(more, hdr, exit));
            m.terminate(exit, Term::Ret);
            m
        };
        let plain = build();
        let mut m = build();
        assert!(m.fold_simple_diamonds());
        let reached = m.reached();
        let two_way = (0..m.blocks.len())
            .filter(|&b| reached[b] && matches!(m.blocks[b].term, Some(Term::CondBr(..))))
            .count();
        assert_eq!(two_way, 1, "only the loop's own branch");
        for inputs in [[0u32, 0], [2, 2], [u32::MAX, 0x8000_0000], [1, 0x7FFF_FFFF]] {
            assert_eq!(run(&m, &inputs), run(&plain, &inputs), "{inputs:?}");
        }
        m.write();

        let mut off = build();
        off.optimise(DEAD | FOLD);
        assert!(branches(&off));
        let reached = off.reached();
        let off_two_way = (0..off.blocks.len())
            .filter(|&b| reached[b] && matches!(off.blocks[b].term, Some(Term::CondBr(..))))
            .count();
        assert_eq!(off_two_way, 2);
        let mut on = build();
        on.optimise(DIAMONDS | DEAD | FOLD);
        let reached = on.reached();
        let on_two_way = (0..on.blocks.len())
            .filter(|&b| reached[b] && matches!(on.blocks[b].term, Some(Term::CondBr(..))))
            .count();
        assert_eq!(on_two_way, 1);
        for inputs in [[0u32, 0], [2, 2], [u32::MAX, 0x8000_0000], [1, 0x7FFF_FFFF]] {
            assert_eq!(run(&on, &inputs), run(&plain, &inputs), "{inputs:?}");
        }
    }

    /// [`DIAMONDS`] over the interpreter (ours): random arms of up to four instructions of
    /// every kind the pass moves, on a sign test, store the same folded as not (2026-12-10).
    #[test]
    fn random_sign_diamonds_store_the_same_folded() {
        const OPS: [Bin; 9] = [
            Bin::Add,
            Bin::Sub,
            Bin::Mul,
            Bin::And,
            Bin::Or,
            Bin::Xor,
            Bin::Shl,
            Bin::LShr,
            Bin::AShr,
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut folded = 0;
        for _ in 0..200 {
            let nt = (next() % 4) as usize;
            let nf = (next() % (5 - nt as u64)) as usize;
            let then: Vec<Bin> = (0..nt).map(|_| OPS[(next() % 9) as usize]).collect();
            let other: Vec<Bin> = (0..nf).map(|_| OPS[(next() % 9) as usize]).collect();
            let (mut m, ..) = sign_diamond(&then, &other);
            let (plain, ..) = sign_diamond(&then, &other);
            folded += usize::from(m.fold_simple_diamonds());
            for inputs in SIGN_INPUTS {
                assert_eq!(run(&m, &inputs), run(&plain, &inputs), "{then:?} {other:?}");
            }
        }
        assert_eq!(folded, 200);
    }

    #[test]
    fn set_1_leaves_what_random_programs_store() {
        random_programs_keep_their_stores(&[
            WIDE,
            RAW_READS,
            NARROW | DEAD,
            PLACE,
            PLACE | FOUR_LANE,
            HOIST,
            DIAMONDS | DEAD,
            WIDE | RAW_READS | NARROW | PLACE | FOUR_LANE | HOIST | DIAMONDS | DEAD | FOLD | REUSE,
        ]);
    }
}

/// SET A (the walk): INT_RANGE, PEEPHOLES, IDIOMS' `fold_idiom`, DOM_LOADS.
#[cfg(test)]
mod set_a_tests {
    #[allow(unused_imports)]
    use super::pr3145_tests::{Kit, body, eval_integer, instruction, kit, random_program, random_programs_keep_their_stores, run, stores};
    #[allow(unused_imports)]
    use super::*;
    // (2026-12-10: the diamond of the shared kit, for vodka's tests of DOM_LOADS)
    use super::pr3145_tests::{Diamond, diamond};
    use crate::emit::shader::Shader;

    // ---- INT_RANGE: from vodka (skuza-oss/vodka, GPL-3.0-or-later) def3cc7, Antigravity (its
    // ---- sprint 2), vodka's tests as they stand at v0.5.2 (its `opt.rs` 9271-9533), unchanged
    // ---- but where a note says otherwise (2026-12-10).

    #[test]
    fn proves_overflow_guards_with_bounded_phi_and_variable_arithmetic() {
        let mut m = Module::default();
        let entry = m.new_block();
        let left = m.new_block();
        let right = m.new_block();
        let join = m.new_block();
        let ty = m.int(32);
        let ptr = m.global("offsets", ty, 3);
        let x = m.load(entry, ptr);
        let y = m.load(entry, ptr);
        let limit = m.i32(15);
        let zero = m.i32(0);
        let flag = m.i32(32);
        let cond = m.cmp(entry, pred::NE, x, zero);
        m.terminate(entry, Term::CondBr(cond, left, right));
        let small = m.bin(left, Bin::And, x, limit);
        let bounded_or = m.bin(left, Bin::Or, small, flag);
        let other = m.bin(right, Bin::And, y, limit);
        m.terminate(left, Term::Br(join));
        m.terminate(right, Term::Br(join));
        let phi = m.phi(join, ty);
        m.set_phi(phi, vec![(bounded_or, left), (other, right)]);
        let ambiguous = m.phi(join, ty);
        m.set_phi(ambiguous, vec![(bounded_or, left), (y, right)]);
        let bound = m.bin(join, Bin::And, y, limit);
        let product = m.bin(join, Bin::Mul, phi, bound);
        let safe = m.bin(join, Bin::Add, product, phi);
        let unsafe_sum = m.bin(join, Bin::Add, ambiguous, bound);
        let high = m.i32(u32::MAX - 15);
        let at_limit = m.bin(join, Bin::Add, high, bound);
        let false_value = m.bool(false);
        for (sum, base, expected) in [
            (safe, phi, Some(false_value)),
            (safe, product, Some(false_value)),
            (safe, bound, None),
            (unsafe_sum, bound, None),
            (at_limit, bound, Some(false_value)),
        ] {
            let V::Inst(compare) = m.cmp(join, pred::IULT, sum, base) else {
                unreachable!()
            };
            assert_eq!(m.simplify_integer(compare, &mut false), expected);
        }
    }

    #[test]
    fn preserves_overflow_fallback_only_when_it_can_change_the_address() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let ptr = s.m.global("offset", s.t.i32, 3);
        let x = s.m.load(b, ptr);
        let mask = s.m.i32(255);
        let clipped = s.m.bin(b, Bin::And, x, mask);
        let bias = s.m.i32(12);
        let checked = s.m.bin(b, Bin::Add, clipped, bias);
        let unchecked = s.m.bin(b, Bin::Add, x, bias);
        let safe = s.op(
            b,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            39,
            &[clipped, checked],
        );
        let unsafe_addr = s.op(
            b,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            39,
            &[x, unchecked],
        );
        s.m.store(b, ptr, safe);
        s.m.store(b, ptr, unsafe_addr);
        s.m.terminate(b, Term::Ret);

        s.m.optimise(INT_RANGE | DEAD);

        let stores: Vec<_> = s.m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match s.m.insts[i as usize].op {
                Op::Store(_, v) => Some(v),
                _ => None,
            })
            .collect();
        assert_eq!(stores, [checked, unsafe_addr]);
    }

    #[test]
    fn removes_alignment_masks_only_from_aligned_offsets() {
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.int(32);
        let ptr = m.global("address", ty, 3);
        let x = m.load(b, ptr);
        let four = m.i32(4);
        let twelve = m.i32(12);
        let mask = m.i32(!3);
        let base = m.bin(b, Bin::Shl, x, four);
        let aligned = m.bin(b, Bin::Add, base, twelve);
        let unknown = m.bin(b, Bin::Add, x, twelve);
        let a = m.bin(b, Bin::And, aligned, mask);
        let u = m.bin(b, Bin::And, unknown, mask);
        m.store(b, ptr, a);
        m.store(b, ptr, u);
        m.terminate(b, Term::Ret);

        m.optimise(INT_RANGE | DEAD);

        assert_eq!(m.blocks[b].body.len(), 7);
        assert!(
            m.blocks[b]
                .body
                .iter()
                .any(|&i| { matches!(m.insts[i as usize].op, Op::Store(_, v) if v == aligned) })
        );
        assert!(matches!(instruction(&m, u), Op::Bin(Bin::And, v, _) if *v == unknown));
    }

    #[test]
    fn removes_descriptor_clamps_and_masks_that_cannot_change_the_address() {
        let mut m = Module::default();
        let b = m.new_block();
        let t = m.int(32);
        let f_ty = m.func_ty(t, vec![t; 3]);
        let umin = m.function("dx.op.binary.i32", f_ty, Some(Attr::ReadNone), false);
        let ptr = m.global("address", t, 3);
        let x = m.load(b, ptr);
        let opcode = m.i32(40);
        let tight = m.i32(606_782);
        let loose = m.i32(999_999);
        let five = m.i32(5);
        let two = m.i32(2);
        let max_byte = m.i32(2_147_483_584);
        let index = m.bin(b, Bin::LShr, x, five);
        let byte = m.bin(b, Bin::Shl, index, two);
        let redundant_byte_clamp = m.call(b, umin, vec![opcode, byte, max_byte]);
        let loose_clamp = m.call(b, umin, vec![opcode, index, loose]);
        let tight_clamp = m.call(b, umin, vec![opcode, tight, loose_clamp]);
        let redundant_slot_clamp = m.call(b, umin, vec![opcode, tight_clamp, loose]);
        let bounded = m.bin(b, Bin::Shl, redundant_slot_clamp, two);
        let all_possible_bits = m.i32(0x3f_ffff);
        let redundant_mask = m.bin(b, Bin::And, bounded, all_possible_bits);
        m.store(b, ptr, redundant_byte_clamp);
        m.store(b, ptr, redundant_mask);
        m.terminate(b, Term::Ret);

        m.optimise(INT_RANGE | DEAD);

        assert!(
            matches!(instruction(&m, tight_clamp), Op::Call(_, args) if args == &[opcode, tight, index])
        );
        assert!(matches!(instruction(&m, bounded), Op::Bin(Bin::Shl, v, _) if *v == tight_clamp));
        let stores: Vec<_> = m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match m.insts[i as usize].op {
                Op::Store(_, v) => Some(v),
                _ => None,
            })
            .collect();
        assert_eq!(stores, [byte, bounded]);
        assert_eq!(m.blocks[b].body.len(), 7);
    }

    #[test]
    fn keeps_bounds_that_can_change_a_value_and_handles_wrapping_arithmetic() {
        let mut m = Module::default();
        let b = m.new_block();
        let t = m.int(32);
        let f_ty = m.func_ty(t, vec![t; 3]);
        let binary = m.function("dx.op.binary.i32", f_ty, Some(Attr::ReadNone), false);
        let ptr = m.global("address", t, 3);
        let x = m.load(b, ptr);
        let umin = m.i32(40);
        let umax = m.i32(39);
        let limit = m.i32(255);
        let mask_with_hole = m.i32(253);
        let upper = m.i32(1 << 31);
        let two = m.i32(2);
        let addend = m.i32(u32::MAX - 127);
        let clipped = m.bin(b, Bin::And, x, limit);
        let wrapping = m.bin(b, Bin::Add, clipped, addend);
        let clamp = m.call(b, binary, vec![umin, wrapping, limit]);
        let product = m.bin(b, Bin::Mul, clipped, upper);
        let product_clamp = m.call(b, binary, vec![umin, product, limit]);
        let unbounded = m.call(b, binary, vec![umax, clipped, upper]);
        let max_clamp = m.call(b, binary, vec![umin, unbounded, limit]);
        let mask = m.bin(b, Bin::And, clipped, mask_with_hole);
        let nonwrapping = m.bin(b, Bin::Mul, clipped, two);
        let exact_limit = m.i32(510);
        let redundant = m.call(b, binary, vec![umin, nonwrapping, exact_limit]);
        let constant_min = m.call(b, binary, vec![umin, exact_limit, limit]);

        for v in [clamp, product_clamp, max_clamp, mask] {
            let V::Inst(i) = v else { unreachable!() };
            let mut changed = false;
            assert_eq!(m.simplify_integer(i, &mut changed), None);
            assert!(!changed);
        }
        for (v, expected) in [(redundant, nonwrapping), (constant_min, limit)] {
            let V::Inst(i) = v else { unreachable!() };
            let mut changed = false;
            assert_eq!(m.simplify_integer(i, &mut changed), Some(expected));
            assert!(!changed);
        }
    }

    // Adapted (2026-12-10): vodka's `optimise` also drops a declaration nothing calls when
    // `DEAD` is off (its lines 759-763); this tree's `optimise`, not part of this set, drops
    // declarations with `DEAD` only. So the integer folding alone is checked to take the call
    // out of the block, and the declaration is checked to go with `DEAD`.
    #[test]
    fn drops_unused_intrinsic_declaration_with_integer_folding_alone() {
        let build = || {
            let mut m = Module::default();
            let b = m.new_block();
            let t = m.int(32);
            let ty = m.func_ty(t, vec![t; 3]);
            let umin = m.function("dx.op.binary.i32", ty, Some(Attr::ReadNone), false);
            let opcode = m.i32(40);
            let zero = m.i32(0);
            let one = m.i32(1);
            m.call(b, umin, vec![opcode, one, zero]);
            m.terminate(b, Term::Ret);
            (m, b)
        };

        let (mut m, b) = build();
        m.optimise(INT_RANGE);
        assert!(m.blocks[b].body.is_empty());

        let (mut m, b) = build();
        m.optimise(INT_RANGE | DEAD);
        assert!(m.blocks[b].body.is_empty());
        assert!(m.funcs.is_empty());
    }

    #[test]
    fn composes_integer_casts_without_changing_sign_bits() {
        let mut m = Module::default();
        let b = m.new_block();
        let t8 = m.int(8);
        let t16 = m.int(16);
        let t32 = m.int(32);
        let t64 = m.int(64);
        let ptr = m.global("word", t16, 3);
        let x = m.load(b, ptr);
        let zext = m.cast(b, Cast::ZExt, x, t32);
        let sext = m.cast(b, Cast::SExt, x, t32);
        let tests = [
            (m.cast(b, Cast::SExt, zext, t64), Cast::ZExt, x),
            (m.cast(b, Cast::ZExt, zext, t64), Cast::ZExt, x),
            (m.cast(b, Cast::SExt, sext, t64), Cast::SExt, x),
            (m.cast(b, Cast::ZExt, sext, t64), Cast::ZExt, sext),
            (m.cast(b, Cast::Trunc, sext, t8), Cast::Trunc, x),
        ];
        let wide = m.cast(b, Cast::SExt, x, t64);
        let narrower = m.cast(b, Cast::Trunc, wide, t32);
        let original = m.cast(b, Cast::Trunc, wide, t16);
        m.store(b, ptr, original);
        m.terminate(b, Term::Ret);

        m.optimise(INT_RANGE);

        for (result, cast, operand) in tests.into_iter().chain([(narrower, Cast::SExt, x)]) {
            assert!(
                matches!(instruction(&m, result), Op::Cast(c, v) if *c == cast && *v == operand)
            );
        }
        let last = *m.blocks[b].body.last().unwrap();
        assert!(matches!(m.insts[last as usize].op, Op::Store(_, v) if v == x));
    }

    // ---- DOM_LOADS and the host's tables as values: from vodka (skuza-oss/vodka,
    // ---- GPL-3.0-or-later) efcd2ae (#3145 as vodka holds it), its tests as they stand at v0.5.2
    // ---- (its `opt.rs` 10365, 10421, 12422, 9090), with the helpers `calls` (8055) and `raw`
    // ---- (8811), unchanged but where a note says otherwise (2026-12-10).

    /// The calls of `name` in block `b`, in order.
    fn calls(m: &Module, b: usize, name: &str) -> Vec<V> {
        m.blocks[b]
            .body
            .iter()
            .copied()
            .map(V::Inst)
            .filter(|&v| m.call_args(v, name).is_some())
            .collect()
    }

    fn raw(s: &mut Shader, b: usize, handle: V, address: V, float: bool) -> V {
        let unused = s.m.undef(s.t.i32);
        let one = s.m.i8(1);
        let four = s.m.i32(4);
        let (name, ret) = if float {
            ("rawBufferLoad.f32", s.t.res_ret)
        } else {
            (
                "rawBufferLoad.i32",
                s.m.ty(TypeDef::Struct(
                    Some("dx.types.ResRet.i32".into()),
                    vec![s.t.i32; 5],
                )),
            )
        };
        s.op(
            b,
            name,
            Attr::ReadOnly,
            ret,
            139,
            &[handle, address, unused, one, four],
        )
    }

    #[test]
    fn raw_srv_reuse_requires_dominance_and_an_unbroken_memory_region() {
        for (uav, write, back_edge, different_offset, same) in [
            (false, false, false, false, true),
            (false, true, false, false, false),
            (false, false, true, false, false),
            (true, false, false, false, false),
            (false, false, false, true, false),
        ] {
            let Diamond {
                k: Kit {
                    mut m, b, writes, ..
                },
                then,
                other,
                join,
                x,
                y,
                c,
            } = diamond();
            let i32t = m.int(32);
            let props = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
            let ty = m.func_ty(i32t, vec![i32t, i32t, props]);
            let annotate = m.function("dx.op.annotateHandle", ty, Some(Attr::ReadNone), false);
            let ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
            let load = m.function("dx.op.rawBufferLoad.i32", ty, Some(Attr::ReadOnly), false);
            let (op, zero) = (m.i32(216), m.i32(0));
            let kind = m.i32(if uav { 0x100b } else { 11 });
            let desc = m.aggregate(props, &[kind, zero]);
            let h = m.call(b, annotate, vec![op, x, desc]);
            let op = m.i32(139);
            let first = m.call(b, load, vec![op, h, x]);
            if write {
                m.call(other, writes, vec![x, y]);
            }
            if back_edge {
                let tail = m.new_block();
                m.terminate(join, Term::CondBr(c, then, tail));
                m.terminate(tail, Term::Ret);
                // The next iteration observes this store before reaching join.
                m.call(then, writes, vec![y, x]);
            }
            let second = m.call(
                join,
                load,
                vec![op, h, if different_offset { y } else { x }],
            );
            m.call(join, writes, vec![first, second]);
            m.optimise(DOM_LOADS);
            assert_eq!(
                stores(&m, join),
                [vec![first, if same { first } else { second }]]
            );
        }
    }

    // (ours, 2026-12-10) The same load in a dominated block, with the passes this tree had
    // before the port: reused with the bit, kept without it.
    #[test]
    fn raw_srv_reuse_across_blocks_needs_its_bit() {
        // (without `DEAD`, which would number the kit's functions anew, and `FOLD`, whose
        // `simplify_cfg` would join the empty diamond's blocks)
        for passes in [REUSE | FACTS | LOADS | FIXED, DOM_LOADS | REUSE | FACTS] {
            let Diamond {
                k: Kit {
                    mut m, b, writes, ..
                },
                join,
                x,
                ..
            } = diamond();
            let i32t = m.int(32);
            let props = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
            let ty = m.func_ty(i32t, vec![i32t, i32t, props]);
            let annotate = m.function("dx.op.annotateHandle", ty, Some(Attr::ReadNone), false);
            let ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
            let load = m.function("dx.op.rawBufferLoad.i32", ty, Some(Attr::ReadOnly), false);
            let (op, zero, kind) = (m.i32(216), m.i32(0), m.i32(11));
            let desc = m.aggregate(props, &[kind, zero]);
            let h = m.call(b, annotate, vec![op, x, desc]);
            let op = m.i32(139);
            let first = m.call(b, load, vec![op, h, x]);
            let second = m.call(join, load, vec![op, h, x]);
            // (the store after the second load keeps `FIXED` from taking every read as fixed,
            // and starts no region before it)
            m.call(join, writes, vec![first, second]);
            m.optimise(passes);
            let reused = passes & DOM_LOADS != 0;
            assert_eq!(
                stores(&m, join),
                [vec![first, if reused { first } else { second }]]
            );
        }
    }

    #[test]
    fn host_table_raw_srv_reads_are_reused_across_writes_and_back_edges() {
        for (slot, space, kind, expected_pure) in [
            (u32::from(SLOT_STRIDES), ROOT_CBV_SPACE, 0i8, true),
            (u32::from(SLOT_SHIFTS), ROOT_CBV_SPACE, 0i8, true),
            (u32::from(SLOT_TABLES), ROOT_CBV_SPACE, 0i8, true),
            (u32::from(SLOT_MEMORY), ROOT_CBV_SPACE, 0i8, true),
            // SLOT_FAULTS shares slot 253 with SLOT_SHIFTS, but is a UAV (kind 2), not an SRV.
            (u32::from(SLOT_SHIFTS), ROOT_CBV_SPACE, 2i8, false),
            (u32::from(SLOT_STRIDES), 0, 0i8, false),
            (10, ROOT_CBV_SPACE, 0i8, false),
        ] {
            let Diamond {
                k: Kit {
                    mut m, b, writes, ..
                },
                then,
                join,
                x,
                y,
                c,
                ..
            } = diamond();
            let i8t = m.int(8);
            let i1t = m.int(1);
            let i32t = m.int(32);
            let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
            let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
            let create_ty = m.func_ty(i32t, vec![i32t, bind_ty, i32t, i1t]);
            let create = m.function(
                "dx.op.createHandleFromBinding",
                create_ty,
                Some(Attr::ReadNone),
                false,
            );
            let ann_ty = m.func_ty(i32t, vec![i32t, i32t, props_ty]);
            let annotate = m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
            let load_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
            let load = m.function("dx.op.rawBufferLoad.i32", load_ty, Some(Attr::ReadOnly), false);

            let slot_c = m.i32(slot);
            let space_c = m.i32(space);
            let srv_kind = m.i8(kind as u8);
            let bind = m.aggregate(bind_ty, &[slot_c, slot_c, space_c, srv_kind]);
            let zero = m.i32(0);
            let eleven = m.i32(11);
            let props = m.aggregate(props_ty, &[eleven, zero]);
            let op_create = m.i32(217);
            let op_ann = m.i32(216);
            let op_load = m.i32(139);
            let non_unif = m.bool(false);

            let raw_h = m.call(b, create, vec![op_create, bind, slot_c, non_unif]);
            let h = m.call(b, annotate, vec![op_ann, raw_h, props]);
            let first = m.call(b, load, vec![op_load, h, x]);
            let tail = m.new_block();
            m.terminate(join, Term::CondBr(c, then, tail));
            m.terminate(tail, Term::Ret);
            m.call(then, writes, vec![y, x]);
            let second = m.call(join, load, vec![op_load, h, x]);
            m.call(join, writes, vec![first, second]);
            m.optimise(REUSE);
            assert_eq!(
                stores(&m, join),
                [vec![first, if expected_pure { first } else { second }]]
            );
        }
    }

    #[test]
    fn fixed_reuses_reads_across_blocks_only_without_buffer_stores() {
        for has_store in [false, true] {
            let Diamond {
                k: Kit { mut m, b, reads, writes, .. },
                x,
                y,
                other,
                join,
                ..
            } = diamond();
            let i32t = m.int(32);
            let fty = m.func_ty(i32t, vec![i32t, i32t]);
            let store_out = m.function("dx.op.storeOutput.i32", fty, Some(Attr::NoUnwind), false);
            let first = m.call(b, reads, vec![x, y]);
            if has_store {
                m.call(other, writes, vec![x, y]);
            }
            let second = m.call(join, reads, vec![x, y]);
            m.call(join, store_out, vec![first, second]);
            m.optimise(FIXED);
            let out_args = m.blocks[join]
                .body
                .iter()
                .find_map(|&i| match &m.insts[i as usize].op {
                    Op::Call(g, args) if m.funcs[*g as usize].name == "dx.op.storeOutput.i32" => {
                        Some(args.clone())
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(out_args, vec![first, if has_store { second } else { first }]);
        }
    }

    // Adapted (2026-12-10): vodka joins the two reads in `right` with `LOADS` and runs the late
    // walk that finds the dominating read only with `GUARDS` ("enabled"); here the join is
    // [`RAW_READS`]'s (set 1) and the late walk follows whenever the passes after the rounds
    // changed something. So "enabled" is `RAW_READS` here, and without it the two reads stay
    // two, neither the dominating one.
    #[test]
    fn late_reuse_requires_a_dominating_immutable_load() {
        for (dominating, immutable, enabled) in [
            (true, true, true),
            (true, true, false),
            (true, false, true),
            (false, true, true),
        ] {
            let mut s = Shader::new(false);
            let entry = s.entry;
            let left = s.m.new_block();
            let right = s.m.new_block();
            let first_block = if dominating { entry } else { left };
            let handle = s.root_srv_handle(if immutable { SLOT_TABLES } else { 3 });
            let ptr = s.m.global("varying", s.t.i32, 3);
            let i = s.m.load(entry, ptr);
            let bound = s.m.i32(252);
            let at = s.m.bin(entry, Bin::And, i, bound);
            let four = s.m.i32(4);
            let next = s.m.bin(entry, Bin::Add, at, four);
            let zero = s.m.i32(0);
            let cond = s.m.cmp(entry, pred::NE, i, zero);
            let first = raw(&mut s, first_block, handle, at, false);
            let mask2 = s.m.i8(3);
            let V::Inst(first_id) = first else { unreachable!() };
            let Op::Call(_, args) = &mut s.m.insts[first_id as usize].op else {
                unreachable!()
            };
            args[4] = mask2;
            let value = s.m.extract(first_block, first, 0);
            // The table stays immutable even with a store through an
            // arbitrary UAV. An ordinary raw resource may alias it.
            let uav = s.root_uav_handle(3);
            let mask1 = s.m.i8(1);
            let undef = s.m.undef(s.t.i32);
            s.op(
                first_block,
                "rawBufferStore.i32",
                Attr::NoUnwind,
                s.t.void,
                140,
                &[uav, at, undef, value, undef, undef, undef, mask1, four],
            );
            s.m.terminate(entry, Term::CondBr(cond, left, right));
            s.m.terminate(left, Term::Ret);
            let a = raw(&mut s, right, handle, at, false);
            let b = raw(&mut s, right, handle, next, false);
            let x = s.m.extract(right, a, 0);
            let y = s.m.extract(right, b, 0);
            s.m.store(right, ptr, x);
            s.m.store(right, ptr, y);
            s.m.terminate(right, Term::Ret);

            let extra = if enabled { RAW_READS | GUARDS } else { GUARDS };
            s.m.optimise(DEAD | FIXED | LOADS | REUSE | extra);

            let name = "dx.op.rawBufferLoad.i32";
            assert_eq!(calls(&s.m, first_block, name), [first]);
            if dominating && immutable {
                // (2026-12-11) Since the vodka ports met upstream LarpCity #5460: upstream's walk
                // reuses a read of the host's tables that a wider one dominates (`known_raw`),
                // so `a` (one dword at `at`) is `first` (two dwords at `at`) before `RAW_READS`
                // can join `a` and `b`; `b` then has nothing to join and stays, with or without
                // `RAW_READS`. Vodka's form (one read left, `first`) was made on the old base.
                assert_eq!(calls(&s.m, right, name), [b]);
                assert!(matches!(instruction(&s.m, x), Op::Extract(r, 0) if *r == first));
                assert!(matches!(instruction(&s.m, y), Op::Extract(r, 0) if *r == b));
            } else if enabled {
                assert_eq!(calls(&s.m, right, name), [a]);
                assert!(matches!(instruction(&s.m, y), Op::Extract(r, 1) if *r == a));
            } else {
                assert_eq!(calls(&s.m, right, name), [a, b]);
                assert!(matches!(instruction(&s.m, y), Op::Extract(r, 0) if *r == b));
            }
        }
    }

    // (ours, 2026-12-10) Without its bit the integer folding changes nothing: the clamp that
    // cannot change the address stays.
    #[test]
    fn integer_bounds_change_nothing_without_their_bit() {
        let build = || {
            let mut m = Module::default();
            let b = m.new_block();
            let t = m.int(32);
            let f_ty = m.func_ty(t, vec![t; 3]);
            let umin = m.function("dx.op.binary.i32", f_ty, Some(Attr::ReadNone), false);
            let ptr = m.global("address", t, 3);
            let x = m.load(b, ptr);
            let (opcode, mask, limit) = (m.i32(40), m.i32(255), m.i32(1000));
            let clipped = m.bin(b, Bin::And, x, mask);
            let clamp = m.call(b, umin, vec![opcode, clipped, limit]);
            m.store(b, ptr, clamp);
            m.terminate(b, Term::Ret);
            (m, b, clamp)
        };
        // (2026-12-11) Without `FOLD`: upstream LarpCity #5460's `simplify` (in `FOLD`) now drops a
        // `UMin` whose operand is known to be below the limit too, so this clamp goes with
        // `FOLD` whatever `INT_RANGE` says. What is checked is still that `INT_RANGE` alone
        // drops it and nothing else here does.
        let (mut m, b, clamp) = build();
        m.optimise(DEAD | REUSE | FACTS);
        assert!(m.blocks[b].body.iter().any(|&i| V::Inst(i) == clamp));
        let (mut m, b, clamp) = build();
        m.optimise(DEAD | REUSE | FACTS | INT_RANGE);
        assert!(!m.blocks[b].body.iter().any(|&i| V::Inst(i) == clamp));
    }

    // ---- IDIOMS, the part in the walk: from vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de
    // ---- and 2a524c5 (Antigravity, its sprints 6 and 7), its tests as they stand at v0.5.2
    // ---- (its `opt.rs` 8288, 8337, 8353, 8402, 8481, 8760, 11339), unchanged but where a note
    // ---- says otherwise (2026-12-10).

    #[test]
    fn f16_round_trip_folds_only_the_widening_use_and_only_with_fast_fp() {
        for fast in [false, true] {
            let mut s = Shader::new(false);
            // (2026-12-10: the field itself; vodka's `set_fast_fp` is SET B's, in `bitcode.rs`)
            s.m.fast_fp = fast;
            let b = s.entry;
            let float = s.m.global("f", s.t.f32, 3);
            let bits = s.m.global("i", s.t.i32, 3);
            let x = s.m.load(b, float);
            let old = s.m.load(b, bits);
            let half = s.op(b, "legacyF32ToF16", Attr::ReadNone, s.t.i32, 130, &[x]);
            let lo = s.m.i32(0xffff);
            let hi = s.m.i32(0xffff_0000);
            let shift = s.m.i32(16);
            let old_hi = s.m.bin(b, Bin::And, old, hi);
            let packed_lo = s.m.bin(b, Bin::Or, old_hi, half);
            let mask_lo = s.m.bin(b, Bin::And, packed_lo, lo);
            let old_lo = s.m.bin(b, Bin::And, lo, old);
            let new_hi = s.m.bin(b, Bin::Shl, half, shift);
            let packed_hi = s.m.bin(b, Bin::Or, new_hi, old_lo);
            let high = s.m.bin(b, Bin::LShr, packed_hi, shift);
            let unsafe_mix = s.m.bin(b, Bin::Or, old, half);
            let wrong_shift = s.m.i32(15);
            let wrong_high = s.m.bin(b, Bin::LShr, packed_hi, wrong_shift);
            for h in [half, packed_lo, mask_lo, high, unsafe_mix, wrong_high] {
                let widened = s.op(b, "legacyF16ToF32", Attr::ReadNone, s.t.f32, 131, &[h]);
                s.m.store(b, float, widened);
            }
            s.m.store(b, bits, packed_hi);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD | INT_RANGE | IDIOMS);
            let kept = calls(&s.m, b, "dx.op.legacyF16ToF32");
            assert_eq!(kept.len(), if fast { 2 } else { 6 });
            let stored: Vec<_> = s.m.blocks[b]
                .body
                .iter()
                .filter_map(|&i| match s.m.insts[i as usize].op {
                    Op::Store(_, v) => Some(v),
                    _ => None,
                })
                .collect();
            assert_eq!(
                stored.iter().filter(|&&v| v == x).count(),
                if fast { 4 } else { 0 }
            );
            assert_eq!(stored.last(), Some(&packed_hi));
            assert_eq!(calls(&s.m, b, "dx.op.legacyF32ToF16"), [half]);
        }
    }

    fn count_low_ones(s: &mut Shader, b: usize, x: V, saturate: bool) -> V {
        let n31 = s.m.i32(31);
        let shift = s.m.bin(b, Bin::And, x, n31);
        let one = s.m.i32(1);
        let shifted = s.m.bin(b, Bin::Shl, one, shift);
        let mut bits = s.m.bin(b, Bin::Sub, shifted, one);
        if saturate {
            let n32 = s.m.i32(32);
            let full = s.m.i32(u32::MAX);
            let test = s.m.cmp(b, pred::IUGE, x, n32);
            bits = s.m.select(b, test, full, bits);
        }
        s.op(b, "unaryBits.i32", Attr::ReadNone, s.t.i32, 31, &[bits])
    }

    #[test]
    fn countbits_lane_masks_fold_at_every_boundary() {
        for bound in [31, 63, 64, u32::MAX] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let ptr = s.m.global("x", s.t.i32, 3);
            let input = s.m.load(b, ptr);
            let x = if bound == u32::MAX {
                input
            } else {
                let max = s.m.i32(bound);
                s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[input, max])
            };
            let zero = s.m.i32(0);
            let n32 = s.m.i32(32);
            let sub = s.m.bin(b, Bin::Sub, x, n32);
            let test = s.m.cmp(b, pred::IULT, x, n32);
            let y = s.m.select(b, test, zero, sub);
            let low = count_low_ones(&mut s, b, x, true);
            let high = count_low_ones(&mut s, b, y, true);
            let unsaturated = count_low_ones(&mut s, b, input, false);
            let sum = s.m.bin(b, Bin::Add, high, low);
            s.m.store(b, ptr, low);
            s.m.store(b, ptr, unsaturated);
            s.m.store(b, ptr, sum);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD | INT_RANGE | IDIOMS);
            let stored: Vec<_> = s.m.blocks[b]
                .body
                .iter()
                .filter_map(|&i| match s.m.insts[i as usize].op {
                    Op::Store(_, v) => Some(v),
                    _ => None,
                })
                .collect();
            assert!(calls(&s.m, b, "dx.op.unaryBits.i32").is_empty());
            if bound <= 64 {
                assert_eq!(stored[2], x);
            } else {
                assert_eq!(s.m.umin_limit(instruction(&s.m, stored[2])), Some((x, 64)));
            }
            for n in [0, 1, 30, 31, 32, 33, 62, 63, 64, 65, u32::MAX] {
                assert_eq!(eval_integer(&s.m, stored[0], n), n.min(bound).min(32));
                assert_eq!(eval_integer(&s.m, stored[1], n), n & 31);
                assert_eq!(eval_integer(&s.m, stored[2], n), n.min(bound).min(64));
            }
        }
    }

    #[test]
    fn uniform_lane_reads_drop_with_their_ballot_and_helper_fallback() {
        let mut s = Shader::new(true);
        let b = s.entry;
        let i32t = s.t.i32;
        let i1t = s.t.i1;
        let zero = s.m.i32(0);
        let yes = s.m.bool(true);
        let ptr = s.m.global("out", i32t, 3);
        let handle = s.user_data_handle();
        let cb_ty = s.m.named_struct("dx.types.CBufRet.i32", vec![i32t; 4]);
        let cb = s.op(
            b,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            cb_ty,
            59,
            &[handle, zero],
        );
        let x = s.m.extract(b, cb, 1);
        let handle = s.root_srv_handle(0);
        let loaded = raw(&mut s, b, handle, x, false);
        let loaded = s.m.extract(b, loaded, 0);
        let varied = s.op(b, "waveGetLaneIndex", Attr::ReadOnly, i32t, 111, &[]);
        let four = s.m.named_struct("dx.types.fouri32", vec![i32t; 4]);
        let ballot = s.op(b, "waveActiveBallot", Attr::NoUnwind, four, 116, &[yes]);
        let lo = s.m.extract(b, ballot, 0);
        let hi = s.m.extract(b, ballot, 1);
        let flo = s.op(b, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[lo]);
        let fhi = s.op(b, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[hi]);
        let n32 = s.m.i32(32);
        let fhi = s.m.bin(b, Bin::Add, fhi, n32);
        let in_lo = s.m.cmp(b, pred::NE, lo, zero);
        let in_hi = s.m.cmp(b, pred::NE, hi, zero);
        let any = s.m.bin(b, Bin::Or, in_lo, in_hi);
        let lane = s.m.select(b, in_lo, flo, fhi);
        let lane = s.m.select(b, any, lane, varied);
        let helper = s.op(b, "isHelperLane.i1", Attr::ReadOnly, i1t, 221, &[]);
        for input in [loaded, varied] {
            let first = s.op(
                b,
                "waveReadLaneFirst.i32",
                Attr::NoUnwind,
                i32t,
                118,
                &[input],
            );
            let at = s.op(
                b,
                "waveReadLaneAt.i32",
                Attr::NoUnwind,
                i32t,
                117,
                &[input, lane],
            );
            let picked = s.m.select(b, any, at, first);
            let guarded = s.m.select(b, helper, input, picked);
            s.m.store(b, ptr, guarded);
        }
        s.m.terminate(b, Term::Ret);
        s.m.optimise(FOLD | DEAD | IDIOMS);
        for (name, opcode) in [
            ("dx.op.waveReadLaneFirst.i32", 118),
            ("dx.op.waveReadLaneAt.i32", 117),
        ] {
            let kept = calls(&s.m, b, name);
            assert_eq!(kept.len(), 1);
            let args = s.m.call_args(kept[0], name).unwrap();
            assert_eq!((s.m.int_value(args[0]), args[1]), (Some(opcode), varied));
        }
        assert_eq!(calls(&s.m, b, "dx.op.waveActiveBallot"), [ballot]);
        assert!(
            s.m.blocks[b]
                .body
                .iter()
                .any(|&i| { matches!(s.m.insts[i as usize].op, Op::Store(_, v) if v == loaded) })
        );
    }

    #[test]
    fn group_id_broadcast_folds_but_a_potentially_mutable_buffer_does_not() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let i32t = s.t.i32;
        let ptr = s.m.global("out", i32t, 3);
        let zero = s.m.i32(0);
        let group = s.op(b, "groupId.i32", Attr::ReadNone, i32t, 94, &[zero]);
        let n128 = s.m.i32(128);
        let x = s.m.bin(b, Bin::Mul, group, n128);
        let broadcast = s.op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[x]);
        s.m.store(b, ptr, broadcast);
        let handle = s.root_uav_handle(0);
        let loaded = raw(&mut s, b, handle, x, false);
        let loaded = s.m.extract(b, loaded, 0);
        let broadcast = s.op(
            b,
            "waveReadLaneFirst.i32",
            Attr::NoUnwind,
            i32t,
            118,
            &[loaded],
        );
        s.m.store(b, ptr, broadcast);
        let one = s.m.i8(1);
        let four = s.m.i32(4);
        let undef = s.m.undef(i32t);
        s.op(
            b,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            s.t.void,
            140,
            &[handle, x, undef, zero, undef, undef, undef, one, four],
        );
        s.m.terminate(b, Term::Ret);
        s.m.optimise(FOLD | DEAD | IDIOMS);
        assert_eq!(calls(&s.m, b, "dx.op.waveReadLaneFirst.i32"), [broadcast]);
        assert!(
            s.m.blocks[b]
                .body
                .iter()
                .any(|&i| { matches!(s.m.insts[i as usize].op, Op::Store(_, v) if v == x) })
        );
    }

    #[test]
    fn bitfield_extract_folds_signed_unsigned_and_bounded_dynamic_offsets() {
        let mut m = Module::default();
        let b = m.new_block();
        let i32t = m.int(32);
        let ptr = m.global("input", i32t, 3);
        let v = m.load(b, ptr);
        let mask31 = m.i32(31);
        let offset = m.bin(b, Bin::And, v, mask31);
        let shifted = m.bin(b, Bin::LShr, v, offset);
        let noncontiguous = m.i32(0x1d);
        let mut cases = vec![(m.bin(b, Bin::And, shifted, noncontiguous), false)];
        for width in 1..=31 {
            let mask = m.i32((1u32 << width) - 1);
            cases.push((m.bin(b, Bin::And, mask, shifted), true));
        }
        let unbounded = m.bin(b, Bin::LShr, v, v);
        let rejected = m.bin(b, Bin::And, unbounded, mask31);
        for l in 1..=31 {
            let sh = m.i32(l);
            let left = m.bin(b, Bin::Shl, v, sh);
            for r in [l - 1, l, 31] {
                let sh = m.i32(r);
                for op in [Bin::AShr, Bin::LShr] {
                    cases.push((m.bin(b, op, left, sh), r >= l));
                }
            }
        }
        m.terminate(b, Term::Ret);
        let inputs = [
            0,
            1,
            0xfedc_ba98,
            0x8000_0000,
            0x7fff_ffff,
            0xffff_ffff,
            0x8000_0001,
        ];
        let expected: Vec<_> = cases
            .iter()
            .map(|&(v, _)| inputs.map(|x| eval_integer(&m, v, x)))
            .collect();

        m.optimise(IDIOMS);

        for ((v, folded), expected) in cases.into_iter().zip(expected) {
            assert_eq!(m.call_args(v, "dx.op.tertiary.i32").is_some(), folded);
            assert_eq!(inputs.map(|x| eval_integer(&m, v, x)), expected);
        }
        assert!(matches!(instruction(&m, rejected), Op::Bin(Bin::And, ..)));
    }

    #[test]
    fn countbits_mask_lt_pair_folds_to_console_lane() {
        let Kit {
            mut m,
            b: entry,
            pure: _,
            reads: _,
            writes,
        } = kit();
        let i32t = m.int(32);
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        let load_input = m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
        let unary_bits = m.function("dx.op.unaryBits.i32", fty, Some(Attr::ReadNone), false);
        let k63 = m.i32(63);
        let k32 = m.i32(32);
        let k31 = m.i32(31);
        let k1 = m.i32(1);
        let k0 = m.i32(0);
        let km1 = m.i32(u32::MAX);
        let k_cb = m.i32(31);

        let tid = m.call(entry, load_input, vec![k0, k0]);
        let cl = m.bin(entry, Bin::And, tid, k63);
        // Low half mask < cl
        let sh_lo = m.bin(entry, Bin::And, cl, k31);
        let s1_lo = m.bin(entry, Bin::Shl, k1, sh_lo);
        let sub_lo = m.bin(entry, Bin::Sub, s1_lo, k1);
        let uge_lo = m.cmp(entry, pred::IUGE, cl, k32);
        let sel_lo = m.select(entry, uge_lo, km1, sub_lo);
        let cnt_lo = m.call(entry, unary_bits, vec![k_cb, sel_lo]);
        // High half mask < cl
        let ult_cl = m.cmp(entry, pred::IULT, cl, k32);
        let cl_m32 = m.bin(entry, Bin::Sub, cl, k32);
        let below_hi = m.select(entry, ult_cl, k0, cl_m32);
        let sh_hi = m.bin(entry, Bin::And, below_hi, k31);
        let s1_hi = m.bin(entry, Bin::Shl, k1, sh_hi);
        let sub_hi = m.bin(entry, Bin::Sub, s1_hi, k1);
        let uge_hi = m.cmp(entry, pred::IUGE, below_hi, k32);
        let sel_hi = m.select(entry, uge_hi, km1, sub_hi);
        let cnt_hi = m.call(entry, unary_bits, vec![k_cb, sel_hi]);
        let total = m.bin(entry, Bin::Add, cnt_hi, cnt_lo);
        m.call(entry, writes, vec![total, k0]);
        m.terminate(entry, Term::Ret);

        let expected: Vec<_> = [0u32, 1, 17, 31, 32, 45, 63, 64, 127]
            .into_iter()
            .map(|x| run(&m, &[x])[0].1[0])
            .collect();
        m.optimise(ALL);
        let kept: Vec<_> = m.blocks[entry]
            .body
            .iter()
            .filter_map(|&id| match &m.insts[id as usize].op {
                Op::Call(f, _) if m.funcs[*f as usize].name == "dx.op.unaryBits.i32" => Some(id),
                _ => None,
            })
            .collect();
        assert!(kept.is_empty(), "expected Countbits pair to fold away: {kept:?}");
        for (x, want) in [0u32, 1, 17, 31, 32, 45, 63, 64, 127].into_iter().zip(expected) {
            assert_eq!(want, (x & 63) as u64);
            assert_eq!(run(&m, &[x])[0].1[0], want);
        }
    }

    // (ours, 2026-12-10) Without its bit nothing of the walk's idioms happens: the extract stays
    // two instructions and the lane read stays.
    #[test]
    fn idioms_change_nothing_without_their_bit() {
        let build = || {
            let mut s = Shader::new(false);
            let b = s.entry;
            let i32t = s.t.i32;
            let ptr = s.m.global("out", i32t, 3);
            let x = s.m.load(b, ptr);
            let (eight, mask) = (s.m.i32(8), s.m.i32(0xff));
            let shifted = s.m.bin(b, Bin::LShr, x, eight);
            let field = s.m.bin(b, Bin::And, shifted, mask);
            s.m.store(b, ptr, field);
            let zero = s.m.i32(0);
            let group = s.op(b, "groupId.i32", Attr::ReadNone, i32t, 94, &[zero]);
            let first = s.op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[group]);
            s.m.store(b, ptr, first);
            s.m.terminate(b, Term::Ret);
            (s, b, field)
        };
        for (passes, folded) in [(DEAD | FOLD | REUSE | FACTS, false), (DEAD | FOLD | IDIOMS, true)]
        {
            let (mut s, b, field) = build();
            s.m.optimise(passes);
            assert_eq!(s.m.call_args(field, "dx.op.tertiary.i32").is_some(), folded);
            assert_eq!(calls(&s.m, b, "dx.op.waveReadLaneFirst.i32").is_empty(), folded);
        }
    }

    // ---- PEEPHOLES, the integer and call folds: from vodka (skuza-oss/vodka,
    // ---- GPL-3.0-or-later), its tests as they stand at v0.5.2 (its `opt.rs` 10605, 11977,
    // ---- 12049, 12853), with `PEEPHOLES` added to their passes (vodka makes these folds under
    // ---- `FOLD`) and adapted where a note says: what they also asked of upstream's `simplify`
    // ---- (#5460: a remainder or division by a power of two, selects of bits, an inverted
    // ---- condition, a value `or` its own `not`) is left out here, as this tree's walk does not
    // ---- have it until the merge onto upstream (2026-12-10).

    #[test]
    fn binary_umin_and_const_heap_handle_fold() {
        let Kit { mut m, b, writes, .. } = kit();
        let i1t = m.int(1);
        let i32t = m.int(32);
        let bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        let bin_fn = m.function("dx.op.binary.i32", bin_ty, Some(Attr::ReadNone), false);
        let heap_ty = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
        let heap_fn = m.function(
            "dx.op.createHandleFromHeap",
            heap_ty,
            Some(Attr::ReadNone),
            false,
        );
        let op_bin = m.i32(40); // UMin
        let c75 = m.i32(75);
        let c2047 = m.i32(2047);
        let clamped = m.call(b, bin_fn, vec![op_bin, c75, c2047]);
        let op_heap = m.i32(218);
        let f_false = m.bool(false);
        let f_true = m.bool(true);
        let h = m.call(b, heap_fn, vec![op_heap, clamped, f_false, f_true]);
        m.call(b, writes, vec![h, clamped]);
        m.terminate(b, Term::Ret);
        // (adapted: the constant UMin is upstream's `simplify`'s since #5460; here INT_RANGE
        // takes it, a clamp that cannot change its value)
        m.optimise(FOLD | DEAD | PEEPHOLES | INT_RANGE);

        let heap_args = m.blocks[b]
            .body
            .iter()
            .find_map(|&id| match &m.insts[id as usize].op {
                Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.createHandleFromHeap" => {
                    Some(args.clone())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(m.int_k(heap_args[1]), Some((32, 75)));
        assert_eq!(m.int_k(heap_args[3]), Some((1, 0)));
    }

    #[test]
    fn folds_urem_pow2_add_low_mask_umin_cmp0_and_bool_selects() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i1t = m.int(1);
        let i32t = m.int(32);
        let k0 = m.i32(0);
        let kneg1 = m.k(i32t, 32, u64::from(u32::MAX));
        let kneg32 = m.k(i32t, 32, u64::from((-32i32) as u32));
        let k4096 = m.i32(4096);
        let btrue = m.bool(true);

        let tid = m.emit_dx_op(entry, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
        let lane = m.emit_dx_op(entry, "waveGetLaneIndex", Attr::ReadNone, i32t, 111, &[]);
        // ((tid & -32) + (lane & 31)) & 31 -> (lane & 31)
        // (adapted: vodka's `% 32`, which upstream's `simplify` makes `& 31`)
        let aligned = m.bin(entry, Bin::And, tid, kneg32);
        let k31 = m.k(i32t, 32, 31);
        let lane_bound = m.bin(entry, Bin::And, lane, k31);
        let sum = m.bin(entry, Bin::Add, aligned, lane_bound);
        let urem = m.bin(entry, Bin::And, sum, k31);

        // cmp ne (UMin(tid, 4096)), 0 inside known != 0 branch -> folds
        let not_zero = m.cmp(entry, pred::EQ, tid, k0);
        let nz_blk = m.new_block();
        let join = m.new_block();
        m.terminate(entry, Term::CondBr(not_zero, join, nz_blk));

        let umin_z = m.emit_dx_op(nz_blk, "binary.i32", Attr::ReadNone, i32t, 40, &[tid, k4096]);
        let cmp_umin = m.cmp(nz_blk, pred::NE, umin_z, k0);
        // select(c, -1, 0) == -1 -> c
        // (adapted: vodka's chain of selects of bits after it is upstream's `simplify`'s)
        let neg_or_zero = m.select(nz_blk, cmp_umin, kneg1, k0);
        let is_neg = m.cmp(nz_blk, pred::EQ, neg_or_zero, kneg1);
        let sel_z = m.cast(nz_blk, Cast::ZExt, is_neg, i32t);
        m.terminate(nz_blk, Term::Br(join));

        let phi_b = m.phi(join, i1t);
        m.set_phi(phi_b, vec![(btrue, entry), (is_neg, nz_blk)]);
        let phi_res = m.phi(join, i32t);
        m.set_phi(phi_res, vec![(k0, entry), (sel_z, nz_blk)]);
        let out = m.bin(join, Bin::Add, urem, phi_res);
        let _w = m.call(join, writes, vec![out, k0]);
        m.terminate(join, Term::Ret);

        m.optimise(ALL);

        let reached = m.reached();
        for (bi, blk) in m.blocks.iter().enumerate() {
            if !reached[bi] {
                continue;
            }
            for &id in &blk.body {
                assert!(
                    !matches!(m.insts[id as usize].op, Op::Bin(Bin::URem, _, _)),
                    "URem pow2 should lower to And"
                );
                if matches!(m.insts[id as usize].op, Op::Select(..)) {
                    panic!("i1 selects and cmp_umin select should all simplify away");
                }
                // (ours: the aligned part of the sum is gone with the mask)
                assert!(
                    !matches!(m.insts[id as usize].op, Op::Bin(Bin::And, _, k) if k == kneg32),
                    "the low mask should drop the aligned term"
                );
            }
        }
    }

    #[test]
    fn folds_pow2_udiv_xor_select_unary_bits_and_wave32_ballot() {
        let before = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(true));
        let result = std::panic::catch_unwind(|| {
            let Kit {
                mut m,
                b: entry,
                writes,
                ..
            } = kit();
            let i32t = m.int(32);
            let four = m.named_struct("dx.types.fouri32", vec![i32t; 4]);
            let k0 = m.i32(0);
            let k8 = m.i32(8);
            let k32 = m.i32(32);
            let k_dead = m.k(i32t, 32, 0x0000_00F0);
            let btrue = m.bool(true);

            let tid = m.emit_dx_op(entry, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
            let lane = m.emit_dx_op(entry, "waveGetLaneIndex", Attr::ReadNone, i32t, 111, &[]);
            let lane_uge_32 = m.cmp(entry, pred::IUGE, lane, k32);

            let ballot = m.emit_dx_op(entry, "waveActiveBallot", Attr::NoUnwind, four, 116, &[btrue]);
            let hi = m.extract(entry, ballot, 1);
            let lo = m.extract(entry, ballot, 0);
            let c = m.cmp(entry, pred::IULT, tid, k32);
            let s0 = m.select(entry, c, k0, lo);
            let s1 = m.select(entry, c, lo, k0);
            let cb0 = m.emit_dx_op(entry, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[s0]);
            let cb1 = m.emit_dx_op(entry, "unaryBits.i32", Attr::ReadNone, i32t, 31, &[s1]);
            let sum_cb = m.bin(entry, Bin::Add, cb0, cb1);
            let any_set = m.cmp(entry, pred::NE, sum_cb, k0);

            // (adapted: vodka's `tid / 8`, its inverted select of bits and that select `or`
            // its own `not` are upstream's `simplify`'s)
            let fbl0 = m.emit_dx_op(entry, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[k0]);
            let fbl4 = m.emit_dx_op(entry, "unaryBits.i32", Attr::ReadNone, i32t, 32, &[k_dead]);

            let any_set_i = m.cast(entry, Cast::ZExt, any_set, i32t);
            let lane_guard_i = m.select(entry, lane_uge_32, k32, k8);

            let _w0 = m.call(entry, writes, vec![tid, hi]);
            let _w1 = m.call(entry, writes, vec![any_set_i, k0]);
            let _w2 = m.call(entry, writes, vec![lane_guard_i, k0]);
            let _w3 = m.call(entry, writes, vec![fbl0, fbl4]);
            m.terminate(entry, Term::Ret);

            m.optimise(ALL);

            let body = &m.blocks[entry].body;
            for &id in body {
                let op = &m.insts[id as usize].op;
                assert!(!matches!(op, Op::Extract(_, 1)), "Wave32 ballot extract 1 should fold to 0");
                if let Op::Call(f, args) = op
                    && m.funcs[*f as usize].name == "dx.op.unaryBits.i32"
                {
                    panic!("all unaryBits (countbits + const FirstbitLo) should fold or be eliminated, found {:?}", args);
                }
                assert!(!matches!(op, Op::Select(..)), "inverted/constant i1 select and lane_uge_32 select should fold");
            }
            // (ours: the constants the folds give are what is written; `DEAD` numbers the
            // functions anew, so the kit's writes are found by name)
            let written: Vec<_> = body
                .iter()
                .filter_map(|&id| match &m.insts[id as usize].op {
                    Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.bufferStore.i32" => {
                        Some((m.int_k(args[0]).map(|k| k.1), m.int_k(args[1]).map(|k| k.1)))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(written[0].1, Some(0), "the ballot's high word");
            assert_eq!(written[2], (Some(8), Some(0)), "the lane is below 32");
            assert_eq!(written[3], (Some(u64::from(u32::MAX)), Some(4)), "FirstbitLo of constants");
        });
        crate::emit::lower::TEST_HOST_WAVE32.set(before);
        result.unwrap();
    }

    #[test]
    fn folds_binary_i32_identities_pow2_mul_and_ubfe_of_shl() {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([64, 1, 1]);
        let b = s.entry;
        let h_srv = s.root_srv_handle(0);
        let h_uav = s.root_uav_handle(1);
        let undef = s.m.undef(s.t.i32);
        let m1 = s.m.i8(1);
        let m15 = s.m.i8(15);
        let k0 = s.m.i32(0);
        let k4 = s.m.i32(4);
        let k24 = s.m.i32(24);
        let k128 = s.m.i32(128);
        let kmask = s.m.i32(0xFFFC);
        let kmax = s.m.i32(u32::MAX);
        let kimin = s.m.i32(0x8000_0000);
        let kimax = s.m.i32(0x7FFF_FFFF);

        let res_i32 = s.m.named_struct("dx.types.ResRet.i32", vec![s.t.i32; 5]);
        // Load a dynamic base x bounded below MAX_BYTE so Shader::op's MAX_BYTE clamp folds too.
        let r_in = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, res_i32, 139, &[h_srv, k0, undef, m1, k4]);
        let raw_x = s.m.extract(b, r_in, 0);
        let x = s.m.bin(b, Bin::And, raw_x, kmask);
        let umax0 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 39, &[k0, x]);
        let umin_max = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[umax0, kmax]);
        let imax_min = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 37, &[umin_max, kimin]);
        let imin_max = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 38, &[imax_min, kimax]);
        // Two adjacent loads at imin_max (= x) and x + 4 should coalesce via WIDE!
        let l0 = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, res_i32, 139, &[h_srv, imin_max, undef, m1, k4]);
        let x4 = s.m.bin(b, Bin::Add, x, k4);
        let l1 = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, res_i32, 139, &[h_srv, x4, undef, m1, k4]);
        let v0 = s.m.extract(b, l0, 0);
        let v1 = s.m.extract(b, l1, 0);

        // mul(v0, 128) -> shl(v0, 7)
        let prod = s.m.bin(b, Bin::Mul, v0, k128);

        // Ubfe(4, 24, v1 << 24) -> v1 & 15
        let sh = s.m.bin(b, Bin::Shl, v1, k24);
        let ubfe = s.op(b, "tertiary.i32", Attr::ReadNone, s.t.i32, 52, &[k4, k24, sh]);

        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &[h_uav, k0, undef, prod, ubfe, v0, v1, m15, k4]);
        s.m.terminate(b, Term::Ret);

        s.m.optimise(ALL);

        let body = &s.m.blocks[b].body;
        let has_binary_i32 = body.iter().any(|&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, _) if s.m.funcs[*f as usize].name == "dx.op.binary.i32"));
        let has_mul = body.iter().any(|&id| matches!(s.m.insts[id as usize].op, Op::Bin(Bin::Mul, _, _)));
        let has_ubfe = body.iter().any(|&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, _) if s.m.funcs[*f as usize].name == "dx.op.tertiary.i32"));
        let raw_loads = body.iter().filter(|&&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, _) if s.m.funcs[*f as usize].name == "dx.op.rawBufferLoad.i32")).count();

        assert!(!has_binary_i32, "all binary.i32 identity clamps should fold away");
        assert!(!has_mul, "power-of-two mul should strength-reduce to shl");
        assert!(!has_ubfe, "Ubfe(4, 24, x << 24) should fold to x & 15");
        assert_eq!(raw_loads, 2, "initial load + coalesced 2-dword load at x");
    }

    // ---- PEEPHOLES, the float folds: from vodka (skuza-oss/vodka, GPL-3.0-or-later), its tests
    // ---- as they stand at v0.5.2 (its `opt.rs` 11803, 13082), with `PEEPHOLES` added and
    // ---- adapted where a note says (2026-12-10).

    #[test]
    fn folds_add_sub_shift_mask_bfrev_float_ops_and_uniform_heap_nu() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i1t = m.int(1);
        let i32t = m.int(32);
        let f32t = m.float();
        let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
        let r_ty = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);
        let cbuf_ty = m.named_struct("dx.types.CBufRet.i32", vec![i32t; 4]);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k4 = m.i32(4);
        let k8 = m.i32(8);
        let k16 = m.i32(16);
        let k255 = m.i32(255);
        let k65535 = m.i32(65535);
        let k17336 = m.i32(17336);
        let bfalse = m.bool(false);
        let btrue = m.bool(true);

        let tid = m.emit_dx_op(
            entry,
            "threadId.i32",
            Attr::ReadNone,
            i32t,
            93,
            &[k0],
        );
        // (tid + 17336) - 17336 -> tid
        let add_k = m.bin(entry, Bin::Add, tid, k17336);
        let cancel_k = m.bin(entry, Bin::Sub, add_k, k17336);
        // zext(tid < 10) + (tid & 255) <= 256 -> ((x << 16) >> 16) -> x
        let cmp = m.cmp(entry, pred::IULT, cancel_k, k8);
        let z = m.cast(entry, Cast::ZExt, cmp, i32t);
        let lo = m.bin(entry, Bin::And, cancel_k, k255);
        let sum_bounded = m.bin(entry, Bin::Add, z, lo);
        let shl16 = m.bin(entry, Bin::Shl, sum_bounded, k16);
        let lshr16 = m.bin(entry, Bin::LShr, shl16, k16);
        // ((tid << 16) >> 16) & 65535 -> tid & 65535
        let shl_u = m.bin(entry, Bin::Shl, tid, k16);
        let lshr_u = m.bin(entry, Bin::LShr, shl_u, k16);
        let masked = m.bin(entry, Bin::And, lshr_u, k65535);
        // Bfrev(1) -> 0x80000000
        let bfrev = m.emit_dx_op(entry, "unary.i32", Attr::ReadNone, i32t, 30, &[k1]);

        // FMax / FMin / FMad
        let f1 = m.f32(1.0f32.to_bits());
        let f2 = m.f32(2.0f32.to_bits());
        let f3 = m.f32(3.0f32.to_bits());
        let fmax_const = m.emit_dx_op(entry, "binary.f32", Attr::ReadNone, f32t, 35, &[f1, f2]);
        let fmad_const =
            m.emit_dx_op(entry, "tertiary.f32", Attr::ReadNone, f32t, 46, &[f2, f3, fmax_const]);
        let f_in = m.cast(entry, Cast::SiToFp, tid, f32t);
        let fmax1 = m.emit_dx_op(entry, "binary.f32", Attr::ReadNone, f32t, 35, &[f_in, f1]);
        let fmax2 = m.emit_dx_op(entry, "binary.f32", Attr::ReadNone, f32t, 35, &[fmax1, f2]);
        let fmin1 = m.emit_dx_op(entry, "binary.f32", Attr::ReadNone, f32t, 36, &[fmax2, fmad_const]);
        let fmin2 = m.emit_dx_op(entry, "binary.f32", Attr::ReadNone, f32t, 36, &[fmin1, fmad_const]);
        let f_bits = m.cast(entry, Cast::Bitcast, fmin2, i32t);

        // Uniform heap handle with nonUniformIndex = true -> cleared to false
        let cbuf_h = m.emit_dx_op(
            entry,
            "createHandleFromHeap",
            Attr::ReadNone,
            h_ty,
            218,
            &[k0, bfalse, bfalse],
        );
        let cb_load = m.emit_dx_op(
            entry,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            cbuf_ty,
            59,
            &[cbuf_h, k0],
        );
        let cb_w = m.extract(entry, cb_load, 0);
        let cb_idx = m.bin(entry, Bin::Add, cb_w, k4);
        let nu_h = m.emit_dx_op(
            entry,
            "createHandleFromHeap",
            Attr::ReadNone,
            h_ty,
            218,
            &[cb_idx, bfalse, btrue],
        );
        let ann = m.emit_dx_op(
            entry,
            "annotateHandle",
            Attr::ReadNone,
            h_ty,
            216,
            &[nu_h, k0],
        );
        let mask1 = m.i8(1);
        let buf = m.emit_dx_op(
            entry,
            "rawBufferLoad.i32",
            Attr::ReadOnly,
            r_ty,
            139,
            &[ann, lshr16, k0, mask1, k4],
        );
        let bw = m.extract(entry, buf, 0);

        let a1 = m.bin(entry, Bin::Add, bw, masked);
        let a2 = m.bin(entry, Bin::Add, a1, bfrev);
        let a3 = m.bin(entry, Bin::Add, a2, f_bits);
        let _w = m.call(entry, writes, vec![a3, k0]);
        m.terminate(entry, Term::Ret);
        let _ = i1t;

        m.optimise(ALL);

        let mut heap_calls = 0usize;
        let mut shl_count = 0usize;
        let mut lshr_count = 0usize;
        let mut bfrev_count = 0usize;
        let mut fmax_count = 0usize;
        let mut fmin_count = 0usize;
        let mut fmad_count = 0usize;
        let mut has_80000000 = false;
        let mut has_17336 = false;
        for &id in &m.blocks[entry].body {
            match &m.insts[id as usize].op {
                Op::Bin(Bin::Shl, _, _) => shl_count += 1,
                Op::Bin(Bin::LShr, _, _) => lshr_count += 1,
                Op::Bin(Bin::Add, _, k) | Op::Bin(Bin::Sub, _, k) => {
                    if m.int_k(*k) == Some((32, 0x8000_0000)) {
                        has_80000000 = true;
                    }
                    if m.int_k(*k) == Some((32, 17336)) {
                        has_17336 = true;
                    }
                }
                Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                    "dx.op.createHandleFromHeap" => heap_calls += 1,
                    "dx.op.unary.i32" => bfrev_count += 1,
                    "dx.op.binary.f32" => {
                        if m.int_k(args[0]) == Some((32, 35)) {
                            fmax_count += 1;
                        } else if m.int_k(args[0]) == Some((32, 36)) {
                            fmin_count += 1;
                        }
                    }
                    "dx.op.tertiary.f32" => fmad_count += 1,
                    _ => {}
                },
                _ => {}
            }
        }
        assert!(!has_17336, "17336 add/sub pair should cancel");
        assert_eq!(shl_count, 0, "both shl(16) should fold away");
        assert_eq!(lshr_count, 0, "both lshr(16) should fold away");
        assert_eq!(bfrev_count, 0, "Bfrev(1) should constant fold");
        assert!(has_80000000, "folded Bfrev(1) constant 0x80000000 should be used");
        assert_eq!(fmax_count, 1, "nested FMax should collapse to one");
        assert_eq!(fmin_count, 1, "redundant FMin should collapse to one");
        assert_eq!(fmad_count, 0, "constant FMad should fold");
        assert!(heap_calls >= 1);
        // (adapted: vodka's last check, a heap handle of a constant-buffer index made uniform,
        // is SET B's `WAVE_UNIFORM`, not a fold of the walk)
    }

    #[test]
    fn folds_and_of_ubfe_and_med3_constant_clamp() {
        let mut s = crate::emit::shader::Shader::new(false);
        let b = s.entry;
        let ptr_i = s.m.global("in_i", s.t.i32, 3);
        let ptr_f = s.m.global("in_f", s.t.f32, 3);
        let iv = s.m.load(b, ptr_i);
        let fv = s.m.load(b, ptr_f);

        // and(Ubfe(16, 8, iv), 255) -> Ubfe(8, 8, iv)
        let k16 = s.m.i32(16);
        let k8 = s.m.i32(8);
        let k255 = s.m.i32(255);
        let ubfe = s.op(b, "tertiary.i32", Attr::ReadNone, s.t.i32, 52, &[k16, k8, iv]);
        let masked = s.m.bin(b, Bin::And, ubfe, k255);

        // med3(fv, 0.0, 1.0) = FMax(FMin(fv, 0.0), FMin(FMax(fv, 0.0), 1.0)) -> Saturate(fv)
        let f0 = s.m.f32(0.0f32.to_bits());
        let f1 = s.m.f32(1.0f32.to_bits());
        let mn0 = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 36, &[fv, f0]);
        let mx0 = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[fv, f0]);
        let mn1 = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 36, &[mx0, f1]);
        let med = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[mn0, mn1]);

        s.m.store(b, ptr_i, masked);
        s.m.store(b, ptr_f, med);
        s.m.terminate(b, Term::Ret);

        // (adapted: the field itself; vodka's `set_fast_fp` is SET B's)
        s.m.fast_fp = true;
        s.m.optimise(DEAD | FOLD | REUSE | PEEPHOLES);

        assert!(matches!(
            s.m.call_args(masked, "dx.op.tertiary.i32"),
            Some([op, w, off, val]) if s.m.int_value(*op) == Some(52)
                && s.m.int_value(*w) == Some(8)
                && s.m.int_value(*off) == Some(8)
                && *val == iv
        ));
        let has_binary_f32 = s.m.blocks[b]
            .body
            .iter()
            .any(|&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, _) if s.m.funcs[*f as usize].name == "dx.op.binary.f32"));
        let has_sat = s.m.blocks[b]
            .body
            .iter()
            .any(|&id| matches!(&s.m.insts[id as usize].op, Op::Call(f, args) if s.m.funcs[*f as usize].name == "dx.op.unary.f32" && s.m.int_value(args[0]) == Some(7)));
        assert!(!has_binary_f32, "med3(x, 0.0, 1.0) should collapse all FMin/FMax calls");
        assert!(has_sat, "med3(x, 0.0, 1.0) should fold to Saturate(x)");
    }

    // (ours, 2026-12-10) Without fast maths only the exact float folds happen: nested FMax
    // constants join, a clamp to [0, 1] stays two calls; without the bit, none.
    #[test]
    fn float_peepholes_are_exact_without_fast_maths_and_need_their_bit() {
        let build = || {
            let mut s = Shader::new(false);
            let b = s.entry;
            let ptr = s.m.global("f", s.t.f32, 3);
            let x = s.m.load(b, ptr);
            let [f0, f1, f2] = [0.0f32, 1.0, 2.0].map(|k| s.m.f32(k.to_bits()));
            let inner = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[x, f1]);
            let outer = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[inner, f2]);
            let low = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 35, &[x, f0]);
            let clamp = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, 36, &[low, f1]);
            s.m.store(b, ptr, outer);
            s.m.store(b, ptr, clamp);
            s.m.terminate(b, Term::Ret);
            (s, b, x, outer, clamp)
        };
        for (passes, folded) in [(DEAD | FOLD | REUSE, false), (DEAD | FOLD | REUSE | PEEPHOLES, true)] {
            let (mut s, b, x, outer, clamp) = build();
            s.m.optimise(passes);
            let args = s.m.call_args(outer, "dx.op.binary.f32").unwrap().to_vec();
            assert_eq!(args[1] == x, folded);
            assert_eq!(s.m.float_k(args[2]), Some(2.0));
            assert!(s.m.call_args(clamp, "dx.op.binary.f32").is_some());
            let saturates = s.m.blocks[b]
                .body
                .iter()
                .any(|&id| s.m.unary_float_arg(V::Inst(id), 7).is_some());
            assert!(!saturates);
        }
    }

    // ---- PEEPHOLES, the pairs that hold: from vodka (skuza-oss/vodka, GPL-3.0-or-later), its
    // ---- test as it stands at v0.5.2 (its `opt.rs` 12269), adapted where a note says
    // ---- (2026-12-10).

    #[test]
    fn select_facts_and_or_pairs_collapse_exec_chains() {
        let Kit {
            mut m,
            b: entry,
            reads,
            writes,
            ..
        } = kit();
        let kt = m.bool(true);
        let kf = m.bool(false);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k2 = m.i32(2);

        let guard = m.call(entry, reads, vec![k0, k1]);
        let a = m.cmp(entry, pred::NE, guard, k0);
        let b = m.cmp(entry, pred::NE, guard, k1);
        let not_b = m.bin(entry, Bin::Xor, b, kt);
        // !a || !b == false on false branch => both `a` and `b` hold.
        // (adapted: vodka's `select(a, not_b, true)`, which only upstream's `learn` (#5460)
        // reads; this tree's reads the same as an `or`)
        let not_a = m.bin(entry, Bin::Xor, a, kt);
        let exit_cond = m.bin(entry, Bin::Or, not_a, not_b);
        let body = m.new_block();
        let early = m.new_block();
        m.terminate(entry, Term::CondBr(exit_cond, early, body));
        m.terminate(early, Term::Ret);

        let g2 = m.call(body, reads, vec![k1, k0]);
        let p = m.cmp(body, pred::EQ, g2, k0);
        let q = m.cmp(body, pred::EQ, g2, k1);
        let not_q = m.bin(body, Bin::Xor, q, kt);
        // !p && !q == false on false branch => `p || q` holds.
        let pair_cond = m.select(body, p, kf, not_q);
        let inner = m.new_block();
        m.terminate(body, Term::CondBr(pair_cond, early, inner));

        let x = m.call(inner, reads, vec![k2, k0]);
        let flag = m.cmp(inner, pred::EQ, x, k2);
        let and_inner = m.bin(inner, Bin::And, q, flag);
        let sel_or = m.select(inner, p, flag, and_inner);
        let exec_and = m.bin(inner, Bin::And, b, sel_or);
        let exec_final = m.bin(inner, Bin::And, a, exec_and);
        let out = m.select(inner, exec_final, x, k0);
        let _w = m.call(inner, writes, vec![out, k0]);
        m.terminate(inner, Term::Ret);

        m.optimise(ALL);

        let writes_arg = m.blocks[inner]
            .body
            .iter()
            .rev()
            .find_map(|&id| match &m.insts[id as usize].op {
                Op::Call(_, args) => Some(args[0]),
                _ => None,
            })
            .unwrap();
        let V::Inst(si) = writes_arg else { panic!("expected select") };
        assert!(
            matches!(m.insts[si as usize].op, Op::Select(c, t, f) if c == flag && t == x && f == k0),
            "expected select and or-pair chain to collapse directly to `flag`"
        );
    }

    // (ours, 2026-12-10) A pair that holds below one side of a branch decides nothing beside
    // it or below the join, and nothing without the bit.
    #[test]
    fn or_pairs_stay_below_their_branch_and_need_their_bit() {
        let build = || {
            let Kit {
                mut m,
                b: entry,
                reads,
                writes,
                ..
            } = kit();
            let kt = m.bool(true);
            let kf = m.bool(false);
            let [k0, k1, k2] = [0, 1, 2].map(|k| m.i32(k));
            let g = m.call(entry, reads, vec![k0, k1]);
            let p = m.cmp(entry, pred::EQ, g, k0);
            let q = m.cmp(entry, pred::EQ, g, k1);
            let not_q = m.bin(entry, Bin::Xor, q, kt);
            // false exactly when `p || q`
            let neither = m.select(entry, p, kf, not_q);
            let (inner, other, join) = (m.new_block(), m.new_block(), m.new_block());
            m.terminate(entry, Term::CondBr(neither, other, inner));
            // `select(p, flag, q & flag)`, which is `flag` where `p || q` holds
            let chain = |m: &mut Module, blk: usize| {
                let x = m.call(blk, reads, vec![k2, k0]);
                let flag = m.cmp(blk, pred::EQ, x, k2);
                let both = m.bin(blk, Bin::And, q, flag);
                let sel = m.select(blk, p, flag, both);
                let out = m.select(blk, sel, x, k0);
                m.call(blk, writes, vec![out, k0]);
                flag
            };
            let flags = [chain(&mut m, inner), chain(&mut m, other), chain(&mut m, join)];
            m.terminate(inner, Term::Br(join));
            m.terminate(other, Term::Br(join));
            m.terminate(join, Term::Ret);
            (m, [inner, other, join], flags)
        };
        // The condition of the select each block writes through, if it still writes one.
        let written = |m: &Module, blk: usize| {
            let arg = m.blocks[blk]
                .body
                .iter()
                .rev()
                .find_map(|&id| match &m.insts[id as usize].op {
                    Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.bufferStore.i32" => {
                        Some(args[0])
                    }
                    _ => None,
                })
                .unwrap();
            match m.op_of(arg) {
                Some(&Op::Select(c, ..)) => Some(c),
                _ => None,
            }
        };
        for (passes, folds) in [(ALL, true), (ALL & !PEEPHOLES, false)] {
            let (mut m, [inner, other, join], [f_inner, f_other, f_join]) = build();
            m.optimise(passes);
            // Below the side where `p || q` holds: `flag`, with the bit only.
            assert_eq!(written(&m, inner) == Some(f_inner), folds, "passes {passes:#x}");
            // Beside it (where upstream's `learn` may decide `p` and `q` themselves): not `flag`.
            assert_ne!(written(&m, other), Some(f_other), "passes {passes:#x}");
            // Below the join, where nothing is known: the select itself.
            // (2026-12-11) Or, since the vodka ports met upstream LarpCity #5460, the form upstream's
            // `factor_select_i1` gives it, `flag & (p | q)`: the same value, still not `flag`.
            let c = written(&m, join).expect("the join's select");
            assert!(
                matches!(m.op_of(c), Some(Op::Select(..) | Op::Bin(Bin::And, ..))),
                "passes {passes:#x}"
            );
            assert_ne!(c, f_join);
        }
    }

    // (ours, 2026-12-10) The integer and call folds against the evaluator, and none of them
    // without their bit.
    #[test]
    fn integer_peepholes_keep_values_and_need_their_bit() {
        let build = || {
            let mut m = Module::default();
            let b = m.new_block();
            let i32t = m.int(32);
            let ptr = m.global("io", i32t, 3);
            let x = m.load(b, ptr);
            let y = m.load(b, ptr);
            let [k0, k1, k7, k8, k15, k16, k255] = [0, 1, 7, 8, 15, 16, 255].map(|k| m.i32(k));
            // Values the evaluator reads: x * 16; (x + 7) - 7; (x & 255) & 15;
            // ((x & 255) << 8) >> 8; x - x; Ubfe(8, 16, x); Ubfe(8, 16, x) & 15.
            let mut values = vec![m.bin(b, Bin::Mul, x, k16)];
            let add7 = m.bin(b, Bin::Add, x, k7);
            values.push(m.bin(b, Bin::Sub, add7, k7));
            let low = m.bin(b, Bin::And, x, k255);
            values.push(m.bin(b, Bin::And, low, k15));
            let up = m.bin(b, Bin::Shl, low, k8);
            values.push(m.bin(b, Bin::LShr, up, k8));
            values.push(m.bin(b, Bin::Sub, x, x));
            let ubfe = m.emit_dx_op(b, "tertiary.i32", Attr::ReadNone, i32t, 52, &[k8, k16, x]);
            values.push(ubfe);
            values.push(m.bin(b, Bin::And, ubfe, k15));
            // And by their form: UMax(x, 0); IMad(x, 1, y); UMad(x, y, 0).
            let calls = [
                m.emit_dx_op(b, "binary.i32", Attr::ReadNone, i32t, 39, &[x, k0]),
                m.emit_dx_op(b, "tertiary.i32", Attr::ReadNone, i32t, 48, &[x, k1, y]),
                m.emit_dx_op(b, "tertiary.i32", Attr::ReadNone, i32t, 49, &[x, y, k0]),
            ];
            for &v in values.iter().chain(&calls) {
                m.store(b, ptr, v);
            }
            m.terminate(b, Term::Ret);
            (m, b, x, values, calls)
        };
        let inputs = [0u32, 1, 7, 255, 0x1234_5678, 0x8000_0000, u32::MAX];
        let (m0, ..) = build();
        let (mut off, b, x, values, calls) = build();
        off.optimise(DEAD | FOLD | REUSE | FACTS);
        let (mut on, ..) = build();
        on.optimise(DEAD | FOLD | REUSE | FACTS | PEEPHOLES);
        let stored = |m: &Module| -> Vec<V> {
            m.blocks[b]
                .body
                .iter()
                .filter_map(|&i| match m.insts[i as usize].op {
                    Op::Store(_, v) => Some(v),
                    _ => None,
                })
                .collect()
        };
        let (off_stored, on_stored) = (stored(&off), stored(&on));
        for (n, &v) in values.iter().enumerate() {
            for &input in &inputs {
                let want = eval_integer(&m0, v, input);
                assert_eq!(eval_integer(&off, off_stored[n], input), want, "value {n}, {input:#x}");
                assert_eq!(eval_integer(&on, on_stored[n], input), want, "value {n}, {input:#x}");
            }
        }
        let n = values.len();
        // Without the bit: the multiply and the calls stay as written.
        assert!(off.blocks[b].body.iter().any(|&i| matches!(off.insts[i as usize].op, Op::Bin(Bin::Mul, ..))));
        assert_eq!(&off_stored[n..], &calls);
        // With it: no multiply; UMax(x, 0) is x; the multiply-adds are an add and a multiply.
        assert!(!on.blocks[b].body.iter().any(|&i| matches!(on.insts[i as usize].op, Op::Bin(Bin::Mul, ..))
            && on_stored[..n].contains(&V::Inst(i))));
        assert_eq!(on_stored[n], x);
        assert!(matches!(instruction(&on, on_stored[n + 1]), Op::Bin(Bin::Add, ..)));
        assert!(matches!(instruction(&on, on_stored[n + 2]), Op::Bin(Bin::Mul, ..)));
        assert!(matches!(
            on.call_args(on_stored[n - 1], "dx.op.tertiary.i32"),
            Some(&[_, w, _, _]) if on.int_value(w) == Some(4)
        ));
    }

    #[test]
    fn set_a_leaves_what_random_programs_store() {
        random_programs_keep_their_stores(&[
            INT_RANGE,
            PEEPHOLES,
            PEEPHOLES | FOLD,
            IDIOMS,
            DOM_LOADS,
            INT_RANGE | PEEPHOLES | IDIOMS | DOM_LOADS | DEAD | FOLD | REUSE | FACTS,
        ]);
    }
}

/// SET B (waves and float joins): WAVE_UNIFORM, SCAN, IDIOMS' passes after the rounds.
#[cfg(test)]
mod set_b_tests {
    #[allow(unused_imports)]
    use super::pr3145_tests::{Kit, body, eval_integer, instruction, kit, random_program, random_programs_keep_their_stores, run, stores};
    #[allow(unused_imports)]
    use super::*;

    #[test]
    fn set_b_leaves_what_random_programs_store() {
        random_programs_keep_their_stores(&[
            WAVE_UNIFORM,
            SCAN,
            IDIOMS | DEAD,
            WAVE_UNIFORM | SCAN | IDIOMS | DEAD | FOLD | REUSE,
        ]);
    }

    /// Vodka's interval scan (its tests of `SCAN`): each lane looks for the first of `count`
    /// 176-byte records from `base` whose interval holds its thread index, and stores the
    /// record's index or -1. `how`: 0 as vodka's, 1 behind a branch on the thread index, 2
    /// with an `or` of another kind out of the loop, 3 with a store in the loop, 4 with an
    /// input for the thread index. `cap`: a second, constant count; `base_in_row`: the base
    /// read from the constants with the count, else 4 (ours, 2026-12-10).
    fn interval_scan(how: u32, cap: Option<u32>, base_in_row: bool) -> Module {
        let Kit { mut m, b: entry, writes, .. } = kit();
        let (i32t, i8t, f32t) = (m.int(32), m.int(8), m.float());
        let (k0, k1, k4, k5) = (m.i32(0), m.i32(1), m.i32(4), m.i32(5));
        let (k64, k176, kneg1) = (m.i32(64), m.i32(176), m.i32(u32::MAX));
        let bfalse = m.bool(false);
        let undef32 = m.undef(i32t);
        let k3_i8 = m.k(i8t, 8, 3);
        let res_ty = m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
        let handle = m.emit_dx_op(
            entry,
            "createHandleFromHeap",
            Attr::ReadOnly,
            i32t,
            218,
            &[k0, k0, bfalse, bfalse],
        );
        let tid = if how == 4 {
            m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k0, k0])
        } else {
            let gid = m.emit_dx_op(entry, "groupId.i32", Attr::ReadNone, i32t, 94, &[k0]);
            let lid = m.emit_dx_op(entry, "threadIdInGroup.i32", Attr::ReadNone, i32t, 95, &[k0]);
            let gbase = m.bin(entry, Bin::Shl, gid, k5);
            m.bin(entry, Bin::Add, gbase, lid)
        };
        let cbuf_ty = m.named_struct("dx.types.CBufRet.i32", vec![i32t; 4]);
        let cbuf =
            m.emit_dx_op(entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, cbuf_ty, 59, &[handle, k0]);
        let count = m.extract(entry, cbuf, 0);
        let base = if base_in_row { m.extract(entry, cbuf, 1) } else { k4 };
        let [pre, hdr, latch, found, miss, join, out]: [usize; 7] =
            std::array::from_fn(|_| m.new_block());
        if how == 1 {
            let guard = m.cmp(entry, pred::NE, tid, k0);
            m.terminate(entry, Term::CondBr(guard, pre, out));
        } else {
            m.terminate(entry, Term::Br(pre));
        }
        m.terminate(pre, Term::Br(hdr));
        let k_phi = m.phi(hdr, i32t);
        let i_phi = m.phi(hdr, i32t);
        let idx = m.bin(hdr, Bin::Add, i_phi, base);
        let off_mul = m.bin(hdr, Bin::Mul, idx, k176);
        let byte_off = m.bin(hdr, Bin::Add, off_mul, k64);
        let raw = m.emit_dx_op(
            hdr,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            res_ty,
            139,
            &[handle, byte_off, undef32, k3_i8, k4],
        );
        let fs = m.extract(hdr, raw, 0);
        let start = m.cast(hdr, Cast::Bitcast, fs, i32t);
        let fl = m.extract(hdr, raw, 1);
        let len = m.cast(hdr, Cast::Bitcast, fl, i32t);
        let end = m.bin(hdr, Bin::Add, start, len);
        let c1 = m.cmp(hdr, pred::IULE, start, tid);
        let c2 = m.cmp(hdr, pred::IUGT, end, tid);
        let hit = m.bin(hdr, Bin::And, c1, c2);
        if how == 3 {
            m.call(hdr, writes, vec![start, k1]);
        }
        m.terminate(hdr, Term::CondBr(hit, found, latch));
        let next_i = m.bin(latch, Bin::Add, i_phi, k1);
        let mut exit = m.cmp(latch, pred::IUGE, next_i, count);
        let next_k = m.bin(latch, Bin::Add, k_phi, k1);
        if let Some(cap) = cap {
            let cap = m.i32(cap);
            let dl = m.cmp(latch, pred::IUGE, next_k, cap);
            exit = m.bin(latch, Bin::Or, exit, dl);
        }
        if how == 2 {
            let k7 = m.i32(7);
            let other = m.cmp(latch, pred::EQ, start, k7);
            exit = m.bin(latch, Bin::Or, exit, other);
        }
        m.terminate(latch, Term::CondBr(exit, miss, hdr));
        m.terminate(found, Term::Br(join));
        m.terminate(miss, Term::Br(join));
        let res = m.phi(join, i32t);
        m.set_phi(k_phi, vec![(k0, pre), (next_k, latch)]);
        m.set_phi(i_phi, vec![(k0, pre), (next_i, latch)]);
        m.set_phi(res, vec![(idx, found), (kneg1, miss)]);
        m.call(join, writes, vec![res, k0]);
        m.terminate(join, Term::Br(out));
        m.terminate(out, Term::Ret);
        m
    }

    /// Runs `m` on one wave whose lanes run with these thread indices, all together: a branch
    /// must go the same way in every lane (as the scan's do; the old loop is run one lane at
    /// a time). The constants' row is `row`; a record at byte `o` is `records[o]` (else 0s).
    /// Each lane's stores, in order (ours, 2026-12-10).
    fn run_wave(
        m: &Module,
        tids: &[u32],
        row: [u32; 4],
        records: &FxHashMap<u32, (u32, u32)>,
    ) -> Vec<Vec<(u64, u64)>> {
        let lanes = tids.len();
        let mut vals = vec![vec![None::<Vec<u64>>; m.insts.len()]; lanes];
        let mut stores = vec![Vec::new(); lanes];
        let get = |vals: &[Option<Vec<u64>>], v: V| -> Vec<u64> {
            match v {
                V::Inst(i) => vals[i as usize].clone().expect("a value defined before its use"),
                V::Const(c) => match (&m.consts[c as usize].1, m.int_bits(m.consts[c as usize].0)) {
                    (Const::Int(x), Some(bits)) => vec![*x as u64 & mask(bits)],
                    _ => vec![0],
                },
                _ => panic!("a global or function as a value"),
            }
        };
        let (mut b, mut from) = (0usize, usize::MAX);
        for _ in 0..100_000 {
            let blk = &m.blocks[b];
            for lane in vals.iter_mut() {
                let joined: Vec<(u32, Vec<u64>)> = blk
                    .phis
                    .iter()
                    .map(|&p| {
                        let Op::Phi(incoming) = &m.insts[p as usize].op else {
                            panic!("a join")
                        };
                        let v = incoming.iter().find(|x| x.1 == from).expect("an edge's value");
                        (p, get(lane, v.0))
                    })
                    .collect();
                for (p, x) in joined {
                    lane[p as usize] = Some(x);
                }
            }
            for &i in &blk.body {
                let inst = &m.insts[i as usize];
                let r: Vec<Vec<u64>> = match &inst.op {
                    Op::Call(f, args) if m.funcs[*f as usize].name.starts_with("dx.op.wave") => {
                        let x: Vec<u64> = vals.iter().map(|l| get(l, args[1])[0]).collect();
                        let k = |n: usize| get(&vals[0], args[n])[0];
                        let total = |x: &[u64]| x.iter().fold(0, |a, &x| (a + x) & 0xffff_ffff);
                        let all = |r: u64| vec![vec![r]; lanes];
                        match m.funcs[*f as usize].name.as_str() {
                            "dx.op.waveAnyTrue" => all(u64::from(x.iter().any(|&x| x != 0))),
                            "dx.op.waveActiveOp.i32" => {
                                assert_eq!(k(3), 1, "unsigned");
                                all(match k(2) {
                                    0 => total(&x),
                                    2 => *x.iter().min().unwrap(),
                                    3 => *x.iter().max().unwrap(),
                                    _ => panic!("a wave operation the scan does not make"),
                                })
                            }
                            "dx.op.wavePrefixOp.i32" => {
                                assert_eq!((k(2), k(3)), (0, 1), "an unsigned sum");
                                (0..lanes).map(|l| vec![total(&x[..l])]).collect()
                            }
                            name => panic!("{name}"),
                        }
                    }
                    op => {
                        let bits = m.int_bits(inst.ty);
                        let mut r = Vec::with_capacity(lanes);
                        for (l, lane) in vals.iter().enumerate() {
                            let s = |v: V| get(lane, v);
                            r.push(match op {
                                Op::Bin(op, x, y) => {
                                    let (x, y) = (s(*x)[0], s(*y)[0]);
                                    let r = match op {
                                        Bin::Add => x.wrapping_add(y),
                                        Bin::Sub => x.wrapping_sub(y),
                                        Bin::Mul => x.wrapping_mul(y),
                                        Bin::And => x & y,
                                        Bin::Or => x | y,
                                        Bin::Xor => x ^ y,
                                        Bin::Shl => x << y,
                                        Bin::LShr => x >> y,
                                        _ => panic!("an operation the scan does not make"),
                                    };
                                    vec![r & mask(bits.expect("integers"))]
                                }
                                Op::Cmp(p, x, y) => {
                                    let (x, y) = (s(*x)[0], s(*y)[0]);
                                    vec![u64::from(match *p {
                                        pred::EQ => x == y,
                                        pred::NE => x != y,
                                        pred::IUGT => x > y,
                                        pred::IUGE => x >= y,
                                        pred::IULT => x < y,
                                        pred::IULE => x <= y,
                                        _ => panic!("a comparison the scan does not make"),
                                    })]
                                }
                                Op::Select(c, t, f) => {
                                    if s(*c)[0] != 0 {
                                        s(*t)
                                    } else {
                                        s(*f)
                                    }
                                }
                                Op::Cast(Cast::Bitcast, x) => s(*x),
                                Op::Extract(a, n) => vec![s(*a)[*n as usize]],
                                Op::Call(f, args) => {
                                    let a: Vec<u64> = args.iter().map(|&v| s(v)[0]).collect();
                                    match m.funcs[*f as usize].name.as_str() {
                                        "dx.op.createHandleFromHeap" | "dx.op.groupId.i32" => vec![0],
                                        "dx.op.threadIdInGroup.i32" | "dx.op.loadInput.i32" => {
                                            vec![u64::from(tids[l])]
                                        }
                                        "dx.op.cbufferLoadLegacy.i32" => {
                                            row.iter().map(|&x| u64::from(x)).collect()
                                        }
                                        "dx.op.rawBufferLoad.f32" => {
                                            let (s, n) =
                                                records.get(&(a[2] as u32)).copied().unwrap_or((0, 0));
                                            vec![u64::from(s), u64::from(n), 0, 0, 0]
                                        }
                                        "dx.op.binary.i32" => vec![match a[0] {
                                            39 => a[1].max(a[2]),
                                            40 => a[1].min(a[2]),
                                            _ => panic!("a binary operation the scan does not make"),
                                        }],
                                        "dx.op.bufferStore.i32" => {
                                            stores[l].push((a[0], a[1]));
                                            vec![0]
                                        }
                                        name => panic!("{name}"),
                                    }
                                }
                                _ => panic!("an instruction the scan does not make"),
                            });
                        }
                        r
                    }
                };
                for (lane, r) in vals.iter_mut().zip(r) {
                    lane[i as usize] = Some(r);
                }
            }
            match blk.term {
                Some(Term::Ret) => return stores,
                Some(Term::Br(t)) => (from, b) = (b, t),
                Some(Term::CondBr(c, t, f)) => {
                    let ways: Vec<bool> = vals.iter().map(|l| get(l, c)[0] != 0).collect();
                    assert!(ways.iter().all(|&w| w == ways[0]), "a branch the lanes part at");
                    (from, b) = (b, if ways[0] { t } else { f });
                }
                None => panic!("a block without an end"),
            }
        }
        panic!("a loop that does not end")
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) `opt.rs` tests, as at v0.5.2: its scan
    /// with a cap of 4096 is made. Ours: built by [`interval_scan`]; told by the prefix count
    /// the scan here makes (vodka's makes a ballot), and the module is written (2026-12-10).
    #[test]
    fn wave32_cooperative_interval_scan_rewrites_176b_lookup() {
        let mut m = interval_scan(0, Some(4096), false);
        m.optimise(ALL);
        assert!(
            m.funcs.iter().any(|f| f.name == "dx.op.wavePrefixOp.i32"),
            "expected cooperative interval scan rewrite"
        );
        m.write();
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) `opt.rs` tests, as at v0.5.2: a scan
    /// behind a branch on the lane's own index stays (2026-12-10).
    #[test]
    fn divergent_guarded_interval_scan_is_not_rewritten() {
        let mut m = interval_scan(1, None, false);
        m.optimise(ALL);
        assert!(
            !m.funcs.iter().any(|f| f.name == "dx.op.wavePrefixOp.i32"),
            "divergent-guarded interval scan must not be rewritten"
        );
    }

    /// Ours: the scan gives each lane the record its own run of the old loop gave it, on
    /// random lists, on waves of 1 to 64 lanes (and ones not full), counts from 0 (the old
    /// loop reads one record then), a cap, and a base where a record's index is -1
    /// (2026-12-10).
    #[test]
    fn an_interval_scan_finds_each_lane_the_record_its_own_loop_found() {
        let mut rng = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u64| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng % n
        };
        for cap in [None, Some(2), Some(40)] {
            for base_in_row in [false, true] {
                let old = interval_scan(0, cap, base_in_row);
                let mut new = interval_scan(0, cap, base_in_row);
                new.optimise(ALL);
                assert!(new.funcs.iter().any(|f| f.name == "dx.op.wavePrefixOp.i32"));
                new.write();
                for case in 0..100 {
                    let count = next(12) as u32;
                    let base = if base_in_row { [0, 4, u32::MAX - 2][next(3) as usize] } else { 4 };
                    let mut records = FxHashMap::default();
                    for i in 0..12u32 {
                        let start = if next(8) == 0 { u32::MAX - next(4) as u32 } else { next(48) as u32 };
                        let at = base.wrapping_add(i).wrapping_mul(176).wrapping_add(64);
                        records.insert(at, (start, next(10) as u32));
                    }
                    let lanes = [1, 5, 16, 31, 32, 64][next(6) as usize];
                    let tids: Vec<u32> = (0..lanes).map(|_| next(52) as u32).collect();
                    let row = [count, base, 0, 0];
                    let got = run_wave(&new, &tids, row, &records);
                    for (l, &tid) in tids.iter().enumerate() {
                        let own = run_wave(&old, &[tid], row, &records);
                        assert_eq!(got[l], own[0], "cap {cap:?}, base {base}, case {case}, lane {l}");
                    }
                }
            }
        }
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) `opt.rs` tests, as at v0.5.2: fast maths
    /// alone contracts no multiply and add (only with the contraction allowed too). Ours: the
    /// module's fields set directly, as `Shader::finish` does (2026-12-10).
    #[test]
    fn fast_fp_preserves_unfused_mul_add_for_depth_invariance() {
        for fast in [false, true] {
            let mut m = Module::default();
            let b = m.new_block();
            let next = m.new_block();
            m.fast_fp = fast;
            let ty = m.float();
            let ptr = m.global("args", ty, 3);
            let [x, y, z] = std::array::from_fn(|_| m.load(b, ptr));
            let single = m.bin(b, Bin::Mul, x, y);
            let shared = m.bin(b, Bin::Mul, y, z);
            let across = m.bin(b, Bin::Mul, z, x);
            let sum = m.bin(b, Bin::Add, z, single);
            let shared_sum = m.bin(b, Bin::Add, x, shared);
            m.store(b, ptr, sum);
            m.store(b, ptr, shared_sum);
            m.store(b, ptr, shared);
            m.terminate(b, Term::Br(next));
            let across_sum = m.bin(next, Bin::Add, across, y);
            m.store(next, ptr, across_sum);
            m.terminate(next, Term::Ret);

            m.optimise(FOLD | DEAD);

            for v in [sum, shared_sum, across_sum] {
                assert!(matches!(instruction(&m, v), Op::Bin(Bin::Add, ..)));
            }
            assert!(m.funcs.iter().all(|f| f.name != "dx.op.tertiary.f32"));
        }
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) `opt.rs` tests, as at v0.5.2: with fast
    /// maths and the contraction, what feeds the position stays strict and unfused, and a
    /// texture coordinate's multiply and add become an FMad. Ours: the fields set directly,
    /// and the module written (its fast-maths records) (2026-12-10).
    #[test]
    fn selective_fast_fp_preserves_sv_position_and_contracts_shading() {
        let mut s = crate::emit::shader::Shader::new(false);
        let b = s.entry;
        let f32t = s.t.f32;
        let i8t = s.m.int(8);
        let ptr = s.m.global("in", f32t, 3);
        let [a, x, c] = std::array::from_fn(|_| s.m.load(b, ptr));
        let pos_mul = s.m.bin(b, Bin::Mul, a, x);
        let pos_add = s.m.bin(b, Bin::Add, pos_mul, c);
        let tex_mul = s.m.bin(b, Bin::Mul, x, c);
        let tex_add = s.m.bin(b, Bin::Add, tex_mul, a);
        let k0 = s.m.i32(0);
        let k1 = s.m.i32(1);
        let c0 = s.m.int_const(i8t, 0);
        let void = s.t.void;
        s.op(b, "storeOutput.f32", Attr::NoUnwind, void, 5, &[k0, k0, c0, pos_add]);
        s.op(b, "storeOutput.f32", Attr::NoUnwind, void, 5, &[k1, k0, c0, tex_add]);
        s.m.terminate(b, Term::Ret);

        s.m.fast_fp = true;
        s.m.strict_outputs = vec![0];
        s.m.allow_fmad_contract = true;
        s.m.optimise(FOLD | DEAD);

        let strict = s.m.strict_fp_insts();
        let V::Inst(pm) = pos_mul else { unreachable!() };
        let V::Inst(pa) = pos_add else { unreachable!() };
        let V::Inst(ta) = tex_add else { unreachable!() };
        assert!(strict[pm as usize], "SV_Position fmul must be strict");
        assert!(strict[pa as usize], "SV_Position fadd must be strict");
        assert!(matches!(s.m.insts[pa as usize].op, Op::Bin(Bin::Add, ..)));
        assert!(!strict[ta as usize], "TEXCOORD0 must not be strict");
        let Op::Call(f, ref args) = s.m.insts[ta as usize].op else { panic!("an FMad") };
        assert_eq!(s.m.funcs[f as usize].name, "dx.op.tertiary.f32");
        assert_eq!(s.m.int_value(args[0]), Some(46));
        s.m.write();
    }

    /// Ours: a scan with a way out of its loop of another kind, a store in its loop, or an
    /// input for the thread index (a program that may have helper lanes) stays (2026-12-10).
    #[test]
    fn an_interval_scan_with_another_way_out_a_store_or_no_thread_index_stays() {
        for how in 2..=4 {
            let mut m = interval_scan(how, None, false);
            m.optimise(ALL);
            assert!(!m.funcs.iter().any(|f| f.name == "dx.op.wavePrefixOp.i32"), "case {how}");
        }
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae and later, as at v0.5.2: its tests
    // of [`WAVE_UNIFORM`] (`fold_uniform_wave_reads`, `collapse_invariant_wave_waterfalls`),
    // unchanged but for this tree's names (2026-12-10).

    #[test]
    fn uniform_wave_read_lane_first_folds() {
        let mut m = Module::default();
        let void = m.void();
        let i32t = m.int(32);
        let fty = m.func_ty(void, vec![]);
        m.ptr(fty);
        let main = m.function("main", fty, None, true);
        let entry = m.new_block();
        let k0 = m.i32(0);
        let k5 = m.i32(5);
        let gid = m.emit_dx_op(entry, "groupId.i32", Attr::ReadNone, i32t, 94, &[k0]);
        let scaled = m.bin(entry, Bin::Shl, gid, k5);
        let rd = m.emit_dx_op(
            entry,
            "waveReadLaneFirst.i32",
            Attr::NoUnwind,
            i32t,
            118,
            &[scaled],
        );
        let (_, _, writes, _) = {
            let _ = main;
            let write_ty = m.func_ty(void, vec![i32t, i32t]);
            m.ptr(write_ty);
            let wf = m.function("test.write", write_ty, Some(Attr::NoUnwind), false);
            ((), (), wf, ())
        };
        m.call(entry, writes, vec![rd, k0]);
        m.terminate(entry, Term::Ret);
        m.optimise(ALL);
        assert!(
            !m.blocks[entry].body.iter().any(|&id| {
                matches!(&m.insts[id as usize].op, Op::Call(f, _) if m.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32")
            }),
            "uniform waveReadLaneFirst should fold away"
        );
    }

    #[test]
    fn invariant_wave_waterfall_loop_collapses() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let i64t = m.int(64);
        let f32t = m.float();
        let bfalse = m.bool(false);
        let btrue = m.bool(true);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k32 = m.k(i64t, 64, 32);
        let k256 = m.i32(256);
        let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
        let res_ty = m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
        let coord = m.emit_dx_op(entry, "loadInput.f32", Attr::ReadNone, f32t, 4, &[k0, k0]);
        let d0 = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k1, k0]);
        let d1 = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k1, k1]);
        let d2 = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k0, k1]);
        let d3 = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k0, k0]);
        let srv = m.emit_dx_op(
            entry,
            "createHandleFromHeap",
            Attr::ReadOnly,
            h_ty,
            218,
            &[k0, k0, bfalse, bfalse],
        );
        let smp = m.emit_dx_op(
            entry,
            "createHandleFromHeap",
            Attr::ReadOnly,
            h_ty,
            218,
            &[k1, btrue, bfalse, bfalse],
        );
        let z0 = m.cast(entry, Cast::ZExt, d0, i64t);
        let z1 = m.cast(entry, Cast::ZExt, d1, i64t);
        let s1 = m.bin(entry, Bin::Shl, z1, k32);
        let p0 = m.bin(entry, Bin::Or, z0, s1);
        let z2 = m.cast(entry, Cast::ZExt, d2, i64t);
        let z3 = m.cast(entry, Cast::ZExt, d3, i64t);
        let s3 = m.bin(entry, Bin::Shl, z3, k32);
        let p1 = m.bin(entry, Bin::Or, z2, s3);

        let hdr = m.new_block();
        let exit = m.new_block();
        m.terminate(entry, Term::Br(hdr));

        let i_phi = m.phi(hdr, i32t);
        let acc0 = m.phi(hdr, i32t);
        let acc1 = m.phi(hdr, i32t);
        let r0 = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[d0]);
        let r1 = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[d1]);
        let r2 = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[d2]);
        let r3 = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[d3]);
        let rz0 = m.cast(hdr, Cast::ZExt, r0, i64t);
        let rz1 = m.cast(hdr, Cast::ZExt, r1, i64t);
        let rs1 = m.bin(hdr, Bin::Shl, rz1, k32);
        let rp0 = m.bin(hdr, Bin::Or, rz0, rs1);
        let eq0 = m.cmp(hdr, pred::EQ, rp0, p0);
        let rz2 = m.cast(hdr, Cast::ZExt, r2, i64t);
        let rz3 = m.cast(hdr, Cast::ZExt, r3, i64t);
        let rs3 = m.bin(hdr, Bin::Shl, rz3, k32);
        let rp1 = m.bin(hdr, Bin::Or, rz2, rs3);
        let eq1 = m.cmp(hdr, pred::EQ, rp1, p1);
        let mcond = m.bin(hdr, Bin::And, eq0, eq1);
        let samp = m.emit_dx_op(
            hdr,
            "sampleLevel.f32",
            Attr::ReadOnly,
            res_ty,
            62,
            &[srv, smp, coord, coord, coord, coord, k0, k0, k0, coord],
        );
        let ex0 = m.extract(hdr, samp, 0);
        let ex1 = m.extract(hdr, samp, 1);
        let b0 = m.cast(hdr, Cast::Bitcast, ex0, i32t);
        let b1 = m.cast(hdr, Cast::Bitcast, ex1, i32t);
        let upd0 = m.select(hdr, mcond, b0, acc0);
        let upd1 = m.select(hdr, mcond, b1, acc1);
        let neg1 = m.bin(hdr, Bin::Xor, eq1, btrue);
        let nomatch = m.select(hdr, eq0, neg1, btrue);
        let i_next = m.bin(hdr, Bin::Add, i_phi, k1);
        let bound = m.cmp(hdr, pred::IULT, i_next, k256);
        let cont = m.bin(hdr, Bin::And, nomatch, bound);
        m.terminate(hdr, Term::CondBr(cont, hdr, exit));
        m.set_phi(i_phi, vec![(k0, entry), (i_next, hdr)]);
        m.set_phi(acc0, vec![(k0, entry), (upd0, hdr)]);
        m.set_phi(acc1, vec![(k1, entry), (upd1, hdr)]);

        let sum = m.bin(exit, Bin::Add, upd0, upd1);
        let _w = m.call(exit, writes, vec![sum, k0]);
        m.terminate(exit, Term::Ret);

        m.optimise(ALL);
        let reached = m.reached();
        assert!(!reached[hdr], "waterfall loop header should be bypassed");
        let has_rlf = (0..m.blocks.len())
            .filter(|&b| reached[b])
            .flat_map(|b| m.blocks[b].body.iter().copied())
            .any(|id| m.wave_rlf_arg(V::Inst(id)).is_some());
        assert!(!has_rlf, "collapsed waterfall should leave no waveReadLaneFirst");
    }

    #[test]
    fn empty_wave_waterfall_spinloop_collapses() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k4096 = m.i32(4096);
        let idx = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k0, k0]);
        let hdr = m.new_block();
        let exit = m.new_block();
        m.terminate(entry, Term::Br(hdr));

        let i_phi = m.phi(hdr, i32t);
        let rlf = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[idx]);
        let eq = m.cmp(hdr, pred::EQ, rlf, idx);
        let i_next = m.bin(hdr, Bin::Add, i_phi, k1);
        let bound = m.cmp(hdr, pred::IUGE, i_next, k4096);
        let exit_cond = m.bin(hdr, Bin::Or, eq, bound);
        m.terminate(hdr, Term::CondBr(exit_cond, exit, hdr));
        m.set_phi(i_phi, vec![(k0, entry), (i_next, hdr)]);

        let _w = m.call(exit, writes, vec![idx, k0]);
        m.terminate(exit, Term::Ret);

        m.optimise(ALL);
        let reached = m.reached();
        assert!(!reached[hdr], "empty waterfall spinloop should collapse");
    }

    #[test]
    fn wave_uniform_tracks_srv_loads_and_uniform_phis_and_rejects_divergent_phis() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
        let r_ty = m.named_struct("dx.types.ResRet.i32", vec![i32t; 5]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let i8t = m.int(8);
        let k8_0 = m.i8(0);
        let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k11 = m.i32(11);
        let u_undef = m.undef(i32t);
        let mask1 = m.i8(1);
        let k4 = m.i32(4);
        let k32 = m.i32(32);
        let bfalse = m.bool(false);
        let btrue = m.bool(true);
        let props = m.aggregate(props_ty, &[k11, k0]);
        let bind = m.aggregate(bind_ty, &[k0, k0, k0, k8_0]);

        let gid = m.emit_dx_op(entry, "groupId.i32", Attr::ReadNone, i32t, 94, &[k0]);
        let tid = m.emit_dx_op(entry, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
        let srv_b = m.emit_dx_op(entry, "createHandleFromBinding", Attr::ReadNone, h_ty, 217, &[bind, k0, bfalse]);
        let srv_h = m.emit_dx_op(entry, "annotateHandle", Attr::ReadNone, h_ty, 216, &[srv_b, props]);

        // Uniform diamond: uniform groupId branch + uniform SRV rawBufferLoad -> Phi -> uniform heap index.
        let uni_c = m.cmp(entry, pred::NE, gid, k0);
        let u_left = m.new_block();
        let u_right = m.new_block();
        let u_join = m.new_block();
        m.terminate(entry, Term::CondBr(uni_c, u_left, u_right));

        let off_l = m.bin(u_left, Bin::Shl, gid, k4);
        let load_l = m.emit_dx_op(u_left, "rawBufferLoad.i32", Attr::ReadOnly, r_ty, 139, &[srv_h, off_l, u_undef, mask1, k4]);
        let val_l = m.extract(u_left, load_l, 0);
        m.terminate(u_left, Term::Br(u_join));

        let load_r = m.emit_dx_op(u_right, "rawBufferLoad.i32", Attr::ReadOnly, r_ty, 139, &[srv_h, k32, u_undef, mask1, k4]);
        let val_r = m.extract(u_right, load_r, 0);
        m.terminate(u_right, Term::Br(u_join));

        let phi_u = m.phi(u_join, i32t);
        m.set_phi(phi_u, vec![(val_l, u_left), (val_r, u_right)]);
        let nu_cleared = m.emit_dx_op(u_join, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[phi_u, bfalse, btrue]);
        let ann_u = m.emit_dx_op(u_join, "annotateHandle", Attr::ReadNone, h_ty, 216, &[nu_cleared, props]);
        let use_u = m.emit_dx_op(u_join, "rawBufferLoad.i32", Attr::ReadOnly, r_ty, 139, &[ann_u, k0, u_undef, mask1, k4]);
        let use_u0 = m.extract(u_join, use_u, 0);

        // Divergent diamond: divergent threadId branch joining constant inputs -> Phi must stay non-uniform.
        let div_c = m.cmp(u_join, pred::NE, tid, k0);
        let d_left = m.new_block();
        let d_right = m.new_block();
        let d_join = m.new_block();
        m.terminate(u_join, Term::CondBr(div_c, d_left, d_right));
        m.terminate(d_left, Term::Br(d_join));
        m.terminate(d_right, Term::Br(d_join));

        let phi_d = m.phi(d_join, i32t);
        m.set_phi(phi_d, vec![(k0, d_left), (k1, d_right)]);
        let nu_kept = m.emit_dx_op(d_join, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[phi_d, bfalse, btrue]);
        let ann_d = m.emit_dx_op(d_join, "annotateHandle", Attr::ReadNone, h_ty, 216, &[nu_kept, props]);
        let use_d = m.emit_dx_op(d_join, "rawBufferLoad.i32", Attr::ReadOnly, r_ty, 139, &[ann_d, k0, u_undef, mask1, k4]);
        let use_d0 = m.extract(d_join, use_d, 0);
        let _w = m.call(d_join, writes, vec![use_u0, use_d0]);
        m.terminate(d_join, Term::Ret);

        m.optimise(ALL);

        let heap_nu_flag = |b_idx: usize| -> Option<bool> {
            m.blocks[b_idx].body.iter().find_map(|&id| {
                if let Op::Call(f, args) = &m.insts[id as usize].op
                    && m.funcs[*f as usize].name == "dx.op.createHandleFromHeap"
                    && let Some(&nu) = args.get(3)
                    && let Some((1, v)) = m.int_k(nu)
                {
                    return Some(v != 0);
                }
                None
            })
        };
        assert_eq!(heap_nu_flag(u_join), Some(false), "uniform SRV + uniform Phi should clear nonUniformIndex");
        assert_eq!(heap_nu_flag(d_join), Some(true), "divergent diamond Phi must keep nonUniformIndex=true");
    }

    #[test]
    fn wave_uniform_and_rlf_fold_collapse_helper_lane_select() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i1t = m.int(1);
        let i32t = m.int(32);
        let k0 = m.i32(0);
        let k1 = m.i32(1);
        let k8 = m.i32(8);

        let lp = m.new_block();
        let exit = m.new_block();
        m.terminate(entry, Term::Br(lp));

        let idx = m.phi(lp, i32t);
        let rlf = m.emit_dx_op(lp, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[idx]);
        let helper = m.emit_dx_op(lp, "isHelperLane.i1", Attr::ReadNone, i1t, 221, &[]);
        let sel = m.select(lp, helper, idx, rlf);
        let next = m.bin(lp, Bin::Add, sel, k1);
        m.set_phi(idx, vec![(k0, entry), (next, lp)]);
        let done = m.cmp(lp, pred::IULT, next, k8);
        m.terminate(lp, Term::CondBr(done, lp, exit));

        let _w = m.call(exit, writes, vec![next, k0]);
        m.terminate(exit, Term::Ret);

        m.optimise(ALL);

        for b in [entry, lp, exit] {
            for &id in &m.blocks[b].body {
                if let Op::Call(f, _) = &m.insts[id as usize].op {
                    let name = &m.funcs[*f as usize].name;
                    assert!(
                        !name.starts_with("dx.op.waveReadLaneFirst"),
                        "uniform helper-lane RLF select should fold away, found {name}"
                    );
                    assert_ne!(name, "dx.op.isHelperLane.i1", "isHelperLane guard should fold away");
                }
            }
        }
    }

    #[test]
    fn reconvergent_divergent_branch_in_loop_preserves_uniform_counter_phi() {
        let Kit {
            mut m,
            b: entry,
            reads,
            writes,
            ..
        } = kit();
        let i1t = m.int(1);
        let i32t = m.int(32);
        let k0 = m.i32(0);
        let k1 = m.i32(1);

        let start = m.emit_dx_op(entry, "waveActiveOp.i32", Attr::NoUnwind, i32t, 119, &[k0]);
        let limit = m.emit_dx_op(entry, "waveActiveOp.i32", Attr::NoUnwind, i32t, 119, &[k1]);
        let hdr = m.new_block();
        let body = m.new_block();
        let arm_t = m.new_block();
        let arm_f = m.new_block();
        let latch = m.new_block();
        let exit = m.new_block();
        m.terminate(entry, Term::Br(hdr));

        let idx = m.phi(hdr, i32t);
        let rlf = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[idx]);
        let helper = m.emit_dx_op(hdr, "isHelperLane.i1", Attr::ReadNone, i1t, 221, &[]);
        let uni_idx = m.select(hdr, helper, idx, rlf);
        let next = m.bin(hdr, Bin::Add, uni_idx, k1);
        let more = m.cmp(hdr, pred::IULT, uni_idx, limit);
        m.terminate(hdr, Term::CondBr(more, body, exit));

        // Divergent if/else diamond inside loop that reconverges cleanly at `latch`.
        let lane_val = m.call(body, reads, vec![uni_idx, k0]);
        let div_cond = m.cmp(body, pred::EQ, lane_val, k0);
        m.terminate(body, Term::CondBr(div_cond, arm_t, arm_f));
        let _wt = m.call(arm_t, writes, vec![uni_idx, k0]);
        m.terminate(arm_t, Term::Br(latch));
        let _wf = m.call(arm_f, writes, vec![uni_idx, k1]);
        m.terminate(arm_f, Term::Br(latch));
        m.terminate(latch, Term::Br(hdr));

        m.set_phi(idx, vec![(start, entry), (next, latch)]);
        m.terminate(exit, Term::Ret);

        m.optimise(ALL);

        for b in [entry, hdr, body, arm_t, arm_f, latch, exit] {
            for &id in &m.blocks[b].body {
                if let Op::Call(f, _) = &m.insts[id as usize].op {
                    let name = &m.funcs[*f as usize].name;
                    assert!(
                        !name.starts_with("dx.op.waveReadLaneFirst"),
                        "uniform loop counter Phi with reconvergent inner branch should fold {name}"
                    );
                }
            }
        }
    }

    #[test]
    fn divergent_cbuffer_load_keeps_wave_read_lane_first() {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let cbuf_ty = m.named_struct("dx.types.CBufRet.i32", vec![i32t; 4]);
        let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
        let k0 = m.i32(0);
        let bfalse = m.bool(false);

        let tid = m.emit_dx_op(entry, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
        let h = m.emit_dx_op(entry, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[k0, bfalse, bfalse]);
        let cb = m.emit_dx_op(entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, cbuf_ty, 59, &[h, tid]);
        let w0 = m.extract(entry, cb, 0);
        let rlf = m.emit_dx_op(entry, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[w0]);
        let _w = m.call(entry, writes, vec![rlf, k0]);
        m.terminate(entry, Term::Ret);

        m.optimise(ALL);
        let has_rlf = m.blocks[entry]
            .body
            .iter()
            .any(|&id| m.wave_rlf_arg(V::Inst(id)).is_some());
        assert!(has_rlf, "divergent cbufferLoadLegacy row must not fold waveReadLaneFirst");
    }

    // Ours (2026-12-10): the guards this tree adds to vodka's [`WAVE_UNIFORM`].

    /// A loop of one block whose lanes leave in different rounds (`leave`, a lane's own
    /// condition) or all together (`leave` uniform), a lane read made in it, and that read's
    /// value read again in the first lane behind the loop.
    fn loop_with_a_lane_read(lanes_part: bool) -> (Module, V, V, usize) {
        let Kit {
            mut m,
            b: entry,
            writes,
            ..
        } = kit();
        let i32t = m.int(32);
        let (k0, k1, k8) = (m.i32(0), m.i32(1), m.i32(8));
        let lane = m.emit_dx_op(entry, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
        let (hdr, exit) = (m.new_block(), m.new_block());
        m.terminate(entry, Term::Br(hdr));
        let i = m.phi(hdr, i32t);
        let next = m.bin(hdr, Bin::Add, i, k1);
        // a value every lane in the loop holds alike in a round: the round's first lane's
        let first = m.emit_dx_op(hdr, "waveActiveOp.i32", Attr::NoUnwind, i32t, 119, &[next, k0]);
        let leave = if lanes_part {
            m.cmp(hdr, pred::EQ, next, lane)
        } else {
            m.cmp(hdr, pred::IUGE, next, k8)
        };
        m.terminate(hdr, Term::CondBr(leave, exit, hdr));
        m.set_phi(i, vec![(k0, entry), (next, hdr)]);
        let again = m.emit_dx_op(exit, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[first]);
        m.call(exit, writes, vec![again, k0]);
        m.terminate(exit, Term::Ret);
        (m, first, again, exit)
    }

    #[test]
    fn a_lane_read_made_in_a_loop_lanes_leave_apart_is_not_uniform_behind_it() {
        for lanes_part in [true, false] {
            let (m, first, again, _) = loop_with_a_lane_read(lanes_part);
            let uni = m.wave_uniform_set();
            let (V::Inst(first), V::Inst(again)) = (first, again) else { unreachable!() };
            // Each lane leaves with the value of the round it left in: the same for all lanes
            // only where they all leave in the same round.
            assert_eq!(uni[first as usize], !lanes_part);
            assert!(uni[again as usize]);

            let (mut m, _, _, exit) = loop_with_a_lane_read(lanes_part);
            m.optimise(ALL);
            let kept = m.blocks[exit].body.iter().any(|&id| m.wave_rlf_arg(V::Inst(id)).is_some());
            assert_eq!(kept, lanes_part, "the first-lane read behind the loop");
        }
    }

    #[test]
    fn first_lane_heap_indices_stay_where_the_host_wants_them() {
        for heap_first_lane in [false, true] {
            let Kit {
                mut m,
                b,
                writes,
                ..
            } = kit();
            let i32t = m.int(32);
            let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
            let (k0, last) = (m.i32(0), m.i32(4095));
            let (bfalse, btrue) = (m.bool(false), m.bool(true));
            // a uniform index, read in the first lane and kept in the heap, as `shader.rs`
            // makes it on such a host
            let gid = m.emit_dx_op(b, "groupId.i32", Attr::ReadNone, i32t, 94, &[k0]);
            let rlf = m.emit_dx_op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[gid]);
            let clamped = m.emit_dx_op(b, "binary.i32", Attr::ReadNone, i32t, 40, &[rlf, last]);
            let h = m.emit_dx_op(b, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[clamped, bfalse, bfalse]);
            // a uniform index marked non-uniform
            let nu = m.emit_dx_op(b, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[gid, bfalse, btrue]);
            let void = m.void();
            let use_ty = m.func_ty(void, vec![h_ty, h_ty]);
            m.ptr(use_ty);
            let f = m.function("test.use", use_ty, Some(Attr::NoUnwind), false);
            m.call(b, f, vec![h, nu]);
            m.call(b, writes, vec![k0, k0]);
            m.terminate(b, Term::Ret);

            let changed = m.fold_uniform_wave_reads_with(heap_first_lane);
            assert_eq!(changed, !heap_first_lane);
            let Op::Call(_, args) = instruction(&m, clamped) else { unreachable!() };
            assert_eq!(args[1] == rlf, heap_first_lane, "the index's first-lane read");
            let Op::Call(_, args) = instruction(&m, nu) else { unreachable!() };
            assert_eq!(m.int_k(args[3]), Some((1, u64::from(heap_first_lane))), "nonUniformIndex");
        }
    }

    // cmac-key:sibling-begin
    /// 2026-12-22 (larp-amd 4.7.1): IDIOMS' read fold leaves a heap index's first-lane read
    /// where the host keeps them, and folds it (the value every lane holds) where not.
    #[test]
    fn idioms_keep_a_heap_indexs_first_lane_read_on_an_amd_host() {
        let Kit { mut m, b, writes, .. } = kit();
        let i32t = m.int(32);
        let h_ty = m.named_struct("dx.types.Handle", vec![i32t]);
        let (k0, last) = (m.i32(0), m.i32(4095));
        let bfalse = m.bool(false);
        let gid = m.emit_dx_op(b, "groupId.i32", Attr::ReadNone, i32t, 94, &[k0]);
        let rlf = m.emit_dx_op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[gid]);
        let clamped = m.emit_dx_op(b, "binary.i32", Attr::ReadNone, i32t, 40, &[rlf, last]);
        let h = m.emit_dx_op(b, "createHandleFromHeap", Attr::ReadNone, h_ty, 218, &[clamped, bfalse, bfalse]);
        let other = m.emit_dx_op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[gid]);
        let void = m.void();
        let use_ty = m.func_ty(void, vec![h_ty, i32t]);
        m.ptr(use_ty);
        let f = m.function("test.use", use_ty, Some(Attr::NoUnwind), false);
        m.call(b, f, vec![h, other]);
        m.call(b, writes, vec![k0, k0]);
        m.terminate(b, Term::Ret);
        let (V::Inst(r), V::Inst(o)) = (rlf, other) else { unreachable!() };
        let keep = m.heap_first_lane_reads();
        assert!(keep[r as usize], "the heap index's read is marked");
        assert!(!keep[o as usize], "a read for anything else is not");
        let uniform = vec![true; m.insts.len()];
        let mut changed = false;
        m.keep_rlf = keep;
        assert_eq!(m.fold_idiom(r, &uniform, &mut changed), None);
        assert_eq!(m.fold_idiom(o, &uniform, &mut changed), Some(gid));
        m.keep_rlf = Vec::new();
        assert_eq!(m.fold_idiom(r, &uniform, &mut changed), Some(gid));
    }

    // cmac-key:sibling-end
    #[test]
    fn a_waterfall_whose_way_out_is_its_preheader_stays() {
        let Kit {
            mut m,
            b: entry,
            ..
        } = kit();
        let i32t = m.int(32);
        let (k0, k1, k64) = (m.i32(0), m.i32(1), m.i32(64));
        let idx = m.emit_dx_op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &[k0, k0]);
        let (pre, hdr) = (m.new_block(), m.new_block());
        m.terminate(entry, Term::Br(pre));
        m.terminate(pre, Term::Br(hdr));
        let i_phi = m.phi(hdr, i32t);
        let rlf = m.emit_dx_op(hdr, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[idx]);
        let eq = m.cmp(hdr, pred::EQ, rlf, idx);
        let i_next = m.bin(hdr, Bin::Add, i_phi, k1);
        let bound = m.cmp(hdr, pred::IUGE, i_next, k64);
        let leave = m.bin(hdr, Bin::Or, eq, bound);
        m.terminate(hdr, Term::CondBr(leave, pre, hdr));
        m.set_phi(i_phi, vec![(k0, pre), (i_next, hdr)]);
        assert!(!m.collapse_invariant_wave_waterfalls());
        assert!(matches!(m.blocks[pre].term, Some(Term::Br(t)) if t == hdr));
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as at v0.5.2: its tests of
    // [`IDIOMS`]' passes after the rounds (`fold_quad_derivatives`, `retype_float_joins`),
    // with this tree's names (2026-12-10).

    /// vodka's test helper: the calls of `name` in block `b`.
    fn calls(m: &Module, b: usize, name: &str) -> Vec<V> {
        m.blocks[b]
            .body
            .iter()
            .copied()
            .map(V::Inst)
            .filter(|&v| m.call_args(v, name).is_some())
            .collect()
    }

    /// The bits of a float constant (vodka's `Module::f32_value`, which this tree has not:
    /// its `float_k` takes an integer's bits too).
    fn float_bits(m: &Module, v: V) -> Option<u32> {
        let V::Const(c) = v else { return None };
        match m.consts[c as usize].1 {
            Const::Float(bits) => Some(bits),
            _ => None,
        }
    }

    #[test]
    fn quad_differences_keep_the_exact_pair_and_require_a_whole_pixel_quad() {
        for (pixel, whole, split) in [
            (true, true, false),
            (false, false, false),
            (true, false, false),
            (true, true, true),
        ] {
            let mut s = crate::emit::shader::Shader::new(pixel);
            let b = s.entry;
            let p = s.m.global("out", s.t.f32, 3);
            let f = s.m.load(b, p);
            let x = s.m.cast(b, Cast::Bitcast, f, s.t.i32);
            let lanes = std::array::from_fn::<_, 4, _>(|lane| {
                let lane = s.m.i32(lane as u32);
                let r = s.op(
                    b,
                    "quadReadLaneAt.i32",
                    Attr::NoUnwind,
                    s.t.i32,
                    122,
                    &[x, lane],
                );
                s.m.cast(b, Cast::Bitcast, r, s.t.f32)
            });
            let body = if split {
                let next = s.m.new_block();
                s.m.terminate(b, Term::Br(next));
                next
            } else {
                b
            };
            if whole {
                s.m.mark_whole_quad(b);
                s.m.mark_whole_quad(body);
            }
            let pairs = [(1, 0, 85), (2, 0, 86), (3, 2, 85), (3, 1, 86), (0, 1, 0)];
            for (a, z, _) in pairs {
                let difference = s.m.bin(body, Bin::Sub, lanes[a], lanes[z]);
                s.m.store(body, p, difference);
            }
            s.m.terminate(body, Term::Ret);
            s.m.optimise(FOLD | DEAD | IDIOMS);
            let broadcast = calls(&s.m, body, "dx.op.quadReadLaneAt.f32");
            if !whole || split {
                assert!(broadcast.is_empty());
                continue;
            }
            assert_eq!(broadcast.len(), 4);
            for (&broadcast, (_, lane, der)) in broadcast.iter().zip(pairs) {
                let &[opcode, fine, pair_lane] =
                    s.m.call_args(broadcast, "dx.op.quadReadLaneAt.f32")
                        .unwrap()
                else {
                    panic!("expected quad read");
                };
                assert_eq!(s.m.int_value(opcode), Some(122));
                assert_eq!(s.m.int_value(pair_lane), Some(lane as i64));
                let &[opcode, input] = s.m.call_args(fine, "dx.op.unary.f32").unwrap() else {
                    panic!("expected derivative");
                };
                assert_eq!(s.m.int_value(opcode), Some(der));
                assert_eq!(input, f);
            }
        }
    }

    /// vodka's test, with this tree's rule on signalling NaNs (ours, 2026-12-10): vodka's
    /// constant `0xff80_0001` (a signalling NaN's bits) keeps its join an integer here, as
    /// in `retype_float_phis`; a quiet NaN's bits (`0xffc0_0001`) take vodka's way.
    #[test]
    fn float_phi_removes_round_trip_bitcasts_and_preserves_integer_consumers() {
        for (integer_use, bits) in [
            (false, 0xffc0_0001),
            (true, 0xffc0_0001),
            (false, 0xff80_0001),
        ] {
            let mut m = Module::default();
            let (float, i32t) = (m.float(), m.int(32));
            let entry = m.new_block();
            let above = m.new_block();
            let below = m.new_block();
            let join = m.new_block();
            let floats = m.global("floats", float, 3);
            let ints = m.global("ints", i32t, 3);
            let selector = m.load(entry, ints);
            let zero = m.i32(0);
            let selector = m.cmp(entry, pred::NE, selector, zero);
            m.terminate(entry, Term::CondBr(selector, above, below));
            let f = m.load(above, floats);
            let cast = m.cast(above, Cast::Bitcast, f, i32t);
            let nan = m.i32(bits);
            m.terminate(above, Term::Br(join));
            m.terminate(below, Term::Br(join));
            let p = m.phi(join, i32t);
            m.set_phi(p, vec![(cast, above), (nan, below)]);
            let widened = m.cast(join, Cast::Bitcast, p, float);
            m.store(join, floats, widened);
            if integer_use {
                m.store(join, ints, p);
            }
            m.terminate(join, Term::Ret);
            m.optimise(DEAD | IDIOMS);
            let Op::Phi(incoming) = instruction(&m, p) else {
                unreachable!()
            };
            if integer_use || bits == 0xff80_0001 {
                assert_eq!(m.type_of(p), i32t);
                assert_eq!(incoming, &[(cast, above), (nan, below)]);
                assert!(m.blocks[above].body.iter().any(|&i| V::Inst(i) == cast));
                assert!(m.blocks[join].body.iter().any(|&i| V::Inst(i) == widened));
            } else {
                assert_eq!(m.type_of(p), float);
                assert_eq!(incoming[0], (f, above));
                assert_eq!(float_bits(&m, incoming[1].0), Some(bits));
                assert!(!m.blocks[above].body.iter().any(|&i| V::Inst(i) == cast));
                assert!(
                    matches!(m.insts[m.blocks[join].body[0] as usize].op, Op::Store(_, v) if v == p)
                );
            }
        }
    }

    #[test]
    fn float_join_cycles_preserve_exact_bits_and_propagate_integer_uses() {
        for integer_use in [false, true] {
            let mut m = Module::default();
            let (f32t, i32t) = (m.float(), m.int(32));
            let (entry, header, latch, exit) =
                (m.new_block(), m.new_block(), m.new_block(), m.new_block());
            let floats = m.global("floats", f32t, 3);
            let ints = m.global("ints", i32t, 3);
            let undef = m.undef(i32t);
            let neg_zero = m.i32(0x8000_0000);
            let zero = m.i32(0);
            let f = m.load(entry, floats);
            let bits = m.cast(entry, Cast::Bitcast, f, i32t);
            m.terminate(entry, Term::Br(header));
            let p = m.phi(header, i32t);
            let v = m.load(header, ints);
            let c = m.cmp(header, pred::NE, v, zero);
            m.terminate(header, Term::CondBr(c, latch, exit));
            let s = m.select(latch, c, p, neg_zero);
            let next = m.select(latch, c, s, undef);
            m.set_phi(p, vec![(bits, entry), (next, latch)]);
            if integer_use {
                m.store(latch, ints, s);
            }
            m.terminate(latch, Term::Br(header));
            let narrowed = m.cast(exit, Cast::Bitcast, p, f32t);
            m.store(exit, floats, narrowed);
            let store = V::Inst(*m.blocks[exit].body.last().unwrap());
            m.terminate(exit, Term::Ret);

            m.optimise(DEAD | IDIOMS);

            let expected = if integer_use { i32t } else { f32t };
            for joined in [p, s, next] {
                assert_eq!(m.type_of(joined), expected);
            }
            let Op::Phi(incoming) = instruction(&m, p) else {
                unreachable!()
            };
            let Op::Select(_, _, sign) = *instruction(&m, s) else {
                unreachable!()
            };
            let Op::Select(_, _, missing) = *instruction(&m, next) else {
                unreachable!()
            };
            assert_eq!(incoming[1], (next, latch));
            assert!(m.undef_value(missing));
            assert_eq!(m.type_of(missing), expected);
            if integer_use {
                assert_eq!(incoming[0], (bits, entry));
                assert_eq!(sign, neg_zero);
                assert!(matches!(instruction(&m, store), Op::Store(_, v) if *v == narrowed));
            } else {
                assert_eq!(incoming[0], (f, entry));
                assert_eq!(float_bits(&m, sign), Some(0x8000_0000));
                assert!(matches!(instruction(&m, store), Op::Store(_, v) if *v == p));
            }
        }
    }

    /// Ours (2026-12-10): a select whose arm is a signalling NaN's bits stays an integer,
    /// with its casts; with a quiet NaN's bits it becomes a float select of the same bits.
    #[test]
    fn a_float_select_keeps_signalling_nan_bits_as_an_integer() {
        for bits in [0x7f80_0001u32, 0x7fc0_0001] {
            let mut m = Module::default();
            let (f32t, i32t) = (m.float(), m.int(32));
            let b = m.new_block();
            let floats = m.global("floats", f32t, 3);
            let ints = m.global("ints", i32t, 3);
            let f = m.load(b, floats);
            let fi = m.cast(b, Cast::Bitcast, f, i32t);
            let z = m.load(b, ints);
            let zero = m.i32(0);
            let cond = m.cmp(b, pred::NE, z, zero);
            let k = m.i32(bits);
            let sel = m.select(b, cond, fi, k);
            let back = m.cast(b, Cast::Bitcast, sel, f32t);
            m.store(b, floats, back);
            m.terminate(b, Term::Ret);
            m.optimise(DEAD | IDIOMS);
            let quiet = bits == 0x7fc0_0001;
            assert_eq!(m.type_of(sel), if quiet { f32t } else { i32t });
            let Op::Select(_, a, k2) = *instruction(&m, sel) else { unreachable!() };
            if quiet {
                assert_eq!((a, float_bits(&m, k2)), (f, Some(bits)));
            } else {
                assert_eq!((a, k2), (fi, k));
            }
        }
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 250f2de, as at v0.5.2: its test of the
    // float class lowering, which `emit::NATIVE_OPS` turns on here (2026-12-10).
    #[test]
    fn every_f32_class_mask_matches_the_gcn_bits() {
        use crate::emit::lower::emit_float_class;

        let cases: [&[u32]; 10] = [
            &[0x7f80_0001, 0xffbf_ffff],
            &[0x7fc0_0000, 0xffff_ffff],
            &[0xff80_0000],
            &[0x8080_0000, 0xff7f_ffff],
            &[0x8000_0001, 0x807f_ffff],
            &[0x8000_0000],
            &[0],
            &[1, 0x007f_ffff],
            &[0x0080_0000, 0x7f7f_ffff],
            &[0x7f80_0000],
        ];
        for native in [false, true] {
            let mut s = crate::emit::shader::Shader::new(false);
            let block = s.entry;
            let ptr = s.m.global("bits", s.t.i32, 3);
            let x = s.m.load(block, ptr);
            for mask in 0..=0x3ff {
                let mask_value = s.m.i32(mask | 0xffff_fc00);
                let result = emit_float_class(&mut s, block, x, mask_value, false, native);
                for (class, bits) in cases.iter().enumerate() {
                    for &bits in *bits {
                        assert_eq!(
                            eval_integer(&s.m, result, bits),
                            mask >> class & 1,
                            "mask={mask:#05x}, bits={bits:#010x}, native={native}"
                        );
                    }
                }
            }
            let special = calls(&s.m, block, "dx.op.isSpecialFloat.f32");
            assert_eq!(special.is_empty(), !native);
        }
    }

    /// Ours (2026-12-10): where `lower::native_bfe` takes a field extract (`NATIVE_OPS`,
    /// vodka 99b03b8), it gives the console's bits, as `Lower::bfe` computes them, for every
    /// constant width and offset (and an offset only known when it runs), signed or not.
    #[test]
    fn host_field_extracts_give_the_console_bits() {
        use crate::emit::lower::native_bfe;

        /// The console's `v_bfe`/`s_bfe`: the field at `o & 31` of width `w` (every bit
        /// from 32 on), sign-extended from its top bit when `signed`.
        fn console(a: u32, o: u32, w: u32, signed: bool) -> u32 {
            let o = o & 31;
            let shifted = if signed { ((a as i32) >> o) as u32 } else { a >> o };
            if w >= 32 {
                return shifted;
            }
            let r = shifted & ((1u32 << w) - 1);
            if !signed || w == 0 {
                return r;
            }
            let left = 32 - w;
            (((r << left) as i32) >> left) as u32
        }
        let inputs = [0, 1, 0x8000_0000, 0xffff_ffff, 0x1234_5678, 0x8765_4321, 0x7fff_ffff, 0xdead_beef, 37];
        let mut taken = 0;
        for signed in [false, true] {
            for w in 0..=40u32 {
                for o in (0..=40u32).map(Some).chain([None]) {
                    let mut s = crate::emit::shader::Shader::new(false);
                    let b = s.entry;
                    let ptr = s.m.global("bits", s.t.i32, 3);
                    let a = s.m.load(b, ptr);
                    let width = s.m.i32(w);
                    // (no offset: the input itself, known only when the program runs)
                    let off = o.map_or(a, |o| s.m.i32(o));
                    let Some(r) = native_bfe(&mut s, b, a, off, width, signed) else {
                        assert!(w >= 32 || signed, "w={w} o={o:?}");
                        continue;
                    };
                    taken += 1;
                    for input in inputs {
                        assert_eq!(
                            eval_integer(&s.m, r, input),
                            console(input, o.unwrap_or(input), w, signed),
                            "signed={signed} w={w} o={o:?} input={input:#010x}"
                        );
                    }
                }
            }
        }
        assert!(taken > 1000);
    }
}

// cmac-key:added-begin
/// 2026-12-18. `relax_class_products` (vodka 0.7.7's `CLASS_CONE_MUL`): a noted exact legacy
/// product gives way to the plain product unless a float class test, a NaN test or a strict
/// output can read it. Ours: vodka has no test of it.
#[cfg(test)]
mod class_cone_tests {
    use super::*;

    /// `select(a == 0 || b == 0, 0, a * b)`, noted; the select and the product.
    fn exact(m: &mut Module, b: usize, x: V, y: V) -> (V, V) {
        let zero = m.f32(0);
        let product = m.bin(b, Bin::Mul, x, y);
        let xz = m.cmp(b, pred::OEQ, x, zero);
        let yz = m.cmp(b, pred::OEQ, y, zero);
        let either = m.bin(b, Bin::Or, xz, yz);
        let select = m.select(b, either, zero, product);
        m.note_class_product(select);
        (select, product)
    }

    fn operands(m: &Module, v: V) -> Vec<V> {
        let V::Inst(i) = v else { unreachable!() };
        let mut out = Vec::new();
        for_each_operand(&m.insts[i as usize].op, |v| out.push(v));
        out
    }

    #[test]
    fn a_noted_product_stays_exact_only_where_a_test_can_read_it() {
        let mut m = Module::default();
        let b = m.new_block();
        let float = m.float();
        let ptr = m.global("in", float, 3);
        let [x, y, z, w] = std::array::from_fn(|_| m.load(b, ptr));
        // Read by a class test, by a NaN test, and by neither.
        let (tested, _) = exact(&mut m, b, x, y);
        let (ordered, _) = exact(&mut m, b, y, z);
        let (free, free_product) = exact(&mut m, b, z, w);
        let i32t = m.int(32);
        let bits = m.cast(b, Cast::Bitcast, tested, i32t);
        m.note_class_input(bits);
        m.cmp(b, pred::UNO, ordered, ordered);
        let sum = m.bin(b, Bin::Add, tested, ordered);
        let all = m.bin(b, Bin::Add, sum, free);

        assert!(m.relax_class_products());
        assert_eq!(operands(&m, sum), [tested, ordered], "what a test reads keeps its select");
        assert_eq!(operands(&m, all), [sum, free_product], "the product no test reads is the plain one");
        let V::Inst(gone) = free else { unreachable!() };
        assert!(!m.blocks[b].body.contains(&gone));
        assert!(m.class_products.is_empty());
        assert!(!m.relax_class_products(), "nothing is noted any more");
    }

    #[test]
    fn nothing_changes_where_nothing_was_noted() {
        let mut m = Module::default();
        let b = m.new_block();
        let float = m.float();
        let ptr = m.global("in", float, 3);
        let [x, y] = std::array::from_fn(|_| m.load(b, ptr));
        let zero = m.f32(0);
        let product = m.bin(b, Bin::Mul, x, y);
        let xz = m.cmp(b, pred::OEQ, x, zero);
        let select = m.select(b, xz, zero, product);
        let sum = m.bin(b, Bin::Add, select, x);
        assert!(!m.relax_class_products());
        assert_eq!(operands(&m, sum), [select, x]);
    }
}
// cmac-key:added-end
