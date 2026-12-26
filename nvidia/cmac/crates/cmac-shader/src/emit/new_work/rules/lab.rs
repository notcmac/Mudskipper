// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The rules' laboratory (plan §6c, "Tests"; 2026-12-23): hand-made integer programs built as
//! modules, a chain applied, and both modules run by a small interpreter on the same inputs, so
//! a test (`tests/rules_exact.rs`) can hold the rewritten program to the original's bits for
//! edge values (0, 1, -1, the signed extremes, NaN bit patterns passed through as integers)
//! and random ones. Not used by the translation itself.

use super::super::super::{Attr, Bin, Cast, Module, Op, Term, TypeDef, V, pred};
use super::search_cost::Cost;
use super::{Chain, ChainOutcome, Rule, apply_chain, mask, signed};
use std::collections::HashMap;

/// An integer operation of [`Expr::bin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    Shl,
    LShr,
    AShr,
    And,
    Or,
    Xor,
}

impl IntOp {
    fn bin(self) -> Bin {
        match self {
            IntOp::Add => Bin::Add,
            IntOp::Sub => Bin::Sub,
            IntOp::Mul => Bin::Mul,
            IntOp::Shl => Bin::Shl,
            IntOp::LShr => Bin::LShr,
            IntOp::AShr => Bin::AShr,
            IntOp::And => Bin::And,
            IntOp::Or => Bin::Or,
            IntOp::Xor => Bin::Xor,
        }
    }
}

/// An integer compare of [`Expr::cmp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pred {
    Eq,
    Ne,
    Ult,
    Ule,
    Ugt,
    Uge,
    Slt,
    Sgt,
}

impl Pred {
    fn code(self) -> u8 {
        match self {
            Pred::Eq => pred::EQ,
            Pred::Ne => pred::NE,
            Pred::Ult => pred::IULT,
            Pred::Ule => pred::IULE,
            Pred::Ugt => pred::IUGT,
            Pred::Uge => pred::IUGE,
            Pred::Slt => pred::SLT,
            Pred::Sgt => pred::SGT,
        }
    }
}

/// A 32-bit integer program (a compare is a 1-bit value, for a select's or a branch's
/// condition). The same expression twice is one value, as the clean-up leaves it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Expr {
    /// The program's `n`th input.
    In(u8),
    K(u32),
    Bin(IntOp, Box<Expr>, Box<Expr>),
    Cmp(Pred, Box<Expr>, Box<Expr>),
    Select(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `dx.op.binary.i32` `UMin` (40).
    UMin(Box<Expr>, Box<Expr>),
    /// A branch on the condition to two blocks, each computing its arm, joined.
    Branch(Box<Expr>, Box<Expr>, Box<Expr>),
    /// 2026-12-25 (the cut plan's PO-K7). A counted loop: its counter runs from `init` by `step`
    /// and the loop leaves when the next value is `end` (`br (next == end), out, latch`, the latch
    /// a block of its own); the value is the xor of the body over the passes. [`Expr::Counter`] in
    /// the body is the counter. With `true` the loop has no latch block: `br (next == end), out,
    /// head` (e622's form).
    Counted(u32, u32, u32, bool, Box<Expr>),
    /// The innermost [`Expr::Counted`] loop's counter.
    Counter,
}

// (Builders, not arithmetic on expressions: no operator traits.)
#[allow(clippy::should_implement_trait)]
impl Expr {
    pub fn input(n: u8) -> Expr {
        Expr::In(n)
    }
    pub fn k(v: u32) -> Expr {
        Expr::K(v)
    }
    pub fn bin(self, op: IntOp, b: Expr) -> Expr {
        Expr::Bin(op, Box::new(self), Box::new(b))
    }
    pub fn add(self, b: Expr) -> Expr {
        self.bin(IntOp::Add, b)
    }
    pub fn sub(self, b: Expr) -> Expr {
        self.bin(IntOp::Sub, b)
    }
    pub fn mul(self, b: Expr) -> Expr {
        self.bin(IntOp::Mul, b)
    }
    pub fn shl(self, b: Expr) -> Expr {
        self.bin(IntOp::Shl, b)
    }
    pub fn lshr(self, b: Expr) -> Expr {
        self.bin(IntOp::LShr, b)
    }
    pub fn ashr(self, b: Expr) -> Expr {
        self.bin(IntOp::AShr, b)
    }
    pub fn and(self, b: Expr) -> Expr {
        self.bin(IntOp::And, b)
    }
    pub fn or(self, b: Expr) -> Expr {
        self.bin(IntOp::Or, b)
    }
    pub fn xor(self, b: Expr) -> Expr {
        self.bin(IntOp::Xor, b)
    }
    pub fn cmp(self, p: Pred, b: Expr) -> Expr {
        Expr::Cmp(p, Box::new(self), Box::new(b))
    }
    pub fn select(c: Expr, t: Expr, f: Expr) -> Expr {
        Expr::Select(Box::new(c), Box::new(t), Box::new(f))
    }
    pub fn umin(self, b: Expr) -> Expr {
        Expr::UMin(Box::new(self), Box::new(b))
    }
    pub fn branch(c: Expr, t: Expr, f: Expr) -> Expr {
        Expr::Branch(Box::new(c), Box::new(t), Box::new(f))
    }
    pub fn counted(init: u32, step: u32, end: u32, body: Expr) -> Expr {
        Expr::Counted(init, step, end, false, Box::new(body))
    }
    pub fn counted_tight(init: u32, step: u32, end: u32, body: Expr) -> Expr {
        Expr::Counted(init, step, end, true, Box::new(body))
    }
}

/// The edge values every exactness test runs: zero, one, all ones, the signed extremes, powers
/// of two and their neighbours, and float NaN, infinity and denormal patterns as integers.
pub const EDGES: [u32; 20] = [
    0,
    1,
    2,
    3,
    4,
    0xffff_ffff,
    0xffff_fffe,
    0xffff_fffc,
    0x7fff_ffff,
    0x8000_0000,
    0x8000_0001,
    0x7fff_0000,
    0x0000_ffff,
    0x0001_0000,
    0x7fc0_0000,
    0xffc0_0000,
    0x7f80_0001,
    0x7f80_0000,
    0x0000_0001 << 23 | 1,
    0x1234_5678,
];

struct Build {
    m: Module,
    block: usize,
    cache: HashMap<(usize, Expr), V>,
    input: V,
    output: V,
    umin: V,
    /// The innermost counted loop's counter ([`Expr::Counter`]).
    counter: Option<V>,
}

impl Build {
    fn new() -> Build {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let in_ty = m.func_ty(i32t, vec![i32t]);
        m.ptr(in_ty);
        let input = m.function("lab.input", in_ty, Some(Attr::ReadNone), false);
        let out_ty = m.func_ty(void, vec![i32t, i32t]);
        m.ptr(out_ty);
        let output = m.function("lab.output", out_ty, None, false);
        let umin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(umin_ty);
        let umin = m.function("dx.op.binary.i32", umin_ty, Some(Attr::ReadNone), false);
        let block = m.new_block();
        Build { m, block, cache: HashMap::new(), input, output, umin, counter: None }
    }

    fn value(&mut self, e: &Expr) -> V {
        if let Some(&v) = self.cache.get(&(self.block, e.clone())).or_else(|| self.cache.get(&(0, e.clone()))) {
            return v;
        }
        let b = self.block;
        let v = match e {
            Expr::In(n) => {
                let k = self.m.i32(u32::from(*n));
                self.m.call(b, self.input, vec![k])
            }
            Expr::K(k) => self.m.i32(*k),
            Expr::Bin(op, x, y) => {
                let (x, y) = (self.value(x), self.value(y));
                self.m.bin(self.block, op.bin(), x, y)
            }
            Expr::Cmp(p, x, y) => {
                let (x, y) = (self.value(x), self.value(y));
                self.m.cmp(self.block, p.code(), x, y)
            }
            Expr::Select(c, t, f) => {
                let (c, t, f) = (self.value(c), self.value(t), self.value(f));
                self.m.select(self.block, c, t, f)
            }
            Expr::UMin(x, y) => {
                let (x, y) = (self.value(x), self.value(y));
                let op = self.m.i32(40);
                self.m.call(self.block, self.umin, vec![op, x, y])
            }
            Expr::Branch(c, t, f) => {
                let c = self.value(c);
                let (tb, fb, jb) = (self.m.new_block(), self.m.new_block(), self.m.new_block());
                self.m.terminate(self.block, Term::CondBr(c, tb, fb));
                self.block = tb;
                let tv = self.value(t);
                let tend = self.block;
                self.m.terminate(tend, Term::Br(jb));
                self.block = fb;
                let fv = self.value(f);
                let fend = self.block;
                self.m.terminate(fend, Term::Br(jb));
                self.block = jb;
                let i32t = self.m.int(32);
                let phi = self.m.phi(jb, i32t);
                self.m.set_phi(phi, vec![(tv, tend), (fv, fend)]);
                phi
            }
            Expr::Counter => self.counter.expect("lab: a counter outside a counted loop"),
            Expr::Counted(init, step, end, tight, body) => {
                let (head, out) = (self.m.new_block(), self.m.new_block());
                let entry = self.block;
                self.m.terminate(entry, Term::Br(head));
                let i32t = self.m.int(32);
                let (ctr, acc) = (self.m.phi(head, i32t), self.m.phi(head, i32t));
                self.block = head;
                let was = self.counter.replace(ctr);
                let v = self.value(body);
                self.counter = was;
                let acc2 = self.m.bin(self.block, Bin::Xor, acc, v);
                let k = self.m.i32(*step);
                let next = self.m.bin(self.block, Bin::Add, ctr, k);
                let e = self.m.i32(*end);
                let c = self.m.cmp(self.block, pred::EQ, next, e);
                let tail = self.block;
                let latch = if *tight { tail } else { self.m.new_block() };
                self.m.terminate(tail, Term::CondBr(c, out, if *tight { head } else { latch }));
                if !*tight {
                    self.m.terminate(latch, Term::Br(head));
                }
                let (i0, z) = (self.m.i32(*init), self.m.i32(0));
                self.m.set_phi(ctr, vec![(i0, entry), (next, latch)]);
                self.m.set_phi(acc, vec![(z, entry), (acc2, latch)]);
                self.block = out;
                // (Values made in the loop are not reused after it: the cache is by block.)
                acc2
            }
        };
        self.cache.insert((self.block, e.clone()), v);
        v
    }

    fn program(outputs: &[Expr]) -> Module {
        let mut b = Build::new();
        for (n, e) in outputs.iter().enumerate() {
            let mut v = b.value(e);
            let i32t = b.m.int(32);
            if b.m.type_of(v) != i32t {
                v = b.m.cast(b.block, Cast::ZExt, v, i32t);
            }
            let n = b.m.i32(n as u32);
            b.m.call(b.block, b.output, vec![n, v]);
        }
        b.m.terminate(b.block, Term::Ret);
        b.m
    }
}

/// Runs a module made by [`Build::program`] on `inputs`: its outputs in order.
fn eval(m: &Module, inputs: &[u32], outputs: usize) -> Vec<u32> {
    let mut vals: Vec<Option<u64>> = vec![None; m.insts.len()];
    let mut outs = vec![0u32; outputs];
    let bits_of = |ty: super::super::super::Ty| match m.types[ty.0 as usize] {
        TypeDef::Int(b) => b,
        ref t => panic!("lab: not an integer: {t:?}"),
    };
    let get = |vals: &[Option<u64>], v: V| -> u64 {
        match v {
            V::Const(_) => m.int_k(v).expect("lab: an integer constant").1,
            V::Inst(i) => vals[i as usize].unwrap_or_else(|| panic!("lab: %{i} read before it is made")),
            _ => panic!("lab: {v:?}"),
        }
    };
    let (mut block, mut prev) = (0usize, usize::MAX);
    for _ in 0..10_000 {
        let blk = &m.blocks[block];
        let joins: Vec<(u32, u64)> = blk
            .phis
            .iter()
            .map(|&p| {
                let Op::Phi(inc) = &m.insts[p as usize].op else { unreachable!() };
                let &(v, _) = inc.iter().find(|(_, from)| *from == prev).expect("lab: a join without this way in");
                (p, get(&vals, v))
            })
            .collect();
        for (p, x) in joins {
            vals[p as usize] = Some(x);
        }
        for &i in &blk.body {
            let inst = &m.insts[i as usize];
            let x = match &inst.op {
                Op::Bin(op, a, b) => {
                    let bits = bits_of(inst.ty);
                    let (a, b) = (get(&vals, *a), get(&vals, *b));
                    let r = match op {
                        Bin::Add => a.wrapping_add(b),
                        Bin::Sub => a.wrapping_sub(b),
                        Bin::Mul => a.wrapping_mul(b),
                        Bin::And => a & b,
                        Bin::Or => a | b,
                        Bin::Xor => a ^ b,
                        Bin::Shl | Bin::LShr | Bin::AShr if b >= u64::from(bits) => panic!("lab: a shift by {b} of {bits} bits"),
                        Bin::Shl => a << b,
                        Bin::LShr => a >> b,
                        Bin::AShr => (signed(bits, a) >> b) as u64,
                        Bin::UDiv | Bin::URem | Bin::SDiv => panic!("lab: no division"),
                    };
                    r & mask(bits)
                }
                Op::Cmp(p, a, b) => {
                    let bits = bits_of(m.type_of(*a));
                    let (a, b) = (get(&vals, *a), get(&vals, *b));
                    let (sa, sb) = (signed(bits, a), signed(bits, b));
                    u64::from(match *p {
                        pred::EQ => a == b,
                        pred::NE => a != b,
                        pred::IULT => a < b,
                        pred::IULE => a <= b,
                        pred::IUGT => a > b,
                        pred::IUGE => a >= b,
                        pred::SLT => sa < sb,
                        pred::SLE => sa <= sb,
                        pred::SGT => sa > sb,
                        pred::SGE => sa >= sb,
                        p => panic!("lab: compare {p}"),
                    })
                }
                Op::Select(c, t, f) => {
                    if get(&vals, *c) != 0 {
                        get(&vals, *t)
                    } else {
                        get(&vals, *f)
                    }
                }
                Op::Cast(op, v) => {
                    let to = bits_of(inst.ty);
                    let from = bits_of(m.type_of(*v));
                    let x = get(&vals, *v);
                    match op {
                        Cast::ZExt | Cast::Trunc => x & mask(to),
                        Cast::SExt => signed(from, x) as u64 & mask(to),
                        c => panic!("lab: cast {c:?}"),
                    }
                }
                Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                    "lab.input" => u64::from(inputs[get(&vals, args[0]) as usize]),
                    "lab.output" => {
                        outs[get(&vals, args[0]) as usize] = get(&vals, args[1]) as u32;
                        0
                    }
                    "dx.op.binary.i32" => {
                        let (a, b) = (get(&vals, args[1]) as u32, get(&vals, args[2]) as u32);
                        u64::from(match get(&vals, args[0]) {
                            37 => (a as i32).max(b as i32) as u32,
                            38 => (a as i32).min(b as i32) as u32,
                            39 => a.max(b),
                            40 => a.min(b),
                            o => panic!("lab: binary op {o}"),
                        })
                    }
                    n => panic!("lab: call {n}"),
                },
                op => panic!("lab: {op:?}"),
            };
            vals[i as usize] = Some(x);
        }
        match blk.term {
            Some(Term::Br(t)) => (prev, block) = (block, t),
            Some(Term::CondBr(c, t, f)) => (prev, block) = (block, if get(&vals, c) != 0 { t } else { f }),
            _ => return outs,
        }
    }
    panic!("lab: the program does not end")
}

/// One laboratory run: what the chain rewrote, both programs' outputs for every input, and the
/// costs.
#[derive(Clone, Debug)]
pub struct LabRun {
    pub outcome: ChainOutcome,
    pub before: Vec<Vec<u32>>,
    pub after: Vec<Vec<u32>>,
    pub cost_before: Cost,
    pub cost_after: Cost,
    /// The rewritten module as text (for a failing test's message).
    pub listing: String,
}

impl LabRun {
    pub fn sites(&self) -> u32 {
        self.outcome.total()
    }

    /// The first input whose outputs differ, with both outputs.
    pub fn first_difference<'a>(&self, inputs: &'a [Vec<u32>]) -> Option<(&'a [u32], Vec<u32>, Vec<u32>)> {
        let n = self.before.iter().zip(&self.after).position(|(a, b)| a != b)?;
        Some((&inputs[n], self.before[n].clone(), self.after[n].clone()))
    }
}

/// Builds the program of `outputs`, runs it on `inputs`, applies `chain`, and runs it again.
pub fn run_chain(chain: Chain, outputs: &[Expr], inputs: &[Vec<u32>]) -> LabRun {
    let mut m = Build::program(outputs);
    let before = inputs.iter().map(|i| eval(&m, i, outputs.len())).collect();
    let cost_before = m.cost();
    let outcome = apply_chain(&mut m, chain);
    let after = inputs.iter().map(|i| eval(&m, i, outputs.len())).collect();
    LabRun { outcome, before, after, cost_before, cost_after: m.cost(), listing: listing(&m) }
}

/// The reached blocks' instructions as text.
fn listing(m: &Module) -> String {
    let reached = m.reached();
    let mut s = String::new();
    for (b, blk) in m.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
        s += &format!("block {b}:\n");
        for &i in blk.phis.iter().chain(&blk.body) {
            s += &format!("  %{i} = {:?}\n", m.insts[i as usize].op);
        }
        s += &format!("  {:?}\n", blk.term);
    }
    s
}

/// [`run_chain`] of one rule.
pub fn run(rule: Rule, outputs: &[Expr], inputs: &[Vec<u32>]) -> LabRun {
    run_chain(Chain::new(&[rule]).expect("one rule"), outputs, inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interpreter_runs_a_branch_and_the_operations() {
        let x = Expr::input(0);
        let e = Expr::branch(x.clone().cmp(Pred::Slt, Expr::k(0)), x.clone().sub(Expr::k(1)), x.clone().umin(Expr::k(9)));
        let m = Build::program(&[e, x.clone().ashr(Expr::k(31))]);
        assert_eq!(eval(&m, &[5], 2), [5, 0]);
        assert_eq!(eval(&m, &[20], 2), [9, 0]);
        assert_eq!(eval(&m, &[u32::MAX], 2), [u32::MAX - 1, u32::MAX]);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
