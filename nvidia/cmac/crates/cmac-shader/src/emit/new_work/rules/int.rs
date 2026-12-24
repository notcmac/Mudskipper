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
    if m.int_k(a).is_some() || c & ((1u64 << sh) - 1) != 0 || u64::from(m.known_u32_max(a, 12)) + c > u64::from(u32::MAX) {
        note(s);
        return None;
    }
    let ty = m.insts[i as usize].ty;
    let mut pre = Vec::new();
    let base = match s.shifts.iter().find(|(x, k, _)| *x == a && *k == sh) {
        Some(&(_, _, v)) => v,
        None => {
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

// cmac-key:new-work-end
// cmac-key:sibling-end
