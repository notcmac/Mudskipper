//! The next plan's wave N2 translator transforms (`research/next-plan/PLAN.md` 2d, 2026-12-27),
//! run through the overhaul (`amd_speed::overhaul`): each only in a program `CMAC_AMD_OVERHAUL`
//! arms on an AMD host, with its own switch on (`overhaul::HAND`), and only in a translation whose
//! key named it (`overhaul::takes`). A child of `bitcode::opt` for `Module`'s own fields; this
//! file's code is the overhaul's (`overhaul::FILES`), so an edit here re-keys the armed programs
//! alone, and no stock, sibling or feature digest takes it.
//!
//! # emul-2 (a): the view-shift wrap test as a compare (`CMAC_AMD_SCALAR_WRAP`)
//!
//! The lowering's raw-view offset (`lower.rs` `shifted_bounded`) is
//! `select((off + shift) <u shift, off, off + shift)`: `off` itself where the sum passes 2^32.
//! amdxc keeps that test on the vector unit (`v_add_co`, `v_cndmask`, then a `v_readfirstlane`
//! for the scalar load) even when both inputs are uniform; the compare `off >u ~shift` stays on the
//! scalar unit (n0\emul-2.md, RGA gfx1100: 4 VALU fewer a site, 0 `v_readfirstlane`) [measured].
//!
//! Exact by an integer identity, for every pair of 32-bit values: `off + shift` wraps exactly when
//! `off > 2^32 - 1 - shift = ~shift`, and `(off + shift) mod 2^32 < shift` exactly then too (with
//! `shift = 0` both are false). So each rewritten compare gives the same bit in every lane, and
//! the program computes and writes what it did, bit for bit (the twin can prove it).
//!
//! What is rewritten, after the clean-up (so every fold that drops a test proven never to wrap has
//! run first): a 32-bit compare `(a + b) <u b` (or `(b + a) <u b`) that is the condition of a
//! `select(c, a, a + b)` (the wrap guard's shape, nothing else: a carry test elsewhere stays). The
//! `xor b, -1` goes just before the compare, in its block; the add stays (the select reads it).

use super::super::{Bin, Inst, Module, Op, V, pred};

/// What [`Module::scalar_wrap`] did in one translation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WrapCounts {
    /// Wrap guards rewritten to the compare form.
    pub rewritten: u32,
    /// Wrap guards of a width other than 32 bits, left as they were.
    pub left: u32,
}

impl Module {
    /// The addend of `sum` other than `base` when `sum` is `base + x` or `x + base`.
    fn wrap_addend(&self, sum: V, base: V) -> Option<V> {
        let V::Inst(s) = sum else { return None };
        match self.insts[s as usize].op {
            Op::Bin(Bin::Add, a, b) if b == base => Some(a),
            Op::Bin(Bin::Add, a, b) if a == base => Some(b),
            _ => None,
        }
    }

    /// emul-2 (a): every wrap guard `select((a + b) <u b, a, a + b)` of the module made
    /// `select(a >u (b ^ -1), a, a + b)` (the same bit for every value). Pure on the module.
    pub(in crate::emit) fn scalar_wrap(&mut self) -> WrapCounts {
        // The compares that guard a wrap: the condition of `select(c, a, sum)`, `c` = `sum <u b`,
        // `sum` = `a + b`.
        let mut guards: Vec<(u32, V)> = Vec::new();
        for inst in &self.insts {
            let Op::Select(V::Inst(c), t, f) = inst.op else { continue };
            let Op::Cmp(pred::IULT, sum, base) = self.insts[c as usize].op else { continue };
            if sum == f && self.wrap_addend(sum, base) == Some(t) && !guards.iter().any(|g| g.0 == c) {
                guards.push((c, t));
            }
        }
        let mut counts = WrapCounts::default();
        if guards.is_empty() {
            return counts;
        }
        for b in 0..self.blocks.len() {
            let mut at = 0;
            while at < self.blocks[b].body.len() {
                let i = self.blocks[b].body[at];
                if let Some(&(_, off)) = guards.iter().find(|g| g.0 == i)
                    && let Op::Cmp(pred::IULT, _, base) = self.insts[i as usize].op
                {
                    let ty = self.type_of(base);
                    if self.int_bits(ty) != Some(32) {
                        counts.left += 1;
                        at += 1;
                        continue;
                    }
                    let ones = self.k(ty, 32, 0xffff_ffff);
                    let x = self.insts.len() as u32;
                    self.insts.push(Inst { ty, op: Op::Bin(Bin::Xor, base, ones) });
                    self.blocks[b].body.insert(at, x);
                    at += 1;
                    self.insts[i as usize].op = Op::Cmp(pred::IUGT, off, V::Inst(x));
                    counts.rewritten += 1;
                }
                at += 1;
            }
        }
        counts
    }
}

/// The transforms at the end of `Shader::finish` (after the clean-up and the other late passes):
/// each one the current translation's key named (`overhaul::takes`); nothing in any other.
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    use crate::emit::amd_speed::overhaul as oh;
    if oh::takes(oh::SCALAR_WRAP) {
        let c = m.scalar_wrap();
        oh::told(&oh::TransformNote {
            program: crate::emit::by_hash::current_hash(),
            transform: oh::SCALAR_WRAP,
            sites: c.rewritten,
            left: c.left,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::amd_speed::overhaul as oh;

    /// A module of one block: `off`, `shift` from two loads of an i32 input (stand-ins), then
    /// `select((off + shift) <u shift, off, off + shift)`; and a carry test `(x + y) <u y` that no
    /// select guards. Returns the module, the guard compare and the carry compare.
    fn wrap_module() -> (Module, V, V, V) {
        use crate::emit::bitcode::Attr;
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        let (one, two) = (m.i32(1), m.i32(2));
        let off = m.call(b, reads, vec![one, one]);
        let shift = m.call(b, reads, vec![two, two]);
        let sum = m.bin(b, Bin::Add, off, shift);
        let wrapped = m.cmp(b, pred::IULT, sum, shift);
        let sel = m.select(b, wrapped, off, sum);
        let carry_sum = m.bin(b, Bin::Add, sel, shift);
        let carry = m.cmp(b, pred::IULT, carry_sum, shift);
        (m, wrapped, carry, sel)
    }

    fn op(m: &Module, v: V) -> Op {
        let V::Inst(i) = v else { panic!("an instruction") };
        m.insts[i as usize].op.clone()
    }

    #[test]
    fn the_wrap_guard_becomes_the_compare_and_a_carry_test_stays() {
        let (mut m, wrapped, carry, sel) = wrap_module();
        let carry_before = op(&m, carry);
        let c = m.scalar_wrap();
        assert_eq!(c, WrapCounts { rewritten: 1, left: 0 });
        let Op::Cmp(p, a, x) = op(&m, wrapped) else { panic!("a compare") };
        assert_eq!(p, pred::IUGT);
        let Op::Select(_, off, _) = op(&m, sel) else { panic!("the select") };
        assert_eq!(a, off, "the compare reads the offset");
        let Op::Bin(Bin::Xor, _, ones) = op(&m, x) else { panic!("xor") };
        assert_eq!(m.int_k(ones), Some((32, 0xffff_ffff)));
        assert_eq!(format!("{:?}", op(&m, carry)), format!("{carry_before:?}"), "a carry test no select guards is left");
        // The xor lies before the compare in its block.
        let (V::Inst(xi), V::Inst(ci)) = (x, wrapped) else { panic!() };
        let body = &m.blocks.iter().find(|bl| bl.body.contains(&ci)).expect("its block").body;
        assert!(body.iter().position(|&i| i == xi) < body.iter().position(|&i| i == ci));
        // Again: nothing more to rewrite.
        assert_eq!(m.scalar_wrap(), WrapCounts::default());
    }

    /// The identity the rewrite rests on, over the edges and a spread of values.
    #[test]
    fn the_compare_is_the_wrap_test_for_every_value() {
        let edges = [0u32, 1, 2, 0x3f, 0x40, 0x7fff_0000, 0x7fff_ffc0, 0x7fff_ffff, 0x8000_0000, 0xffff_fffe, 0xffff_ffff];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut values: Vec<u32> = edges.to_vec();
        for _ in 0..4000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            values.push(seed as u32);
        }
        for &off in &values {
            for &shift in edges.iter().chain(values.iter().take(64)) {
                let today = off.wrapping_add(shift) < shift;
                let compare = off > !shift;
                assert_eq!(today, compare, "off {off:#x}, shift {shift:#x}");
            }
        }
    }

    /// Only a translation whose key named the transform takes it; a program not keyed so, or keyed
    /// without it, is left as it was.
    #[test]
    fn it_runs_only_where_the_key_named_it() {
        const P: u64 = 0x17af_15c4_015c_b4b6;
        for (keyed, transforms, want) in [
            (P, &[oh::SCALAR_WRAP][..], 1),
            (P, &[][..], 0),
            (P ^ 1, &[oh::SCALAR_WRAP][..], 0),
        ] {
            let (mut m, wrapped, _, _) = wrap_module();
            let before = op(&m, wrapped);
            // The setting pinned off: a key that does not match falls back to the live arming,
            // which must not read this process's environment.
            oh::test_setting(oh::Setting::Off, || {
                oh::test_keyed(keyed, transforms, || {
                    let _h = crate::emit::by_hash::enter_hash(P);
                    run_scoped(&mut m);
                })
            });
            let changed = format!("{:?}", op(&m, wrapped)) != format!("{before:?}");
            assert_eq!(u32::from(changed), want, "keyed {keyed:016x}, {transforms:?}");
        }
    }
}
