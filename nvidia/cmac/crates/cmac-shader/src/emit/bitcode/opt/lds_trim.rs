// cmac-key:sibling-begin
// cmac-key:new-work-begin lds-trim
//! The automatic group-memory trim (the learning plan's C2, `CMAC_LDS_AUTO_TRIM`; 2026-12-23).
//!
//! A compute program's group memory is one array, `lds = [N x i32]` in address space 3
//! (`Shader::lds`), sized from the console's register (its 512-byte granules), with the
//! translator's own slots after it. The finished code reaches it only through
//! `getelementptr lds, 0, index`. This pass, run in `Shader::finish` after the clean-up:
//!
//! 1. finds the unsigned range of every such index ([`Ranges`]: constants, thread ids from the
//!    declared group, the lane index, and `+ - * << >> & | ^ urem udiv umin umax umad ubfe
//!    select phi zext sext trunc` over them);
//! 2. merges the ranges into disjoint segments ([`segments`]);
//! 3. lays the segments out again tightly, keeping each variable segment's index mod 64
//!    (the bank pattern; [`place`]);
//! 4. rewrites each access's index to `index - delta` (the `sub` and its constant in the
//!    index's own type) and shrinks the array.
//!
//! It does so only where an occupancy model of the host says more groups then fit a unit
//! ([`lds_waves`]); everywhere else the module is not touched, so its DXIL bytes, and with them
//! the driver's pipeline blob, stay as they were.
//!
//! Exact: group memory is private to the group and has no contents the host sees. Every
//! access keeps its operation, its order, its barriers and its value; only its address
//! changes, by a map that is one-to-one on the dwords the program can reach. An index the pass
//! cannot bound ([`Kept::Unbounded`]), one that can reach past the declared size
//! ([`Kept::PastDeclared`]: the console's out-of-bounds territory, whose undefined result the
//! pass must not change) or a use of the array or an element pointer it does not know
//! ([`Kept::Escapes`]) keeps the array whole.
//!
//! The switch is resolved by `cmac-gpu` (`new_work`) and said with `emit::set_new_work`; the
//! pass reads no environment. Counted ([`counts`]) and told to the host's note ([`set_note`]):
//! `cmac-gpu`'s black box logs each program and records event 865 `lds_auto_trim`.
//! The hand-trimmed `amd-lds` replacements are dxc-built and never reach this pass.
//!
//! Plan (`AGENTS.md`: "becomes default or removed"): `CMAC_LDS_AUTO_TRIM` leaves
//! `NOT_YET_ON_AMD` after the standing off/on check; the switch is removed (the pass always
//! runs) after two releases with no trim report and a tuning check pass on every trimmed
//! program. NVIDIA: held in `NOT_YET_ON_NVIDIA` until a tester's off/on run.

use super::super::{Bin, Cast, FxHashMap, Inst, MdDef, Module, Op, Ty, TypeDef, V, for_each_operand};
use super::mask;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How deep the range walk goes before it gives up (a loop's phi then is unbounded).
const DEPTH: u32 = 12;

/// The group's shape as the host runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// The thread group the DXIL declares (`Shader::host_threads`).
    pub threads: [u32; 3],
    /// The `WaveSize` the program requires, if any: the lane index's bound (else 128, the
    /// D3D12 maximum).
    pub wave: Option<u32>,
    /// The wave width the occupancy model counts with: the declared one, else the host's
    /// widest (review C §2.5).
    pub model_wave: u32,
    /// The program allocates ray queries: the AMD driver adds its walk stack to the group's
    /// group memory.
    pub ray_query: bool,
}

/// One access: its `getelementptr` and the unsigned range of its dword index.
#[derive(Clone, Copy, Debug)]
struct Access {
    gep: u32,
    lo: u32,
    hi: u32,
    /// The index is a constant.
    constant: bool,
}

/// A run of dwords some access can reach, and where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub lo: u32,
    pub hi: u32,
    /// The new index of `lo`.
    pub to: u32,
}

/// What a trim did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trim {
    /// Dwords declared before and after.
    pub before: u32,
    pub after: u32,
    pub segments: Vec<Segment>,
    /// Group-memory-limited waves a SIMD and groups a unit, by the model, before and after.
    pub waves_before: u32,
    pub waves_after: u32,
    pub groups_before: u32,
    pub groups_after: u32,
    /// The first segment was moved down as well (an extra `sub` on its accesses).
    pub rebased: bool,
}

/// Why an array was kept whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kept {
    /// Not a compute program (mesh and the other stages are left in v1).
    NotCompute,
    /// No group memory declared.
    NoArray,
    /// An index the analysis cannot bound.
    Unbounded,
    /// An index that can reach past the declared size.
    PastDeclared,
    /// The array or an element pointer is used other than `getelementptr` into a load,
    /// store or atomic.
    Escapes,
    /// The model says no more groups fit.
    NoGain,
    /// A tuned program's group-memory floor (B1, `emit::tune`): the floor is the declaration
    /// that program asked for, so the trim leaves it (review waves 0-2 [b1]). Not examined.
    TunedFloor,
}

impl Kept {
    pub const ALL: [Kept; KEPT_REASONS] =
        [Kept::NotCompute, Kept::NoArray, Kept::Unbounded, Kept::PastDeclared, Kept::Escapes, Kept::NoGain, Kept::TunedFloor];

    /// Its words in the log.
    pub const fn words(self) -> &'static str {
        match self {
            Kept::NotCompute => "not compute",
            Kept::NoArray => "no group memory",
            Kept::Unbounded => "an index not bounded",
            Kept::PastDeclared => "an index past the declared size",
            Kept::Escapes => "a pointer use not known",
            Kept::NoGain => "no more groups would fit",
            Kept::TunedFloor => "a tuned group-memory floor",
        }
    }
}

/// How many reasons there are ([`Kept::ALL`]).
pub const KEPT_REASONS: usize = 7;

/// A host's occupancy model. The figures are UNVERIFIED hardware facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Occupancy {
    /// Bytes of group memory a unit (an AMD WGP, an NVIDIA SM).
    pub lds_per_unit: u32,
    /// The allocation granule, bytes.
    pub granule: u32,
    /// Bytes the driver reserves a group.
    pub reserved_per_group: u32,
    pub simds: u32,
    /// The waves a SIMD can hold.
    pub waves_per_simd: u32,
    /// The driver's ray-query walk stack, bytes a 32-lane wave.
    pub ray_stack_per_wave32: u32,
}

/// RDNA 1-3 (and assumed 4): 128 KB a WGP, 512-byte granules, 4 SIMDs of 16 waves, 2,048 bytes
/// of ray-query stack a 32-lane wave (RGA on the hand-trimmed traces).
pub const RDNA: Occupancy =
    Occupancy { lds_per_unit: 131_072, granule: 512, reserved_per_group: 0, simds: 4, waves_per_simd: 16, ray_stack_per_wave32: 2048 };

/// NVIDIA Ada (UNVERIFIED: 100 KB of shared memory an SM, 1 KB reserved a block, 48 warps as
/// 4 x 12, 128-byte granules; ray queries use no shared memory).
pub const NV: Occupancy =
    Occupancy { lds_per_unit: 102_400, granule: 128, reserved_per_group: 1024, simds: 4, waves_per_simd: 12, ray_stack_per_wave32: 0 };

/// The groups of `g` with `dwords` of group memory that fit one unit by the model.
pub fn lds_groups(occ: &Occupancy, dwords: u32, g: &Group) -> u32 {
    let threads = u64::from(g.threads.iter().product::<u32>().max(1));
    let stack = if g.ray_query { u64::from(occ.ray_stack_per_wave32) * threads.div_ceil(32) } else { 0 };
    let bytes = (u64::from(dwords) * 4 + stack).next_multiple_of(u64::from(occ.granule.max(1))) + u64::from(occ.reserved_per_group);
    u32::try_from(u64::from(occ.lds_per_unit) / bytes.max(1)).unwrap_or(u32::MAX)
}

/// The waves a SIMD of `g` with `dwords` of group memory, as far as group memory limits them
/// (capped at the SIMD's waves).
pub fn lds_waves(occ: &Occupancy, dwords: u32, g: &Group) -> u32 {
    let threads = u64::from(g.threads.iter().product::<u32>().max(1));
    let waves = threads.div_ceil(u64::from(g.model_wave.max(1)));
    let by_memory = u64::from(lds_groups(occ, dwords, g)) * waves / u64::from(occ.simds.max(1));
    by_memory.min(u64::from(occ.waves_per_simd)) as u32
}

/// The unsigned ranges of integer values, memoised for one module.
struct Ranges<'a> {
    m: &'a Module,
    g: &'a Group,
    memo: FxHashMap<(V, u32), Option<(u64, u64)>>,
}

impl Ranges<'_> {
    /// `[lo, hi]` of `v` as unsigned, or `None` where not known or a step could wrap.
    fn of(&mut self, v: V, depth: u32) -> Option<(u64, u64)> {
        let m = self.m;
        if let Some((_, k)) = m.int_k(v) {
            return Some((k, k));
        }
        let V::Inst(i) = v else { return None };
        if depth == 0 {
            return None;
        }
        if let Some(&known) = self.memo.get(&(v, depth)) {
            return known;
        }
        let full = mask(m.int_bits(m.type_of(v))?);
        let fits = |r: (u64, u64)| (r.0 <= r.1 && r.1 <= full).then_some(r);
        let konst = |x: V| m.int_k(x).map(|(_, k)| k);
        let d = depth - 1;
        let range = match &m.insts[i as usize].op {
            &Op::Bin(op, a, b) => match op {
                Bin::Add => {
                    let (a, b) = (self.of(a, d)?, self.of(b, d)?);
                    fits((a.0.saturating_add(b.0), a.1.checked_add(b.1)?))
                }
                Bin::Sub => {
                    let (a, b) = (self.of(a, d)?, self.of(b, d)?);
                    (a.0 >= b.1).then(|| (a.0 - b.1, a.1 - b.0))
                }
                Bin::Mul => {
                    let (a, b) = (self.of(a, d)?, self.of(b, d)?);
                    fits((a.0.saturating_mul(b.0), a.1.checked_mul(b.1)?))
                }
                Bin::Shl => {
                    let n = konst(b).filter(|&n| n < 64 && (1u64 << n) <= full)?;
                    let a = self.of(a, d)?;
                    fits((a.0 << n, a.1.checked_mul(1 << n)?))
                }
                Bin::LShr => {
                    let n = konst(b).filter(|&n| n < 64 && (1u64 << n) <= full)?;
                    let a = self.of(a, d)?;
                    Some((a.0 >> n, a.1 >> n))
                }
                Bin::And => match (self.of(a, d), self.of(b, d)) {
                    (None, None) => None,
                    (Some(x), None) | (None, Some(x)) => Some((0, x.1)),
                    (Some(x), Some(y)) => Some((0, x.1.min(y.1))),
                },
                Bin::Or | Bin::Xor => {
                    let (x, y) = (self.of(a, d)?, self.of(b, d)?);
                    let top = x.1.max(y.1);
                    let hi = if top == 0 { 0 } else { u64::MAX >> top.leading_zeros() };
                    let lo = if op == Bin::Or { x.0.max(y.0) } else { 0 };
                    fits((lo, hi))
                }
                Bin::URem => {
                    let k = konst(b).filter(|&k| k > 0)?;
                    match self.of(a, d) {
                        Some(x) if x.1 < k => Some(x),
                        Some(x) => Some((0, x.1.min(k - 1))),
                        None => Some((0, k - 1)),
                    }
                }
                Bin::UDiv => {
                    let k = konst(b).filter(|&k| k > 0)?;
                    let x = self.of(a, d)?;
                    Some((x.0 / k, x.1 / k))
                }
                _ => None,
            },
            &Op::Cast(Cast::ZExt, x) => self.of(x, d),
            &Op::Cast(Cast::SExt, x) => {
                let from = m.int_bits(m.type_of(x))?;
                self.of(x, d).filter(|r| from >= 1 && r.1 < 1u64 << (from - 1))
            }
            &Op::Cast(Cast::Trunc, x) => self.of(x, d).and_then(fits),
            &Op::Select(_, a, b) => {
                let (x, y) = (self.of(a, d)?, self.of(b, d)?);
                Some((x.0.min(y.0), x.1.max(y.1)))
            }
            Op::Phi(incoming) if !incoming.is_empty() => {
                let mut hull: Option<(u64, u64)> = None;
                for &(x, _) in incoming {
                    let r = self.of(x, d)?;
                    hull = Some(hull.map_or(r, |h| (h.0.min(r.0), h.1.max(r.1))));
                }
                hull
            }
            Op::Call(f, args) if m.funcs[*f as usize].name.starts_with("dx.op.") => {
                let args = args.clone();
                self.call(&args, d, full)
            }
            _ => None,
        };
        self.memo.insert((v, depth), range);
        range
    }

    /// A `dx.op` call's range (its operation is `args[0]`).
    fn call(&mut self, args: &[V], d: u32, full: u64) -> Option<(u64, u64)> {
        let m = self.m;
        let fits = |r: (u64, u64)| (r.0 <= r.1 && r.1 <= full).then_some(r);
        let threads = self.g.threads.map(u64::from);
        match (m.int_value(*args.first()?)?, args.len()) {
            // threadIdInGroup(component)
            (95, 2) => {
                let c = usize::try_from(m.int_value(args[1])?).ok().filter(|&c| c < 3)?;
                (threads[c] > 0).then(|| (0, threads[c] - 1))
            }
            // flattenedThreadIdInGroup
            (96, 1) => {
                let all = threads.iter().product::<u64>();
                (all > 0).then(|| (0, all - 1))
            }
            // waveGetLaneIndex
            (111, 1) => Some((0, u64::from(self.g.wave.unwrap_or(128).max(1)) - 1)),
            // waveReadLaneFirst(x): some lane's x
            (118, 2) => self.of(args[1], d),
            // binary UMax / UMin
            (39, 3) => {
                let (x, y) = (self.of(args[1], d)?, self.of(args[2], d)?);
                Some((x.0.max(y.0), x.1.max(y.1)))
            }
            (40, 3) => match (self.of(args[1], d), self.of(args[2], d)) {
                (None, None) => None,
                (Some(x), None) | (None, Some(x)) => Some((0, x.1)),
                (Some(x), Some(y)) => Some((x.0.min(y.0), x.1.min(y.1))),
            },
            // tertiary UMad(a, b, c) = a * b + c
            (49, 4) => {
                let (a, b, c) = (self.of(args[1], d)?, self.of(args[2], d)?, self.of(args[3], d)?);
                fits((a.0.saturating_mul(b.0).saturating_add(c.0), a.1.checked_mul(b.1)?.checked_add(c.1)?))
            }
            // tertiary Ubfe(width, offset, value)
            (52, 4) => {
                let w = m.int_value(args[1])? as u64 & 31;
                Some((0, (1u64 << w) - 1))
            }
            _ => None,
        }
    }
}

/// The accesses' ranges merged into disjoint runs `(lo, hi, every access constant)`, by `lo`.
fn segments(accesses: &[Access]) -> Vec<(u32, u32, bool)> {
    let mut sorted: Vec<&Access> = accesses.iter().collect();
    sorted.sort_by_key(|a| (a.lo, a.hi));
    let mut out: Vec<(u32, u32, bool)> = Vec::new();
    for a in sorted {
        match out.last_mut() {
            Some(last) if u64::from(a.lo) <= u64::from(last.1) + 1 => {
                last.1 = last.1.max(a.hi);
                last.2 &= a.constant;
            }
            _ => out.push((a.lo, a.hi, a.constant)),
        }
    }
    out
}

/// The segments laid out again, and the new length (at least 1). A variable segment keeps its
/// index mod 64; a segment of constants alone goes right after the one before. The first
/// stays where it is unless `rebase_first`. No segment moves up.
fn place(segs: &[(u32, u32, bool)], rebase_first: bool) -> (Vec<Segment>, u32) {
    let mut out = Vec::with_capacity(segs.len());
    let mut end: Option<u32> = None;
    for &(lo, hi, constant) in segs {
        let to = match end {
            None if !rebase_first => lo,
            None if constant => 0,
            None => lo % 64,
            Some(e) if constant => e,
            Some(e) => {
                let t = e - e % 64 + lo % 64;
                if t < e { t + 64 } else { t }
            }
        };
        debug_assert!(to <= lo);
        out.push(Segment { lo, hi, to });
        end = Some(to + (hi - lo) + 1);
    }
    (out, end.unwrap_or(1).max(1))
}

impl Module {
    /// The group memory global, `lds` in address space 3.
    fn lds_global(&self) -> Option<usize> {
        self.globals.iter().position(|g| g.space == 3 && g.name == "lds")
    }

    /// The whole pass over this module's group memory, for a group `g` on a host of model `occ`.
    /// On any `Err` the module is as it was.
    pub(in crate::emit) fn trim_lds(&mut self, g: &Group, occ: &Occupancy) -> Result<Trim, Kept> {
        let n = self.lds_global().ok_or(Kept::NoArray)?;
        let TypeDef::Array(declared, elem) = self.types[self.globals[n].ty.0 as usize] else { return Err(Kept::Escapes) };
        if self.int_bits(elem) != Some(32) {
            return Err(Kept::Escapes);
        }
        let accesses = self.lds_accesses(n, declared, g)?;
        let segs = segments(&accesses);
        let waves_before = lds_waves(occ, declared, g);
        for rebased in [false, true] {
            let (placed, after) = place(&segs, rebased);
            let waves_after = lds_waves(occ, after, g);
            if after < declared && waves_after > waves_before {
                self.relayout(n, elem, &accesses, &placed, after);
                return Ok(Trim {
                    before: declared,
                    after,
                    segments: placed,
                    waves_before,
                    waves_after,
                    groups_before: lds_groups(occ, declared, g),
                    groups_after: lds_groups(occ, after, g),
                    rebased,
                });
            }
        }
        Err(Kept::NoGain)
    }

    /// Every access to global `n` (`declared` dwords) with its index's range.
    fn lds_accesses(&self, n: usize, declared: u32, g: &Group) -> Result<Vec<Access>, Kept> {
        let lds = V::Global(n as u32);
        let arr = self.globals[n].ty;
        if self.mds.iter().any(|md| matches!(md, MdDef::Value(_, v) if *v == lds)) {
            return Err(Kept::Escapes);
        }
        let ids: Vec<u32> = self.blocks.iter().flat_map(|b| b.phis.iter().chain(&b.body)).copied().collect();
        let mut geps: FxHashMap<u32, V> = FxHashMap::default();
        for &i in &ids {
            let op = &self.insts[i as usize].op;
            if let Op::Gep(ty, p, idx) = op
                && *p == lds
            {
                let zero = idx.first().and_then(|&z| self.int_k(z)).is_some_and(|(_, k)| k == 0);
                if *ty != arr || idx.len() != 2 || !zero || idx[1] == lds {
                    return Err(Kept::Escapes);
                }
                geps.insert(i, idx[1]);
                continue;
            }
            let mut uses = false;
            for_each_operand(op, |v| uses |= v == lds);
            if uses {
                return Err(Kept::Escapes);
            }
        }
        let is_gep = |v: V| matches!(v, V::Inst(j) if geps.contains_key(&j));
        for &i in &ids {
            let ok = match self.insts[i as usize].op {
                Op::Load(_) => true,
                Op::Store(_, v) | Op::AtomicRmw(_, _, v) => !is_gep(v),
                Op::CmpXchg(_, a, b) => !is_gep(a) && !is_gep(b),
                ref op => {
                    let mut any = false;
                    for_each_operand(op, |v| any |= is_gep(v));
                    !any
                }
            };
            if !ok {
                return Err(Kept::Escapes);
            }
        }
        for b in &self.blocks {
            if let Some(super::super::Term::CondBr(c, ..)) = b.term
                && (c == lds || is_gep(c))
            {
                return Err(Kept::Escapes);
            }
        }
        let mut ranges = Ranges { m: self, g, memo: FxHashMap::default() };
        let mut out = Vec::with_capacity(geps.len());
        let mut sorted: Vec<(u32, V)> = geps.into_iter().collect();
        sorted.sort_unstable_by_key(|x| x.0);
        let mut past = false;
        for (gep, index) in sorted {
            let (lo, hi) = ranges.of(index, DEPTH).ok_or(Kept::Unbounded)?;
            if hi >= u64::from(declared) {
                past = true;
                continue;
            }
            out.push(Access { gep, lo: lo as u32, hi: hi as u32, constant: self.int_k(index).is_some() });
        }
        if past {
            return Err(Kept::PastDeclared);
        }
        Ok(out)
    }

    /// Global `n` becomes `[after x elem]`; each access's index moves down by its segment's
    /// delta: a constant made anew, else a `sub` in the index's type right before the first
    /// access of the block that needs it.
    fn relayout(&mut self, n: usize, elem: Ty, accesses: &[Access], placed: &[Segment], after: u32) {
        let arr = self.array(after, elem);
        let ptr = self.ptr_in(arr, 3);
        self.globals[n].ty = arr;
        self.globals[n].ptr = ptr;
        let delta: FxHashMap<u32, u32> = accesses
            .iter()
            .map(|a| {
                let s = placed.iter().find(|s| s.lo <= a.lo && a.hi <= s.hi).expect("every access lies in a segment");
                (a.gep, s.lo - s.to)
            })
            .collect();
        for b in 0..self.blocks.len() {
            if !self.blocks[b].body.iter().any(|i| delta.contains_key(i)) {
                continue;
            }
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut out = Vec::with_capacity(body.len() + 4);
            let mut made: FxHashMap<(V, u32), V> = FxHashMap::default();
            for i in body {
                if let Some(&dw) = delta.get(&i) {
                    let Op::Gep(_, _, idx) = &self.insts[i as usize].op else { unreachable!("an access is a getelementptr") };
                    let index = idx[1];
                    let moved = if dw == 0 {
                        index
                    } else if let Some((bits, k)) = self.int_k(index) {
                        let ty = self.type_of(index);
                        self.k(ty, bits, k - u64::from(dw))
                    } else if let Some(&v) = made.get(&(index, dw)) {
                        v
                    } else {
                        let ty = self.type_of(index);
                        let bits = self.int_bits(ty).expect("an integer index");
                        let by = self.k(ty, bits, u64::from(dw));
                        let s = self.insts.len() as u32;
                        self.insts.push(Inst { ty, op: Op::Bin(Bin::Sub, index, by) });
                        out.push(s);
                        made.insert((index, dw), V::Inst(s));
                        V::Inst(s)
                    };
                    if let Op::Gep(t, _, idx) = &mut self.insts[i as usize].op {
                        *t = arr;
                        idx[1] = moved;
                    }
                } else if let Op::Gep(t, p, _) = &mut self.insts[i as usize].op
                    && *p == V::Global(n as u32)
                {
                    *t = arr;
                }
                out.push(i);
            }
            self.blocks[b].body = out;
        }
        // Any other access of a block with nothing to move still names the old type.
        for b in 0..self.blocks.len() {
            for k in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[k] as usize;
                if let Op::Gep(t, p, _) = &mut self.insts[i].op
                    && *p == V::Global(n as u32)
                {
                    *t = arr;
                }
            }
        }
        self.nonfinite_cache = None;
    }
}

// ---- the note, the counts, and the translator's hook ----

/// One program the pass looked at, for the host's note ([`set_note`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LdsTrimNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub threads: [u32; 3],
    /// The wave width the model counted with.
    pub wave: u32,
    pub ray_query: bool,
    /// The dwords declared.
    pub declared: u32,
    /// The AMD model (else NVIDIA's).
    pub amd: bool,
    pub outcome: Result<Trim, Kept>,
}

/// The counts since the process started (fresh translations only: a translation served from
/// the disk cache does not run the pass).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LdsTrimCounts {
    /// Compute programs with group memory the pass analysed.
    pub examined: u64,
    pub trimmed: u64,
    /// Dwords of group memory taken off, over the trimmed programs.
    pub dwords_saved: u64,
    /// Kept whole, by [`Kept::ALL`]'s order.
    pub kept: [u64; KEPT_REASONS],
}

static EXAMINED: AtomicU64 = AtomicU64::new(0);
static TRIMMED: AtomicU64 = AtomicU64::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
static KEPT: [AtomicU64; KEPT_REASONS] = [const { AtomicU64::new(0) }; KEPT_REASONS];
static NOTE: OnceLock<fn(&LdsTrimNote)> = OnceLock::new();

/// The host's note for each program the pass looked at (once; later calls are ignored).
pub fn set_note(note: fn(&LdsTrimNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> LdsTrimCounts {
    LdsTrimCounts {
        examined: EXAMINED.load(Relaxed),
        trimmed: TRIMMED.load(Relaxed),
        dwords_saved: SAVED.load(Relaxed),
        kept: std::array::from_fn(|i| KEPT[i].load(Relaxed)),
    }
}

#[cfg(test)]
thread_local! {
    /// A test's host maker for the model (else the translator's `set_host_amd`).
    static TEST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The notes this thread's passes made while a test collects them.
    static TEST_NOTES: std::cell::RefCell<Option<Vec<LdsTrimNote>>> = const { std::cell::RefCell::new(None) };
}

fn host_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return amd;
    }
    crate::emit::lower::host_is_amd()
}

fn tell(note: LdsTrimNote) {
    match &note.outcome {
        Ok(t) => {
            EXAMINED.fetch_add(1, Relaxed);
            TRIMMED.fetch_add(1, Relaxed);
            SAVED.fetch_add(u64::from(t.before - t.after), Relaxed);
        }
        Err(kept) => {
            if !matches!(kept, Kept::NotCompute | Kept::NoArray | Kept::TunedFloor) {
                EXAMINED.fetch_add(1, Relaxed);
            }
            let at = Kept::ALL.iter().position(|k| k == kept).expect("every reason is listed");
            KEPT[at].fetch_add(1, Relaxed);
        }
    }
    #[cfg(test)]
    TEST_NOTES.with(|n| {
        if let Some(all) = n.borrow_mut().as_mut() {
            all.push(note.clone());
        }
    });
    if let Some(f) = NOTE.get() {
        f(&note);
    }
}

impl crate::emit::shader::Shader {
    /// The learning plan's C2, after the clean-up: the group memory laid out again where more
    /// groups then fit a unit. `None`: the part is off for this translation.
    pub(in crate::emit) fn trim_lds(&mut self) -> Option<Result<Trim, Kept>> {
        if !crate::emit::new_work_on(crate::emit::NEW_WORK_LDS_TRIM) {
            return None;
        }
        let amd = host_amd();
        let ray_query = self.flags & crate::emit::shader::flags::RAYTRACING_TIER_1_1 != 0;
        let model_wave = self.wave_size.unwrap_or(match crate::emit::host_max_wave() {
            0 => 32,
            w => w,
        });
        let threads = self.host_threads().filter(|_| !self.pixel && self.mesh.is_none());
        let declared = self.lds_dwords;
        let made = match threads {
            // (a tuned group-memory floor is the declaration its program asked for: trimmed, the
            // floor would never run while B1 records it; review waves 0-2 [b1])
            Some(_) if crate::emit::tune::floor_in_scope() => Err(Kept::TunedFloor),
            Some(threads) => {
                let g = Group { threads, wave: self.wave_size, model_wave, ray_query };
                let made = self.m.trim_lds(&g, if amd { &RDNA } else { &NV });
                if let Ok(t) = &made {
                    self.lds_dwords = t.after;
                }
                made
            }
            None => Err(Kept::NotCompute),
        };
        tell(LdsTrimNote {
            program: crate::emit::by_hash::current_hash(),
            threads: threads.unwrap_or_default(),
            wave: model_wave,
            ray_query,
            declared,
            amd,
            outcome: made.clone(),
        });
        Some(made)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Term, pred};
    use super::*;
    use crate::emit::{NEW_WORK_LDS_TRIM, NEW_WORK_TUNE, with_new_work};

    /// A module's `dx.op` call `name` (operation `code`, `args` after it) of `ret`.
    fn dx(m: &mut Module, block: usize, name: &str, attr: Attr, ret: Ty, code: u32, args: &[V]) -> V {
        let i32t = m.int(32);
        let mut params = vec![i32t];
        params.extend(args.iter().map(|&a| m.type_of(a)));
        let ty = m.func_ty(ret, params);
        let f = m.function(&format!("dx.op.{name}"), ty, Some(attr), false);
        let op = m.i32(code);
        let mut all = vec![op];
        all.extend_from_slice(args);
        m.call(block, f, all)
    }

    /// A module with `declared` dwords of group memory, its entry block and the global.
    fn module(declared: u32) -> (Module, usize, V) {
        let mut m = Module::default();
        let i32t = m.int(32);
        let arr = m.array(declared, i32t);
        let lds = m.global("lds", arr, 3);
        let entry = m.new_block();
        (m, entry, lds)
    }

    fn tid(m: &mut Module, b: usize) -> V {
        let i32t = m.int(32);
        let zero = m.i32(0);
        dx(m, b, "threadIdInGroup.i32", Attr::ReadNone, i32t, 95, &[zero])
    }

    fn buffer_read(m: &mut Module, b: usize) -> V {
        let i32t = m.int(32);
        let zero = m.i32(0);
        dx(m, b, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[zero])
    }

    /// A store of 1 and a load at `index`.
    fn touch(m: &mut Module, b: usize, lds: V, index: V) {
        let one = m.i32(1);
        let p = m.element(b, lds, index);
        m.store(b, p, one);
        let p = m.element(b, lds, index);
        m.load(b, p);
    }

    fn group(threads: u32, ray_query: bool) -> Group {
        Group { threads: [threads, 1, 1], wave: Some(32), model_wave: 32, ray_query }
    }

    fn text(m: &Module) -> String {
        let globals: Vec<(Ty, Ty)> = m.globals.iter().map(|g| (g.ty, g.ptr)).collect();
        format!("{:?} {:?} {:?} {} {}", m.insts, m.blocks, globals, m.consts.len(), m.types.len())
    }

    /// The constant or the `sub` an access's index now is.
    fn gep_indices(m: &Module) -> Vec<V> {
        let mut out = Vec::new();
        for b in &m.blocks {
            for &i in &b.body {
                if let Op::Gep(_, V::Global(_), idx) = &m.insts[i as usize].op {
                    out.push(idx[1]);
                }
            }
        }
        out
    }

    fn subs(m: &Module) -> usize {
        m.blocks.iter().flat_map(|b| &b.body).filter(|&&i| matches!(m.insts[i as usize].op, Op::Bin(Bin::Sub, ..))).count()
    }

    fn declared(m: &Module) -> u32 {
        let TypeDef::Array(n, _) = m.types[m.globals[0].ty.0 as usize] else { panic!("an array") };
        n
    }

    /// T1: the hand trim's case: 640 dwords, one constant 512 only, one 32-lane wave with ray
    /// queries: rebased to one dword, 7 -> 12 waves.
    #[test]
    fn a_constant_window_is_rebased() {
        let (mut m, b, lds) = module(640);
        let at = m.i32(512);
        touch(&mut m, b, lds, at);
        m.terminate(b, Term::Ret);
        let t = m.trim_lds(&group(32, true), &RDNA).expect("trimmed");
        assert_eq!((t.before, t.after, t.waves_before, t.waves_after), (640, 1, 7, 12));
        assert!(t.rebased);
        assert_eq!(t.segments, [Segment { lo: 512, hi: 512, to: 0 }]);
        assert_eq!(declared(&m), 1);
        let zero = m.i32(0);
        assert_eq!(gep_indices(&m), [zero, zero]);
        assert_eq!(subs(&m), 0, "a constant is made anew");
    }

    /// T2: `tid * 4 + 2` of 64 threads in 2048 dwords: the top alone, no `sub`; and the same
    /// with an i64 index, whose `sub` (where one is needed) is an i64 one.
    #[test]
    fn a_thread_id_bound_trims_the_top_only() {
        let (mut m, b, lds) = module(2048);
        let t = tid(&mut m, b);
        let (four, two) = (m.i32(4), m.i32(2));
        let x = m.bin(b, Bin::Mul, t, four);
        let index = m.bin(b, Bin::Add, x, two);
        touch(&mut m, b, lds, index);
        m.terminate(b, Term::Ret);
        let g = Group { threads: [64, 1, 1], wave: Some(32), model_wave: 32, ray_query: false };
        let trim = m.trim_lds(&g, &RDNA).expect("trimmed");
        assert_eq!(trim.segments, [Segment { lo: 2, hi: 254, to: 2 }]);
        assert_eq!((trim.after, trim.rebased), (255, false));
        assert!(trim.waves_after > trim.waves_before);
        assert_eq!(subs(&m), 0);
        assert_eq!(gep_indices(&m), [index, index]);

        // An i64 index near the top past a dead window (the top alone gains nothing): rebased,
        // the `sub` and its constant i64.
        let (mut m, b, lds) = module(8192);
        let i64t = m.int(64);
        let t = tid(&mut m, b);
        let wide = m.cast(b, Cast::ZExt, t, i64t);
        let base = m.int_const(i64t, 8000);
        let index = m.bin(b, Bin::Add, wide, base);
        touch(&mut m, b, lds, index);
        m.terminate(b, Term::Ret);
        let trim = m.trim_lds(&g, &RDNA).expect("trimmed");
        assert!(trim.rebased && trim.after == 64, "{trim:?}");
        let [V::Inst(s), again] = gep_indices(&m)[..] else { panic!("a sub") };
        assert_eq!(again, V::Inst(s), "one sub for the block");
        let Op::Bin(Bin::Sub, from, by) = m.insts[s as usize].op else { panic!("a sub") };
        assert_eq!(from, index);
        assert_eq!(m.type_of(V::Inst(s)), i64t);
        assert_eq!(m.int_k(by), Some((64, 8000)));
    }

    /// T3: `urem(load, 32)` is bounded though its numerator is not.
    #[test]
    fn a_urem_of_an_unknown_is_bounded() {
        let (mut m, b, lds) = module(640);
        let read = buffer_read(&mut m, b);
        let k = m.i32(32);
        let index = m.bin(b, Bin::URem, read, k);
        touch(&mut m, b, lds, index);
        m.terminate(b, Term::Ret);
        let t = m.trim_lds(&group(32, true), &RDNA).expect("trimmed");
        assert_eq!(t.segments, [Segment { lo: 0, hi: 31, to: 0 }]);
        assert_eq!(t.after, 32);
    }

    /// T4: an index from a buffer read keeps the array whole, and the module as it was.
    #[test]
    fn an_unbounded_index_keeps_the_whole_array() {
        let (mut m, b, lds) = module(640);
        let read = buffer_read(&mut m, b);
        touch(&mut m, b, lds, read);
        m.terminate(b, Term::Ret);
        let before = (text(&m), m.write());
        assert_eq!(m.trim_lds(&group(32, true), &RDNA), Err(Kept::Unbounded));
        assert_eq!((text(&m), m.write()), before);
    }

    /// T5: a constant past the declared size.
    #[test]
    fn an_index_past_the_declared_size_keeps_the_array() {
        let (mut m, b, lds) = module(640);
        let (ok, past) = (m.i32(3), m.i32(700));
        touch(&mut m, b, lds, ok);
        touch(&mut m, b, lds, past);
        m.terminate(b, Term::Ret);
        let before = text(&m);
        assert_eq!(m.trim_lds(&group(32, true), &RDNA), Err(Kept::PastDeclared));
        assert_eq!(text(&m), before);
    }

    /// T6: an element pointer through a select, stored as a value, or bitcast; the array as a
    /// call's operand.
    #[test]
    fn escaping_pointers_keep_the_array() {
        for case in 0..4 {
            let (mut m, b, lds) = module(640);
            let (zero, one) = (m.i32(0), m.i32(1));
            let p = m.element(b, lds, zero);
            let q = m.element(b, lds, one);
            match case {
                0 => {
                    let c = m.cmp(b, pred::EQ, zero, one);
                    let r = m.select(b, c, p, q);
                    m.load(b, r);
                }
                1 => {
                    let slot = m.element(b, lds, one);
                    m.store(b, slot, p);
                }
                2 => {
                    let f32t = m.float();
                    let fp = m.ptr_in(f32t, 3);
                    let c = m.cast(b, Cast::Bitcast, p, fp);
                    m.load(b, c);
                }
                _ => {
                    let void = m.void();
                    dx(&mut m, b, "odd", Attr::NoUnwind, void, 999, &[lds]);
                }
            }
            m.terminate(b, Term::Ret);
            let before = text(&m);
            assert_eq!(m.trim_lds(&group(32, true), &RDNA), Err(Kept::Escapes), "case {case}");
            assert_eq!(text(&m), before, "case {case}");
        }
    }

    /// T7: a loop's counter is not bounded (the v1 limit).
    #[test]
    fn a_loop_index_is_unbounded() {
        let (mut m, entry, lds) = module(640);
        let i32t = m.int(32);
        let body = m.new_block();
        let end = m.new_block();
        m.terminate(entry, Term::Br(body));
        let i = m.phi(body, i32t);
        let (zero, one, ten) = (m.i32(0), m.i32(1), m.i32(10));
        touch(&mut m, body, lds, i);
        let next = m.bin(body, Bin::Add, i, one);
        m.set_phi(i, vec![(zero, entry), (next, body)]);
        let more = m.cmp(body, pred::IULT, next, ten);
        m.terminate(body, Term::CondBr(more, body, end));
        m.terminate(end, Term::Ret);
        assert_eq!(m.trim_lds(&group(32, true), &RDNA), Err(Kept::Unbounded));
    }

    /// T8 and T9: the program's dwords 0..31 by thread, and the translator's slots at 640 and
    /// 641 after a dead gap: both packed, the slots' constants made anew, every variable
    /// segment's index kept mod 64.
    #[test]
    fn slots_after_a_gap_are_packed_and_the_banks_kept() {
        let (mut m, b, lds) = module(642);
        let t = tid(&mut m, b);
        touch(&mut m, b, lds, t);
        let (s0, s1) = (m.i32(640), m.i32(641));
        touch(&mut m, b, lds, s0);
        touch(&mut m, b, lds, s1);
        // A second variable run, by thread, high in the array.
        let k = m.i32(300);
        let high = m.bin(b, Bin::Add, t, k);
        touch(&mut m, b, lds, high);
        m.terminate(b, Term::Ret);
        let g = Group { threads: [32, 1, 1], wave: Some(32), model_wave: 32, ray_query: true };
        let trim = m.trim_lds(&g, &RDNA).expect("trimmed");
        assert!(trim.after <= 64 + 32 + 2, "{trim:?}");
        for s in &trim.segments {
            let constant = s.lo >= 640;
            if !constant {
                assert_eq!(s.to % 64, s.lo % 64, "{s:?}");
            }
            assert!(s.to <= s.lo);
        }
        // One-to-one: the new ranges do not overlap.
        let mut spans: Vec<(u32, u32)> = trim.segments.iter().map(|s| (s.to, s.to + s.hi - s.lo)).collect();
        spans.sort_unstable();
        assert!(spans.windows(2).all(|w| w[0].1 < w[1].0), "{spans:?}");
        assert!(spans.last().unwrap().1 < trim.after);
        // The slots' constants are made anew: no index names 640 or 641 any more.
        assert!(!gep_indices(&m).contains(&s0) && !gep_indices(&m).contains(&s1));
    }

    /// T10: a program already at the cap: left as it was.
    #[test]
    fn no_gain_leaves_the_bytes() {
        let (mut m, b, lds) = module(64);
        let k = m.i32(3);
        touch(&mut m, b, lds, k);
        m.terminate(b, Term::Ret);
        let before = (text(&m), m.write());
        assert_eq!(m.trim_lds(&group(64, false), &RDNA), Err(Kept::NoGain));
        assert_eq!((text(&m), m.write()), before);
    }

    /// The occupancy model gives the hand trims' figures (lds-trim.md): 4,608 bytes -> 7 waves,
    /// 2,560 -> 12; a wider wave halves the waves a group.
    #[test]
    fn the_model_gives_the_measured_figures() {
        let g = group(32, true);
        assert_eq!(lds_waves(&RDNA, 640, &g), 7);
        assert_eq!(lds_groups(&RDNA, 640, &g), 28);
        assert_eq!(lds_waves(&RDNA, 128, &g), 12);
        let wide = Group { model_wave: 64, ..group(64, false) };
        assert_eq!(lds_waves(&RDNA, 0, &wide), 16);
        assert_eq!(lds_waves(&RDNA, 4096, &wide), 2);
        assert_eq!(lds_waves(&RDNA, 4096, &Group { model_wave: 32, ..wide }), 4);
    }

    /// A compute program of 32 threads: each writes its thread's value into the group memory at
    /// `512 + tid` (a dead console window below it), a barrier, reads its neighbour's and
    /// writes it to a buffer. 640 dwords declared.
    fn shader_program() -> crate::emit::shader::Shader {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        s.wave_size = Some(32);
        s.lds_dwords = 640;
        let b = s.entry;
        let h = s.root_uav_handle(1);
        let (i32t, void) = (s.t.i32, s.t.void);
        let zero = s.m.i32(0);
        let t = s.op(b, "threadIdInGroup.i32", Attr::ReadNone, i32t, 95, &[zero]);
        let lds = s.lds();
        let base = s.m.i32(512);
        let at = s.m.bin(b, Bin::Add, t, base);
        let p = s.m.element(b, lds, at);
        s.m.store(b, p, t);
        let mode = s.m.i32(9);
        s.op(b, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
        let (one, mask31) = (s.m.i32(1), s.m.i32(31));
        let next = s.m.bin(b, Bin::Add, t, one);
        let wrapped = s.m.bin(b, Bin::And, next, mask31);
        let other = s.m.bin(b, Bin::Add, wrapped, base);
        let q = s.m.element(b, lds, other);
        let v = s.m.load(b, q);
        let four = s.m.i32(4);
        let off = s.m.bin(b, Bin::Mul, t, four);
        let undef = s.m.undef(i32t);
        let write = s.m.i8(1);
        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[h, off, undef, v, undef, undef, undef, write, four]);
        s.m.terminate(b, Term::Ret);
        s
    }

    fn finish_with(bits: u8, amd: bool) -> (Vec<u8>, Vec<LdsTrimNote>) {
        let was = TEST_AMD.replace(Some(amd));
        TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
        let bytes = with_new_work(bits, || shader_program().finish());
        let notes = TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap_or_default();
        TEST_AMD.set(was);
        (bytes, notes)
    }

    /// T11: off, the pass is not there: the same bytes with no part and with another part on,
    /// on either maker, and no note. On, the program changes and is told.
    #[test]
    fn off_is_byte_identical_and_on_trims() {
        for amd in [false, true] {
            let (off, notes) = finish_with(0, amd);
            assert!(notes.is_empty());
            assert_eq!(finish_with(NEW_WORK_TUNE, amd).0, off, "another part does not run the pass");
            let (on, notes) = finish_with(NEW_WORK_LDS_TRIM, amd);
            let [note] = &notes[..] else { panic!("one note: {notes:?}") };
            assert_eq!((note.declared, note.amd, note.wave, note.ray_query), (640, amd, 32, false));
            if amd {
                let t = note.outcome.as_ref().expect("trimmed on the AMD model");
                assert_eq!((t.before, t.after, t.waves_before, t.waves_after, t.rebased), (640, 32, 12, 16, true));
                assert_ne!(on, off);
            } else {
                // NVIDIA's model: 640 dwords + 1 KB a block already fit its warps.
                assert!(note.outcome.is_err() || on != off);
            }
        }
    }

    /// T6v: a trimmed program passes the DXIL validator (where `dxil.dll` is found).
    #[test]
    fn a_trimmed_program_passes_the_validator() {
        let (on, notes) = finish_with(NEW_WORK_LDS_TRIM, true);
        assert!(notes[0].outcome.is_ok());
        let (off, _) = finish_with(0, true);
        let default = crate::emit::validator::Validator::default_path();
        match crate::emit::validator::Validator::load(default.as_deref()) {
            Ok(mut v) => {
                for bytes in [off, on] {
                    let mut copy = bytes.clone();
                    v.validate(&mut copy).expect("DXIL validation failed");
                }
            }
            Err(err) => assert!(!(cfg!(windows) && default.is_some()), "dxil.dll at {default:?} did not load: {err}"),
        }
    }

    /// The pass's own file keys C2 alone: it is a new-work source, in C2's digest, and in no
    /// other part's.
    #[test]
    fn this_file_keys_c2_alone() {
        let me = include_str!("lds_trim.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let parts = crate::NewWorkPart::ALL.map(|p| *crate::new_work_code(p));
        assert!(parts[0] != parts[1] && parts[0] != parts[2]);
    }

    /// The census (plan §6.1, Gate 0): every compute program of the player's corpus
    /// (`CMAC_CORPUS_DXBC_DIR`, never shipped) translated on the AMD model with C2 on, a line
    /// each and the totals by reason. Run alone: it sets the process's host.
    #[test]
    #[ignore = "run alone, with CMAC_CORPUS_DXBC_DIR and --ignored"]
    fn census() {
        let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else { return };
        // The five the AMD build trims by hand (dxc replacements the pass never sees in play).
        const HAND: [u64; 5] = [0x002e_93a6_cc2a_a355, 0x07c9_3bfb_77fe_cebb, 0x0e64_f14f_ae06_0d04, 0x96cc_b14e_f981_fd85, 0xdbdb_f362_9872_7135];
        crate::emit::set_host_amd(true);
        let mut files: Vec<_> = std::fs::read_dir(&dir).expect("the corpus").filter_map(Result::ok).map(|e| e.path()).collect();
        files.retain(|p| p.extension().is_some_and(|e| e == "dxbc"));
        files.sort();
        let mut totals: FxHashMap<&str, u64> = FxHashMap::default();
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
            let _ = with_new_work(NEW_WORK_LDS_TRIM, || crate::emit::translate(&bytes));
            for n in TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap_or_default() {
                let (segs, after, waves, kept) = match &n.outcome {
                    Ok(t) => {
                        let segs: Vec<String> = t.segments.iter().map(|s| format!("{}-{}>{}", s.lo, s.hi, s.to)).collect();
                        (segs.join(","), t.after, format!("{}->{}", t.waves_before, t.waves_after), "trimmed")
                    }
                    Err(k) => (String::new(), n.declared, String::new(), k.words()),
                };
                if matches!(n.outcome, Err(Kept::NotCompute | Kept::NoArray)) {
                    *totals.entry(kept).or_default() += 1;
                    continue;
                }
                let hand = if HAND.contains(&n.program) { " hand-trimmed" } else { "" };
                println!(
                    "CENSUS {:016x} threads={},{},{} wave={} rq={} declared={} segments={segs} after={after} waves={waves} kept={kept}{hand}",
                    n.program,
                    n.threads[0],
                    n.threads[1],
                    n.threads[2],
                    n.wave,
                    u8::from(n.ray_query),
                    n.declared
                );
                *totals.entry(kept).or_default() += 1;
            }
        }
        let mut totals: Vec<_> = totals.into_iter().collect();
        totals.sort();
        println!("CENSUS totals {totals:?}");
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
