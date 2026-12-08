//! Legacy products (`v_mul_legacy_f32` and its kin, 0 times anything is 0)
//! with `LARP_LEGACY_MUL=data` (off unless set; `emit::lower`
//! `legacy_mul_data`). Ported from Mudskipper (`mudskipper-shader`
//! `emit/bitcode/opt.rs`, `MUD_LEGACY_MUL=data`, GPL-3.0-or-later, as
//! this; plan-hardware-unlocks step 4.4), without its ranges and further
//! proofs (`MUD_LEGACY_RANGES`, `MUD_LEGACY_PROOFS`).
//!
//! The lowering writes such a product as `select(a == 0 || b == 0, 0, a * b)`
//! and lists the select ([`Module::legacy`]). Once every join is known, the
//! clean-up ([`Module::legacy_product`]) drops a factor's test where the
//! other factor is finite: if `a` is 0 and `b` finite, `a * b` is a zero
//! too (the sign may differ), so only a factor that may be an infinity or no
//! number needs the other's test. Finite is [`Module::bounded_late`] (exact),
//! and with [`Module::finite_reads`] also [`Module::finite_data`]: what the
//! program reads (memory, constants, inputs) is taken to be finite, as are
//! sums and products of finite values. That is the approximation: 0 times an
//! infinity or no number the program computes (a reciprocal of 0, a
//! logarithm of 0) is still 0; 0 times one it reads is not. Mudskipper
//! measured -1.46 ms a frame with it on an RX 7900 XTX.

use super::super::{Bin, Cast, Const, Module, Op, TypeDef, V, pred};

impl Module {
    /// A float constant's value: a float constant, or the bitcast of an
    /// integer constant.
    pub(crate) fn legacy_float_k(&self, v: V) -> Option<f32> {
        let (v, cast) = match v {
            V::Inst(i) => match self.insts[i as usize].op {
                Op::Cast(Cast::Bitcast, x) => (x, true),
                _ => return None,
            },
            _ => (v, false),
        };
        let V::Const(i) = v else { return None };
        match &self.consts[i as usize].1 {
            Const::Float(bits) if !cast => Some(f32::from_bits(*bits)),
            Const::Int(_) if cast => {
                let (bits, x) = self.int_k(v)?;
                (bits == 32).then_some(f32::from_bits(x as u32))
            }
            _ => None,
        }
    }

    /// For a float that is a number and not an infinity whatever the program
    /// reads: a power of two its magnitude does not pass.
    pub(crate) fn bounded(&self, v: V, depth: u32) -> Option<f32> {
        self.bounded_in(v, depth, false)
    }

    /// [`Module::bounded`]; `joins`: through joins (a register's join is of
    /// integers, read as a float by a cast).
    fn bounded_in(&self, v: V, depth: u32, joins: bool) -> Option<f32> {
        if let Some(k) = self.legacy_float_k(v) {
            return k.is_finite().then(|| k.abs().max(1e-30).log2().ceil());
        }
        let V::Inst(i) = v else { return None };
        let depth = depth.checked_sub(1)?;
        let of = |v: V| self.bounded_in(v, depth, joins);
        if joins && !matches!(self.types[self.type_of(v).0 as usize], TypeDef::Float) {
            // An integer register: only as the bits of a float it holds.
            return match &self.insts[i as usize].op {
                Op::Phi(incoming) if !incoming.is_empty() => {
                    let mut most = f32::MIN;
                    for &(x, _) in incoming {
                        most = most.max(of(x)?);
                    }
                    Some(most)
                }
                Op::Cast(Cast::Bitcast, x) if matches!(self.types[self.type_of(*x).0 as usize], TypeDef::Float) => of(*x),
                Op::Select(_, a, b) => Some(of(*a)?.max(of(*b)?)),
                _ => None,
            };
        }
        if joins {
            match &self.insts[i as usize].op {
                Op::Phi(incoming) if !incoming.is_empty() => {
                    let mut most = f32::MIN;
                    for &(x, _) in incoming {
                        most = most.max(of(x)?);
                    }
                    return Some(most);
                }
                Op::Cast(Cast::Bitcast, x) => {
                    // A float kept in an integer register, or such a register read.
                    if let Some(b) = of(*x) {
                        return Some(b);
                    }
                }
                _ => {}
            }
        }
        // (A power that overflows, or might with rounding, is no bound.)
        let held = |b: f32| (b < 126.0).then_some(b);
        match &self.insts[i as usize].op {
            Op::Cast(Cast::UiToFp | Cast::SiToFp, _) => Some(32.0),
            Op::Cast(Cast::Bitcast, x) => match *x {
                V::Inst(j) => match self.insts[j as usize].op {
                    Op::Cast(Cast::Bitcast, y) if self.type_of(y) == self.type_of(v) => of(y),
                    _ => None,
                },
                _ => None,
            },
            Op::Bin(Bin::Mul, a, b) => held(of(*a)? + of(*b)?),
            Op::Bin(Bin::Add | Bin::Sub, a, b) => held(of(*a)?.max(of(*b)?) + 1.0),
            Op::Bin(Bin::SDiv | Bin::UDiv, a, b) => {
                let k = self.legacy_float_k(*b).filter(|k| k.is_finite() && *k != 0.0)?;
                held(of(*a)? - k.abs().log2().floor() + 1.0)
            }
            Op::Select(_, a, b) => Some(of(*a)?.max(of(*b)?)),
            Op::Call(_, args) => {
                let (_, code) = self.int_k(*args.first()?)?;
                match (code, &args[1..]) {
                    // Saturated, a fraction, a cosine or sine (of a number).
                    (7, [_]) => Some(0.0),
                    (6, [x]) => of(*x),
                    (22 | 12 | 13, [x]) => of(*x).map(|_| 0.0),
                    (21, [x]) => of(*x).and_then(|e| (e <= 6.0).then(|| 2.0f32.powf(e).ceil().max(0.0))),
                    (24, [x]) => {
                        let e = of(*x)?;
                        self.exact_nonneg(*x, depth, joins).then(|| (e * 0.5).ceil())
                    }
                    (26..=29, [x]) => held(of(*x)? + 1.0),
                    // Of two numbers; or one of them the other way round: the
                    // minimum (36) of a constant and a maximum of another.
                    (35 | 36, [a, b]) => match (of(*a), of(*b)) {
                        (Some(x), Some(y)) => Some(x.max(y)),
                        _ => {
                            let other = if code == 35 { 36 } else { 35 };
                            let (inner, k) = if self.legacy_float_k(*b).is_some() { (*a, *b) } else { (*b, *a) };
                            let k = self.legacy_float_k(k).and_then(|_| of(k))?;
                            let V::Inst(j) = self.strip(inner) else { return None };
                            let Op::Call(_, inner) = &self.insts[j as usize].op else { return None };
                            let (_, code) = self.int_k(*inner.first()?)?;
                            let low = inner[1..].iter().find(|x| self.legacy_float_k(**x).is_some())?;
                            (code == other).then_some(())?;
                            Some(k.max(of(*low)?))
                        }
                    },
                    (46, [a, b, c]) => held((of(*a)? + of(*b)?).max(of(*c)?) + 1.0),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether `v` (already known finite by [`Module::bounded_in`]) is
    /// guaranteed `>= 0.0` (exact, no approximations).
    fn exact_nonneg(&self, v: V, depth: u32, joins: bool) -> bool {
        if let Some(k) = self.legacy_float_k(v) {
            return k.is_finite() && k >= 0.0;
        }
        let Some(depth) = depth.checked_sub(1) else { return false };
        let V::Inst(i) = self.strip(v) else { return false };
        let inst = &self.insts[i as usize];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        match &inst.op {
            Op::Cast(Cast::UiToFp, _) => true,
            Op::Bin(Bin::Add, a, b) if float => {
                self.exact_nonneg(*a, depth, joins) && self.exact_nonneg(*b, depth, joins)
            }
            Op::Bin(Bin::Mul, a, b) if float => {
                (self.strip(*a) == self.strip(*b) && self.bounded_in(*a, depth, joins).is_some())
                    || (self.exact_nonneg(*a, depth, joins) && self.exact_nonneg(*b, depth, joins))
            }
            Op::Select(_, a, b) if float => {
                self.exact_nonneg(*a, depth, joins) && self.exact_nonneg(*b, depth, joins)
            }
            Op::Call(_, args) => {
                let Some((_, code)) = args.first().and_then(|a| self.int_k(*a)) else { return false };
                match (code, &args[1..]) {
                    (7, [_]) => true,
                    (6 | 22, [x]) => self.bounded_in(*x, depth, joins).is_some(),
                    (21, [x]) => self.bounded_in(*x, depth, joins).is_some_and(|e| e <= 6.0),
                    (24, [x]) => self.bounded_in(*x, depth, joins).is_some() && self.exact_nonneg(*x, depth, joins),
                    (35, [a, b]) => {
                        (self.exact_nonneg(*a, depth, joins) && self.bounded_in(*b, depth, joins).is_some())
                            || (self.exact_nonneg(*b, depth, joins) && self.bounded_in(*a, depth, joins).is_some())
                    }
                    (36, [a, b]) => self.exact_nonneg(*a, depth, joins) && self.exact_nonneg(*b, depth, joins),
                    (46, [a, b, c]) => {
                        self.exact_nonneg(*c, depth, joins)
                            && ((self.strip(*a) == self.strip(*b) && self.bounded_in(*a, depth, joins).is_some())
                                || (self.exact_nonneg(*a, depth, joins) && self.exact_nonneg(*b, depth, joins)))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// A legacy product's select ([`Module::legacy`]),
    /// `select(a == 0 || b == 0, 0, a * b)`, now that every join is known:
    /// the product where both factors are finite, a test of `a` alone where
    /// `b` is (if `a` is 0 the product is 0 whatever `b` is; if not, `a * b`
    /// is the legacy product, an infinity or no number of `b` included), and
    /// likewise of `b`. Finite is [`Module::bounded_late`], and with
    /// [`Module::finite_reads`] also [`Module::finite_data`].
    pub(super) fn legacy_product(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let Op::Select(cond, zero, m) = self.insts[i as usize].op else { return None };
        if self.legacy_float_k(zero) != Some(0.0) {
            return None;
        }
        let V::Inst(mi) = m else { return None };
        let Op::Bin(Bin::Mul, a, b) = self.insts[mi as usize].op else { return None };
        let test_of = |s: &Self, c: V, x: V| match c {
            V::Inst(ci) => matches!(s.insts[ci as usize].op,
                Op::Cmp(p, y, k) if p == pred::OEQ && y == x && s.legacy_float_k(k) == Some(0.0)),
            _ => false,
        };
        // (Only the form the lowering makes, or one test left of it.)
        let (ta, tb) = match cond {
            V::Inst(ci) => match self.insts[ci as usize].op {
                Op::Bin(Bin::Or, x, y) if test_of(self, x, a) && test_of(self, y, b) => (Some(x), Some(y)),
                _ if test_of(self, cond, a) => (Some(cond), None),
                _ if test_of(self, cond, b) => (None, Some(cond)),
                _ => return None,
            },
            _ => return None,
        };
        if self.finite_reads && self.nonfinite_cache.is_none() {
            self.nonfinite_cache = Some(self.nonfinite());
        }
        let nf = self.nonfinite_cache.as_deref().unwrap_or(&[]);
        let finite = |x: V| self.bounded_late(x) || self.finite_reads && self.finite_data(x, nf);
        let (fa, fb) = (finite(a), finite(b));
        if fa && fb {
            return Some(m);
        }
        let keep = match (fa, fb, ta, tb) {
            (true, _, Some(t), Some(_)) => t,
            (_, true, Some(_), Some(t)) => t,
            _ => return None,
        };
        self.insts[i as usize].op = Op::Select(keep, zero, m);
        *changed = true;
        None
    }

    /// [`Module::bounded`], through joins whose values are all bounded (none
    /// of a loop: a join met again on the way is no bound).
    pub(crate) fn bounded_late(&self, v: V) -> bool {
        self.bounded_in(v, 12, true).is_some()
    }

    /// Whether the 32-bit value `v` (a float, or an integer whose bits are
    /// read as one) is a number and not an infinity when everything the
    /// program reads is: what memory, constants and inputs hold, and what
    /// other lanes send, is taken to be finite, and so are sums and products
    /// of finite values (no overflow). Only what the program makes itself can
    /// be an infinity or no number: a quotient, a reciprocal square root, a
    /// logarithm or a square root of what may be 0 or below, a power, the
    /// registers it keeps in arrays. A saturation and a clamp between two
    /// constants are numbers whatever they are given; a component times the
    /// reciprocal length of its vector is taken to be one (no underflow: the
    /// length is 0 only where the component is, and the legacy product is 0).
    /// 16-bit arithmetic is as finite as what it is given (no overflow).
    /// (`LARP_LEGACY_MUL=data`, an approximation; [`Module::bounded`] is
    /// the exact test.) `nonfinite`: [`Module::nonfinite`].
    pub(crate) fn finite_data(&self, v: V, nonfinite: &[bool]) -> bool {
        match v {
            V::Inst(i) => !nonfinite.get(i as usize).copied().unwrap_or(true),
            V::Const(_) => self.const_finite(v),
            _ => false,
        }
    }

    /// A constant's value, or its bits read as a float, is finite.
    fn const_finite(&self, v: V) -> bool {
        if let Some(k) = self.legacy_float_k(v) {
            return k.is_finite();
        }
        self.int_k(v).is_some_and(|(bits, x)| bits != 32 || f32::from_bits(x as u32).is_finite())
    }

    /// Per instruction: whether its value may be an infinity or no number in
    /// [`Module::finite_data`]'s sense. Taken to be finite at first, then
    /// marked where an operand or the operation itself may not be, until
    /// nothing changes (so a loop's join stays finite only if each step is).
    /// Joins must be complete.
    pub(crate) fn nonfinite(&self) -> Vec<bool> {
        let mut nf = vec![false; self.insts.len()];
        loop {
            let mut changed = false;
            for i in 0..self.insts.len() {
                if !nf[i] && self.may_be_nonfinite(i, &nf) {
                    nf[i] = true;
                    changed = true;
                }
            }
            if !changed {
                return nf;
            }
        }
    }

    fn may_be_nonfinite(&self, i: usize, nf: &[bool]) -> bool {
        let inst = &self.insts[i];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        let bad = |x: V| !self.finite_data(x, nf);
        match &inst.op {
            Op::Cast(Cast::Bitcast, x) => bad(*x),
            // Integers made from floats or other integers, and floats from
            // integers.
            Op::Cast(_, _) => false,
            Op::Bin(Bin::SDiv | Bin::UDiv, a, b) if float => {
                // (A quotient by a constant that is not zero, or by a value
                // kept above 0, of a number.)
                let by = self.legacy_float_k(*b).is_some_and(|k| k != 0.0 && k.is_finite())
                    || self.floor(*b, nf).is_some_and(|f| f > 0.0);
                !by || bad(*a)
            }
            Op::Bin(Bin::Add | Bin::Sub | Bin::Mul, a, b) if float => bad(*a) || bad(*b),
            Op::Bin(_, _, _) if float => true,
            // A sign or magnitude taken with a mask keeps an infinity.
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => match (self.int_k(*a), self.int_k(*b)) {
                (_, Some(_)) => bad(*a),
                (Some(_), _) => bad(*b),
                _ => bad(*a) || bad(*b),
            },
            // Other integer arithmetic: the bits of a number it computes.
            Op::Bin(_, _, _) => false,
            // A legacy product of a component and the reciprocal length of
            // its vector (a normalisation): the length is 0 only where every
            // component is (no underflow), and then the product is 0.
            Op::Select(_, _, m) if self.legacy.contains(&(i as u32)) && self.normalised(*m, nf) => false,
            Op::Select(_, a, b) => bad(*a) || bad(*b),
            Op::Phi(incoming) => incoming.is_empty() || incoming.iter().any(|&(x, _)| bad(x)),
            Op::Extract(x, _) => {
                let read = match *x {
                    V::Inst(j) => matches!(&self.insts[j as usize].op, Op::Call(_, args)
                        if args.first().and_then(|a| self.int_k(*a)).is_some_and(|(_, code)| reads_data(code))),
                    _ => false,
                };
                float && !read
            }
            Op::Call(_, args) => {
                let Some((_, code)) = args.first().and_then(|a| self.int_k(*a)) else { return true };
                match (code, &args[1..]) {
                    // Inputs and values of other lanes.
                    (4 | 137 | 89 | 90 | 91, _) => false,
                    (117 | 118 | 122 | 123, [x, ..]) => bad(*x),
                    // A saturation is a number whatever it is given (no number
                    // gives 0), and so is a clamp between two constants.
                    (7, [_]) => false,
                    (35 | 36, [_, _]) if self.bounded(V::Inst(i as u32), 2).is_some() => false,
                    // Absolute value, fraction, roundings, cosine and sine.
                    (6 | 22 | 26..=29 | 12 | 13, [x]) => bad(*x),
                    (35 | 36, [a, b]) => bad(*a) || bad(*b),
                    (46, [a, b, c]) => bad(*a) || bad(*b) || bad(*c),
                    // A square root of a value not below 0; a reciprocal
                    // square root and a logarithm of one kept above 0
                    // (`rsqrt(max(x, 1e-6))`, the normalisations); `exp2` of a
                    // bounded exponent (`|x| <= 64`, never overflows `f32`).
                    (21, [x]) => !self.bounded_in(*x, 6, true).is_some_and(|e| e <= 6.0),
                    (24, [x]) => !self.floor(*x, nf).is_some_and(|f| f >= 0.0),
                    (23 | 25, [x]) => !self.floor(*x, nf).is_some_and(|f| f > 0.0),
                    // A 16-bit float made and widened again (the 16-bit
                    // arithmetic): as finite as what it was made of, the bits
                    // of halves read from memory being data.
                    (130 | 131, [x]) => bad(*x),
                    // Integer results (thread ids, bit counts ...) are data;
                    // other floats (powers ...) are not.
                    _ => float,
                }
            }
            // Registers kept in arrays, atomics' old values.
            _ => true,
        }
    }

    /// `m` is `c × rsqrt(s)` with `c` finite and `s` a sum of squares of
    /// finite values, `c²` among them.
    fn normalised(&self, m: V, nf: &[bool]) -> bool {
        let V::Inst(mi) = m else { return false };
        let Op::Bin(Bin::Mul, p, q) = self.insts[mi as usize].op else { return false };
        let rsqrt_of = |x: V| match x {
            V::Inst(j) => match &self.insts[j as usize].op {
                Op::Call(_, args) if args.len() == 2 && self.int_k(args[0]).is_some_and(|k| k.1 == 25) => Some(args[1]),
                _ => None,
            },
            _ => None,
        };
        let (c, s) = match (rsqrt_of(p), rsqrt_of(q)) {
            (_, Some(s)) => (p, s),
            (Some(s), _) => (q, s),
            _ => return false,
        };
        if !self.finite_data(c, nf) {
            return false;
        }
        let mut squares = Vec::new();
        self.sum_of_squares(s, nf, &mut squares, 8) && squares.contains(&self.strip(c))
    }

    /// A float through casts there and back.
    fn strip(&self, mut v: V) -> V {
        while let V::Inst(i) = v {
            match self.insts[i as usize].op {
                Op::Cast(Cast::Bitcast, x) => v = x,
                _ => break,
            }
        }
        v
    }

    /// Whether `s` is a sum of squares of finite values (and finite constants
    /// not below 0); the values squared go to `out`.
    fn sum_of_squares(&self, s: V, nf: &[bool], out: &mut Vec<V>, depth: u32) -> bool {
        if let Some(k) = self.legacy_float_k(s) {
            return k.is_finite() && k >= 0.0;
        }
        let Some(depth) = depth.checked_sub(1) else { return false };
        let V::Inst(i) = self.strip(s) else { return false };
        let square = |u: V, out: &mut Vec<V>| {
            out.push(self.strip(u));
            self.finite_data(u, nf)
        };
        match &self.insts[i as usize].op {
            Op::Bin(Bin::Mul, a, b) if self.strip(*a) == self.strip(*b) => square(*a, out),
            Op::Bin(Bin::Add, a, b) => {
                self.sum_of_squares(*a, nf, out, depth) && self.sum_of_squares(*b, nf, out, depth)
            }
            Op::Call(_, args)
                if args.len() == 4 && self.int_k(args[0]).is_some_and(|k| k.1 == 46) && self.strip(args[1]) == self.strip(args[2]) =>
            {
                square(args[1], out) && self.sum_of_squares(args[3], nf, out, depth)
            }
            _ => false,
        }
    }

    /// For a finite float ([`Module::finite_data`]'s sense): a value it is
    /// never below. Tracks lower bounds through sums, non-negative products,
    /// squares, `fma`, `fmax`/`fmin` (including `clamp`), `saturate`, `abs`,
    /// `frc`, `sqrt`/`rsqrt`/`exp2`, `select`, unsigned casts, and quotients.
    fn floor(&self, v: V, nf: &[bool]) -> Option<f32> {
        self.floor_in(v, nf, 8)
    }

    fn floor_in(&self, v: V, nf: &[bool], depth: u32) -> Option<f32> {
        if let Some(k) = self.legacy_float_k(v) {
            return k.is_finite().then_some(k);
        }
        let V::Inst(i) = v else { return None };
        let depth = depth.checked_sub(1)?;
        let inst = &self.insts[i as usize];
        let float = matches!(self.types[inst.ty.0 as usize], TypeDef::Float);
        let finite = |x: V| self.finite_data(x, nf);
        let of = |x: V| self.floor_in(x, nf, depth);
        match &inst.op {
            Op::Cast(Cast::Bitcast, x) => of(*x),
            Op::Cast(Cast::UiToFp, _) => Some(0.0),
            Op::Bin(Bin::Add, a, b) if float => {
                let s = of(*a)? + of(*b)?;
                s.is_finite().then_some(s)
            }
            Op::Bin(Bin::Sub, a, b) if float => {
                let k = self.legacy_float_k(*b).filter(|k| k.is_finite())?;
                let d = of(*a)? - k;
                d.is_finite().then_some(d)
            }
            Op::Bin(Bin::Mul, a, b) if float => {
                if self.strip(*a) == self.strip(*b) {
                    if !finite(*a) {
                        return None;
                    }
                    if let Some(fa) = of(*a)
                        && fa > 0.0
                    {
                        let sq = fa * fa;
                        if sq.is_finite() {
                            return Some(sq);
                        }
                    }
                    return Some(0.0);
                }
                let (fa, fb) = (of(*a)?, of(*b)?);
                if fa >= 0.0 && fb >= 0.0 {
                    let p = fa * fb;
                    p.is_finite().then_some(p)
                } else {
                    None
                }
            }
            Op::Bin(Bin::SDiv | Bin::UDiv, a, b) if float => {
                let fa = of(*a)?;
                if fa < 0.0 {
                    return None;
                }
                if let Some(k) = self.legacy_float_k(*b)
                    && k.is_finite()
                    && k > 0.0
                {
                    let q = fa / k;
                    return q.is_finite().then_some(q);
                }
                of(*b).is_some_and(|fb| fb > 0.0).then_some(0.0)
            }
            Op::Select(_, a, b) if float => Some(of(*a)?.min(of(*b)?)),
            Op::Call(_, args) => {
                let (_, code) = self.int_k(*args.first()?)?;
                match (code, &args[1..]) {
                    (35, [a, b]) => match (of(*a), of(*b)) {
                        (Some(fa), Some(fb)) => Some(fa.max(fb)),
                        (Some(fa), None) if finite(*b) => Some(fa),
                        (None, Some(fb)) if finite(*a) => Some(fb),
                        _ => None,
                    },
                    (36, [a, b]) => Some(of(*a)?.min(of(*b)?)),
                    (7, [_]) => Some(0.0),
                    (6 | 22, [x]) => finite(*x).then_some(0.0),
                    (21 | 25, [_]) => finite(v).then_some(0.0),
                    (24, [x]) => finite(v).then(|| of(*x).filter(|&f| f >= 0.0).map_or(0.0, f32::sqrt)),
                    (26..=29, [x]) => of(*x).and_then(|f| (f >= 0.0).then_some(0.0)),
                    (46, [a, b, c]) => {
                        let fc = of(*c)?;
                        if self.strip(*a) == self.strip(*b) {
                            if !finite(*a) {
                                return None;
                            }
                            if let Some(fa) = of(*a)
                                && fa > 0.0
                            {
                                let lo = fa * fa + fc;
                                if lo.is_finite() {
                                    return Some(lo);
                                }
                            }
                            return Some(fc);
                        }
                        let (fa, fb) = (of(*a)?, of(*b)?);
                        if fa >= 0.0 && fb >= 0.0 {
                            let lo = fa * fb + fc;
                            lo.is_finite().then_some(lo)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether a DXIL operation of `code` reads data the program is given
/// (constants, textures, buffers): its results are taken to be finite.
fn reads_data(code: u64) -> bool {
    matches!(code, 59 | 60..=66 | 68 | 73 | 74 | 116 | 139)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Bin, Module, V, pred};

    /// A module with two inputs read (`loadInput`, data) and a legacy
    /// product of `x` and `y` as the lowering writes it with `data`.
    fn product(m: &mut Module, x: V, y: V) -> u32 {
        let zero = m.f32(0);
        let p = m.bin(0, Bin::Mul, x, y);
        let xz = m.cmp(0, pred::OEQ, x, zero);
        let yz = m.cmp(0, pred::OEQ, y, zero);
        let z = m.bin(0, Bin::Or, xz, yz);
        let V::Inst(i) = m.select(0, z, zero, p) else { unreachable!() };
        m.legacy.insert(i);
        m.finite_reads = true;
        i
    }

    fn inputs(m: &mut Module) -> (V, V) {
        let f = m.float();
        let i32t = m.int(32);
        let i8t = m.int(8);
        let ty = m.func_ty(f, vec![i32t, i32t, i32t, i8t, i32t]);
        let load = m.function("dx.op.loadInput.f32", ty, Some(Attr::ReadNone), false);
        m.new_block();
        let read = |m: &mut Module, n: u32| {
            let args = vec![m.i32(4), m.i32(n), m.i32(0), m.i8(0), m.i32(0)];
            m.call(0, load, args)
        };
        (read(m, 0), read(m, 1))
    }

    #[test]
    fn the_tests_go_where_both_factors_are_read() {
        let mut m = Module::default();
        let (x, y) = inputs(&mut m);
        let i = product(&mut m, x, y);
        let mut changed = false;
        let out = m.legacy_product(i, &mut changed);
        // The plain product: both factors are data.
        assert!(matches!(out, Some(V::Inst(_))));
        assert!(m.legacy_float_k(out.unwrap()).is_none());
    }

    #[test]
    fn a_computed_factor_keeps_the_other_factors_test() {
        let mut m = Module::default();
        let (x, y) = inputs(&mut m);
        // 1 / y: an infinity where y is 0, so x's test stays.
        let one = m.f32(1.0f32.to_bits());
        let q = m.bin(0, Bin::SDiv, one, y);
        let i = product(&mut m, x, q);
        let mut changed = false;
        assert_eq!(m.legacy_product(i, &mut changed), None);
        assert!(changed);
        let super::super::super::Op::Select(cond, _, _) = m.insts[i as usize].op else { panic!() };
        let V::Inst(c) = cond else { panic!() };
        assert!(matches!(m.insts[c as usize].op, super::super::super::Op::Cmp(_, a, _) if a == x));
    }

    #[test]
    fn without_data_reads_are_not_taken_to_be_finite() {
        let mut m = Module::default();
        let (x, y) = inputs(&mut m);
        let i = product(&mut m, x, y);
        m.finite_reads = false;
        let mut changed = false;
        assert_eq!(m.legacy_product(i, &mut changed), None);
        assert!(!changed);
    }

    #[test]
    fn constants_bound_a_factor_exactly() {
        let mut m = Module::default();
        let (x, _) = inputs(&mut m);
        let k = m.f32(2.5f32.to_bits());
        let x2 = m.bin(0, Bin::Mul, k, k);
        assert!(m.bounded(x2, 12).is_some());
        assert!(m.bounded(x, 12).is_none());
        let inf = m.f32(f32::INFINITY.to_bits());
        assert!(m.bounded(inf, 12).is_none());
    }
}
