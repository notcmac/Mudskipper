// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The rewrite search's cost estimate (plan §6c, step 2; 2026-12-23): how a candidate module
//! is scored on the PC without the card, to keep the best three of a round. Counts of the
//! reached code (operations, memory reads, calls, branches) and the most values live at once
//! (the options list's P5 max-live counter, a stand-in for the registers the driver needs).
//!
//! The weights ([`Cost::score`]) are a first guess (UNVERIFIED): only the on-card duel (B4)
//! decides what wins; the score only orders the candidates worth a duel.

use super::super::super::{Module, Op, Term, Ty, TypeDef, V, for_each_operand, successors};
use super::super::{Effect, effect};

/// A module's cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    /// Instructions of the reached blocks, joins included.
    pub insts: u32,
    /// Arithmetic, compares, selects and casts.
    pub alu: u32,
    /// Memory reads: loads and calls that read memory.
    pub loads: u32,
    /// Other calls (`dx.op` operations without memory reads, stores, barriers).
    pub calls: u32,
    /// Conditional branches.
    pub branches: u32,
    /// The most 32-bit values live at once at any instruction (a 64-bit value counts twice, a
    /// 1-bit one not at all).
    pub max_live: u32,
}

impl Cost {
    /// One number, lower is better (weights UNVERIFIED).
    pub fn score(&self) -> u64 {
        4 * u64::from(self.alu)
            + 6 * u64::from(self.calls)
            + 16 * u64::from(self.loads)
            + 8 * u64::from(self.branches)
            + 2 * u64::from(self.max_live)
            + u64::from(self.insts)
    }

    /// Whether `self` beats `other` by at least `percent` per cent of `other`'s score (the
    /// search stops a program's rounds when no candidate beats the best by 3%).
    pub fn beats(&self, other: &Cost, percent: u32) -> bool {
        let (a, b) = (self.score(), other.score());
        a * 100 + b * u64::from(percent) <= b * 100 && a < b
    }
}

/// How many 32-bit registers a value of `ty` takes.
fn width(m: &Module, ty: Ty) -> u32 {
    match m.types[ty.0 as usize] {
        TypeDef::Int(1) | TypeDef::Void => 0,
        TypeDef::Int(b) if b > 32 => 2,
        TypeDef::Double => 2,
        TypeDef::Int(_) | TypeDef::Float | TypeDef::Ptr(..) => 1,
        _ => 0,
    }
}

impl Module {
    /// The cost of the module as it stands ([`Cost`]).
    pub(in crate::emit) fn cost(&self) -> Cost {
        let mut c = Cost::default();
        if self.blocks.is_empty() {
            return c;
        }
        let reached = self.reached();
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            if matches!(blk.term, Some(Term::CondBr(..))) {
                c.branches += 1;
            }
            for &i in blk.phis.iter().chain(&blk.body) {
                c.insts += 1;
                match &self.insts[i as usize].op {
                    Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) | Op::Gep(..) => c.alu += 1,
                    Op::Load(_) => c.loads += 1,
                    Op::Call(f, _) => match effect(&self.funcs[*f as usize]) {
                        Effect::Reads => c.loads += 1,
                        _ => c.calls += 1,
                    },
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => c.calls += 1,
                    Op::Phi(_) => {}
                }
            }
        }
        c.max_live = self.max_live(&reached);
        c
    }

    /// The most register widths live at once (SSA liveness over the reached blocks).
    fn max_live(&self, reached: &[bool]) -> u32 {
        let n = self.insts.len();
        let words = n.div_ceil(64);
        let nb = self.blocks.len();
        let w: Vec<u32> = self.insts.iter().map(|inst| width(self, inst.ty)).collect();
        let inst_of = |v: V| match v {
            V::Inst(i) if w[i as usize] > 0 => Some(i as usize),
            _ => None,
        };
        let set = |s: &mut [u64], i: usize| s[i / 64] |= 1 << (i % 64);
        let clear = |s: &mut [u64], i: usize| s[i / 64] &= !(1 << (i % 64));
        // Per block: what it reads before defining (`uses`), what it defines (`defs`), and what
        // its successors' joins read from it (`out_phi`).
        let mut uses = vec![vec![0u64; words]; nb];
        let mut defs = vec![vec![0u64; words]; nb];
        let mut out_phi = vec![vec![0u64; words]; nb];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &p in &blk.phis {
                set(&mut defs[b], p as usize);
                if let Op::Phi(inc) = &self.insts[p as usize].op {
                    for &(v, from) in inc {
                        if let Some(i) = inst_of(v)
                            && from < nb
                        {
                            set(&mut out_phi[from], i);
                        }
                    }
                }
            }
            let read = |v: V, defs: &[u64], uses: &mut [u64]| {
                if let Some(i) = inst_of(v)
                    && defs[i / 64] >> (i % 64) & 1 == 0
                {
                    set(uses, i);
                }
            };
            for &i in &blk.body {
                for_each_operand(&self.insts[i as usize].op, |v| read(v, &defs[b], &mut uses[b]));
                set(&mut defs[b], i as usize);
            }
            if let Some(Term::CondBr(cv, ..)) = blk.term {
                read(cv, &defs[b], &mut uses[b]);
            }
        }
        // Live in = uses ∪ (live out − defs); live out = joins' reads ∪ successors' live in.
        let mut live_in = vec![vec![0u64; words]; nb];
        let mut live_out = vec![vec![0u64; words]; nb];
        let mut changed = true;
        let mut rounds = 0;
        while changed && rounds < 64 {
            changed = false;
            rounds += 1;
            for b in (0..nb).rev() {
                if !reached[b] {
                    continue;
                }
                let mut out = out_phi[b].clone();
                for &s in successors(self.blocks[b].term).iter() {
                    for (o, x) in out.iter_mut().zip(&live_in[s]) {
                        *o |= *x;
                    }
                }
                let inn: Vec<u64> = (0..words).map(|k| uses[b][k] | (out[k] & !defs[b][k])).collect();
                if inn != live_in[b] || out != live_out[b] {
                    changed = true;
                    live_in[b] = inn;
                    live_out[b] = out;
                }
            }
        }
        // The walk back through each block from what is live at its end.
        let weight = |s: &[u64]| -> u32 {
            let mut t = 0;
            for (k, &word) in s.iter().enumerate() {
                let mut x = word;
                while x != 0 {
                    let bit = x.trailing_zeros() as usize;
                    t += w[k * 64 + bit];
                    x &= x - 1;
                }
            }
            t
        };
        let mut best = 0;
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            let mut live = live_out[b].clone();
            if let Some(Term::CondBr(cv, ..)) = blk.term
                && let Some(i) = inst_of(cv)
            {
                set(&mut live, i);
            }
            best = best.max(weight(&live));
            for &i in blk.body.iter().rev() {
                clear(&mut live, i as usize);
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let Some(j) = inst_of(v) {
                        set(&mut live, j);
                    }
                });
                best = best.max(weight(&live));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::Cost;

    #[test]
    fn beats_asks_for_the_margin() {
        let base = Cost { alu: 100, ..Cost::default() };
        let less = |alu| Cost { alu, ..Cost::default() };
        assert!(less(97).beats(&base, 3));
        assert!(!less(98).beats(&base, 3));
        assert!(less(99).beats(&base, 0));
        assert!(!base.beats(&base, 0));
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
