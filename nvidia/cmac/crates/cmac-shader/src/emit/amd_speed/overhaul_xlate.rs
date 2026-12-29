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

// ---- dk-1: shared buffer bounds (`CMAC_AMD_SHARED_BOUNDS`, `PLAN.md` 2f) ----
//
// The lowering's raw read through a view that begins `shift` bytes early (`lower.rs`
// `shifted_bounded` and the clamp in `Shader::op_inner`) is, where the sum may pass 2^32,
// `umin(select((off + shift) <u shift, off, off + shift), C)` with `C = 0x7fff_ffc0`: an add, a
// compare, a select and the clamp a read. With the view's own bound `L = C - shift` (made once
// for the view, a scalar subtract) it is `umin(off, L) + shift`: two a read, and the clamp then
// proven (the result is at most `L + shift = C`).
//
// Exact for every 32-bit `off` and every `shift <= C` (`shared_bound_is_today` checks it):
// - `off <= L`: `off + shift <= C`, no wrap; both give `off + shift`.
// - `off > L`, no wrap: today `umin(off + shift, C) = C`; the new form `L + shift = C`.
// - the sum wraps: `off > 2^32 - 1 - shift >= 2^32 - 1 - C = 0x8000_003f > C`, so today
//   `umin(off, C) = C`; the new form `C`.
// The lowering's bound on the shift (`shift_max`: `CONSTANTS_REACH = 0x7fff_0000` for a heap or
// listed view, 12 for a table's packed one, the value itself for a constant) proves `shift <= C`
// for every view it takes; one it cannot bound so (a constant whole-heap offset past `C`) is left.
// The byte every read is made at is the one it was, so each load returns what it did.

/// The raw-read clamp (`Shader::op_inner`'s cap for opcodes 139/140).
pub const RAW_CAP: u32 = 0x7fff_ffc0;

/// Whether dk-1 takes a read (pure): a read today guarded against the wrap (its offset may pass
/// 2^32 with the shift, `off_max > u32::MAX - shift_max`) and clamped (not proven below the cap),
/// through a view the lowering bounds to begin at most [`RAW_CAP`] bytes early. Elsewhere today's
/// form has no wrap guard (an add and the clamp, already two) and is left.
pub fn shared_bound_applies(off_max: u32, shift_max: u32) -> SharedBound {
    let guarded = off_max > u32::MAX - shift_max;
    let proven = off_max <= RAW_CAP.saturating_sub(shift_max);
    match (guarded && !proven, shift_max <= RAW_CAP) {
        (false, _) => SharedBound::NotGuarded,
        (true, true) => SharedBound::Shared,
        (true, false) => SharedBound::Left,
    }
}

/// [`shared_bound_applies`]'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedBound {
    /// No wrap guard today: nothing to share.
    NotGuarded,
    /// The read takes the view's shared bound.
    Shared,
    /// Guarded, but the shift is not bounded to [`RAW_CAP`]: left as it was (counted).
    Left,
}

/// The byte today's form reads at (pure, for the tests and the notes).
pub fn today_byte(off: u32, shift: u32) -> u32 {
    let sum = off.wrapping_add(shift);
    let sel = if sum < shift { off } else { sum };
    sel.min(RAW_CAP)
}

/// The byte the shared-bound form reads at (pure).
pub fn shared_byte(off: u32, shift: u32) -> u32 {
    off.min(RAW_CAP.wrapping_sub(shift)).wrapping_add(shift)
}

thread_local! {
    /// The reads dk-1 shared and left in the translation being made on this thread (its program
    /// first; a count for another program is started again).
    static SHARED: std::cell::Cell<(u64, u32, u32)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// Counts one read dk-1 met (the lowering calls it).
pub(in crate::emit) fn count_shared(shared: bool) {
    let hash = crate::emit::by_hash::current_hash();
    SHARED.with(|c| {
        let (h, s, l) = c.get();
        let (s, l) = if h == hash { (s, l) } else { (0, 0) };
        c.set(if shared { (hash, s + 1, l) } else { (hash, s, l + 1) });
    });
}

/// The reads shared and left for `hash` so far, and the count started again.
fn take_shared(hash: u64) -> (u32, u32) {
    SHARED.with(|c| {
        let (h, s, l) = c.replace((0, 0, 0));
        if h == hash { (s, l) } else { (0, 0) }
    })
}

// # Round 1 lane "scalar" P2: the list word's address folded (`CMAC_AMD_XR1_LIST_FOLD`)
//
// A view table's descriptor at console byte `u + K` (`u` the table's user-data word, `K` the load's
// constant offset) is the slot in dword `(u + K) / 32` of the stage's lists (`t252`), read today at
// byte `((u + K) >> 5) << 2` (`lower.rs` `heap_slot`): an add, two shifts per read. Folded, the
// byte is `((u >> 5) << 2) + ((K >> 5) << 2)`: the table's part `(u >> 5) << 2` is the same value
// for every read of the table (made once), and each read adds a constant, which the driver takes
// as the load's immediate offset.
//
// Exact by the host's word (`cmac-gpu` `draw.rs`, `table_lists`: the list's byte offset times 8,
// the offset 4-byte aligned in a scratch chunk of at most 4 MiB): `u` is a multiple of 32 below
// 2^26. Then `u + K` does not wrap for `K < 2^31`, and `(u + K) >> 5 = u / 32 + (K >> 5)` (the low
// five bits of `u` are 0), times 4 below 2^29: the same dword for every such pair
// (`list_fold_is_today_for_every_host_word` checks every `u` against `K`'s residues and edges).
// The fold is taken only where `K < 2^31` and `(K >> 5) << 2 < 0x10_0000` (the place pass's
// `fixed_table_offset` takes the folded add only below that, so the forced siblings keep their
// matches), and only where the load's base register is the table's user-data word itself (no
// offset register). A word the host writes that is not such a multiple is counted by `cmac-gpu`
// while the switch is on (`amd.xr1_list_fold_host`): the proof's one outside fact.

/// The largest constant term the fold makes (`opt.rs` `fixed_table_offset`'s bound, exclusive).
pub const LIST_FOLD_MAX_TERM: u32 = 0x10_0000;

/// Whether the fold takes a list read at constant offset `k` (pure).
pub fn list_fold_applies(k: u32) -> bool {
    k < 0x8000_0000 && ((k >> 5) << 2) < LIST_FOLD_MAX_TERM
}

/// The byte of the lists today's form reads for table word `u` and offset `k` (pure).
#[cfg(test)]
pub fn list_byte_today(u: u32, k: u32) -> u32 {
    (u.wrapping_add(k) >> 5) << 2
}

/// The byte of the lists the folded form reads (pure).
#[cfg(test)]
pub fn list_byte_folded(u: u32, k: u32) -> u32 {
    ((u >> 5) << 2).wrapping_add((k >> 5) << 2)
}

/// Whether `u` is a table word the host may write (a multiple of 32 below 2^26; pure).
#[cfg(test)]
pub fn list_word_holds(u: u32) -> bool {
    u.is_multiple_of(32) && u < (1 << 26)
}

thread_local! {
    /// The list reads the fold took and left in the translation being made on this thread.
    static FOLDED: std::cell::Cell<(u64, u32, u32)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// Counts one fixed-offset list read the fold met (the lowering calls it).
pub(in crate::emit) fn count_folded(folded: bool) {
    let hash = crate::emit::by_hash::current_hash();
    FOLDED.with(|c| {
        let (h, f, l) = c.get();
        let (f, l) = if h == hash { (f, l) } else { (0, 0) };
        c.set(if folded { (hash, f + 1, l) } else { (hash, f, l + 1) });
    });
}

fn take_folded(hash: u64) -> (u32, u32) {
    FOLDED.with(|c| {
        let (h, f, l) = c.replace((0, 0, 0));
        if h == hash { (f, l) } else { (0, 0) }
    })
}

// # Translator round 2 item 6b: the fold through a copy of the table's word (`CMAC_AMD_XR2_LIST_FOLD`)
//
// The console code often reads a second table through a register pair it makes first,
// `s_mov_b32 sN, s<word>` and `s_mov_b32 sN+1, 0`, and loads at `s[N:N+1] + K`: the round-1 fold
// left those reads (their base is not the table's own entry register). The lowering reads the same
// low dword either way (`listed_index` takes `i32_of(base)` and adds `K`), and a move copies the 32
// bits as they are, so the base holds the host's table word `u` itself: the same multiple of 32
// below 2^26 the round-1 proof rests on (`cmac-gpu` checks every table's dword-0 word a draw binds,
// this table's too), and the same dword of `t252` for every `K` the fold takes. Taken only where
// the list fold is (`overhaul::runnable` keeps it out of a key without the fold).

thread_local! {
    /// The list reads through a copy of the table's word the fold took and left, this translation.
    static COPIED: std::cell::Cell<(u64, u32, u32)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// Counts one list read through a copy of the table's word (the lowering calls it).
pub(in crate::emit) fn count_copied(folded: bool) {
    let hash = crate::emit::by_hash::current_hash();
    COPIED.with(|c| {
        let (h, f, l) = c.get();
        let (f, l) = if h == hash { (f, l) } else { (0, 0) };
        c.set(if folded { (hash, f + 1, l) } else { (hash, f, l + 1) });
    });
}

fn take_copied(hash: u64) -> (u32, u32) {
    COPIED.with(|c| {
        let (h, f, l) = c.replace((0, 0, 0));
        if h == hash { (f, l) } else { (0, 0) }
    })
}

/// The transforms at the end of `Shader::finish` (after the clean-up and the other late passes):
/// each one the current translation's key named (`overhaul::takes`); nothing in any other.
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    use crate::emit::amd_speed::overhaul as oh;
    // dk-1 runs in the lowering (`lower.rs` `shared_bound`); its note is told here, once a
    // translation.
    if oh::takes(oh::SHARED_BOUNDS) {
        let program = crate::emit::by_hash::current_hash();
        let (sites, left) = take_shared(program);
        oh::told(&oh::TransformNote { program, transform: oh::SHARED_BOUNDS, sites, left });
    }
    // (Round 1 lane "scalar" P2: the fold runs in the lowering, `lower.rs` `list_fold`; its note
    // here, once a translation.)
    if oh::takes(oh::LIST_FOLD) {
        let program = crate::emit::by_hash::current_hash();
        let (sites, left) = take_folded(program);
        oh::told(&oh::TransformNote { program, transform: oh::LIST_FOLD, sites, left });
    }
    // (Round 2 item 6b: the reads through a copy of the table's word, counted apart, once a
    // translation.)
    if oh::takes(oh::LIST_COPY) {
        let program = crate::emit::by_hash::current_hash();
        let (sites, left) = take_copied(program);
        oh::told(&oh::TransformNote { program, transform: oh::LIST_COPY, sites, left });
    }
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

    /// dk-1's identity: the shared-bound byte is today's for every offset and every shift up to
    /// the cap (edges and a spread of values).
    #[test]
    fn the_shared_bound_is_today_for_every_offset_and_shift_up_to_the_cap() {
        let edges = [
            0u32, 1, 3, 4, 8, 12, 0x3f, 0x40, 0x80, 0xffc0, 0x7fff_0000, 0x7fff_ffbf, 0x7fff_ffc0, 0x7fff_ffc1,
            0x7fff_ffff, 0x8000_0000, 0x8000_003f, 0x8000_0040, 0xffff_fff0, 0xffff_fff4, 0xffff_fffc, 0xffff_ffff,
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut values: Vec<u32> = edges.to_vec();
        for _ in 0..4000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            values.push(seed as u32);
        }
        // The edges at or under the cap, then 256 of the spread (past the edges, which `values`
        // begins with) folded under it (review of dk-1, finding 4: the spread was the edges again).
        let at_or_under: Vec<u32> = edges.iter().copied().filter(|&s| s <= RAW_CAP).collect();
        let spread = values.iter().skip(edges.len()).take(256).map(|&s| s % (RAW_CAP + 1));
        let shifts: Vec<u32> = at_or_under.iter().copied().chain(spread).collect();
        assert_eq!((at_or_under.len(), shifts.len()), (13, 13 + 256));
        assert!(shifts.contains(&RAW_CAP) && shifts.contains(&0x7fff_0000) && shifts.contains(&12));
        for &off in &values {
            for &shift in &shifts {
                assert_eq!(shared_byte(off, shift), today_byte(off, shift), "off {off:#x}, shift {shift:#x}");
                assert!(shared_byte(off, shift) <= RAW_CAP, "the clamp is proven");
            }
        }
        // Past the cap the identity fails (why such a read is left): a shift of 2^31 + 0x40 with
        // offset 0 reads at the cap today and at the shift itself in the shared form.
        assert_ne!(shared_byte(0, 0x8000_0040), today_byte(0, 0x8000_0040));
    }

    /// dk-1's choice of read: only a wrap-guarded, clamped read, and only with the shift bounded
    /// to the cap.
    #[test]
    fn the_shared_bound_takes_guarded_reads_with_a_bounded_shift() {
        let reach = 0x7fff_0000;
        // An offset the code computes (unknown): guarded and clamped.
        assert_eq!(shared_bound_applies(u32::MAX, reach), SharedBound::Shared);
        assert_eq!(shared_bound_applies(u32::MAX, 12), SharedBound::Shared);
        assert_eq!(shared_bound_applies(u32::MAX, RAW_CAP), SharedBound::Shared);
        // A shift past the cap (a constant whole-heap offset): left.
        assert_eq!(shared_bound_applies(u32::MAX, RAW_CAP + 1), SharedBound::Left);
        assert_eq!(shared_bound_applies(u32::MAX, 0xffff_fff0), SharedBound::Left);
        // An offset that cannot wrap: today's form has no guard (an add and the clamp).
        assert_eq!(shared_bound_applies(u32::MAX - 12, 12), SharedBound::NotGuarded);
        assert_eq!(shared_bound_applies(0xffff, reach), SharedBound::NotGuarded);
        // A shift of 0 never wraps.
        assert_eq!(shared_bound_applies(u32::MAX, 0), SharedBound::NotGuarded);
    }

    /// dk-1's black box: the reads a translation shared and left are told for its program alone,
    /// once, and a count left by another program is not.
    #[test]
    fn the_shared_bound_count_is_the_translations_own() {
        const P: u64 = 0x915e_0000_0000_0001;
        const Q: u64 = 0x8bbc_0000_0000_0002;
        {
            let _h = crate::emit::by_hash::enter_hash(Q);
            count_shared(true);
        }
        let _h = crate::emit::by_hash::enter_hash(P);
        count_shared(true);
        count_shared(true);
        count_shared(false);
        assert_eq!(take_shared(P), (2, 1));
        assert_eq!(take_shared(P), (0, 0), "taken once");
        {
            let _q = crate::emit::by_hash::enter_hash(Q);
            count_shared(true);
        }
        assert_eq!(take_shared(P), (0, 0), "another program's count");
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

    /// Round 1 lane "scalar" P2: the folded list byte is today's for every table word the host
    /// may write (all 2^21 multiples of 32 below 2^26) against every residue of the offset mod 32,
    /// the small offsets and the top of the range the fold takes; and for every offset the fold
    /// takes (all `k < 0x80_0000`) against the edge words. Both stay below the raw cap.
    #[test]
    fn list_fold_is_today_for_every_host_word() {
        let top = (LIST_FOLD_MAX_TERM >> 2) << 5; // the first offset the fold leaves
        assert_eq!(top, 0x80_0000);
        assert!(list_fold_applies(0) && list_fold_applies(top - 1));
        assert!(!list_fold_applies(top) && !list_fold_applies(0x8000_0000) && !list_fold_applies(u32::MAX));
        let ks: Vec<u32> = (0..256).chain(top - 256..top).collect();
        for u in (0..1u32 << 26).step_by(32) {
            assert!(list_word_holds(u));
            for &k in &ks {
                let (a, b) = (list_byte_today(u, k), list_byte_folded(u, k));
                if a != b {
                    panic!("u {u:#x} k {k:#x}: {a:#x} vs {b:#x}");
                }
                assert!(b < RAW_CAP);
            }
        }
        let edges = [0u32, 32, 64, 0x1000, 0x3f_ffe0, 0x40_0000, (1 << 26) - 64, (1 << 26) - 32];
        for k in 0..top {
            for &u in &edges {
                if list_byte_today(u, k) != list_byte_folded(u, k) {
                    panic!("u {u:#x} k {k:#x}");
                }
            }
        }
        // The one outside fact: a word that is no multiple of 32 (or that wraps) reads another dword,
        // which is why the host counts its words while the switch is on.
        assert!(!list_word_holds(16) && !list_word_holds(1 << 26));
        assert_ne!(list_byte_today(16, 16), list_byte_folded(16, 16));
        assert_ne!(list_byte_today(u32::MAX - 31, 64), list_byte_folded(u32::MAX - 31, 64));
    }

    /// The fold's note: counted per translation, started again for another program.
    #[test]
    fn list_fold_counts_per_program() {
        {
            let _h = crate::emit::by_hash::enter_hash(0x1111);
            count_folded(true);
            count_folded(true);
            count_folded(false);
        }
        assert_eq!(take_folded(0x1111), (2, 1));
        assert_eq!(take_folded(0x1111), (0, 0));
        {
            let _h = crate::emit::by_hash::enter_hash(0x2222);
            count_folded(true);
        }
        assert_eq!(take_folded(0x1111), (0, 0));
    }
}
