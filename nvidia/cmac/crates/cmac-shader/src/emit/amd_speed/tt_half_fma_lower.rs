//! p05-a5's lowering (`CMAC_AMD_HALF_ALU_FMA`, the AMD speed plan; `emit/amd_speed/tt_half_fma.rs`
//! says what and why): a child of `lower.rs`, for the emitter's own state, declared there by the
//! registry's hook (`research/speed-plan/exec/hooks/translator-tune.md`). Each entry returns
//! `None`, and nothing is made or counted, unless the native half form takes the program, the
//! switch takes it on an AMD host, and the site is one of `tt_half_fma::KINDS`; a site kept (not
//! to nearest even, an output modifier, clamp) is counted and returns `None` too, so today's
//! lowering runs.

use super::{Fields, Inst, Lower, Operand, Reg, Why};
use crate::emit::amd_speed::translator_tune::half_fma as hf;
use crate::emit::bitcode::{Bin, V};

impl Lower<'_> {
    /// Whether the site of kind `kind` with `omod` / `clamp` is lowered natively here (counted
    /// either way, once the program is taken).
    fn tt_half_fma_takes(&mut self, kind: usize, omod: u8, clamp: bool) -> bool {
        if self.half_alu.is_none() {
            return false;
        }
        let program = crate::emit::by_hash::current_hash();
        if !hf::takes(program) {
            return false;
        }
        hf::count(program, kind, hf::kept_reason(omod, clamp, self.float_mode.round16))
    }

    /// The hook in `valu16_op` (before its three-source float ops): `v_fma_f16` / `v_fmac_f16` as
    /// one native half fma, or `None` (today's lowering).
    pub(super) fn tt_half_fma(&mut self, inst: &Inst, name: &str, guard: Option<V>) -> Option<Result<(), Why>> {
        let kind = hf::kind_of(name).filter(|&k| k != hf::PK)?;
        let Fields::Valu(v) = &inst.fields else { return None };
        if !self.tt_half_fma_takes(kind, v.omod, v.clamp) {
            return None;
        }
        Some(self.tt_half_fma_scalar(inst, name == "v_fmac_f16", guard))
    }

    fn tt_half_fma_scalar(&mut self, inst: &Inst, fmac: bool, guard: Option<V>) -> Result<(), Why> {
        let Fields::Valu(v) = &inst.fields else {
            unreachable!()
        };
        let c = self.cur;
        let (a, b) = (self.half_native_src(inst, 0)?, self.half_native_src(inst, 1)?);
        let acc = if fmac {
            // The accumulator is the destination's half that is written (as today's lowering
            // reads it: no modifiers).
            let Some(Operand::Vector { reg, .. }) = v.dst else {
                return Err("an accumulator");
            };
            let x = self.i32_of(inst.read(Reg::V(reg)).ok_or("an accumulator")?)?;
            let x = if v.opsel >> 3 & 1 != 0 {
                let k16 = self.s.m.i32(16);
                self.s.m.bin(c, Bin::LShr, x, k16)
            } else {
                x
            };
            let m = self.s.m.i32(0xFFFF);
            let x = self.s.m.bin(c, Bin::And, x, m);
            self.half_of_bits(x)
        } else {
            self.half_native_src(inst, 2)?
        };
        let r = hf::fma(&mut self.s, c, a, b, acc);
        let h = self.bits_of_half(r);
        self.write_half(inst, h, guard)
    }

    /// The hook in `packed16` (after the native half form's packed ops): `v_pk_fma_f16` as one
    /// native half fma for each half, `neg` / `neg_hi` applied to the bits, or `None`.
    pub(super) fn tt_half_fma_packed(&mut self, inst: &Inst, op: &str, guard: Option<V>) -> Option<Result<(), Why>> {
        if hf::kind_of(op) != Some(hf::PK) {
            return None;
        }
        let Fields::Valu(v) = &inst.fields else { return None };
        if !self.tt_half_fma_takes(hf::PK, v.omod, v.clamp) {
            return None;
        }
        Some(self.tt_half_fma_pk(inst, guard))
    }

    fn tt_half_fma_pk(&mut self, inst: &Inst, guard: Option<V>) -> Result<(), Why> {
        let Fields::Valu(v) = &inst.fields else {
            unreachable!()
        };
        let c = self.cur;
        let mut halves = Vec::with_capacity(2);
        for high in [false, true] {
            let neg = if high { v.neg_hi } else { v.neg };
            let mut xs = [V::Const(0); 3];
            for (k, x) in xs.iter_mut().enumerate() {
                let mut h = self.packed_src(inst, k, high, true)?;
                if neg >> k & 1 != 0 {
                    let m = self.s.m.i32(0x8000);
                    h = self.s.m.bin(c, Bin::Xor, h, m);
                }
                *x = self.half_of_bits(h);
            }
            let r = hf::fma(&mut self.s, c, xs[0], xs[1], xs[2]);
            halves.push(self.bits_of_half(r));
        }
        let k16 = self.s.m.i32(16);
        let hi = self.s.m.bin(c, Bin::Shl, halves[1], k16);
        let r = self.s.m.bin(c, Bin::Or, halves[0], hi);
        let Some(Operand::Vector { reg, .. }) = v.dst else {
            return Err("a packed result outside a VGPR");
        };
        self.write(inst, Reg::V(reg), r, guard);
        Ok(())
    }
}
