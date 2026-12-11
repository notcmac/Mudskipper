//! More proofs for the clean-up of legacy products with
//! `MUD_LEGACY_MUL=data` and its ranges (`MUD_LEGACY_PROOFS`, on by
//! default; docs/render-cost-plan.md T7, step R2), and the census of why
//! each zero test left is kept.
//!
//! [`Module::finite_more`] adds to [`Module::nonfinite`] with ranges:
//! - **The program's own memory.** A value read from a register array, from
//!   group-shared memory or from a constant table of the program's is finite
//!   where everything put there is: the array's or the table's first
//!   contents (group-shared memory starts with what memory holds: data), and
//!   every value stored into it. Its span is the hull of the same; a read at
//!   a constant index of a constant table, that element's. An atomic on the
//!   memory, or a store whose address is not known to be in one global,
//!   takes that away.
//! - **Spans through loops.** Spans are found from no value up, a join taking
//!   what has reached it so far, until nothing grows; a join that still grows
//!   after [`WIDEN`] rounds goes to the infinity on the side it grows. A
//!   loop's value that stays in a range (a transmittance times values between
//!   0 and 1) gets that range, where before it was any.
//! - **Products by a factor between -1 and 1** lie between 0 and the other
//!   factor (or within its size): those bounds are floats, which no faithful
//!   rounding passes. Without this a loop's product by such a factor would
//!   grow by the spare widening every round.
//! - **A select's arm narrowed by its compare:** `select(x > k, x, y)` takes
//!   `x` only where `x > k`, less twice the smallest normal float (a card
//!   that flushes compares smaller values as 0).
//!
//! The census ([`Module::legacy_cause`]): for each zero test left, what may
//! make the other factor an infinity or no number, found by following the
//! values that may not be finite back to one that is so by itself.

use std::collections::HashMap;

use super::super::{Bin, Cast, Const, Module, Op, TypeDef, V, for_each_operand, pred};
use super::Span;

/// Rounds a join may grow before it goes to the infinities.
const WIDEN: u8 = 2;
/// Rounds the spans through loops may take; past them, the spans as before.
const ROUNDS: usize = 64;
/// How far back [`Module::legacy_cause`] follows values.
const DEPTH: u32 = 200;

/// What the program's own memory may hold ([`Module::memory`]).
pub(crate) struct Memory {
    /// Per global: the values stored into it.
    written: Vec<Vec<V>>,
    /// Per global: an atomic or a compare-exchange changes it.
    atomic: Vec<bool>,
    /// A store or atomic whose address is not known to be in one global.
    unknown: bool,
    /// Per global with first contents: their hull, and whether each is a
    /// finite number.
    first: Vec<(Span, bool)>,
}

/// `v` has a span yet (constants and globals always do).
fn ready(known: &[bool], v: V) -> bool {
    match v {
        V::Inst(j) => known.get(j as usize).copied().unwrap_or(false),
        _ => true,
    }
}

/// The predicate with its operands swapped (`k > x` is `x < k`).
fn mirrored(p: u8) -> u8 {
    match p {
        pred::OGT => pred::OLT,
        pred::OLT => pred::OGT,
        pred::OGE => pred::OLE,
        pred::OLE => pred::OGE,
        pred::UGT => pred::ULT,
        pred::ULT => pred::UGT,
        pred::UGE => pred::ULE,
        pred::ULE => pred::UGE,
        p => p,
    }
}

impl Module {
    /// What the program stores into its own memory, by global.
    pub(crate) fn memory(&self) -> Memory {
        let n = self.globals.len();
        let mut mem = Memory {
            written: vec![Vec::new(); n],
            atomic: vec![false; n],
            unknown: false,
            first: Vec::with_capacity(n),
        };
        for g in &self.globals {
            let first = match g.init {
                Some(c) => {
                    let mut leaves = Vec::new();
                    self.leaves(c, &mut leaves);
                    self.hull_of(&leaves)
                }
                None => (Span::ANY, false),
            };
            mem.first.push(first);
        }
        for inst in &self.insts {
            match inst.op {
                Op::Store(p, v) => match self.root_global(p) {
                    Some(g) => mem.written[g].push(v),
                    None => mem.unknown = true,
                },
                Op::AtomicRmw(_, p, _) | Op::CmpXchg(p, _, _) => match self.root_global(p) {
                    Some(g) => mem.atomic[g] = true,
                    None => mem.unknown = true,
                },
                _ => {}
            }
        }
        mem
    }

    /// The global `p` points into (through element addresses and casts).
    fn root_global(&self, mut p: V) -> Option<usize> {
        loop {
            match p {
                V::Global(g) => return Some(g as usize),
                V::Inst(i) => match &self.insts[i as usize].op {
                    Op::Gep(_, base, _) => p = *base,
                    Op::Cast(Cast::Bitcast, x) => p = *x,
                    _ => return None,
                },
                _ => return None,
            }
        }
    }

    /// The constants an aggregate constant is made of, leaves only.
    fn leaves(&self, c: u32, out: &mut Vec<u32>) {
        match &self.consts[c as usize].1 {
            Const::Aggregate(ids) => ids.iter().for_each(|&id| self.leaves(id, out)),
            _ => out.push(c),
        }
    }

    /// The hull of constant leaves (floats, or the bits of 32-bit integers
    /// read as floats; no number passed over), and whether each is a finite
    /// number (other integers are; an undefined value is not).
    fn hull_of(&self, leaves: &[u32]) -> (Span, bool) {
        let (mut s, mut finite) = (None::<Span>, true);
        for &c in leaves {
            let (ty, k) = &self.consts[c as usize];
            let x = match (k, &self.types[ty.0 as usize]) {
                (Const::Float(bits), TypeDef::Float) => f32::from_bits(*bits),
                (Const::Int(x), TypeDef::Int(32)) => f32::from_bits(*x as u32),
                (Const::Int(_), _) => {
                    s = Some(Span::ANY);
                    continue;
                }
                _ => {
                    finite = false;
                    s = Some(Span::ANY);
                    continue;
                }
            };
            finite &= x.is_finite();
            if x.is_nan() {
                continue;
            }
            let o = Span::at(x);
            s = Some(s.map_or(o, |s| s.hull(o)));
        }
        (s.unwrap_or(Span::ANY), finite)
    }

    /// Instruction `i` is a float or a 32-bit register.
    fn is_word(&self, i: usize) -> bool {
        matches!(self.types[self.insts[i].ty.0 as usize], TypeDef::Float | TypeDef::Int(32))
    }

    /// The memory a load at `p` reads, where it is followed: the global, and
    /// whether the program writes it (a register array, group-shared memory).
    fn followed(&self, p: V, mem: &Memory) -> Option<(usize, bool)> {
        let g = self.root_global(p)?;
        // (A load the clean-up left out of every block may name a constant table it dropped
        // afterwards, `drop_unused_tables`, by its old number: not followed. Only the census,
        // which looks at every instruction after the clean-up, came here with one, and
        // panicked: `MUD_SHADER_CENSUS` with `MUD_LEGACY_MUL=data`, 2026-12-09.)
        let gl = self.globals.get(g)?;
        let written = gl.writable || gl.space == 3;
        if mem.atomic[g] || written && mem.unknown || gl.init.is_none() && gl.space != 3 {
            return None;
        }
        Some((g, written))
    }

    /// A read at a constant index of the constant table `c` (an array): the
    /// element's hull and whether it is finite ([`Module::hull_of`]).
    fn table_element(&self, p: V, c: u32) -> Option<(Span, bool)> {
        let V::Inst(i) = p else { return None };
        let Op::Gep(_, V::Global(_), idx) = &self.insts[i as usize].op else { return None };
        let [first, k] = idx.as_slice() else { return None };
        if self.int_k(*first)?.1 != 0 {
            return None;
        }
        let k = usize::try_from(self.int_k(*k)?.1).ok()?;
        let Const::Aggregate(ids) = &self.consts[c as usize].1 else { return None };
        let mut leaves = Vec::new();
        self.leaves(*ids.get(k)?, &mut leaves);
        Some(self.hull_of(&leaves))
    }

    /// With [`Module::finite_more`]: load `i` reads only finite values, its
    /// memory's first contents and every value stored there being finite
    /// (`nf`: [`Module::nonfinite`] so far).
    pub(crate) fn load_finite(&self, i: usize, nf: &[bool], mem: &Memory) -> bool {
        let Op::Load(p) = self.insts[i].op else { return false };
        if !self.is_word(i) {
            return false;
        }
        let Some((g, written)) = self.followed(p, mem) else { return false };
        let first = match self.globals[g].init {
            Some(c) if !written => self.table_element(p, c).map_or(mem.first[g].1, |e| e.1),
            Some(_) => mem.first[g].1,
            // Group-shared memory as it was: data.
            None => true,
        };
        first && (!written || mem.written[g].iter().all(|&v| self.finite_data(v, nf)))
    }

    /// With [`Module::finite_more`]: load `i`'s span, the hull of its
    /// memory's first contents and of the values stored there that `known`
    /// says have spans in `spans`.
    pub(super) fn load_span(&self, i: usize, spans: &[Span], mem: &Memory, known: impl Fn(V) -> bool) -> Span {
        let Op::Load(p) = self.insts[i].op else { return Span::ANY };
        if !self.is_word(i) {
            return Span::ANY;
        }
        let Some((g, written)) = self.followed(p, mem) else { return Span::ANY };
        // Group-shared memory as it was: any number.
        let Some(c) = self.globals[g].init else { return Span::ANY };
        let mut s = match self.table_element(p, c) {
            Some((e, _)) if !written => e,
            _ => mem.first[g].0,
        };
        if written {
            for &v in &mem.written[g] {
                if known(v) {
                    s = s.hull(self.span_in(v, spans));
                }
            }
        }
        s
    }

    /// [`Module::spans`] with [`Module::finite_more`] (see the module's
    /// notes); `None` where they do not settle within [`ROUNDS`].
    pub(super) fn spans_more(&self, nan: &[bool], mem: &Memory) -> Option<Vec<Span>> {
        let n = self.insts.len();
        let mut spans = vec![Span::ANY; n];
        let mut known = vec![false; n];
        let mut grew = vec![0u8; n];
        for _ in 0..ROUNDS {
            let mut changed = false;
            for i in 0..n {
                let s = match &self.insts[i].op {
                    Op::Phi(incoming) if incoming.is_empty() => Some(Span::ANY),
                    Op::Phi(incoming) => incoming
                        .iter()
                        .filter(|x| ready(&known, x.0))
                        .map(|x| self.span_in(x.0, &spans))
                        .reduce(Span::hull),
                    Op::Load(_) => Some(self.load_span(i, &spans, mem, |v| ready(&known, v))),
                    op => {
                        let mut all = true;
                        for_each_operand(op, |v| all &= ready(&known, v));
                        all.then(|| self.span_of(i, &spans, nan, Some(mem)))
                    }
                };
                let Some(mut s) = s else { continue };
                if known[i] {
                    let old = spans[i];
                    s = old.hull(s);
                    if s == old {
                        continue;
                    }
                    if matches!(self.insts[i].op, Op::Phi(_) | Op::Load(_)) {
                        grew[i] = grew[i].saturating_add(1);
                        if grew[i] > WIDEN {
                            s = Span {
                                lo: if s.lo < old.lo { f32::NEG_INFINITY } else { s.lo },
                                hi: if s.hi > old.hi { f32::INFINITY } else { s.hi },
                            };
                        }
                    }
                }
                spans[i] = s;
                known[i] = true;
                changed = true;
            }
            if !changed {
                return Some(spans);
            }
        }
        None
    }

    /// With [`Module::finite_more`]: a select's span, each arm narrowed by the
    /// compare that picks it where the arm is the value compared with a
    /// constant.
    pub(super) fn narrowed(&self, c: V, a: V, b: V, spans: &[Span]) -> Span {
        let (sa, sb) = (self.span_in(a, spans), self.span_in(b, spans));
        let Some((x, taken, not)) = self.compared(c) else { return sa.hull(sb) };
        let pa = if self.strip(a) == x { sa.intersect(taken) } else { Some(sa) };
        let pb = if self.strip(b) == x { sb.intersect(not) } else { Some(sb) };
        match (pa, pb) {
            (Some(p), Some(q)) => p.hull(q),
            // An arm whose span and region do not meet is taken only where its
            // value is no number.
            (Some(p), None) | (None, Some(p)) => p,
            (None, None) => sa.hull(sb),
        }
    }

    /// `c` compares a float with a finite constant: the value (through
    /// casts), and where it lies where `c` holds and where it does not (no
    /// number aside).
    fn compared(&self, c: V) -> Option<(V, Span, Span)> {
        let V::Inst(ci) = c else { return None };
        let Op::Cmp(p, l, r) = self.insts[ci as usize].op else { return None };
        if p > pred::TRUE {
            return None;
        }
        let (x, k, p) = match (self.float_k(l), self.float_k(r)) {
            (None, Some(k)) => (l, k, p),
            (Some(k), None) => (r, k, mirrored(p)),
            _ => return None,
        };
        if !k.is_finite() {
            return None;
        }
        // A card that flushes compares values below the smallest normal float
        // (the constant among them) as 0.
        let d = 2.0 * f32::MIN_POSITIVE;
        let up = Span::new(k - d, f32::INFINITY);
        let down = Span::new(f32::NEG_INFINITY, k + d);
        let at = Span::new(k - d, k + d);
        let (taken, not) = match p {
            pred::OGT | pred::OGE | pred::UGT | pred::UGE => (up, down),
            pred::OLT | pred::OLE | pred::ULT | pred::ULE => (down, up),
            pred::OEQ | pred::UEQ => (at, Span::ANY),
            pred::ONE | pred::UNE => (Span::ANY, at),
            _ => return None,
        };
        Some((self.strip(x), taken, not))
    }
}

/// Why a zero test is kept ([`Module::legacy_cause`]): what may make the
/// other factor an infinity or no number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// A quotient by what may be 0.
    Quotient,
    /// A square root, reciprocal square root or logarithm of what may be 0
    /// or below.
    Root,
    /// `exp2` of what may be large.
    Exp,
    /// The program's own memory (register arrays, group-shared memory,
    /// atomics).
    Memory,
    /// Another call that makes a float.
    Call,
    /// Anything else (a join without a way in, other float arithmetic).
    Other,
    /// The other factor is finite: the form, or a test the clean-up did not
    /// see.
    Form,
}

impl Cause {
    /// Its kind in the census (`census::KINDS`).
    pub(crate) fn kind(self) -> &'static str {
        match self {
            Cause::Quotient => "legacy_quotient",
            Cause::Root => "legacy_root",
            Cause::Exp => "legacy_exp",
            Cause::Memory => "legacy_memory",
            Cause::Call => "legacy_call",
            Cause::Other => "legacy_other",
            Cause::Form => "legacy_form",
        }
    }
}

/// What [`Module::legacy_cause`] finds once for a module.
pub(crate) struct Causes {
    nf: Vec<bool>,
    mem: Option<Memory>,
    /// Per instruction followed: its cause (`None` while it is followed).
    origin: HashMap<u32, Option<Cause>>,
}

impl Module {
    /// What [`Module::legacy_cause`] needs, found once.
    pub(crate) fn causes(&self) -> Causes {
        Causes {
            nf: if self.finite_reads { self.nonfinite() } else { Vec::new() },
            mem: (self.finite_reads && self.finite_more).then(|| self.memory()),
            origin: HashMap::new(),
        }
    }

    /// Why the legacy product's select `i` keeps a zero test: what may make
    /// the factor not tested (of the first tested) an infinity or no number.
    pub(crate) fn legacy_cause(&self, i: u32, c: &mut Causes) -> Cause {
        let Op::Select(cond, _, V::Inst(mi)) = self.insts[i as usize].op else { return Cause::Form };
        let Op::Bin(Bin::Mul, a, b) = self.insts[mi as usize].op else { return Cause::Form };
        let other = if self.tests_zero(cond, a) {
            b
        } else if self.tests_zero(cond, b) {
            a
        } else {
            return Cause::Form;
        };
        if !self.finite_reads || self.finite_data(other, &c.nf) {
            return Cause::Form;
        }
        self.origin(other, c, DEPTH).unwrap_or(Cause::Other)
    }

    /// `cond` is (or has, of two joined) the test `x == 0`.
    fn tests_zero(&self, cond: V, x: V) -> bool {
        let V::Inst(ci) = cond else { return false };
        match self.insts[ci as usize].op {
            Op::Cmp(p, y, k) => p == pred::OEQ && y == x && self.float_k(k) == Some(0.0),
            Op::Bin(Bin::Or, p, q) => self.tests_zero(p, x) || self.tests_zero(q, x),
            _ => false,
        }
    }

    /// What makes `v` possibly not finite: the cause of the first value it is
    /// made of (or read, for memory followed) that may not be finite, else its
    /// own; `None` where following it came round to a value being followed.
    fn origin(&self, v: V, c: &mut Causes, depth: u32) -> Option<Cause> {
        let V::Inst(i) = v else { return Some(Cause::Other) };
        if let Some(&o) = c.origin.get(&i) {
            return o;
        }
        c.origin.insert(i, None);
        let mut next = Vec::new();
        match &self.insts[i as usize].op {
            Op::Load(p) => {
                if let Some(mem) = &c.mem
                    && let Some((g, true)) = self.followed(*p, mem)
                {
                    next.extend(mem.written[g].iter().copied());
                }
            }
            Op::Cmp(..) | Op::Gep(..) => {}
            op => for_each_operand(op, |x| next.push(x)),
        }
        let mut found = None;
        if depth > 0 {
            for x in next {
                let word = matches!(x, V::Inst(j) if self.is_word(j as usize));
                if !word || self.finite_data(x, &c.nf) {
                    continue;
                }
                if let Some(o) = self.origin(x, c, depth - 1) {
                    found = Some(o);
                    break;
                }
            }
        }
        let o = found.unwrap_or_else(|| self.own_cause(i as usize));
        c.origin.insert(i, Some(o));
        Some(o)
    }

    /// Why instruction `i` may not be finite by itself.
    fn own_cause(&self, i: usize) -> Cause {
        let float = matches!(self.types[self.insts[i].ty.0 as usize], TypeDef::Float);
        match &self.insts[i].op {
            Op::Bin(Bin::SDiv | Bin::UDiv, ..) if float => Cause::Quotient,
            Op::Load(_) | Op::AtomicRmw(..) | Op::CmpXchg(..) => Cause::Memory,
            Op::Extract(V::Inst(j), _) if matches!(self.insts[*j as usize].op, Op::CmpXchg(..)) => Cause::Memory,
            Op::Call(_, args) => match args.first().and_then(|a| self.int_k(*a)).map(|k| k.1) {
                Some(23..=25) => Cause::Root,
                Some(21) => Cause::Exp,
                _ if float => Cause::Call,
                _ => Cause::Other,
            },
            _ => Cause::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Term};
    use super::*;

    /// A module whose `main` reads two inputs, `x` and `y`, in block `b`,
    /// and the `dx.op` functions the cases below call.
    struct T {
        m: Module,
        b: usize,
        x: V,
        y: V,
        unary: V,
        binary: V,
        tertiary: V,
    }

    fn t() -> T {
        let mut m = Module::default();
        let i32t = m.int(32);
        let f32t = m.float();
        let void = m.void();
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        let in_ty = m.func_ty(f32t, vec![i32t, i32t]);
        let input = m.function("dx.op.loadInput.f32", in_ty, Some(Attr::ReadNone), false);
        let u_ty = m.func_ty(f32t, vec![i32t, f32t]);
        let unary = m.function("dx.op.unary.f32", u_ty, Some(Attr::ReadNone), false);
        let b_ty = m.func_ty(f32t, vec![i32t, f32t, f32t]);
        let binary = m.function("dx.op.binary.f32", b_ty, Some(Attr::ReadNone), false);
        let t_ty = m.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
        let tertiary = m.function("dx.op.tertiary.f32", t_ty, Some(Attr::ReadNone), false);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        let load = m.i32(4);
        let (zero, one) = (m.i32(0), m.i32(1));
        let x = m.call(b, input, vec![load, zero]);
        let y = m.call(b, input, vec![load, one]);
        m.finite_reads = true;
        m.finite_ranges = true;
        T { m, b, x, y, unary, binary, tertiary }
    }

    impl T {
        fn k(&mut self, x: f32) -> V {
            self.m.f32(x.to_bits())
        }
        fn un(&mut self, b: usize, code: u32, x: V) -> V {
            let op = self.m.i32(code);
            self.m.call(b, self.unary, vec![op, x])
        }
        fn bi(&mut self, b: usize, code: u32, x: V, y: V) -> V {
            let op = self.m.i32(code);
            self.m.call(b, self.binary, vec![op, x, y])
        }
        fn mad(&mut self, b: usize, x: V, y: V, z: V) -> V {
            let op = self.m.i32(46);
            self.m.call(b, self.tertiary, vec![op, x, y, z])
        }
        /// A legacy product as the lowering makes it with `data`.
        fn legacy(&mut self, b: usize, x: V, y: V) -> V {
            let zero = self.k(0.0);
            let m = self.m.bin(b, Bin::Mul, x, y);
            let tx = self.m.cmp(b, pred::OEQ, x, zero);
            let ty = self.m.cmp(b, pred::OEQ, y, zero);
            let t = self.m.bin(b, Bin::Or, tx, ty);
            let s = self.m.select(b, t, zero, m);
            let V::Inst(i) = s else { unreachable!() };
            self.m.legacy.insert(i);
            s
        }
        /// A float array with these first contents: a register array
        /// (`writable`) or a constant table.
        fn array(&mut self, name: &str, first: &[f32], writable: bool) -> V {
            let f32t = self.m.float();
            let elems: Vec<V> = first.iter().map(|&x| self.k(x)).collect();
            let arr = self.m.array(first.len() as u32, f32t);
            let init = self.m.aggregate(arr, &elems);
            if writable { self.m.private_global(name, init) } else { self.m.constant_global(name, init) }
        }
        fn at(&mut self, b: usize, g: V, k: u32) -> V {
            let k = self.m.i32(k);
            self.m.element(b, g, k)
        }
        /// What is finite, and the spans, with the more proofs and without.
        fn both(&mut self) -> ((Vec<bool>, Vec<Span>), (Vec<bool>, Vec<Span>)) {
            self.m.finite_more = true;
            let more = self.m.nonfinite_ranged();
            self.m.finite_more = false;
            let before = self.m.nonfinite_ranged();
            self.m.finite_more = true;
            (more, before)
        }
    }

    /// What each proof finds that the ranges alone did not, what stays
    /// unproven, and why the census says tests are kept.
    #[test]
    fn memory_loops_and_compares_prove_more() {
        let mut o = t();
        let (b, x, y) = (o.b, o.x, o.y);
        let f32t = o.m.float();
        let i32t = o.m.int(32);
        let sat_x = o.un(b, 7, x);
        let sat_y = o.un(b, 7, y);
        let (zero, one, two, fifty) = (o.k(0.0), o.k(1.0), o.k(2.0), o.k(50.0));

        // A register array holding a saturation and 2: what is read is finite,
        // between 0 and 2, and exp2 of 10 times it too.
        let regs = o.array("regs", &[0.0, 0.5, 1.0, 0.0], true);
        let r1 = o.at(b, regs, 1);
        o.m.store(b, r1, sat_x);
        let r2 = o.at(b, regs, 2);
        o.m.store(b, r2, two);
        let r1b = o.at(b, regs, 1);
        let read = o.m.load(b, r1b);
        let ten = o.k(10.0);
        let e10 = o.m.bin(b, Bin::Mul, read, ten);
        let exp_read = o.un(b, 21, e10);
        // One that holds a reciprocal of an input is not finite.
        let bad_regs = o.array("bad", &[1.0, 1.0], true);
        let q = o.m.bin(b, Bin::SDiv, one, x);
        let at_bad = o.at(b, bad_regs, 0);
        o.m.store(b, at_bad, q);
        let at_bad2 = o.at(b, bad_regs, 1);
        let bad_read = o.m.load(b, at_bad2);

        // A constant table with no number in it: its finite element is
        // finite; that element, and a read at an index not known, are not.
        let words = [1.5f32.to_bits(), 0x7fc0_0000, (-2.0f32).to_bits()].map(|w| o.m.i32(w));
        let arr = o.m.array(3, i32t);
        let init = o.m.aggregate(arr, &words);
        let table = o.m.constant_global("code", init);
        let t0 = o.at(b, table, 0);
        let word0 = o.m.load(b, t0);
        let t1 = o.at(b, table, 1);
        let word1 = o.m.load(b, t1);
        let ix = o.m.cast(b, Cast::FpToUi, sat_x, i32t);
        let tx = o.m.element(b, table, ix);
        let word_x = o.m.load(b, tx);

        // Group-shared memory where only bits of a saturation are stored: what
        // is read is finite (its first contents are data), but any number.
        let lds_ty = o.m.array(4, i32t);
        let lds = o.m.global("lds", lds_ty, 3);
        let bits = o.m.cast(b, Cast::Bitcast, sat_y, i32t);
        let l0 = o.at(b, lds, 0);
        o.m.store(b, l0, bits);
        let l1 = o.at(b, lds, 1);
        let lds_word = o.m.load(b, l1);
        let lds_read = o.m.cast(b, Cast::Bitcast, lds_word, f32t);
        let lds_exp = o.un(b, 21, lds_read);

        // A loop: t = 1, then t *= saturate(y) each time round; exp2(50 t) and
        // 1 / (2 - t) after it.
        let lp = o.m.new_block();
        let ex = o.m.new_block();
        let tr = o.m.phi(lp, f32t);
        let next = o.m.bin(lp, Bin::Mul, tr, sat_y);
        let again = o.m.cmp(lp, pred::OLT, next, one);
        o.m.set_phi(tr, vec![(one, b), (next, lp)]);
        let t50 = o.m.bin(ex, Bin::Mul, tr, fifty);
        let e50 = o.un(ex, 21, t50);
        let two_less = o.m.bin(ex, Bin::Sub, two, tr);
        let inv = o.m.bin(ex, Bin::SDiv, one, two_less);
        // A loop's sum grows: exp2 of it is not finite.
        let acc = o.m.phi(lp, f32t);
        let acc_next = o.m.bin(lp, Bin::Add, acc, sat_y);
        o.m.set_phi(acc, vec![(one, b), (acc_next, lp)]);
        let e_acc = o.un(ex, 21, acc);
        // A product by a saturation in a multiply-add, round a loop.
        let mad_lp = o.m.phi(lp, f32t);
        let mad_next = o.mad(lp, mad_lp, sat_x, zero);
        o.m.set_phi(mad_lp, vec![(two, b), (mad_next, lp)]);
        let e_mad = o.un(ex, 21, mad_lp);

        // Compares: 1 / select(x > 1e-3, x, 1) is finite, as are the mirrored
        // form and the false arm's; 1 / select(x > 0, x, 1) is not (x may be
        // below the smallest normal float).
        let eps = o.k(1e-3);
        let gt = o.m.cmp(ex, pred::OGT, x, eps);
        let s = o.m.select(ex, gt, x, one);
        let qs = o.m.bin(ex, Bin::SDiv, one, s);
        let lt = o.m.cmp(ex, pred::OLT, eps, x);
        let s2 = o.m.select(ex, lt, x, one);
        let qs2 = o.m.bin(ex, Bin::SDiv, one, s2);
        let gt0 = o.m.cmp(ex, pred::OGT, x, zero);
        let s0 = o.m.select(ex, gt0, x, one);
        let qs0 = o.m.bin(ex, Bin::SDiv, one, s0);
        let lt2 = o.m.cmp(ex, pred::OLT, x, eps);
        let s3 = o.m.select(ex, lt2, one, x);
        let qs3 = o.m.bin(ex, Bin::SDiv, one, s3);

        // Legacy products of an input and values that may not be finite, and
        // one of two finite values (the census).
        let kept_q = o.legacy(ex, y, q);
        let kept_e = o.legacy(ex, y, e_acc);
        let kept_m = o.legacy(ex, y, bad_read);
        let kept_f = o.legacy(ex, y, inv);
        o.m.terminate(b, Term::Br(lp));
        o.m.terminate(lp, Term::CondBr(again, lp, ex));
        o.m.terminate(ex, Term::Ret);

        let ((nf, spans), (old, _)) = o.both();
        let fin = |v: V, nf: &[bool]| o.m.finite_data(v, nf);
        for (v, what) in [
            (read, "a register array's value"),
            (exp_read, "exp2(10 × a register array's value)"),
            (word0, "a constant table's finite element"),
            (lds_read, "group-shared memory holding saturations"),
            (e50, "exp2(50 × a transmittance)"),
            (inv, "1 / (2 - a transmittance)"),
            (e_mad, "exp2 of a multiply-add by a saturation, round a loop"),
            (qs, "1 / select(x > 1e-3, x, 1)"),
            (qs2, "1 / select(1e-3 < x, x, 1)"),
            (qs3, "1 / select(x < 1e-3, 1, x)"),
        ] {
            assert!(fin(v, &nf), "{what} should be finite");
            assert!(!fin(v, &old), "{what} was not before");
        }
        for (v, what) in [
            (bad_read, "a register array holding 1 / x"),
            (word1, "a constant table's element that is no number"),
            (word_x, "a constant table with no number, at an index not known"),
            (lds_exp, "exp2 of group-shared memory (its first contents are any number)"),
            (e_acc, "exp2 of a loop's sum"),
            (qs0, "1 / select(x > 0, x, 1)"),
        ] {
            assert!(!fin(v, &nf), "{what} may not be finite");
        }
        let span = |v: V| o.m.span_in(v, &spans);
        assert_eq!(span(word0), Span::at(1.5));
        let r = span(read);
        assert!(r.lo == 0.0 && r.hi == 2.0, "{r:?}");
        let tr_s = span(tr);
        assert!(tr_s.lo == 0.0 && tr_s.hi == 1.0, "{tr_s:?}");

        // The census: why each test is kept.
        let mut causes = o.m.causes();
        let mut cause = |v: V| {
            let V::Inst(i) = v else { unreachable!() };
            o.m.legacy_cause(i, &mut causes)
        };
        assert_eq!(cause(kept_q), Cause::Quotient);
        assert_eq!(cause(kept_e), Cause::Exp, "exp2 of a loop's sum (finite, not bounded)");
        // (The array holds a quotient: followed to it.)
        assert_eq!(cause(kept_m), Cause::Quotient);
        assert_eq!(cause(kept_f), Cause::Form, "both factors finite: kept only by the form");
    }

    /// A value of the evaluator below.
    #[derive(Clone, Copy, Debug)]
    enum Val {
        F(f32),
        B(bool),
        /// An element of a global.
        P(usize, usize),
        None,
    }

    /// Runs the program of blocks `entry`, `lp` (round `rounds` times) and
    /// `ex` on `inputs`, IEEE (`fused`: multiply-adds fused), noting each
    /// float made in `seen`; `false` where a sum, product or quotient of
    /// finite values overflowed (what `data` takes not to happen).
    fn run(m: &Module, blocks: [usize; 3], rounds: usize, inputs: [f32; 2], fused: bool, seen: &mut Vec<(usize, f32)>) -> bool {
        let mut vals = vec![Val::None; m.insts.len()];
        let mut memory: Vec<Vec<f32>> = m
            .globals
            .iter()
            .map(|g| match g.init {
                Some(c) => {
                    let mut leaves = Vec::new();
                    m.leaves(c, &mut leaves);
                    leaves
                        .iter()
                        .map(|&l| match m.consts[l as usize].1 {
                            Const::Float(bits) => f32::from_bits(bits),
                            Const::Int(x) => f32::from_bits(x as u32),
                            _ => 0.0,
                        })
                        .collect()
                }
                // Group-shared memory as it was: some number.
                None => vec![3.0; 8],
            })
            .collect();
        let mut overflowed = false;
        let [entry, lp, ex] = blocks;
        let get = |vals: &[Val], v: V| match v {
            V::Inst(j) => vals[j as usize],
            V::Const(_) => m.float_k(v).map_or(Val::None, Val::F),
            V::Global(g) => Val::P(g as usize, 0),
            _ => Val::None,
        };
        let f = |vals: &[Val], v: V| match get(vals, v) {
            Val::F(x) => x,
            o => panic!("not a float: {o:?}"),
        };
        let mut body = |blk: usize, vals: &mut Vec<Val>, memory: &mut Vec<Vec<f32>>, seen: &mut Vec<(usize, f32)>| {
            for &i in &m.blocks[blk].body {
                let i = i as usize;
                let mut ov = |a: f32, b: f32, r: f32| {
                    if a.is_finite() && b.is_finite() && r.is_infinite() {
                        overflowed = true;
                    }
                    r
                };
                let v = match &m.insts[i].op {
                    Op::Bin(op, a, b) => match (get(vals, *a), get(vals, *b)) {
                        (Val::F(x), Val::F(y)) => Val::F(match op {
                            Bin::Add => ov(x, y, x + y),
                            Bin::Sub => ov(x, y, x - y),
                            Bin::Mul => ov(x, y, x * y),
                            Bin::SDiv => ov(x, y, x / y),
                            _ => unreachable!(),
                        }),
                        (Val::B(x), Val::B(y)) => Val::B(x || y),
                        o => unreachable!("{o:?}"),
                    },
                    Op::Cmp(p, a, b) => {
                        let (x, y) = (f(vals, *a), f(vals, *b));
                        Val::B(match *p {
                            pred::OEQ => x == y,
                            pred::OLT => x < y,
                            pred::OGT => x > y,
                            pred::OLE => x <= y,
                            pred::OGE => x >= y,
                            _ => unreachable!(),
                        })
                    }
                    Op::Select(c, a, b) => match get(vals, *c) {
                        Val::B(true) => get(vals, *a),
                        _ => get(vals, *b),
                    },
                    Op::Cast(Cast::Bitcast, x) => get(vals, *x),
                    Op::Gep(_, p, idx) => match get(vals, *p) {
                        Val::P(g, _) => Val::P(g, m.int_k(idx[1]).unwrap().1 as usize),
                        o => unreachable!("{o:?}"),
                    },
                    Op::Load(p) => match get(vals, *p) {
                        Val::P(g, k) => Val::F(memory[g][k]),
                        o => unreachable!("{o:?}"),
                    },
                    Op::Store(p, v) => {
                        if let (Val::P(g, k), Val::F(x)) = (get(vals, *p), get(vals, *v)) {
                            memory[g][k] = x;
                        }
                        Val::None
                    }
                    Op::Call(_, args) => {
                        let code = m.int_k(args[0]).unwrap().1;
                        if code == 4 {
                            Val::F(inputs[m.int_k(args[1]).unwrap().1 as usize])
                        } else {
                            let x = f(vals, args[1]);
                            Val::F(match code {
                                6 => x.abs(),
                                7 => {
                                    if x.is_nan() {
                                        0.0
                                    } else {
                                        x.clamp(0.0, 1.0)
                                    }
                                }
                                21 => x.exp2(),
                                23 => x.log2(),
                                24 => x.sqrt(),
                                25 => 1.0 / x.sqrt(),
                                27 => x.floor(),
                                35 => x.max(f(vals, args[2])),
                                36 => x.min(f(vals, args[2])),
                                46 => {
                                    let (y, z) = (f(vals, args[2]), f(vals, args[3]));
                                    let r = if fused { x.mul_add(y, z) } else { x * y + z };
                                    ov(x, y, x * y);
                                    ov(x * y, z, r)
                                }
                                _ => unreachable!(),
                            })
                        }
                    }
                    _ => Val::None,
                };
                vals[i] = v;
                if let Val::F(x) = v {
                    seen.push((i, x));
                }
            }
        };
        body(entry, &mut vals, &mut memory, seen);
        for round in 0..rounds {
            // The phis take their values all at once: from the entry first,
            // then from the loop's last round.
            let from = if round == 0 { entry } else { lp };
            let now: Vec<(usize, Val)> = m.blocks[lp]
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(inc) = &m.insts[p as usize].op else { unreachable!() };
                    let v = inc.iter().find(|x| x.1 == from).map(|x| x.0).expect("incoming");
                    (p as usize, get(&vals, v))
                })
                .collect();
            for (p, val) in now {
                vals[p] = val;
                if let Val::F(x) = val {
                    seen.push((p, x));
                }
            }
            body(lp, &mut vals, &mut memory, seen);
        }
        body(ex, &mut vals, &mut memory, seen);
        !overflowed
    }

    /// Random programs with a loop, a register array and group-shared memory:
    /// on every pair of inputs and number of rounds where nothing overflows,
    /// each value lies in its span (or is no number), and what is found
    /// finite is.
    #[test]
    fn spans_and_marks_hold_for_random_loops_and_memory() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let consts = [0.0f32, 1.0, -1.0, 0.5, 2.2, 1e-3, -1e-4, 3.0, 40.0, -10.0];
        let unary = [6u32, 7, 21, 23, 24, 25, 27];
        let inputs = [0.0f32, -0.0, 1.0, -1.0, 0.25, -3.5, 1e-3, 70.0, 1e-30, 2e-38];
        let preds = [pred::OGT, pred::OLT, pred::OGE, pred::OLE, pred::OEQ];
        let (mut checked, mut proven, mut by_more) = (0usize, 0usize, 0usize);
        for _ in 0..250 {
            let mut o = t();
            let (b, lp, ex) = (o.b, o.m.new_block(), o.m.new_block());
            let f32t = o.m.float();
            let i32t = o.m.int(32);
            let regs = o.array("regs", &[0.0, 1.0, -2.0, 0.5], true);
            let lds_ty = o.m.array(2, i32t);
            let lds = o.m.global("lds", lds_ty, 3);
            let mut pool = vec![o.x, o.y];
            for &k in &consts {
                pool.push(o.k(k));
            }
            let make = |o: &mut T, blk: usize, pool: &mut Vec<V>, rnd: &mut dyn FnMut(u64) -> u64| {
                let a = pool[rnd(pool.len() as u64) as usize];
                let c = pool[rnd(pool.len() as u64) as usize];
                let v = match rnd(13) {
                    0 => o.m.bin(blk, Bin::Add, a, c),
                    1 => o.m.bin(blk, Bin::Sub, a, c),
                    2 => o.m.bin(blk, Bin::Mul, a, c),
                    3 => o.m.bin(blk, Bin::SDiv, a, c),
                    4 => o.legacy(blk, a, c),
                    5 => {
                        let code = unary[rnd(unary.len() as u64) as usize];
                        o.un(blk, code, a)
                    }
                    6 => {
                        let code = 35 + rnd(2) as u32;
                        o.bi(blk, code, a, c)
                    }
                    7 => {
                        let d = pool[rnd(pool.len() as u64) as usize];
                        o.mad(blk, a, c, d)
                    }
                    8 => {
                        // A select by a compare of an arm with a constant.
                        let k = o.k(consts[rnd(consts.len() as u64) as usize]);
                        let p = preds[rnd(preds.len() as u64) as usize];
                        let cmp = if rnd(2) == 0 { o.m.cmp(blk, p, a, k) } else { o.m.cmp(blk, p, k, a) };
                        if rnd(2) == 0 { o.m.select(blk, cmp, a, c) } else { o.m.select(blk, cmp, c, a) }
                    }
                    9 => {
                        // A product by a saturation.
                        let s = o.un(blk, 7, c);
                        o.m.bin(blk, Bin::Mul, a, s)
                    }
                    10 => {
                        let at = o.at(blk, regs, rnd(4) as u32);
                        if rnd(2) == 0 {
                            o.m.store(blk, at, a);
                            return;
                        }
                        o.m.load(blk, at)
                    }
                    11 => {
                        let at = o.at(blk, lds, rnd(2) as u32);
                        if rnd(2) == 0 {
                            let bits = o.m.cast(blk, Cast::Bitcast, a, i32t);
                            o.m.store(blk, at, bits);
                            return;
                        }
                        let w = o.m.load(blk, at);
                        o.m.cast(blk, Cast::Bitcast, w, f32t)
                    }
                    _ => {
                        let d = pool[rnd(pool.len() as u64) as usize];
                        let e = pool[rnd(pool.len() as u64) as usize];
                        let cmp = o.m.cmp(blk, pred::OLT, d, e);
                        o.m.select(blk, cmp, a, c)
                    }
                };
                pool.push(v);
            };
            for _ in 0..6 {
                make(&mut o, b, &mut pool, &mut rnd);
            }
            let entry_pool = pool.clone();
            let phis = [o.m.phi(lp, f32t), o.m.phi(lp, f32t)];
            pool.extend(phis);
            let before_body = pool.len();
            for _ in 0..14 {
                make(&mut o, lp, &mut pool, &mut rnd);
            }
            let picks: Vec<(V, V)> = phis
                .iter()
                .map(|&p| {
                    let init = entry_pool[rnd(entry_pool.len() as u64) as usize];
                    let body = &pool[before_body..];
                    let next = if body.is_empty() { p } else { body[rnd(body.len() as u64) as usize] };
                    (init, next)
                })
                .collect();
            for (&p, &(init, next)) in phis.iter().zip(&picks) {
                o.m.set_phi(p, vec![(init, b), (next, lp)]);
            }
            let (one, two) = (o.k(1.0), o.k(2.0));
            let again = o.m.cmp(lp, pred::OLT, one, two);
            for _ in 0..6 {
                make(&mut o, ex, &mut pool, &mut rnd);
            }
            o.m.terminate(b, Term::Br(lp));
            o.m.terminate(lp, Term::CondBr(again, lp, ex));
            o.m.terminate(ex, Term::Ret);
            let ((nf, spans), (old, _)) = o.both();
            for &x in &inputs {
                for &y in &inputs {
                    for rounds in 1..=4 {
                        for fused in [false, true] {
                            let mut found = Vec::new();
                            if !run(&o.m, [b, lp, ex], rounds, [x, y], fused, &mut found) {
                                continue;
                            }
                            for (i, v) in found {
                                checked += 1;
                                let s = spans[i];
                                assert!(
                                    v.is_nan() || s.lo <= v && v <= s.hi,
                                    "inst {i} = {v} outside {s:?} (x {x}, y {y}, {rounds} rounds)"
                                );
                                if !nf[i] {
                                    proven += 1;
                                    by_more += usize::from(old[i]);
                                    assert!(v.is_finite(), "inst {i} = {v} found finite (x {x}, y {y}, {rounds} rounds)");
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            checked > 500_000 && proven > checked / 4 && by_more > 0,
            "{checked} values, {proven} found finite, {by_more} by the more proofs alone"
        );
    }
}
