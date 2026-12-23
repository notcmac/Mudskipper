// cmac-key:sibling-begin
//! 2026-12-22. The lowering of a local wave body (`by_hash::local_body`, which says what it is and
//! where it is from: vodka v0.9.0, skuza-oss/vodka, GPL-3.0-or-later, 599d6c4, `emit/lower.rs`).
//! Two host waves of 32 are one console wave; inside the body each answers for its own lanes.
use super::*;

impl Lower<'_> {
    /// Whether the instruction at `offset` of the console code is in this program's body, on a
    /// host whose two waves would exchange there.
    pub(super) fn in_local_wave_body(&self, offset: usize) -> bool {
        self.exchange.is_some()
            && !self.local
            && crate::emit::by_hash::local_body::body(crate::emit::by_hash::current_hash())
                .is_some_and(|(from, to)| (from..to).contains(&offset))
    }

    /// Whether the IR block `made`, where a mask is written, is in the body.
    pub(super) fn made_in_local_wave_body(&self, made: Option<usize>) -> bool {
        made.is_some_and(|b| self.in_local_wave_body(self.x.p.blocks[b].offset))
    }

    /// The block to ask the lanes' bits of a mask in, written in IR block `made`.
    fn local_mask_block(&self, made: Option<usize>) -> Result<usize, Why> {
        Ok(match made {
            None => self.s.entry,
            Some(b) if b == self.cur_ir => self.cur,
            Some(b) => self.tail[b].ok_or("a lane mask written after its use")?,
        })
    }

    /// `mask_dword` of the mask `lo` (`m`), written in the body: this host wave's own ballot in
    /// its half of the 64 bits, and nothing in the other half.
    pub(super) fn local_mask_dword(&mut self, lo: Value, high: bool, m: Bool, made: Option<usize>) -> Result<V, Why> {
        let (x, y) = match self.ballots.get(&lo) {
            Some(&xy) => xy,
            None => {
                let at = self.local_mask_block(made)?;
                if !self.balloting.insert(lo) {
                    return Err("a lane mask whose lanes depend on its own value");
                }
                let bit = self.boolean(m, at);
                self.balloting.remove(&lo);
                let bit = bit?;
                let i32t = self.s.t.i32;
                let four = self.s.m.named_struct("dx.types.fouri32", vec![i32t; 4]);
                let r = self.s.op(at, "waveActiveBallot", Attr::NoUnwind, four, 116, &[bit]);
                self.s.flags |= flags::WAVE_OPS;
                let own = self.s.m.extract(at, r, 0);
                let lane = self.console_lane();
                let (k32, z) = (self.s.m.i32(32), self.s.m.i32(0));
                let upper = self.s.m.cmp(at, pred::IUGE, lane, k32);
                let xy = (self.s.m.select(at, upper, z, own), self.s.m.select(at, upper, own, z));
                self.ballots.insert(lo, xy);
                xy
            }
        };
        Ok(if high { y } else { x })
    }

    /// `scc_some` of a mask operation in the body: whether a lane of this host wave has its bit.
    pub(super) fn local_scc_some(&mut self, m: Bool, made: Option<usize>) -> Result<V, Why> {
        let at = self.local_mask_block(made)?;
        let bit = self.boolean(m, at)?;
        let i1t = self.s.t.i1;
        self.s.flags |= flags::WAVE_OPS;
        Ok(self.s.op(at, "waveAnyTrue", Attr::NoUnwind, i1t, 113, &[bit]))
    }

    /// The lane of this host wave that stands for the console's lane `lane` in the body: a scalar
    /// spilled to a lane there is spilled in both halves.
    pub(super) fn local_lane(&mut self, lane: V) -> V {
        let k31 = self.s.m.i32(31);
        self.s.m.bin(self.cur, Bin::And, lane, k31)
    }
}
// cmac-key:sibling-end
