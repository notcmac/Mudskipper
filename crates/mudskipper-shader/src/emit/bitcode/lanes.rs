//! Which values may differ between the lanes of a wave: what [`census`]
//! counts the loads read per lane by (a diagnostic; nothing else reads it).
//!
//! A value is taken to be per lane when it is read from a per-lane source
//! (a lane's thread number, an input, a prefix or quad operation, what an
//! atomic returns, a lane's own private memory), when it is made from one,
//! or when it merges different values where lanes that took different ways
//! at a branch on a per-lane value meet again. Values a loop's leavers
//! carry out without a merge are not counted that way: an estimate, near
//! what a driver's own uniformity analysis finds, not a proof.
//!
//! [`census`]: super::census

use super::{Module, Op, Term, V, for_each_operand, successors};

/// The class of a `dx.op` function's name (`dx.op.<class>.<overload>`).
fn class(name: &str) -> &str {
    let n = name.strip_prefix("dx.op.").unwrap_or(name);
    n.split('.').next().unwrap_or(n)
}

/// Calls whose result may differ between lanes whatever their operands.
fn source(class: &str) -> bool {
    matches!(
        class,
        "threadId"
            | "threadIdInGroup"
            | "flattenedThreadIdInGroup"
            | "waveGetLaneIndex"
            | "waveIsFirstLane"
            | "loadInput"
            | "loadOutputControlPoint"
            | "loadPatchConstant"
            | "primitiveID"
            | "sampleIndex"
            | "coverage"
            | "innerCoverage"
            | "isHelperLane"
            | "gsInstanceID"
            | "outputControlPointID"
            | "domainLocation"
            | "barycentrics"
            | "attributeAtVertex"
            | "evalSnapped"
            | "evalCentroid"
            | "evalSampleIndex"
            | "atomicBinOp"
            | "atomicCompareExchange"
            | "dispatchRaysIndex"
    ) || class.starts_with("wavePrefix")
        || class.starts_with("waveMultiPrefix")
        || class.starts_with("quad")
        || class.starts_with("rayQuery")
}

/// Calls whose result is the same in every running lane whatever their
/// operands.
fn same(class: &str) -> bool {
    matches!(
        class,
        "waveReadLaneFirst"
            | "waveActiveBallot"
            | "waveActiveOp"
            | "waveActiveBit"
            | "waveAllOp"
            | "waveAnyTrue"
            | "waveAllTrue"
            | "waveActiveAllEqual"
            | "waveGetLaneCount"
    )
}

/// Immediate dominators of the graph `succ` over `0..count` from `root`
/// (Cooper, Harvey and Kennedy's iteration; `usize::MAX`: not reached).
fn idoms(count: usize, root: usize, succ: &dyn Fn(usize) -> Vec<usize>) -> Vec<usize> {
    let mut seen = vec![false; count];
    let mut post = Vec::new();
    let mut stack = vec![(root, succ(root), 0usize)];
    seen[root] = true;
    while let Some(top) = stack.last_mut() {
        let k = top.2;
        top.2 += 1;
        match top.1.get(k).copied() {
            Some(s) if !seen[s] => {
                seen[s] = true;
                stack.push((s, succ(s), 0));
            }
            Some(_) => {}
            None => {
                post.push(top.0);
                stack.pop();
            }
        }
    }
    post.reverse();
    let mut number = vec![usize::MAX; count];
    for (k, &b) in post.iter().enumerate() {
        number[b] = k;
    }
    let mut preds = vec![Vec::new(); count];
    for &b in &post {
        for s in succ(b) {
            preds[s].push(b);
        }
    }
    let mut idom = vec![usize::MAX; count];
    idom[root] = root;
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &post[1..] {
            let mut new = usize::MAX;
            for &p in &preds[b] {
                if idom[p] == usize::MAX {
                    continue;
                }
                if new == usize::MAX {
                    new = p;
                    continue;
                }
                let (mut x, mut y) = (p, new);
                while x != y {
                    while number[x] > number[y] {
                        x = idom[x];
                    }
                    while number[y] > number[x] {
                        y = idom[y];
                    }
                }
                new = x;
            }
            if idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
    }
    idom
}

impl Module {
    /// Whether `p` points into a lane's own writable memory (an HLSL
    /// `static` array), which may hold a different value in each lane.
    fn private(&self, mut p: V) -> bool {
        loop {
            match p {
                V::Inst(i) => match &self.insts[i as usize].op {
                    Op::Gep(_, base, _) => p = *base,
                    _ => return false,
                },
                V::Global(g) => {
                    let g = &self.globals[g as usize];
                    return g.space != 3 && g.writable;
                }
                _ => return false,
            }
        }
    }

    /// Per block: its immediate post-dominator (`None`: the end, or none).
    fn post_dominators(&self) -> Vec<Option<usize>> {
        let n = self.blocks.len();
        let reached = self.reached_blocks();
        let mut preds = vec![Vec::new(); n];
        let mut exits = Vec::new();
        for b in (0..n).filter(|&b| reached[b]) {
            let s = successors(self.blocks[b].term);
            if s.is_empty() {
                exits.push(b);
            }
            for &s in s.iter() {
                preds[s].push(b);
            }
        }
        let succ = |b: usize| if b == n { exits.clone() } else { preds[b].clone() };
        let idom = idoms(n + 1, n, &succ);
        idom[..n].iter().map(|&d| (d < n).then_some(d)).collect()
    }

    fn reached_blocks(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        if self.blocks.is_empty() {
            return seen;
        }
        let mut stack = vec![0usize];
        seen[0] = true;
        while let Some(b) = stack.pop() {
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    /// The blocks reached from `from` without passing `stop` (which is
    /// reached, not passed).
    fn reach(&self, from: usize, stop: Option<usize>) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        seen[from] = true;
        let mut stack = vec![from];
        while let Some(b) = stack.pop() {
            if Some(b) == stop {
                continue;
            }
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    /// Per instruction: whether its value may differ between lanes.
    pub(crate) fn per_lane(&self) -> Vec<bool> {
        let n = self.blocks.len();
        let classes: Vec<&str> = self.funcs.iter().map(|f| class(&f.name)).collect();
        let is = |lane: &[bool], v: V| matches!(v, V::Inst(i) if lane[i as usize]);
        let mut lane = vec![false; self.insts.len()];
        // Blocks where lanes that took different ways may meet again.
        let mut joins = vec![false; n];
        // Branches on per-lane values already looked at.
        let mut split = vec![false; n];
        let mut ipdom: Option<Vec<Option<usize>>> = None;
        loop {
            // The values, to a fixed point (loops carry them round).
            let mut changed = true;
            while changed {
                changed = false;
                for (b, blk) in self.blocks.iter().enumerate() {
                    for &i in blk.phis.iter().chain(&blk.body) {
                        if lane[i as usize] {
                            continue;
                        }
                        let per = match &self.insts[i as usize].op {
                            Op::Phi(inc) => {
                                inc.iter().any(|&(v, _)| is(&lane, v))
                                    || (joins[b] && inc.iter().any(|&(v, _)| v != inc[0].0))
                            }
                            Op::Call(f, args) => {
                                let c = classes[*f as usize];
                                if source(c) {
                                    true
                                } else if same(c) {
                                    false
                                } else if c == "waveReadLaneAt" {
                                    args.get(2).is_some_and(|&v| is(&lane, v))
                                } else {
                                    args.iter().any(|&v| is(&lane, v))
                                }
                            }
                            Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
                            Op::Load(p) => is(&lane, *p) || self.private(*p),
                            op => {
                                let mut any = false;
                                for_each_operand(op, |v| any |= is(&lane, v));
                                any
                            }
                        };
                        if per {
                            lane[i as usize] = true;
                            changed = true;
                        }
                    }
                }
            }
            // Branches on per-lane values: where their ways meet again,
            // before the block every way from them passes.
            let mut more = false;
            for b in 0..n {
                let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                    continue;
                };
                if split[b] || t == f || !is(&lane, c) {
                    continue;
                }
                split[b] = true;
                let stop = ipdom.get_or_insert_with(|| self.post_dominators())[b];
                let (from_t, from_f) = (self.reach(t, stop), self.reach(f, stop));
                for j in 0..n {
                    if from_t[j] && from_f[j] && !joins[j] {
                        joins[j] = true;
                        more = true;
                    }
                }
            }
            if !more {
                return lane;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, Term, V, pred};
    use super::*;

    /// A thread's number makes what is made from it per lane; a constant,
    /// a wave's first lane's value and what is made from them are not; a
    /// merge after a branch on a per-lane value is, after a branch on the
    /// same value in every lane is not.
    #[test]
    fn per_lane_values_follow_their_sources_and_branches() {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let id_ty = m.func_ty(i32t, vec![i32t]);
        let id = m.function("dx.op.flattenedThreadIdInGroup.i32", id_ty, Some(Attr::ReadNone), false);
        let first_ty = m.func_ty(i32t, vec![i32t, i32t]);
        let first = m.function("dx.op.waveReadLaneFirst.i32", first_ty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.function("main", main_ty, None, true);
        let entry = m.new_block();
        let (left, right, join) = (m.new_block(), m.new_block(), m.new_block());
        let (last_l, last_r, end) = (m.new_block(), m.new_block(), m.new_block());
        let (zero, one, op) = (m.i32(0), m.i32(1), m.i32(96));
        let lane = m.call(entry, id, vec![op]);
        let made = m.bin(entry, Bin::Add, lane, one);
        let op = m.i32(118);
        let read = m.call(entry, first, vec![op, made]);
        let kept = m.bin(entry, Bin::Mul, read, one);
        let per_test = m.cmp(entry, pred::EQ, made, zero);
        m.terminate(entry, Term::CondBr(per_test, left, right));
        m.terminate(left, Term::Br(join));
        m.terminate(right, Term::Br(join));
        let merged = m.phi(join, i32t);
        m.set_phi(merged, vec![(zero, left), (one, right)]);
        let same_test = m.cmp(join, pred::EQ, kept, zero);
        m.terminate(join, Term::CondBr(same_test, last_l, last_r));
        m.terminate(last_l, Term::Br(end));
        m.terminate(last_r, Term::Br(end));
        let after = m.phi(end, i32t);
        m.set_phi(after, vec![(zero, last_l), (one, last_r)]);
        m.terminate(end, Term::Ret);
        let per = m.per_lane();
        let at = |v: V| match v {
            V::Inst(i) => per[i as usize],
            _ => false,
        };
        assert!(at(lane) && at(made) && at(per_test));
        assert!(!at(read) && !at(kept) && !at(same_test));
        assert!(at(merged), "merged after a per-lane branch");
        assert!(!at(after), "merged after a branch the same in every lane");
    }
}
