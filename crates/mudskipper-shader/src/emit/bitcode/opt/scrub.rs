//! `MUD_LEGACY_SCRUB` (on by default since 2026-12-11, `0` turns it off; with `MUD_LEGACY_MUL=data` and its
//! ranges, `MUD_LEGACY_RANGES`; docs/gpu-plan.md B4, 2026-12-11): the legacy
//! products whose zero tests the clean-up kept, of factors that are never no
//! number, lose them for a maximum and a minimum with 0.
//!
//! A legacy product (`v_mul_legacy_f32`, `select(a == 0 || b == 0, 0, a * b)`)
//! and the host's product `a * b` differ only where one factor is 0 and the
//! other an infinity or no number: the legacy one is 0, the host's no number
//! (and in the sign of a zero, which the legacy forms here already let go).
//! Where neither factor is ever no number, the host's product is no number
//! only where it is 0 times an infinity, where the legacy one is 0; so
//! `min(max(p, 0), p)` of the host's product `p` (D3D's maximum and minimum
//! give the operand that is a number) is the legacy product for every input:
//! a no number becomes 0 (`max` gives 0, `min` 0), and every other value
//! stays (`max(p, 0)` is `p` or 0, and the minimum of that and `p` is `p`).
//! The card makes it one instruction (`v_maxmin_f32` on RDNA 3; two on
//! RDNA 2), in place of each factor's compare (shared by the products a
//! factor is in), their `or` and a `v_cndmask`, with nothing waiting for the
//! compares (RGA, gfx1100, 2026-12-11).
//!
//! Which values may be no number is [`Module::nonfinite_ranged_all`]'s: with
//! data's model, what the program reads is finite (`Module::finite_data`), so
//! the reciprocals (`v_rcp_f32` of a read is an infinity at 0, never no
//! number) and the reciprocal square roots of what is never below 0 (the
//! normalisations' `rsq(dot(v, v))`) are never no number though they may be
//! infinite; with the switch, so is a value times itself (an infinity squared
//! is one, never 0 times one: `ranges`), so the squares a length is summed
//! from: most of the tests data's clean-up keeps (the census of the
//! title's 25,889 programs, 2026-12-11: 2.69 M kept, 0.93 M by a quotient
//! and 1.61 M by a root).

use std::collections::HashSet;

use super::{Attr, Bin, Module, Op, V};

impl Module {
    /// [`Module::legacy_scrub`]: each legacy product's select whose factors
    /// are never no number becomes `min(max(a * b, 0), a * b)`. Run once the
    /// merges and the other drops are done. Returns whether one did.
    pub(super) fn scrub_legacy(&mut self) -> bool {
        if !(self.finite_reads && self.finite_ranges) {
            return false;
        }
        let (_, _, nan) = self.nonfinite_ranged_all();
        let may_be_nan = |m: &Module, x: V| match x {
            V::Inst(j) => nan.get(j as usize).copied().unwrap_or(true),
            V::Const(_) => !m.const_finite(x),
            _ => true,
        };
        let reached = self.reached();
        let mut picked: HashSet<u32> = HashSet::new();
        // (`MUD_SCRUB_WHY=1`, diagnostics: why the factors left may be no number, on stderr.)
        let why = std::env::var_os("MUD_SCRUB_WHY").is_some();
        let mut causes: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                if !self.legacy.contains(&i) {
                    continue;
                }
                let Op::Select(_, zero, m) = self.insts[i as usize].op else { continue };
                if self.float_k(zero) != Some(0.0) {
                    continue;
                }
                let V::Inst(mi) = m else { continue };
                let Op::Bin(Bin::Mul, a, b) = self.insts[mi as usize].op else { continue };
                if !may_be_nan(self, a) && !may_be_nan(self, b) {
                    picked.insert(i);
                } else if why {
                    for x in [a, b].into_iter().filter(|&x| may_be_nan(self, x)) {
                        *causes.entry(self.nan_origin(x, &nan)).or_default() += 1;
                    }
                }
            }
        }
        if why && !causes.is_empty() {
            let mut list: Vec<(String, u32)> = causes.into_iter().collect();
            list.sort_by_key(|x| std::cmp::Reverse(x.1));
            eprintln!("scrub: {} scrubbed; factors left that may be no number, by where that starts: {list:?}", picked.len());
        }
        if picked.is_empty() {
            return false;
        }
        let (f32t, i32t) = (self.float(), self.int(32));
        let fty = self.func_ty(f32t, vec![i32t, f32t, f32t]);
        self.ptr(fty);
        let V::Func(f) = self.function("dx.op.binary.f32", fty, Some(Attr::ReadNone), false) else {
            unreachable!("a function")
        };
        // FMax and FMin (`dx.op.binary`, 35 and 36).
        let (max, min, zero) = (self.i32(35), self.i32(36), self.f32(0));
        for b in 0..self.blocks.len() {
            if !self.blocks[b].body.iter().any(|i| picked.contains(i)) {
                continue;
            }
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut out = Vec::with_capacity(body.len() + 8);
            for i in body {
                if picked.contains(&i) {
                    let Op::Select(_, _, m) = self.insts[i as usize].op else { unreachable!("picked a select") };
                    let ty = self.insts[i as usize].ty;
                    let t = self.insts.len() as u32;
                    self.insts.push(super::super::Inst { ty, op: Op::Call(f, vec![max, m, zero]) });
                    out.push(t);
                    self.insts[i as usize].op = Op::Call(f, vec![min, V::Inst(t), m]);
                    self.legacy.remove(&i);
                }
                out.push(i);
            }
            self.blocks[b].body = out;
        }
        self.legacy_scrubbed += picked.len() as u32;
        self.nonfinite_cache = None;
        self.spans_cache = None;
        true
    }

    /// Where `x`'s may-be-no-number starts (`MUD_SCRUB_WHY`): the first
    /// instruction back through operands that may be no number whose own
    /// operands are never, named by its operation.
    fn nan_origin(&self, x: V, nan: &[bool]) -> String {
        let mut at = x;
        for _ in 0..64 {
            let V::Inst(j) = at else { return "a constant or argument".into() };
            let op = &self.insts[j as usize].op;
            let mut next = None;
            // (Only values: a select's condition, a compare, is no float.)
            let value = |k: u32| {
                matches!(self.types[self.insts[k as usize].ty.0 as usize], super::TypeDef::Float | super::TypeDef::Int(32))
            };
            super::for_each_operand(op, |v| {
                if next.is_none() && matches!(v, V::Inst(k) if value(k) && nan.get(k as usize).copied().unwrap_or(false)) {
                    next = Some(v);
                }
            });
            match next {
                Some(v) => at = v,
                None => {
                    return match op {
                        Op::Call(f, args) => format!(
                            "{} {}",
                            self.funcs[*f as usize].name,
                            args.first().and_then(|a| self.int_k(*a)).map_or(0, |k| k.1)
                        ),
                        Op::Bin(b, ..) => format!("{b:?}"),
                        Op::Phi(_) => "phi".into(),
                        Op::Load(_) => "load".into(),
                        other => format!("{:?}", std::mem::discriminant(other)),
                    };
                }
            }
        }
        "deep".into()
    }
}
