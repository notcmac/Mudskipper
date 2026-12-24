// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! `addr-wrap-as-umin` (plan §6c; options list #26; 2026-12-23): the clamped raw access the
//! lowering makes for a view that begins `s` bytes early (`lower.rs` `shifted_bounded`, then a
//! clamp to the view's end `C`):
//!
//! ```text
//! sum = off + s; wrapped = sum <u s; r = select(wrapped, off, sum); UMin(r, C)
//! ```
//!
//! becomes `UMin(UMin(off, C) + s, C)`: three operations for four. Exact wherever
//! `max C + max s <= 2^32 - 1` (both bounds the translator's sound `known_u32_max`):
//!
//! - no wrap, `off <= C`: both are `UMin(off + s, C)`;
//! - no wrap, `off > C`: `off + s >= off > C`, so the first is `C`; the second is
//!   `UMin(C + s, C) = C` (`C + s` cannot wrap);
//! - a wrap: `off >= 2^32 - s >= 2^32 - max s > max C >= C`, so the first is `UMin(off, C) = C`;
//!   the second is `UMin(C + s, C) = C`.
//!
//! The wrap test may compare the sum with `s` or with `off` (each holds exactly when the sum
//! passed `2^32`).

use super::super::super::{Bin, Module, Op, V, pred};
use super::{Rewrite, Sweep};

pub(super) fn wrap_as_umin(m: &mut Module, s: &mut Sweep, i: u32) -> Option<Rewrite> {
    let Op::Call(f, ref args) = m.insts[i as usize].op else { return None };
    let (x, y) = m.umin_args(f, args)?;
    let op40 = args[0];
    for (r, c) in [(x, y), (y, x)] {
        let Some((off, shift)) = clamped(m, r) else { continue };
        if !s.once(r) {
            continue;
        }
        let bound = u64::from(m.known_u32_max(c, 12)) + u64::from(m.known_u32_max(shift, 12));
        if bound > u64::from(u32::MAX) {
            continue;
        }
        let ty = m.insts[i as usize].ty;
        let inner = m.rule_inst(ty, Op::Call(f, vec![op40, off, c]));
        let sum = m.rule_inst(ty, Op::Bin(Bin::Add, V::Inst(inner), shift));
        return Some(Rewrite::Op { op: Op::Call(f, vec![op40, V::Inst(sum), c]), pre: vec![inner, sum] });
    }
    None
}

/// `r` as `select(off + s <u s, off, off + s)` (or `<u off`): `off`, `s`.
fn clamped(m: &Module, r: V) -> Option<(V, V)> {
    let V::Inst(ri) = r else { return None };
    if m.rule_int_bits(ri)? != 32 {
        return None;
    }
    let Op::Select(w, off, sum) = m.insts[ri as usize].op else { return None };
    let Some(&Op::Bin(Bin::Add, p, q)) = m.rule_def(sum) else { return None };
    let shift = if p == off {
        q
    } else if q == off {
        p
    } else {
        return None;
    };
    let Some(&Op::Cmp(pred::IULT, a, b)) = m.rule_def(w) else { return None };
    (a == sum && (b == shift || b == off)).then_some((off, shift))
}
// cmac-key:new-work-end
// cmac-key:sibling-end
