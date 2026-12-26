// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The integer rules of the rewrite search (plan §6c; options list #30 `peepholes-int` and #32
//! `lds-index-split`; 2026-12-23). Each looks at one integer instruction and the one that
//! defines an operand, and gives an operation with the same value for every input. The
//! module's binary operations carry no `nsw`/`nuw`/`exact` flags, so integer arithmetic wraps
//! and every identity of arithmetic modulo `2^w` holds. Only integer-typed instructions are
//! touched: the float forms share the opcodes ([`Bin`]) and are never matched.

use super::super::super::{Bin, Module, Op, V, pred};
use super::{Rewrite, Sweep, wrap};

/// `i`'s integer binary operation and its width.
fn int_bin(m: &Module, i: u32) -> Option<(Bin, V, V, u32)> {
    let bits = m.rule_int_bits(i)?;
    match m.insts[i as usize].op {
        Op::Bin(op, a, b) => Some((op, a, b, bits)),
        _ => None,
    }
}

fn commutes(op: Bin) -> bool {
    matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
}

/// `v` as `op(x, k)` with `k` a constant: `x`, `k`. For an operation that commutes the
/// constant may be on either side; for the others (shifts, `sub`) only on the right.
fn with_k(m: &Module, v: V, op: Bin) -> Option<(V, u64)> {
    let V::Inst(j) = v else { return None };
    let (o, a, b, _) = int_bin(m, j)?;
    if o != op {
        return None;
    }
    if let Some((_, k)) = m.int_k(b) {
        return Some((a, k));
    }
    if commutes(op)
        && let Some((_, k)) = m.int_k(a)
    {
        return Some((b, k));
    }
    None
}

/// `i` as `op(x, k)` (see [`with_k`]).
fn self_with_k(m: &Module, i: u32) -> Option<(Bin, V, u64, u32)> {
    let (op, a, b, bits) = int_bin(m, i)?;
    if let Some((_, k)) = m.int_k(b) {
        return Some((op, a, k, bits));
    }
    if commutes(op)
        && let Some((_, k)) = m.int_k(a)
    {
        return Some((op, b, k, bits));
    }
    None
}

fn op_k(m: &mut Module, i: u32, op: Bin, x: V, k: u64, bits: u32) -> Rewrite {
    let ty = m.insts[i as usize].ty;
    let kv = m.rule_k(ty, bits, k);
    Rewrite::Op { op: Op::Bin(op, x, kv), pre: Vec::new() }
}

/// `shift-pair`: `(x << a) << b` = `x << (a + b)` and `(x >> a) >> b` = `x >> (a + b)` while
/// `a + b < w` (each shift in range, the bits shifted out are out either way); `(x >>s a) >>s b`
/// = `x >>s min(a + b, w - 1)` (an arithmetic shift past `w - 1` gives what `w - 1` gives).
pub(super) fn shift_pair(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let (op, x, b, bits) = self_with_k(m, i)?;
    if !matches!(op, Bin::Shl | Bin::LShr | Bin::AShr) || b >= u64::from(bits) {
        return None;
    }
    let (y, a) = with_k(m, x, op)?;
    if a >= u64::from(bits) {
        return None;
    }
    let sum = a + b;
    let to = match op {
        Bin::AShr => sum.min(u64::from(bits) - 1),
        _ if sum >= u64::from(bits) => return None,
        _ => sum,
    };
    Some(op_k(m, i, op, y, to, bits))
}

/// `shift-mask`: `(x << k) >> k` = `x & (~0 >> k)` and `(x >> k) << k` = `x & (~0 << k)` (the
/// logical shifts; `k < w`): the bits shifted out and back in are zero, the others are `x`'s.
pub(super) fn shift_mask(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let (op, x, k, bits) = self_with_k(m, i)?;
    let inner = match op {
        Bin::LShr => Bin::Shl,
        Bin::Shl => Bin::LShr,
        _ => return None,
    };
    if k >= u64::from(bits) {
        return None;
    }
    let (y, k2) = with_k(m, x, inner)?;
    if k2 != k {
        return None;
    }
    let all = wrap(bits, u64::MAX);
    let keep = if op == Bin::LShr { all >> k } else { wrap(bits, all << k) };
    Some(op_k(m, i, Bin::And, y, keep, bits))
}

/// `mask-merge`: `(x & a) & b` = `x & (a & b)`, and alike for `|` and `^`.
pub(super) fn mask_merge(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let (op, x, b, bits) = self_with_k(m, i)?;
    if !matches!(op, Bin::And | Bin::Or | Bin::Xor) {
        return None;
    }
    let (y, a) = with_k(m, x, op)?;
    if m.int_k(y).is_some() {
        return None;
    }
    let k = match op {
        Bin::And => a & b,
        Bin::Or => a | b,
        _ => a ^ b,
    };
    Some(op_k(m, i, op, y, k, bits))
}

/// `mask-elide`: `y & m` = `y` where every bit `y` can have is one of `m`'s: `y <= B` (the
/// translator's sound bound, `known_u32_max`), so `y`'s bits lie in the lowest
/// `bit_length(B)` bits, all of which `m` has. 32-bit values only (the bound's width).
pub(super) fn mask_elide(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let (op, y, k, bits) = self_with_k(m, i)?;
    if op != Bin::And || bits != 32 || m.int_k(y).is_some() {
        return None;
    }
    let bound = m.known_u32_max(y, 12);
    let cover = if bound == 0 { 0 } else { u32::MAX >> bound.leading_zeros() };
    (u64::from(cover) & !k == 0).then_some(Rewrite::Same(y))
}

/// `v` as `x + d` for a constant `d` (`x + k`, `k + x`, `x - k`).
fn offset(m: &Module, v: V, bits: u32) -> Option<(V, u64)> {
    if let Some((x, k)) = with_k(m, v, Bin::Add) {
        return Some((x, k));
    }
    with_k(m, v, Bin::Sub).map(|(x, k)| (x, wrap(bits, k.wrapping_neg())))
}

/// `add-chain`: `(x ± a) ± b` = `x + (±a ± b)` modulo `2^w`; `x` itself where the sum is 0.
pub(super) fn add_chain(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let bits = m.rule_int_bits(i)?;
    let (p, d2) = offset(m, V::Inst(i), bits)?;
    let (y, d1) = offset(m, p, bits)?;
    if m.int_k(y).is_some() {
        return None;
    }
    let total = wrap(bits, d1.wrapping_add(d2));
    if total == 0 {
        return Some(Rewrite::Same(y));
    }
    Some(op_k(m, i, Bin::Add, y, total, bits))
}

/// `v` as `x * f` for a constant factor (`x * k`, `k * x`, `x << k` with `k < w`).
fn factor(m: &Module, v: V, bits: u32) -> Option<(V, u64, bool)> {
    if let Some((x, k)) = with_k(m, v, Bin::Mul) {
        return Some((x, k, true));
    }
    let (x, s) = with_k(m, v, Bin::Shl)?;
    (s < u64::from(bits)).then(|| (x, wrap(bits, 1u64 << s), false))
}

/// `mul-chain`: `(x * a) * b`, `(x << a) * b` and `(x * a) << b` = `x * (a * b)` modulo `2^w`
/// (a shift by `s < w` is a product by `2^s`). Two shifts are [`shift_pair`]'s.
pub(super) fn mul_chain(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let bits = m.rule_int_bits(i)?;
    let (p, f2, mul2) = factor(m, V::Inst(i), bits)?;
    let (y, f1, mul1) = factor(m, p, bits)?;
    if !(mul1 || mul2) || m.int_k(y).is_some() {
        return None;
    }
    Some(op_k(m, i, Bin::Mul, y, wrap(bits, f1.wrapping_mul(f2)), bits))
}

/// `cmp-offset`: `x + a == b` is `x == b - a`, `x - a == b` is `x == b + a`, `x ^ a == b` is
/// `x == b ^ a` (each a one-to-one map of `x`), and alike for `!=`.
pub(super) fn cmp_offset(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let Op::Cmp(p, l, r) = m.insts[i as usize].op else { return None };
    if p != pred::EQ && p != pred::NE {
        return None;
    }
    let (side, k) = match (m.int_k(l), m.int_k(r)) {
        (None, Some((_, k))) => (l, k),
        (Some((_, k)), None) => (r, k),
        _ => return None,
    };
    let bits = m.rule_bits_of(side)?;
    let (y, to) = if let Some((y, a)) = offset(m, side, bits) {
        (y, wrap(bits, k.wrapping_sub(a)))
    } else {
        let (y, a) = with_k(m, side, Bin::Xor)?;
        (y, a ^ k)
    };
    if m.int_k(y).is_some() {
        return None;
    }
    let ty = m.type_of(y);
    let kv = m.rule_k(ty, bits, to);
    Some(Rewrite::Op { op: Op::Cmp(p, y, kv), pre: Vec::new() })
}

/// `lds-index-split`: `(a + c) >> s` = `(a >> s) + (c >> s)` where `c`'s low `s` bits are zero
/// and `a + c` cannot pass `2^32` (`known_u32_max(a) + c <= 2^32 - 1`): adding a multiple of
/// `2^s` without a carry out leaves the low `s` bits alone and adds `c >> s` above them. The
/// base `a >> s` is made once a block and shared, so the dwords of one wide group-memory
/// access read one base (the driver can join them). 32-bit values only.
///
/// 2026-12-25 (the cut plan's PO-K7, rule set 2). `a`'s bound is [`index_max`]'s: also a counted
/// loop's counter ([`counted_max`]), which `known_u32_max` leaves unbounded (a phi of itself).
/// And where `a` is `x << s` with `x <= (2^32 - 1) >> s`, the base is `x` itself: no bit of `x`
/// is shifted out, so `(x << s) >> s = x` (no instruction is made, so `a + c` may have other
/// readers).
pub(super) fn lds_index_split(m: &mut Module, s: &mut Sweep, i: u32) -> Option<Rewrite> {
    let (op, p, sh, bits) = self_with_k(m, i)?;
    if op != Bin::LShr || bits != 32 {
        return None;
    }
    // An existing `a >> s` of this block is a base later sites can share.
    let note = |s: &mut Sweep| s.shifts.push((p, sh, V::Inst(i)));
    if sh == 0 || sh >= 32 {
        return None;
    }
    let Some((a, c)) = with_k(m, p, Bin::Add) else {
        note(s);
        return None;
    };
    if m.int_k(a).is_some() || c & ((1u64 << sh) - 1) != 0 || u64::from(index_max(m, a)) + c > u64::from(u32::MAX) {
        note(s);
        return None;
    }
    let ty = m.insts[i as usize].ty;
    let mut pre = Vec::new();
    let base = match s.shifts.iter().find(|(x, k, _)| *x == a && *k == sh) {
        Some(&(_, _, v)) => v,
        None => {
            // `a = x << s` with no bit of `x` shifted out: `a >> s` is `x`.
            if let Some(x) = shl_of(m, a, sh)
                && u64::from(index_max(m, x)) <= u64::from(u32::MAX >> sh)
            {
                s.shifts.push((a, sh, x));
                let kv = m.rule_k(ty, 32, c >> sh);
                return Some(Rewrite::Op { op: Op::Bin(Bin::Add, x, kv), pre });
            }
            if !s.once(p) {
                return None;
            }
            let shv = m.rule_k(ty, 32, sh);
            let j = m.rule_inst(ty, Op::Bin(Bin::LShr, a, shv));
            pre.push(j);
            s.shifts.push((a, sh, V::Inst(j)));
            V::Inst(j)
        }
    };
    let kv = m.rule_k(ty, 32, c >> sh);
    Some(Rewrite::Op { op: Op::Bin(Bin::Add, base, kv), pre })
}

/// `v` as `x << s` (a 32-bit shift by the constant `s`): `x`.
fn shl_of(m: &Module, v: V, s: u64) -> Option<V> {
    let (x, k) = with_k(m, v, Bin::Shl)?;
    (k == s && m.rule_bits_of(v) == Some(32)).then_some(x)
}

/// A sound bound of the 32-bit value `v`: `known_u32_max`'s, and for a counted loop's counter
/// (or the counter shifted left by a constant, no bit shifted out) [`counted_max`]'s.
fn index_max(m: &Module, v: V) -> u32 {
    let known = m.known_u32_max(v, 12);
    let V::Inst(i) = v else { return known };
    let counted = match m.insts[i as usize].op {
        Op::Phi(_) => counted_max(m, i),
        Op::Bin(Bin::Shl, x, k) => match (x, m.int_k(k)) {
            (V::Inst(phi), Some((_, s))) if s < 32 && m.rule_int_bits(i) == Some(32) => counted_max(m, phi)
                .map(|b| u64::from(b) << s)
                .filter(|b| *b <= u64::from(u32::MAX))
                .map(|b| b as u32),
            _ => None,
        },
        _ => None,
    };
    counted.map_or(known, |c| c.min(known))
}

/// 2026-12-25 (the cut plan's PO-K7). The largest value of a counted loop's 32-bit counter `phi`
/// (in block `h`): `phi = [init, entry], [next, latch]` with `next = phi + k` (`k > 0`), and the
/// back edge `latch -> h` taken only with `next != n`, `n > init` and `n - init` a multiple of
/// `k`. The back edge is so guarded when the latch's own branch is `br (next == n), out, h` (or
/// `br (next != n), h, out`), or when the latch is a block of its own (`br h`, not making `next`)
/// reached from one block only, whose branch is `br (next == n), out, latch` (or the `!=` form).
/// Either way the branch tests the very value the back edge passes on. Then `phi <= n - k`, by
/// induction: `init <= n - k`; if `phi = v <= n - k` with `v = init (mod k)`, `next = v + k <= n`
/// does not wrap, and the back edge passes a value `= init (mod k)`, `<= n` and `!= n`: `<= n - k`.
/// `None` for any other form.
fn counted_max(m: &Module, phi: u32) -> Option<u32> {
    use super::super::super::Term;
    if m.rule_int_bits(phi) != Some(32) {
        return None;
    }
    let Op::Phi(inc) = &m.insts[phi as usize].op else { return None };
    let [(v0, b0), (v1, b1)] = inc.as_slice() else { return None };
    let ((init, entry), (next, latch)) = match (m.int_k(*v0), m.int_k(*v1)) {
        (Some((_, k)), None) => ((wrap(32, k), *b0), (*v1, *b1)),
        (None, Some((_, k))) => ((wrap(32, k), *b1), (*v0, *b0)),
        _ => return None,
    };
    if entry == latch {
        return None;
    }
    let V::Inst(j) = next else { return None };
    let (x, k) = with_k(m, next, Bin::Add)?;
    let k = wrap(32, k);
    if x != V::Inst(phi) || k == 0 || m.rule_int_bits(j) != Some(32) {
        return None;
    }
    let h = m.blocks.iter().position(|b| b.phis.contains(&phi))?;
    // The `n` of `br (next == n), away, to` or `br (next != n), to, away` (`away != to`).
    let leaves = |term: Option<Term>, to: usize| -> Option<u64> {
        let Some(Term::CondBr(V::Inst(c), t, f)) = term else { return None };
        if t == f {
            return None;
        }
        let Op::Cmp(p, ca, cb) = m.insts[c as usize].op else { return None };
        let n = match (ca, cb) {
            (a, b) if a == next => m.int_k(b),
            (a, b) if b == next => m.int_k(a),
            _ => None,
        }?;
        let guarded = match p {
            pred::EQ => f == to,
            pred::NE => t == to,
            _ => false,
        };
        guarded.then_some(wrap(32, n.1))
    };
    let blk = m.blocks.get(latch)?;
    let n = match blk.term {
        Some(Term::CondBr(..)) => leaves(blk.term, h)?,
        Some(Term::Br(to)) if to == h => {
            if blk.phis.contains(&j) || blk.body.contains(&j) {
                return None;
            }
            // The latch's one way in.
            let reached = m.reached();
            let into = |t: &Term| match *t {
                Term::Br(b) => b == latch,
                Term::CondBr(_, t, f) => t == latch || f == latch,
                Term::Ret => false,
            };
            let mut ins = m.blocks.iter().enumerate().filter(|(b, blk)| reached[*b] && blk.term.as_ref().is_some_and(into));
            let (q, qb) = ins.next()?;
            if ins.next().is_some() || q == latch {
                return None;
            }
            leaves(qb.term, latch)?
        }
        _ => return None,
    };
    if n <= init || (n - init) % k != 0 {
        return None;
    }
    Some((n - k) as u32)
}

// cmac-key:new-work-end
// cmac-key:sibling-end
