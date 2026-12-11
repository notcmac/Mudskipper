//! What a float lies between, for the clean-up of legacy products with
//! `MUD_LEGACY_MUL=data` (`MUD_LEGACY_RANGES`, on by default;
//! docs/gpu-plan.md B3).
//!
//! [`Module::nonfinite`] with [`Module::finite_ranges`] keeps every rule of
//! its own and adds these, from each value's [`Span`]:
//! - a quotient by a value kept away from 0, and a reciprocal square root or
//!   logarithm of one kept above 0, of finite values, is finite (as a
//!   quotient by a positive constant already was: no overflow);
//! - a square root of a value never below 0 is finite;
//! - any value whose span is finite and that is never no number is finite:
//!   `exp2` of what is never above 126 (an infinitely small exponent
//!   included: `pow(saturate(x), 2.2)`), a maximum of what may be an
//!   infinitely small logarithm and a constant, a clamp after a join.
//!
//! Which values may be no number is found beside which may not be finite:
//! an infinity is often harmless (`exp2(-inf)` is 0), no number never is.
//! A legacy product's own value is no number only where a factor is (its
//! tests give 0 for 0 times an infinity).
//!
//! [`Module::legacy_product`] then also drops the test of a factor that is
//! never 0: the test only ever says no.
//!
//! A [`Span`] holds on every run: the value is no number, or lies between
//! its ends, infinities included. Ends are widened outwards a little where
//! the card's arithmetic may round otherwise (the transcendental functions
//! and division are not exact; a multiply-add may or may not be fused), and
//! a positive lower end below the smallest normal float is taken as 0 (the
//! card may flush such values to 0).

use super::super::{Bin, Cast, Module, Op, TypeDef, V};
use super::more::Memory;

/// Outward widening of each end, relative to its size: for add, subtract
/// and multiply (exact on the card; this is spare).
const REL: f32 = 1.0 / (1u32 << 20) as f32;
/// For division and the transcendental functions (D3D allows them a few
/// units in the last place).
const APPROX: f32 = 1.0 / (1u32 << 16) as f32;

/// A float is no number, or lies between `lo` and `hi`, infinities included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    pub(crate) lo: f32,
    pub(crate) hi: f32,
}

impl Span {
    /// No bound known.
    pub(crate) const ANY: Span = Span {
        lo: f32::NEG_INFINITY,
        hi: f32::INFINITY,
    };

    pub(super) fn new(lo: f32, hi: f32) -> Span {
        Span { lo, hi }.snap()
    }

    /// The constant `k`.
    pub(super) fn at(k: f32) -> Span {
        if k.is_nan() { Span::ANY } else { Span::new(k, k) }
    }

    /// Ends that came out as no number bound nothing; a positive lower end
    /// below the smallest normal float is 0, and a negative upper end above
    /// its negative is 0.
    fn snap(self) -> Span {
        let mut lo = if self.lo.is_nan() { f32::NEG_INFINITY } else { self.lo };
        let mut hi = if self.hi.is_nan() { f32::INFINITY } else { self.hi };
        if lo > 0.0 && lo < f32::MIN_POSITIVE {
            lo = 0.0;
        }
        if hi < 0.0 && hi > -f32::MIN_POSITIVE {
            hi = 0.0;
        }
        if lo > hi {
            return Span::ANY;
        }
        Span { lo, hi }
    }

    /// Each finite end moved outwards by `rel` of its size.
    fn widen(self, rel: f32) -> Span {
        let out = |x: f32, dir: f32| if x.is_finite() { x + dir * x.abs() * rel } else { x };
        Span::new(out(self.lo, -1.0), out(self.hi, 1.0))
    }

    /// Each finite end moved outwards by `abs`, and by `abs` of its size.
    fn widen_abs(self, abs: f32) -> Span {
        let out = |x: f32, dir: f32| if x.is_finite() { x + dir * (abs + x.abs() * abs) } else { x };
        Span::new(out(self.lo, -1.0), out(self.hi, 1.0))
    }

    /// Neither end is an infinity.
    pub(crate) fn finite(self) -> bool {
        self.lo.is_finite() && self.hi.is_finite()
    }

    /// 0 lies between the ends.
    pub(crate) fn has_zero(self) -> bool {
        self.lo <= 0.0 && self.hi >= 0.0
    }

    /// The value is at least the smallest normal float from 0, on one side.
    pub(crate) fn away_from_zero(self) -> bool {
        self.lo >= f32::MIN_POSITIVE || self.hi <= -f32::MIN_POSITIVE
    }

    pub(super) fn hull(self, o: Span) -> Span {
        Span {
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }

    /// A sum, exact where a term is 0 (with [`Module::finite_more`]: adding 0
    /// rounds nothing, so a loop's value plus 0 does not grow).
    fn add_more(self, o: Span) -> Span {
        let zero = Span { lo: 0.0, hi: 0.0 };
        if o == zero {
            self
        } else if self == zero {
            o
        } else {
            self.add(o)
        }
    }

    /// Where both lie; `None` where they do not meet.
    pub(super) fn intersect(self, o: Span) -> Option<Span> {
        let (lo, hi) = (self.lo.max(o.lo), self.hi.min(o.hi));
        (lo <= hi).then_some(Span { lo, hi })
    }

    /// A product's span `p` of factors with spans `self` and `o`, kept
    /// between 0 and a factor where the other lies between 0 and 1, and
    /// within a factor's size where the other lies between -1 and 1 (with
    /// [`Module::finite_more`]): those bounds are floats, which no faithful
    /// rounding passes, so they need no widening.
    fn within_unit(self, o: Span, p: Span) -> Span {
        let bound = |a: Span, f: Span| {
            if f.lo >= 0.0 && f.hi <= 1.0 {
                Some(Span { lo: a.lo.min(0.0), hi: a.hi.max(0.0) })
            } else if f.lo >= -1.0 && f.hi <= 0.0 {
                Some(Span { lo: (-a.hi).min(0.0), hi: (-a.lo).max(0.0) })
            } else if f.lo >= -1.0 && f.hi <= 1.0 {
                let m = a.lo.abs().max(a.hi.abs());
                Some(Span { lo: -m, hi: m })
            } else {
                None
            }
        };
        let mut p = p;
        for b in [bound(self, o), bound(o, self)].into_iter().flatten() {
            p = p.intersect(b).unwrap_or(b);
        }
        p
    }

    fn neg(self) -> Span {
        Span {
            lo: -self.hi,
            hi: -self.lo,
        }
    }

    fn abs(self) -> Span {
        if self.lo >= 0.0 {
            self
        } else if self.hi <= 0.0 {
            self.neg()
        } else {
            Span {
                lo: 0.0,
                hi: (-self.lo).max(self.hi),
            }
        }
    }

    fn add(self, o: Span) -> Span {
        Span::new(self.lo + o.lo, self.hi + o.hi).widen(REL)
    }

    fn sub(self, o: Span) -> Span {
        self.add(o.neg())
    }

    /// A product: between the least and greatest products of the ends. A
    /// pair of ends that gives no number (0 times an infinity) is passed
    /// over: near it the products reach no further than the other pairs.
    fn mul(self, o: Span) -> Span {
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for x in [self.lo * o.lo, self.lo * o.hi, self.hi * o.lo, self.hi * o.hi] {
            if !x.is_nan() {
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        if lo > hi {
            return Span::ANY;
        }
        Span::new(lo, hi).widen(REL)
    }

    /// A value times itself.
    fn square(self) -> Span {
        let a = self.abs();
        Span::new(a.lo * a.lo, a.hi * a.hi).widen(REL)
    }

    /// `1 / x`, for a value kept away from 0.
    fn recip(self) -> Option<Span> {
        self.away_from_zero().then(|| Span::new(1.0 / self.hi, 1.0 / self.lo))
    }

    fn div(self, o: Span) -> Span {
        match o.recip() {
            Some(r) => self.mul(r).widen(APPROX),
            None => Span::ANY,
        }
    }

    /// `fmax`, which gives the other operand where one is no number:
    /// `a_nan`, `b_nan` say which may be.
    fn max(self, o: Span, a_nan: bool, b_nan: bool) -> Span {
        let lo = match (a_nan, b_nan) {
            (false, false) => self.lo.max(o.lo),
            (true, false) => o.lo,
            (false, true) => self.lo,
            (true, true) => self.lo.min(o.lo),
        };
        Span::new(lo, self.hi.max(o.hi))
    }

    /// `fmin`, likewise.
    fn min(self, o: Span, a_nan: bool, b_nan: bool) -> Span {
        let hi = match (a_nan, b_nan) {
            (false, false) => self.hi.min(o.hi),
            (true, false) => o.hi,
            (false, true) => self.hi,
            (true, true) => self.hi.max(o.hi),
        };
        Span::new(self.lo.min(o.lo), hi)
    }
}

impl Module {
    /// The span of a constant: a float, or the bits of a 32-bit integer
    /// read as one.
    pub(super) fn const_span(&self, v: V) -> Span {
        if let Some(k) = self.float_k(v) {
            return Span::at(k);
        }
        match self.int_k(v) {
            Some((32, x)) => Span::at(f32::from_bits(x as u32)),
            _ => Span::ANY,
        }
    }

    /// `v`'s span in `spans` ([`Module::spans`]).
    pub(crate) fn span_in(&self, v: V, spans: &[Span]) -> Span {
        match v {
            V::Inst(i) => spans.get(i as usize).copied().unwrap_or(Span::ANY),
            V::Const(_) => self.const_span(v),
            _ => Span::ANY,
        }
    }

    /// Every instruction's [`Span`], a float's or a 32-bit register's bits
    /// read as one; `nan`: which may be no number. Each is made from its
    /// operands' spans as the passes have them so far (none at first), so
    /// each is right whatever is left to find; a few passes carry spans
    /// through joins made before the values they join. With `mem`
    /// ([`Module::finite_more`]) they are found from no value up through
    /// loops instead (`more`), and as before where those do not settle.
    pub(crate) fn spans(&self, nan: &[bool], mem: Option<&Memory>) -> Vec<Span> {
        if let Some(spans) = mem.and_then(|mem| self.spans_more(nan, mem)) {
            return spans;
        }
        let mut spans = vec![Span::ANY; self.insts.len()];
        for _ in 0..4 {
            let mut changed = false;
            for i in 0..self.insts.len() {
                let s = self.span_of(i, &spans, nan, mem);
                if s != spans[i] {
                    spans[i] = s;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        spans
    }

    /// Instruction `i`'s span from its operands' in `spans`; with `mem`
    /// ([`Module::finite_more`]) also through the program's own memory, by
    /// unit bounds on products, and with a select's arms narrowed (`more`).
    pub(super) fn span_of(&self, i: usize, spans: &[Span], nan: &[bool], mem: Option<&Memory>) -> Span {
        let inst = &self.insts[i];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        let int32 = matches!(self.types[inst.ty.0 as usize], TypeDef::Int(32));
        if !float && !int32 {
            return Span::ANY;
        }
        let more = mem.is_some();
        let of = |x: V| self.span_in(x, spans);
        let may_nan = |x: V| match x {
            V::Inst(j) => nan.get(j as usize).copied().unwrap_or(true),
            V::Const(_) => !self.const_finite(x),
            _ => true,
        };
        match &inst.op {
            Op::Load(_) if let Some(mem) = mem => self.load_span(i, spans, mem, |_| true),
            Op::Cast(Cast::Bitcast, x) => of(*x),
            Op::Cast(Cast::UiToFp, x) if float => {
                let bits = self.int_bits(self.type_of(*x)).unwrap_or(64);
                Span::new(0.0, 2f32.powi(bits as i32))
            }
            Op::Cast(Cast::SiToFp, x) if float => {
                let bits = self.int_bits(self.type_of(*x)).unwrap_or(64);
                let m = 2f32.powi(bits as i32 - 1);
                Span::new(-m, m)
            }
            Op::Bin(op, a, b) if float => match op {
                Bin::Add if more => of(*a).add_more(of(*b)),
                Bin::Add => of(*a).add(of(*b)),
                Bin::Sub => of(*a).sub(of(*b)),
                Bin::Mul if self.strip(*a) == self.strip(*b) => of(*a).square(),
                Bin::Mul if more => of(*a).within_unit(of(*b), of(*a).mul(of(*b))),
                Bin::Mul => of(*a).mul(of(*b)),
                Bin::SDiv | Bin::UDiv => of(*a).div(of(*b)),
                _ => Span::ANY,
            },
            // A float's sign or magnitude taken with a mask.
            Op::Bin(op @ (Bin::And | Bin::Or | Bin::Xor), a, b) if int32 => {
                let (x, k) = match (self.int_k(*a), self.int_k(*b)) {
                    (_, Some((32, k))) => (*a, k),
                    (Some((32, k)), _) => (*b, k),
                    _ => return Span::ANY,
                };
                match (op, k) {
                    (Bin::And, 0x7fff_ffff) => of(x).abs(),
                    (Bin::Xor, 0x8000_0000) => of(x).neg(),
                    (Bin::Or, 0x8000_0000) => of(x).abs().neg(),
                    _ => Span::ANY,
                }
            }
            Op::Select(c, a, b) if more => self.narrowed(*c, *a, *b, spans),
            Op::Select(_, a, b) => of(*a).hull(of(*b)),
            Op::Phi(incoming) => {
                let mut s: Option<Span> = None;
                for &(x, _) in incoming {
                    let o = of(x);
                    s = Some(s.map_or(o, |s| s.hull(o)));
                }
                s.unwrap_or(Span::ANY)
            }
            Op::Call(_, args) if float => {
                let Some((_, code)) = args.first().and_then(|a| self.int_k(*a)) else { return Span::ANY };
                match (code, &args[1..]) {
                    (6, [x]) => of(*x).abs(),
                    (7, [_]) => Span::new(0.0, 1.0),
                    (12 | 13, [_]) => Span::new(-1.0, 1.0).widen(APPROX),
                    (21, [x]) => {
                        let x = of(*x);
                        Span::new(x.lo.exp2(), x.hi.exp2()).widen(APPROX)
                    }
                    (22, [_]) => Span::new(0.0, 1.0),
                    (23, [x]) => {
                        let x = of(*x);
                        let lo = if x.lo >= f32::MIN_POSITIVE { x.lo.log2() } else { f32::NEG_INFINITY };
                        let hi = if x.hi > 0.0 { x.hi.log2() } else { f32::NEG_INFINITY };
                        Span::new(lo, hi).widen_abs(APPROX)
                    }
                    (24, [x]) => {
                        let x = of(*x);
                        Span::new(x.lo.max(0.0).sqrt(), x.hi.max(0.0).sqrt()).widen(APPROX)
                    }
                    (25, [x]) => {
                        let x = of(*x);
                        if x.lo >= f32::MIN_POSITIVE {
                            Span::new(1.0 / x.hi.sqrt(), 1.0 / x.lo.sqrt()).widen(APPROX)
                        } else {
                            Span::ANY
                        }
                    }
                    (26..=29, [x]) => {
                        let x = of(*x);
                        Span::new(x.lo.floor(), x.hi.ceil())
                    }
                    (35, [a, b]) => of(*a).max(of(*b), may_nan(*a), may_nan(*b)),
                    (36, [a, b]) => of(*a).min(of(*b), may_nan(*a), may_nan(*b)),
                    (46, [a, b, c]) if more && self.strip(*a) != self.strip(*b) => {
                        let p = self.product_span(*a, *b, spans).widen(APPROX);
                        of(*a).within_unit(of(*b), p).add_more(of(*c))
                    }
                    (46, [a, b, c]) => self.product_span(*a, *b, spans).widen(APPROX).add(of(*c)),
                    // The value of another lane.
                    (117 | 118 | 122 | 123, [x, ..]) => of(*x),
                    _ => Span::ANY,
                }
            }
            _ => Span::ANY,
        }
    }

    /// `a * b`'s span.
    fn product_span(&self, a: V, b: V, spans: &[Span]) -> Span {
        if self.strip(a) == self.strip(b) {
            self.span_in(a, spans).square()
        } else {
            self.span_in(a, spans).mul(self.span_in(b, spans))
        }
    }

    /// [`Module::nonfinite`] with [`Module::finite_ranges`]; and the spans
    /// it found ([`Module::spans`]). Marks only grow, so it ends; spans are
    /// made again when what may be no number grows.
    pub(crate) fn nonfinite_ranged(&self) -> (Vec<bool>, Vec<Span>) {
        let (nf, spans, _) = self.nonfinite_ranged_all();
        (nf, spans)
    }

    /// [`Module::nonfinite_ranged`], and which values may be no number
    /// (each of them among those that may not be finite).
    pub(crate) fn nonfinite_ranged_all(&self) -> (Vec<bool>, Vec<Span>, Vec<bool>) {
        let n = self.insts.len();
        // More proofs (`more`, `MUD_LEGACY_PROOFS`).
        let mem = self.finite_more.then(|| self.memory());
        let mem = mem.as_ref();
        let (mut nf, mut nan) = (vec![false; n], vec![false; n]);
        let mut spans = self.spans(&nan, mem);
        loop {
            let (mut changed, mut nan_changed) = (false, false);
            for i in 0..n {
                if !nf[i] && self.may_be_nonfinite(i, &nf, mem) && !self.ranged_finite(i, &nf, &nan, &spans) {
                    nf[i] = true;
                    changed = true;
                }
                if nf[i] && !nan[i] && self.may_be_nan(i, &nf, &nan, &spans) {
                    nan[i] = true;
                    changed = true;
                    nan_changed = true;
                }
            }
            if !changed {
                return (nf, spans, nan);
            }
            if nan_changed {
                spans = self.spans(&nan, mem);
            }
        }
    }

    /// Instruction `i` is finite by its operands' spans (see the module's
    /// notes).
    fn ranged_finite(&self, i: usize, nf: &[bool], nan: &[bool], spans: &[Span]) -> bool {
        let inst = &self.insts[i];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        let int32 = matches!(self.types[inst.ty.0 as usize], TypeDef::Int(32));
        if !float && !int32 {
            return false;
        }
        let bad = |x: V| !self.finite_data(x, nf);
        let sp = |x: V| self.span_in(x, spans);
        match &inst.op {
            Op::Bin(Bin::SDiv | Bin::UDiv, a, b) if float && !bad(*a) && !bad(*b) && sp(*b).away_from_zero() => {
                return true;
            }
            Op::Call(_, args) if float => {
                let code = args.first().and_then(|a| self.int_k(*a)).map(|k| k.1);
                match (code, &args[1..]) {
                    (Some(23 | 25), [x]) if !bad(*x) && sp(*x).lo >= f32::MIN_POSITIVE => return true,
                    (Some(24), [x]) if !bad(*x) && sp(*x).lo >= 0.0 => return true,
                    _ => {}
                }
            }
            _ => {}
        }
        spans[i].finite() && !self.may_be_nan(i, nf, nan, spans)
    }

    /// Whether instruction `i`'s value may be no number, given which values
    /// may not be finite (`nf`) and which may be no number (`nan`).
    fn may_be_nan(&self, i: usize, nf: &[bool], nan: &[bool], spans: &[Span]) -> bool {
        let inst = &self.insts[i];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        let m = |x: V| match x {
            V::Inst(j) => nan.get(j as usize).copied().unwrap_or(true),
            V::Const(_) => !self.const_finite(x),
            _ => true,
        };
        let inf = |x: V| !self.finite_data(x, nf);
        let sp = |x: V| self.span_in(x, spans);
        let pinf = |x: V| inf(x) && sp(x).hi == f32::INFINITY;
        let ninf = |x: V| inf(x) && sp(x).lo == f32::NEG_INFINITY;
        let sum = |a: V, b: V| m(a) || m(b) || pinf(a) && ninf(b) || ninf(a) && pinf(b);
        // (`MUD_LEGACY_SCRUB`, `scrub`: a value times itself is no number only
        // where it is, an infinity squared being an infinity, never 0 times one;
        // so are the squares a length's sum is made of. Behind the switch: what
        // may be no number moves the spans, and so the translations.)
        let square = |a: V, b: V| self.legacy_scrub && self.strip(a) == self.strip(b);
        let product = |a: V, b: V| {
            m(a) || m(b) || !square(a, b) && (inf(a) && sp(b).has_zero() || inf(b) && sp(a).has_zero())
        };
        match &inst.op {
            Op::Cast(Cast::Bitcast, x) => m(*x),
            Op::Cast(_, _) => false,
            Op::Bin(Bin::Add, a, b) if float => sum(*a, *b),
            Op::Bin(Bin::Sub, a, b) if float => m(*a) || m(*b) || pinf(*a) && pinf(*b) || ninf(*a) && ninf(*b),
            Op::Bin(Bin::Mul, a, b) if float => product(*a, *b),
            Op::Bin(Bin::SDiv | Bin::UDiv, a, b) if float => {
                m(*a) || m(*b) || sp(*a).has_zero() && sp(*b).has_zero() || inf(*a) && inf(*b)
            }
            Op::Bin(_, _, _) if float => true,
            // A sign or magnitude taken with a mask.
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => match (self.int_k(*a), self.int_k(*b)) {
                (_, Some(_)) => m(*a),
                (Some(_), _) => m(*b),
                _ => true,
            },
            Op::Bin(_, _, _) => false,
            // A legacy product: 0 where a factor is 0, so no number only
            // where a factor is.
            Op::Select(_, _, p) if self.legacy.contains(&(i as u32)) => match *p {
                V::Inst(j) => match self.insts[j as usize].op {
                    Op::Bin(Bin::Mul, a, b) => m(a) || m(b),
                    _ => m(*p),
                },
                _ => m(*p),
            },
            Op::Select(_, a, b) => m(*a) || m(*b),
            Op::Phi(incoming) => incoming.is_empty() || incoming.iter().any(|&(x, _)| m(x)),
            Op::Call(_, args) => {
                let Some((_, code)) = args.first().and_then(|a| self.int_k(*a)) else { return true };
                match (code, &args[1..]) {
                    (4 | 137 | 89 | 90 | 91, _) => false,
                    (117 | 118 | 122 | 123, [x, ..]) => m(*x),
                    (7, [_]) => false,
                    (35 | 36, [a, b]) => m(*a) && m(*b),
                    (6 | 21 | 26..=29 | 130 | 131, [x]) => m(*x),
                    // A fraction, cosine or sine of an infinity.
                    (22 | 12 | 13, [x]) => m(*x) || inf(*x),
                    // Square roots and logarithms of what may be below 0.
                    (23..=25, [x]) => m(*x) || sp(*x).lo < 0.0,
                    (46, [a, b, c]) => {
                        let p = self.product_span(*a, *b, spans);
                        let p_inf = inf(*a) || inf(*b);
                        product(*a, *b)
                            || m(*c)
                            || p_inf && p.hi == f32::INFINITY && ninf(*c)
                            || p_inf && p.lo == f32::NEG_INFINITY && pinf(*c)
                    }
                    _ => true,
                }
            }
            _ => true,
        }
    }

    /// With [`Module::finite_ranges`]: `x` is never 0 by its span (from the
    /// spans [`Module::legacy_product`] keeps).
    pub(crate) fn never_zero(&self, x: V, spans: &[Span]) -> bool {
        !self.span_in(x, spans).has_zero()
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Term, pred};
    use super::*;

    #[test]
    fn spans_widen_and_snap_as_the_card_may_round() {
        let s = Span::new(1e-6, 2.0).widen(REL);
        assert!(s.lo < 1e-6 && s.lo > 0.99e-6 && s.hi > 2.0);
        // A positive end below the smallest normal float is 0.
        assert_eq!(Span::new(1e-40, 1.0).lo, 0.0);
        assert_eq!(Span::new(-1.0, -1e-40).hi, 0.0);
        // 0 times an infinity is passed over; the other pairs bound it.
        let p = Span::new(0.0, 1.0).mul(Span::new(2.0, f32::INFINITY));
        assert_eq!((p.lo, p.hi), (0.0, f32::INFINITY));
        assert_eq!(Span::new(0.0, 0.0).mul(Span::new(f32::INFINITY, f32::INFINITY)), Span::ANY);
        // A division only by a value kept away from 0.
        assert_eq!(Span::new(1.0, 2.0).div(Span::new(0.0, 1.0)), Span::ANY);
        let q = Span::new(1.0, 2.0).div(Span::new(-4.0, -2.0));
        assert!(q.lo < -0.99 && q.lo >= -1.01 && q.hi > -0.26 && q.hi <= -0.24);
        // A maximum with what may be no number keeps only the other's bound.
        let x = Span::ANY;
        let k = Span::at(0.5);
        assert_eq!(x.max(k, true, false).lo, 0.5);
        assert_eq!(x.max(k, true, true).lo, f32::NEG_INFINITY);
        assert_eq!(Span::new(-3.0, 2.0).abs(), Span { lo: 0.0, hi: 3.0 });
        assert!(Span::new(-1.0, 1.0).has_zero() && !Span::new(1e-3, 1.0).has_zero());
        assert!(Span::new(1e-3, 1.0).away_from_zero() && !Span::new(1e-39, 1.0).away_from_zero());
    }

    /// A module whose `main` reads two inputs, `x` and `y`, and the `dx.op`
    /// functions the cases below call.
    struct Ops {
        m: Module,
        b: usize,
        x: V,
        y: V,
        unary: V,
        binary: V,
        tertiary: V,
    }

    fn ops() -> Ops {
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
        Ops {
            m,
            b,
            x,
            y,
            unary,
            binary,
            tertiary,
        }
    }

    impl Ops {
        fn k(&mut self, x: f32) -> V {
            self.m.f32(x.to_bits())
        }
        fn un(&mut self, code: u32, x: V) -> V {
            let op = self.m.i32(code);
            self.m.call(self.b, self.unary, vec![op, x])
        }
        fn bi(&mut self, code: u32, x: V, y: V) -> V {
            let op = self.m.i32(code);
            self.m.call(self.b, self.binary, vec![op, x, y])
        }
        fn mad(&mut self, a: V, b: V, c: V) -> V {
            let op = self.m.i32(46);
            self.m.call(self.b, self.tertiary, vec![op, a, b, c])
        }
        fn bin(&mut self, op: Bin, a: V, b: V) -> V {
            self.m.bin(self.b, op, a, b)
        }
        /// A legacy product as the lowering makes it with `data`.
        fn legacy(&mut self, a: V, b: V) -> V {
            let zero = self.k(0.0);
            let m = self.bin(Bin::Mul, a, b);
            let ta = self.m.cmp(self.b, pred::OEQ, a, zero);
            let tb = self.m.cmp(self.b, pred::OEQ, b, zero);
            let t = self.bin(Bin::Or, ta, tb);
            let s = self.m.select(self.b, t, zero, m);
            let V::Inst(i) = s else { unreachable!() };
            self.m.legacy.insert(i);
            s
        }
    }

    #[test]
    fn ranges_prove_more_values_finite_and_keep_unsafe_ones_marked() {
        let mut o = ops();
        let (x, y) = (o.x, o.y);
        let (one, half, two_two, eps, neg_eps) = (o.k(1.0), o.k(0.5), o.k(2.2), o.k(1e-4), o.k(-1e-4));

        // 1 / (1 - 0.5 * saturate(x)): the divisor is at least 0.5.
        let sat = o.un(7, x);
        let half_sat = o.bin(Bin::Mul, half, sat);
        let d = o.bin(Bin::Sub, one, half_sat);
        let q = o.bin(Bin::SDiv, one, d);
        // 1 / min(-abs(x), -1e-4): a divisor kept below 0.
        let ax = o.un(6, x);
        let zero = o.k(0.0);
        let nax = o.bin(Bin::Sub, zero, ax);
        let below = o.bi(36, nax, neg_eps);
        let qn = o.bin(Bin::SDiv, one, below);
        // pow(saturate(x), 2.2) = exp2(2.2 * log2(saturate(x))): log2 may be
        // an infinitely small number, and exp2 of it is 0.
        let lg = o.un(23, sat);
        let p = o.legacy(two_two, lg);
        let pw = o.un(21, p);
        // Its product with an input needs no test.
        let lit = o.legacy(pw, y);
        // max(log2(saturate(x)), -10): finite.
        let ten = o.k(-10.0);
        let lgm = o.bi(35, lg, ten);
        // rsqrt(fma(y, y, 1e-4)) as a multiply-add: the old rules have it too.
        let ss = o.mad(y, y, eps);
        let rs = o.un(25, ss);
        // A join of two clamped values, divided by.
        let jb = o.m.new_block();
        let f32t = o.m.float();
        let ph = o.m.phi(jb, f32t);
        let c1 = o.bi(35, x, eps);
        let c2 = o.k(3.0);
        o.m.set_phi(ph, vec![(c1, o.b), (c2, o.b)]);
        let qj = o.m.bin(jb, Bin::SDiv, one, ph);

        // Unsafe: 1 / x, rsqrt(x * x), exp2(x), log2(x), pow(y, 2.2),
        // exp2 of a product of an input and log2 (the input may be below 0).
        let qx = o.bin(Bin::SDiv, one, x);
        let xx = o.bin(Bin::Mul, x, x);
        let rxx = o.un(25, xx);
        let ex = o.un(21, x);
        let lx = o.un(23, x);
        let ly = o.un(23, y);
        let py = o.legacy(two_two, ly);
        let pwy = o.un(21, py);
        let pin = o.legacy(y, lg);
        let epin = o.un(21, pin);
        o.m.terminate(o.b, Term::Br(jb));
        o.m.terminate(jb, Term::Ret);

        let (nf, spans) = o.m.nonfinite_ranged();
        let finite = |v: V| o.m.finite_data(v, &nf);
        for (v, what) in [
            (q, "1 / (1 - 0.5 * saturate(x))"),
            (qn, "1 / min(-abs(x), -1e-4)"),
            (pw, "pow(saturate(x), 2.2)"),
            (lit, "pow(saturate(x), 2.2) * y"),
            (lgm, "max(log2(saturate(x)), -10)"),
            (rs, "rsqrt(fma(y, y, 1e-4))"),
            (qj, "1 / join(max(x, 1e-4), 3)"),
        ] {
            assert!(finite(v), "{what} should be finite");
        }
        for (v, what) in [
            (qx, "1 / x"),
            (rxx, "rsqrt(x * x)"),
            (ex, "exp2(x)"),
            (lx, "log2(x)"),
            (pwy, "pow(y, 2.2)"),
            (epin, "exp2(y * log2(saturate(x)))"),
            (lg, "log2(saturate(x))"),
        ] {
            assert!(!finite(v), "{what} may not be finite");
        }
        // The old rules alone find fewer.
        let old = o.m.nonfinite_plain();
        assert!(!o.m.finite_data(q, &old) && !o.m.finite_data(pw, &old) && !o.m.finite_data(qj, &old));
        // Spans: what a factor may be.
        assert!(o.m.never_zero(d, &spans) && o.m.never_zero(below, &spans));
        assert!(!o.m.never_zero(sat, &spans) && !o.m.never_zero(x, &spans));
        let s = o.m.span_in(pw, &spans);
        assert!(s.lo == 0.0 && s.hi >= 1.0 && s.hi < 1.01, "{s:?}");
    }

    /// A value of the evaluator below.
    #[derive(Clone, Copy)]
    enum Val {
        F(f32),
        B(bool),
        None,
    }

    /// Runs a program of one block on `inputs` as IEEE arithmetic does
    /// (`fused`: multiply-adds fused); says whether a sum, product or
    /// quotient of finite values overflowed (what `MUD_LEGACY_MUL=data`
    /// takes not to happen).
    fn run(m: &Module, inputs: &[f32], fused: bool) -> (Vec<Val>, bool) {
        let mut vals = vec![Val::None; m.insts.len()];
        let mut overflowed = false;
        let get = |vals: &[Val], v: V| match v {
            V::Inst(i) => vals[i as usize],
            V::Const(_) => m.float_k(v).map_or(Val::None, Val::F),
            _ => Val::None,
        };
        let f = |vals: &[Val], v: V| match get(vals, v) {
            Val::F(x) => x,
            _ => panic!("not a float"),
        };
        for i in 0..m.insts.len() {
            let mut ov = |a: f32, b: f32, r: f32| {
                if a.is_finite() && b.is_finite() && r.is_infinite() {
                    overflowed = true;
                }
                r
            };
            vals[i] = match &m.insts[i].op {
                Op::Bin(op, a, b) => match (get(&vals, *a), get(&vals, *b)) {
                    (Val::F(x), Val::F(y)) => Val::F(match op {
                        Bin::Add => ov(x, y, x + y),
                        Bin::Sub => ov(x, y, x - y),
                        Bin::Mul => ov(x, y, x * y),
                        Bin::SDiv => ov(x, y, x / y),
                        _ => unreachable!(),
                    }),
                    (Val::B(x), Val::B(y)) if *op == Bin::Or => Val::B(x || y),
                    _ => unreachable!(),
                },
                Op::Cmp(p, a, b) => {
                    let (x, y) = (f(&vals, *a), f(&vals, *b));
                    Val::B(if *p == pred::OEQ { x == y } else { x < y })
                }
                Op::Select(c, a, b) => match get(&vals, *c) {
                    Val::B(true) => get(&vals, *a),
                    _ => get(&vals, *b),
                },
                Op::Call(_, args) => {
                    let code = m.int_k(args[0]).unwrap().1;
                    if code == 4 {
                        Val::F(inputs[m.int_k(args[1]).unwrap().1 as usize])
                    } else {
                        let x = f(&vals, args[1]);
                        Val::F(match code {
                            6 => x.abs(),
                            7 => {
                                if x.is_nan() {
                                    0.0
                                } else {
                                    x.clamp(0.0, 1.0)
                                }
                            }
                            12 => x.cos(),
                            13 => x.sin(),
                            21 => x.exp2(),
                            22 => x - x.floor(),
                            23 => x.log2(),
                            24 => x.sqrt(),
                            25 => 1.0 / x.sqrt(),
                            26 => x.round_ties_even(),
                            27 => x.floor(),
                            28 => x.ceil(),
                            29 => x.trunc(),
                            35 => x.max(f(&vals, args[2])),
                            36 => x.min(f(&vals, args[2])),
                            46 => {
                                let (y, z) = (f(&vals, args[2]), f(&vals, args[3]));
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
        }
        (vals, overflowed)
    }

    /// Random programs of float arithmetic and `dx.op` calls on two inputs:
    /// on every pair of inputs where nothing overflows, each value lies in
    /// its span (or is no number), and what is found finite is.
    #[test]
    fn spans_and_marks_hold_for_random_programs_on_any_inputs() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let consts = [0.0f32, 1.0, -1.0, 0.5, 2.2, 1e-4, -1e-4, 3.0, 126.0, -10.0, 1e6];
        let unary = [6u32, 7, 12, 13, 21, 22, 23, 24, 25, 26, 27, 28, 29];
        let inputs = [0.0f32, -0.0, 1.0, -1.0, 0.25, -3.5, 1e-3, 70.0, -100.0, 1e-30, 2e-38];
        let (mut checked, mut proven, mut by_ranges) = (0usize, 0usize, 0usize);
        for _ in 0..300 {
            let mut o = ops();
            let mut pool = vec![o.x, o.y];
            for &k in &consts {
                pool.push(o.k(k));
            }
            for _ in 0..30 {
                let a = pool[rnd(pool.len() as u64) as usize];
                let b = pool[rnd(pool.len() as u64) as usize];
                let v = match rnd(9) {
                    0 => o.bin(Bin::Add, a, b),
                    1 => o.bin(Bin::Sub, a, b),
                    2 => {
                        let b = if rnd(3) == 0 { a } else { b };
                        o.bin(Bin::Mul, a, b)
                    }
                    3 => o.bin(Bin::SDiv, a, b),
                    4 => o.legacy(a, b),
                    5 => {
                        let code = unary[rnd(unary.len() as u64) as usize];
                        o.un(code, a)
                    }
                    6 => {
                        let code = 35 + rnd(2) as u32;
                        o.bi(code, a, b)
                    }
                    7 => {
                        let b = if rnd(3) == 0 { a } else { b };
                        let c = pool[rnd(pool.len() as u64) as usize];
                        o.mad(a, b, c)
                    }
                    _ => {
                        let c = pool[rnd(pool.len() as u64) as usize];
                        let d = pool[rnd(pool.len() as u64) as usize];
                        let t = o.m.cmp(o.b, pred::OLT, c, d);
                        o.m.select(o.b, t, a, b)
                    }
                };
                pool.push(v);
            }
            o.m.terminate(o.b, Term::Ret);
            let (nf, spans) = o.m.nonfinite_ranged();
            let old = o.m.nonfinite_plain();
            for &x in &inputs {
                for &y in &inputs {
                    for fused in [false, true] {
                        let (vals, overflowed) = run(&o.m, &[x, y], fused);
                        if overflowed {
                            continue;
                        }
                        for (i, v) in vals.iter().enumerate() {
                            let Val::F(v) = *v else { continue };
                            checked += 1;
                            let s = spans[i];
                            assert!(v.is_nan() || s.lo <= v && v <= s.hi, "inst {i} = {v} outside {s:?} (x {x}, y {y})");
                            if !nf[i] {
                                proven += 1;
                                by_ranges += usize::from(old[i]);
                                assert!(v.is_finite(), "inst {i} = {v} found finite (x {x}, y {y})");
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 500_000 && proven > checked / 4 && by_ranges > 0, "{checked} values, {proven} found finite, {by_ranges} by ranges alone");
    }

    /// `MUD_LEGACY_IMAGES`: a texel (a texture load's component) is taken to
    /// be finite only without the switch; a constant buffer's word and an
    /// input stay finite either way, and so does a legacy product of two of
    /// them. A product with a texel loses its zero test only without it.
    #[test]
    fn texels_are_not_taken_to_be_finite_with_the_images_switch() {
        for images in [false, true] {
            let mut o = ops();
            o.m.image_reads_nonfinite = images;
            let (i32t, f32t) = (o.m.int(32), o.m.float());
            let ret = o.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
            let load_ty = o.m.func_ty(ret, vec![i32t, i32t, i32t]);
            let texture_load = o.m.function("dx.op.textureLoad.f32", load_ty, Some(Attr::ReadOnly), false);
            let cbuffer_load = o.m.function("dx.op.cbufferLoadLegacy.f32", load_ty, Some(Attr::ReadOnly), false);
            let (k66, k59, zero) = (o.m.i32(66), o.m.i32(59), o.m.i32(0));
            let t = o.m.call(o.b, texture_load, vec![k66, zero, zero]);
            let texel = o.m.extract(o.b, t, 0);
            let cb = o.m.call(o.b, cbuffer_load, vec![k59, zero, zero]);
            let word = o.m.extract(o.b, cb, 0);
            let (x, y) = (o.x, o.y);
            let with_texel = o.legacy(texel, x);
            let of_data = o.legacy(word, y);
            o.m.blocks[o.b].term = Some(Term::Ret);
            let nf = o.m.nonfinite();
            let finite = |v: V| o.m.finite_data(v, &nf);
            assert_eq!(finite(texel), !images, "a texel, images {images}");
            assert!(finite(word) && finite(x), "a constant and an input, images {images}");
            let V::Inst(wt) = with_texel else { unreachable!() };
            let V::Inst(wd) = of_data else { unreachable!() };
            let mut changed = false;
            // A product of a constant's word and an input: no test either way.
            assert!(o.m.legacy_product(wd, &mut changed).is_some(), "the product of a constant and an input, images {images}");
            let dropped = o.m.legacy_product(wt, &mut changed);
            if images {
                // The input's test stays: 0 times a texel that is an
                // infinity is 0.
                assert!(dropped.is_none() && changed, "the product with a texel kept its test");
                let Op::Select(cond, _, _) = o.m.insts[wt as usize].op else { panic!("no select left") };
                let V::Inst(ci) = cond else { panic!("no test") };
                assert!(matches!(o.m.insts[ci as usize].op, Op::Cmp(_, v, _) if v == x), "the test is the input's");
            } else {
                assert!(dropped.is_some(), "the product with a texel lost its test");
            }
        }
    }
}
