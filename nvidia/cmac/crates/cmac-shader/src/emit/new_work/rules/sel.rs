// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The select and branch rules of the rewrite search (plan §6c; options list #39 `sel-trees`
//! and #37 `flatten-arms`; 2026-12-23).

use super::super::super::{Module, Op, Term};
use super::{Rewrite, Sweep};

/// `sel-same-cond`: `select(c, select(c, a, b), d)` = `select(c, a, d)` and
/// `select(c, a, select(c, b, d))` = `select(c, a, d)`: the inner select is read only where
/// the outer's condition (the very same value) holds, or only where it fails, so it gives that
/// arm there. Any type: no arithmetic changes.
pub(super) fn same_cond(m: &mut Module, _: &mut Sweep, i: u32) -> Option<Rewrite> {
    let Op::Select(c, t, f) = m.insts[i as usize].op else { return None };
    if let Some(&Op::Select(c2, a, _)) = m.rule_def(t)
        && c2 == c
    {
        return Some(Rewrite::Op { op: Op::Select(c, a, f), pre: Vec::new() });
    }
    if let Some(&Op::Select(c2, _, d)) = m.rule_def(f)
        && c2 == c
    {
        return Some(Rewrite::Op { op: Op::Select(c, t, d), pre: Vec::new() });
    }
    None
}

/// The conditional branches of the reached blocks.
fn branches(m: &Module) -> u32 {
    let reached = m.reached();
    m.blocks.iter().enumerate().filter(|(b, blk)| reached[*b] && matches!(blk.term, Some(Term::CondBr(..)))).count() as u32
}

/// `flatten-arms`: the clean-up's `DIAMONDS` pass (`fold_simple_diamonds`) as a chain link:
/// a two-arm diamond of at most four plain operations (no division) as selects on the branch's
/// own condition. Its exactness is that pass's own (both arms only compute, so running both
/// cannot fault, read or write). Sites: the branches it took away. AMD's compiler has crashed
/// on such selects (options list #37): a chain with it is made under B2's guarded compile
/// ([`super::Rule::needs_guarded_compile`]).
pub(super) fn flatten_arms(m: &mut Module) -> u32 {
    let before = branches(m);
    if !m.fold_simple_diamonds() {
        return 0;
    }
    before.saturating_sub(branches(m)).max(1)
}
// cmac-key:new-work-end
// cmac-key:sibling-end
