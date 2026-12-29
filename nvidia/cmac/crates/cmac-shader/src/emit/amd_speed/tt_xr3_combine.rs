//! Translator phase 3, re-optimizing the translation (2026-12-28, `research/translator/phase3/
//! reopt.md` route 2(b)): the integer folds of LLVM's `-instcombine` that made the instruction
//! win on the translated DXIL (`CMAC_AMD_XR3_COMBINE`). Off by default but on an AMD RDNA 3 card (the phase 3 default list, 2026-12-28,
//! `amd_speed::AMD_DEFAULT_VALUES_RDNA3`); an AMD host only.
//!
//! What `-instcombine` changed on the translations (diffed before / after, `IDxcOptimizer`) and
//! what this takes of it:
//!
//! - **i64 address math narrowed** [built]: the lowering builds a 64-bit value from a register
//!   pair (`zext lo | zext hi << 32`, or one `zext` / `sext`), shifts it, and keeps its low half
//!   (`trunc`). Each such `trunc` whose 64-bit tree is made only of `zext` / `sext` of an `i32`
//!   (or an `i1`), constant shifts, `and` / `or` / `xor`, and (for the low half only) `add` /
//!   `sub` / `mul`, is computed in 32 bits: bits `[s, s + 32)` of each node, from its operands'
//!   bits (modular arithmetic: the low 32 bits of a sum, difference or product depend on the
//!   operands' low 32 bits alone; a constant shift moves the window). Exact for every input. A
//!   tree with anything else (a 64-bit product's high half, a join, a call, an arithmetic shift
//!   right of a 64-bit value) stays as it is. Where the 32-bit form would be an `or` / `xor` /
//!   `and` of two new shifts (a funnel shift of the pair, one `v_alignbit_b32` either way), it
//!   stays too, as LLVM leaves it.
//! - **Integer compare / select folds** [built], exact for every input (integers only, no float
//!   compare or float value is read or made):
//!   - `icmp eq|ne (select c, K1, K2), K` -> `c`, `!c`, `true` or `false`;
//!   - `icmp eq|ne (lshr x, 31), 0` -> `icmp sge|slt x, 0` (`x` an `i32`);
//!   - an integer `add`, `sub`, `mul`, `and`, `or`, `xor`, `shl`, `lshr` or `ashr` of a constant
//!     and a `select c, K1, K2` (constant arms, read by nothing else) -> `select c, K op K1,
//!     K op K2` (a shift only by an amount below the width).
//! - **Refused**: `select c, 1, 0` -> `zext c` and `select c, -1, 0` -> `sext c` (most of the
//!   select count `-instcombine` drops; the same `v_cndmask` on the card); `select` of an `i32`
//!   then `bitcast` made a float `select` (the same op); `or (fcmp olt a b), (fcmp ogt a b)` ->
//!   `fcmp one` (the AMD driver takes ONE as UNE, `bitcode::pred::ONE`); every float rewrite
//!   (`c + (-y)` -> `c - y`, predicate inversions); GVN / CSE reuse (more registers live). A
//!   select a legacy product guards (`select(a == 0, 0, a * b)`) is a float select: never read.
//!   `select c, x, x`, a constant condition and nested selects on one condition the clean-up
//!   folds already (`opt`'s `simplify`).
//!
//! Runs once after the clean-up (`Module::optimise`) and before the module's flags are read
//! (so a program with no 64-bit operation left loses `Int64Ops`), then drops what it left dead.
//! Keys: a program this takes has the tag and this file's code in its own rules digest
//! ([`feed`]); no other program's key, and no key on another card or with the switch off, moves.
//! A child of `bitcode::opt` for `Module`'s own fields, as `tt_fma_fuse` is.

use super::super::{Bin, Cast, Inst, Module, Op, V, pred};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch: `1` (or any on word) every program, else a list of program hashes (16 hex digits,
/// separated by commas or spaces); unset, an off word or anything it cannot read: off.
pub const SWITCH: &str = "CMAC_AMD_XR3_COMBINE";

/// The rules digest's tag of a program this takes ("XR3C" 1).
const TAG: u64 = 0x5852_3343_0000_0001;

/// How deep a 64-bit tree is followed from its `trunc`.
const DEPTH: u32 = 12;

/// What the switch takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sel {
    Off,
    /// Every program.
    All,
    /// These programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Sel {
    /// Whether it takes the program `hash` (`0`: outside a translation, never).
    pub fn takes(&self, hash: u64) -> bool {
        match self {
            Sel::Off => false,
            Sel::All => hash != 0,
            Sel::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// The switch's value read (pure): unset, blank or an off word off; an on word every program;
/// else program hashes, and one word it cannot read turns the whole value off (never a guess).
pub fn parse(value: Option<&str>) -> Sel {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Sel::Off;
    };
    let lower = v.to_ascii_lowercase();
    if matches!(lower.as_str(), "0" | "off" | "false" | "no") {
        return Sel::Off;
    }
    if matches!(lower.as_str(), "1" | "on" | "true" | "yes" | "all") {
        return Sel::All;
    }
    let mut list = Vec::new();
    for word in lower.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.trim_start_matches("0x");
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
            _ => return Sel::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Sel::Off } else { Sel::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's switch on this thread (else off).
    static TEST_SEL: std::cell::RefCell<Option<Sel>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` with the switch as `sel` on this thread.
#[cfg(test)]
pub(crate) fn test_sel<R>(sel: Sel, f: impl FnOnce() -> R) -> R {
    let was = TEST_SEL.replace(Some(sel));
    let r = f();
    TEST_SEL.set(was);
    r
}

/// For tests: the switch asked for [`KEY_TEST_PROGRAMS`] (`asked`) or off, on this thread (the
/// shared key test's form).
#[cfg(test)]
pub(crate) fn test_asked<R>(asked: bool, f: impl FnOnce() -> R) -> R {
    test_sel(if asked { Sel::Programs(KEY_TEST_PROGRAMS.to_vec()) } else { Sel::Off }, f)
}

/// The programs the shared key test names (any two hashes, sorted as the switch keeps them).
#[cfg(test)]
pub(crate) const KEY_TEST_PROGRAMS: [u64; 2] = [0x0e6d_44a1_c3f8_2b17, 0x5c1e_0a3d_77b2_9e41];

/// The switch as this process has it (the environment read once).
pub fn sel() -> Sel {
    #[cfg(test)]
    {
        TEST_SEL.with_borrow(|s| s.clone().unwrap_or(Sel::Off))
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: unset, the AMD RDNA 3 default list, `amd_speed::default_value`;
        // one parse per answer)
        static READ: [OnceLock<Sel>; 2] = [const { OnceLock::new() }; 2];
        let default = crate::emit::amd_speed::default_value(SWITCH);
        READ[usize::from(default.is_some())].get_or_init(|| parse(crate::emit::amd_speed::value_or(SWITCH, default).as_deref())).clone()
    }
}

/// Whether the switch, as `sel` on a host that is AMD's or not (`amd`), takes the program `hash`.
/// Never on another maker's card. Pure.
pub fn takes_for(sel: &Sel, amd: bool, hash: u64) -> bool {
    amd && sel.takes(hash)
}

/// [`takes_for`] in this process.
pub fn takes(hash: u64) -> bool {
    takes_for(&sel(), crate::emit::amd_speed::host_amd(), hash)
}

/// Whether the switch is armed in this process: on and an AMD host.
pub fn armed() -> bool {
    crate::emit::amd_speed::host_amd() && sel() != Sel::Off
}

/// What one run of the folds did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Folds {
    /// 64-bit `trunc`s computed in 32 bits.
    pub narrowed: u32,
    /// `icmp eq|ne` of a select of constants made its condition (or a constant).
    pub cmp_select: u32,
    /// `icmp eq|ne (lshr x, 31), 0` made a sign test.
    pub sign_test: u32,
    /// An operation of a constant and a select of constants made a select of constants.
    pub op_select: u32,
    /// Instructions the module has fewer of after the folds and the dead ones dropped (64-bit
    /// ones included; can be below zero only if a narrowing's 64-bit tree stays read elsewhere).
    pub fewer: i32,
}

impl Folds {
    /// Every fold.
    pub fn total(&self) -> u32 {
        self.narrowed + self.cmp_select + self.sign_test + self.op_select
    }
}

/// The hook after the clean-up (`Shader::finish`, before the module's flags are read): in a
/// program this takes, the folds, counted and told. Nothing in any other program, with the
/// switch off or on another card.
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    let program = crate::emit::by_hash::current_hash();
    if !takes(program) {
        return;
    }
    let folds = m.xr3_combine();
    survey(program, folds);
}

/// One bit window of a 64-bit node in 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    /// A constant.
    K(u32),
    /// A value; `shifted`: made by a new shift here.
    Val(V, bool),
}

impl Module {
    /// The folds on the finished module, then the instructions they left dead dropped.
    pub(in crate::emit) fn xr3_combine(&mut self) -> Folds {
        let before = self.live_count();
        let mut f = Folds { narrowed: self.xr3_narrow(), ..Folds::default() };
        for _ in 0..4 {
            let (a, b, c) = self.xr3_int_selects();
            f.cmp_select += a;
            f.sign_test += b;
            f.op_select += c;
            if a + b + c == 0 {
                break;
            }
        }
        if f.total() != 0 {
            let effects = self.effects();
            self.drop_dead_insts(&effects);
        }
        f.fewer = before as i32 - self.live_count() as i32;
        f
    }

    /// Instructions in blocks (joins included).
    fn live_count(&self) -> usize {
        self.blocks.iter().map(|b| b.phis.len() + b.body.len()).sum()
    }

    fn xr3_is_int(&self, v: V, bits: u32) -> bool {
        self.int_bits(self.type_of(v)) == Some(bits)
    }

    /// A new instruction in no block yet (its place is given by the caller).
    fn xr3_new(&mut self, made: &mut Vec<u32>, op: Op) -> V {
        let ty = self.int(32);
        let i = self.insts.len() as u32;
        self.insts.push(Inst { ty, op });
        made.push(i);
        V::Inst(i)
    }

    fn xr3_val(&mut self, p: Piece) -> V {
        match p {
            Piece::K(k) => self.i32(k),
            Piece::Val(v, _) => v,
        }
    }

    /// Every `trunc i64 -> i32` whose tree narrows: the 32-bit form placed right before it and
    /// read in its place. How many.
    fn xr3_narrow(&mut self) -> u32 {
        let mut repl: Vec<Option<V>> = Vec::new();
        let mut n = 0;
        for b in 0..self.blocks.len() {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut out = Vec::with_capacity(body.len());
            for &i in &body {
                let root = match self.insts[i as usize].op {
                    Op::Cast(Cast::Trunc, src) if self.xr3_is_int(src, 64) && self.int_bits(self.insts[i as usize].ty) == Some(32) => Some(src),
                    _ => None,
                };
                if let Some(src) = root {
                    let mark = self.insts.len();
                    let mut made = Vec::new();
                    let mut memo = HashMap::new();
                    match self.xr3_bits(src, 0, DEPTH, &mut made, &mut memo) {
                        Some(p) => {
                            let v = self.xr3_val(p);
                            out.extend_from_slice(&made);
                            if repl.len() < self.insts.len() {
                                repl.resize(self.insts.len(), None);
                            }
                            repl[i as usize] = Some(v);
                            n += 1;
                        }
                        None => self.insts.truncate(mark),
                    }
                }
                out.push(i);
            }
            self.blocks[b].body = out;
        }
        if n != 0 {
            repl.resize(self.insts.len(), None);
            self.rewrite_values(&repl);
        }
        n
    }

    /// Bits `[s, s + 32)` of the 64-bit `v` (`trunc(v >>u s)`), in 32 bits, or `None` where the
    /// tree has a node that does not narrow.
    fn xr3_bits(&mut self, v: V, s: u32, depth: u32, made: &mut Vec<u32>, memo: &mut HashMap<(V, u32), Piece>) -> Option<Piece> {
        debug_assert!(s < 64);
        if let Some((_, k)) = self.int_k(v) {
            return Some(Piece::K((k >> s) as u32));
        }
        if depth == 0 {
            return None;
        }
        if let Some(&p) = memo.get(&(v, s)) {
            return Some(p);
        }
        let V::Inst(i) = v else { return None };
        let op = self.insts[i as usize].op.clone();
        let p = match op {
            Op::Cast(Cast::ZExt, x) => {
                let w = self.int_bits(self.type_of(x))?;
                match (w, s) {
                    (32, 0) => Piece::Val(x, false),
                    (32, s) if s < 32 => {
                        let k = self.i32(s);
                        Piece::Val(self.xr3_new(made, Op::Bin(Bin::LShr, x, k)), true)
                    }
                    (1, 0) => Piece::Val(self.xr3_new(made, Op::Cast(Cast::ZExt, x)), false),
                    (32 | 1, _) => Piece::K(0),
                    _ => return None,
                }
            }
            Op::Cast(Cast::SExt, x) => {
                if !self.xr3_is_int(x, 32) {
                    return None;
                }
                match s {
                    0 => Piece::Val(x, false),
                    1..=31 => {
                        let k = self.i32(s);
                        Piece::Val(self.xr3_new(made, Op::Bin(Bin::AShr, x, k)), true)
                    }
                    _ => {
                        let k = self.i32(31);
                        let sign = self.xr3_new(made, Op::Bin(Bin::AShr, x, k));
                        if s == 32 {
                            Piece::Val(sign, true)
                        } else {
                            let k = self.i32(s - 32);
                            Piece::Val(self.xr3_new(made, Op::Bin(Bin::LShr, sign, k)), true)
                        }
                    }
                }
            }
            Op::Bin(Bin::Shl, a, amount) => {
                let (_, k) = self.int_k(amount)?;
                if k >= 64 {
                    return None;
                }
                let k = k as u32;
                if s >= k {
                    self.xr3_bits(a, s - k, depth - 1, made, memo)?
                } else if k - s >= 32 {
                    Piece::K(0)
                } else {
                    let d = k - s;
                    match self.xr3_bits(a, 0, depth - 1, made, memo)? {
                        Piece::K(x) => Piece::K(x << d),
                        Piece::Val(x, _) => {
                            let kd = self.i32(d);
                            Piece::Val(self.xr3_new(made, Op::Bin(Bin::Shl, x, kd)), true)
                        }
                    }
                }
            }
            Op::Bin(Bin::LShr, a, amount) => {
                let (_, k) = self.int_k(amount)?;
                if k >= 64 {
                    return None;
                }
                let t = s + k as u32;
                if t >= 64 { Piece::K(0) } else { self.xr3_bits(a, t, depth - 1, made, memo)? }
            }
            Op::Bin(op @ (Bin::And | Bin::Or | Bin::Xor), a, b) => {
                let pa = self.xr3_bits(a, s, depth - 1, made, memo)?;
                let pb = self.xr3_bits(b, s, depth - 1, made, memo)?;
                match (pa, pb) {
                    (Piece::K(x), Piece::K(y)) => Piece::K(match op {
                        Bin::And => x & y,
                        Bin::Or => x | y,
                        _ => x ^ y,
                    }),
                    (Piece::K(k), p @ Piece::Val(..)) | (p @ Piece::Val(..), Piece::K(k)) => match (op, k) {
                        (Bin::And, 0) => Piece::K(0),
                        (Bin::And, u32::MAX) | (Bin::Or | Bin::Xor, 0) => p,
                        (Bin::Or, u32::MAX) => Piece::K(u32::MAX),
                        _ => {
                            let Piece::Val(x, _) = p else { unreachable!() };
                            let kv = self.i32(k);
                            Piece::Val(self.xr3_new(made, Op::Bin(op, x, kv)), false)
                        }
                    },
                    (Piece::Val(x, sx), Piece::Val(y, sy)) => {
                        // Two halves of the pair shifted into one word: a funnel shift, one
                        // `v_alignbit_b32` as the 64-bit shift is; LLVM leaves it too.
                        if sx || sy {
                            return None;
                        }
                        Piece::Val(self.xr3_new(made, Op::Bin(op, x, y)), false)
                    }
                }
            }
            Op::Bin(op @ (Bin::Add | Bin::Sub | Bin::Mul), a, b) if s == 0 => {
                let pa = self.xr3_bits(a, 0, depth - 1, made, memo)?;
                let pb = self.xr3_bits(b, 0, depth - 1, made, memo)?;
                match (pa, pb) {
                    (Piece::K(x), Piece::K(y)) => Piece::K(match op {
                        Bin::Add => x.wrapping_add(y),
                        Bin::Sub => x.wrapping_sub(y),
                        _ => x.wrapping_mul(y),
                    }),
                    (p, Piece::K(0)) if op != Bin::Mul => p,
                    (Piece::K(0), p) if op == Bin::Add => p,
                    _ => {
                        let (x, y) = (self.xr3_val(pa), self.xr3_val(pb));
                        Piece::Val(self.xr3_new(made, Op::Bin(op, x, y)), false)
                    }
                }
            }
            _ => return None,
        };
        memo.insert((v, s), p);
        Some(p)
    }

    /// How many times each instruction is read (operands, joins, branch conditions).
    fn xr3_reads(&self) -> Vec<u32> {
        let mut n = vec![0u32; self.insts.len()];
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                let mut op = self.insts[i as usize].op.clone();
                super::map_operands(&mut op, |v| {
                    if let V::Inst(x) = v {
                        n[x as usize] += 1;
                    }
                    v
                });
            }
            if let Some(super::super::Term::CondBr(V::Inst(c), ..)) = blk.term {
                n[c as usize] += 1;
            }
        }
        n
    }

    /// `select c, K1, K2` of integer constants: `(c, K1, K2, bits)`.
    fn xr3_select_k(&self, v: V) -> Option<(V, u64, u64, u32)> {
        let V::Inst(i) = v else { return None };
        let Op::Select(c, t, f) = self.insts[i as usize].op else { return None };
        if self.is_undef(c) || self.int_k(c).is_some() {
            return None;
        }
        let (bits, a) = self.int_k(t)?;
        let (_, b) = self.int_k(f)?;
        Some((c, a, b, bits))
    }

    /// One walk of the integer compare / select folds: (compares of a select of constants,
    /// sign tests, operations folded into a select).
    fn xr3_int_selects(&mut self) -> (u32, u32, u32) {
        let reads = self.xr3_reads();
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let (mut cs, mut st, mut os) = (0, 0, 0);
        let order: Vec<u32> = self.blocks.iter().flat_map(|b| b.body.clone()).collect();
        for i in order {
            // (nothing reads it: dead, or a fold of an earlier walk already read in its place)
            if reads[i as usize] == 0 {
                continue;
            }
            match self.insts[i as usize].op.clone() {
                Op::Cmp(p @ (pred::EQ | pred::NE), a, b) => {
                    let (x, k) = match (self.int_k(a), self.int_k(b)) {
                        (None, Some((_, k))) => (a, k),
                        (Some((_, k)), None) => (b, k),
                        _ => continue,
                    };
                    let eq = p == pred::EQ;
                    if let Some((c, k1, k2, _)) = self.xr3_select_k(x) {
                        // Per lane the select gives k1 where `c`, else k2.
                        let (on_t, on_f) = ((k1 == k) == eq, (k2 == k) == eq);
                        let new = match (on_t, on_f) {
                            (true, true) => Some(self.bool(true)),
                            (false, false) => Some(self.bool(false)),
                            (true, false) => Some(c),
                            (false, true) => None,
                        };
                        match new {
                            Some(v) => repl[i as usize] = Some(v),
                            None => {
                                let yes = self.bool(true);
                                self.insts[i as usize].op = Op::Bin(Bin::Xor, c, yes);
                            }
                        }
                        cs += 1;
                        continue;
                    }
                    if k == 0
                        && let V::Inst(xi) = x
                        && let Op::Bin(Bin::LShr, y, amount) = self.insts[xi as usize].op
                        && self.int_k(amount) == Some((32, 31))
                        && self.xr3_is_int(y, 32)
                    {
                        // The sign bit clear: `y >= 0` (signed); set: `y < 0`.
                        let zero = self.i32(0);
                        self.insts[i as usize].op = Op::Cmp(if eq { pred::SGE } else { pred::SLT }, y, zero);
                        st += 1;
                    }
                }
                Op::Bin(op, a, b) => {
                    let ty = self.insts[i as usize].ty;
                    let Some(bits) = self.int_bits(ty).filter(|&w| w > 1 && w <= 64) else { continue };
                    let (sel, k, k_left) = match (self.int_k(a), self.int_k(b)) {
                        (None, Some((_, k))) => (a, k, false),
                        (Some((_, k)), None) => (b, k, true),
                        _ => continue,
                    };
                    let V::Inst(si) = sel else { continue };
                    if reads[si as usize] != 1 {
                        continue;
                    }
                    let Some((c, k1, k2, _)) = self.xr3_select_k(sel) else { continue };
                    let eval = |x: u64| -> Option<u64> {
                        let (l, r) = if k_left { (k, x) } else { (x, k) };
                        xr3_eval(op, bits, l, r)
                    };
                    let (Some(r1), Some(r2)) = (eval(k1), eval(k2)) else { continue };
                    let (t, f) = (self.k(ty, bits, r1), self.k(ty, bits, r2));
                    self.insts[i as usize].op = Op::Select(c, t, f);
                    os += 1;
                }
                _ => {}
            }
        }
        if cs != 0 {
            self.rewrite_values(&repl);
        }
        (cs, st, os)
    }
}

/// `l op r` in `bits` bits (both already masked); `None` for an operation not folded here or a
/// shift by the width or more (no defined value).
fn xr3_eval(op: Bin, bits: u32, l: u64, r: u64) -> Option<u64> {
    let m = super::mask(bits);
    let v = match op {
        Bin::Add => l.wrapping_add(r),
        Bin::Sub => l.wrapping_sub(r),
        Bin::Mul => l.wrapping_mul(r),
        Bin::And => l & r,
        Bin::Or => l | r,
        Bin::Xor => l ^ r,
        Bin::Shl if r < u64::from(bits) => l << r,
        Bin::LShr if r < u64::from(bits) => l >> r,
        Bin::AShr if r < u64::from(bits) => (super::signed(bits, l) >> r) as u64,
        _ => return None,
    };
    Some(v & m)
}

/// The rules digest of `hash` (`by_hash::rules_for`): the tag and this form's code where
/// [`takes`] says so; nothing for every other program, with the switch off or on another card.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    // (the program itself too, so each program taken has a digest of its own)
    f.u64(hash);
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_xr3_combine.rs")).as_bytes()).as_bytes());
    if !ARMED.swap(true, Relaxed) {
        tell(&CombineNote { program: hash, kind: CombineKind::Armed, folds: Folds::default(), counts: counts() });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// What a [`CombineNote`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombineKind {
    /// A program was keyed with the switch on (once a process).
    Armed,
    /// A program's module was folded (again whenever a later run changes its counts).
    Folded,
}

impl CombineKind {
    /// Its number in the event's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            CombineKind::Armed => 0,
            CombineKind::Folded => 1,
        }
    }
}

/// The programs folded since the start (each by its latest translation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CombineCounts {
    pub armed: bool,
    pub programs: u64,
    /// 64-bit `trunc`s narrowed, in all.
    pub narrowed: u64,
    /// Compare / select folds, in all.
    pub selects: u64,
    /// Translations folded (retries included).
    pub runs: u64,
}

/// One thing the folds did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CombineNote {
    pub program: u64,
    pub kind: CombineKind,
    /// The translation's folds (empty for [`CombineKind::Armed`]).
    pub folds: Folds,
    pub counts: CombineCounts,
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, Folds>,
    runs: u64,
}

impl Survey {
    fn counts(&self) -> CombineCounts {
        CombineCounts {
            armed: ARMED.load(Relaxed),
            programs: self.seen.len() as u64,
            narrowed: self.seen.values().map(|f| u64::from(f.narrowed)).sum(),
            selects: self.seen.values().map(|f| u64::from(f.cmp_select + f.sign_test + f.op_select)).sum(),
            runs: self.runs,
        }
    }
}

static ARMED: AtomicBool = AtomicBool::new(false);
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);
static NOTE: OnceLock<fn(&CombineNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&CombineNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> CombineCounts {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(s) => s.counts(),
        None => CombineCounts { armed: ARMED.load(Relaxed), ..CombineCounts::default() },
    }
}

fn survey(program: u64, folds: Folds) {
    let (changed, counts) = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        s.runs += 1;
        let changed = s.seen.insert(program, folds) != Some(folds);
        (changed, s.counts())
    };
    if changed {
        tell(&CombineNote { program, kind: CombineKind::Folded, folds, counts });
    }
}

fn tell(n: &CombineNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::amd_speed::test_host;
    use crate::emit::bitcode::{Attr, Term};
    use crate::emit::shader::Shader;

    const P: u64 = 0x5c1e_0a3d_77b2_9e41;

    #[test]
    fn the_switch_reads_all_a_list_or_off() {
        assert_eq!(parse(None), Sel::Off);
        for off in ["", " ", "0", "off", "OFF", "false", "no"] {
            assert_eq!(parse(Some(off)), Sel::Off, "{off:?}");
        }
        for all in ["1", "on", "true", "yes", "all"] {
            assert_eq!(parse(Some(all)), Sel::All, "{all}");
        }
        assert_eq!(parse(Some("0e6d44a1c3f82b17, 5c1e0a3d77b29e41 5c1e0a3d77b29e41")), Sel::Programs(vec![0x0e6d_44a1_c3f8_2b17, P]));
        assert_eq!(parse(Some("5c1e0a3d77b29e41, zz")), Sel::Off, "one word it cannot read");
        assert_eq!(parse(Some("5c1e0a3d77b2")), Sel::Off, "a short hash");
        assert!(!Sel::All.takes(0), "outside a translation");
    }

    #[test]
    fn it_takes_programs_only_on_an_amd_host() {
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            assert!(takes_for(&sel, true, P));
            assert!(!takes_for(&sel, false, P), "another card (NVIDIA)");
        }
        assert!(!takes_for(&Sel::Off, true, P));
        assert!(!takes_for(&Sel::Programs(vec![P]), true, P ^ 1));
        for (amd, on) in [(false, false), (true, true)] {
            test_host(amd, || {
                test_sel(Sel::All, || assert_eq!((takes(P), armed()), (on, on), "amd {amd}"));
                test_sel(Sel::Off, || assert!(!takes(P) && !armed()));
            });
        }
    }

    #[test]
    fn the_key_moves_only_for_a_program_it_takes_on_an_amd_host() {
        let digest = |hash: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed(hash, &mut f);
            (fed, f.finish_for_tests())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        for (amd, sel) in [(false, Sel::Off), (false, Sel::All), (true, Sel::Off)] {
            test_host(amd, || test_sel(sel.clone(), || assert_eq!(digest(P), (false, empty), "off: amd {amd}, {sel:?}")));
        }
        test_host(true, || {
            test_sel(Sel::Programs(vec![P]), || {
                let (fed, d) = digest(P);
                assert!(fed && d != empty);
                assert_eq!(digest(P), (true, d));
                assert_eq!(digest(P ^ 1), (false, empty));
            });
        });
    }

    // ---- the folds, against a small interpreter ----

    /// The value of `v` (masked to its width) with the leaf calls' values `leaf` (by order made).
    fn eval(m: &Module, v: V, leaves: &HashMap<u32, u64>) -> u64 {
        if let Some((_, k)) = m.int_k(v) {
            return k;
        }
        let V::Inst(i) = v else { panic!("{v:?}") };
        let bits = m.int_bits(m.insts[i as usize].ty).expect("an integer");
        let mk = super::super::mask(bits);
        let width = |x: V| m.int_bits(m.type_of(x)).unwrap();
        let r = match m.insts[i as usize].op.clone() {
            Op::Call(..) => leaves[&i],
            Op::Bin(op, a, b) => {
                let (x, y) = (eval(m, a, leaves), eval(m, b, leaves));
                // (a shift by the width or more: the amount's low bits, as the card takes it; never
                // folded, so before and after agree whatever it gives)
                xr3_eval(op, bits, x, y).unwrap_or_else(|| xr3_eval(op, bits, x, y % u64::from(bits)).expect("defined"))
            }
            Op::Cast(Cast::ZExt, x) => eval(m, x, leaves),
            Op::Cast(Cast::SExt, x) => super::super::signed(width(x), eval(m, x, leaves)) as u64,
            Op::Cast(Cast::Trunc, x) => eval(m, x, leaves),
            Op::Select(c, t, f) => {
                if eval(m, c, leaves) & 1 != 0 { eval(m, t, leaves) } else { eval(m, f, leaves) }
            }
            Op::Cmp(p, a, b) => {
                let w = width(a);
                let (x, y) = (eval(m, a, leaves), eval(m, b, leaves));
                let (sx, sy) = (super::super::signed(w, x), super::super::signed(w, y));
                u64::from(match p {
                    pred::EQ => x == y,
                    pred::NE => x != y,
                    pred::IUGT => x > y,
                    pred::IULT => x < y,
                    pred::SGT => sx > sy,
                    pred::SGE => sx >= sy,
                    pred::SLT => sx < sy,
                    pred::SLE => sx <= sy,
                    _ => panic!("pred {p}"),
                })
            }
            op => panic!("{op:?}"),
        };
        r & mk
    }

    const EDGES: [u32; 12] = [0, 1, 2, 31, 32, 0x7fff_ffff, 0x8000_0000, 0x8000_0001, 0xffff_fffe, 0xffff_ffff, 0x1234_5678, 0xdead_beef];

    /// A module with two `i32` leaves (`threadId` calls), `build` making one root from them,
    /// read by a call with an effect; the root's value before and after the folds for every
    /// pair of edge values, and the folds.
    fn check(build: impl Fn(&mut Shader, usize, V, V) -> V) -> Folds {
        let mut s = Shader::new(false);
        let b = s.entry;
        let i32t = s.t.i32;
        let void = s.t.void;
        let (k0, k1) = (s.m.i32(0), s.m.i32(1));
        let x = s.op(b, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
        let y = s.op(b, "threadId.i32", Attr::ReadNone, i32t, 93, &[k1]);
        let root = build(&mut s, b, x, y);
        let rt = s.m.type_of(root);
        let root32 = if s.m.int_bits(rt) == Some(1) { s.m.cast(b, Cast::ZExt, root, i32t) } else { root };
        let sink = s.op(b, "sink.i32", Attr::NoUnwind, void, 0, &[root32]);
        s.m.terminate(b, Term::Ret);
        let (V::Inst(xi), V::Inst(yi), V::Inst(si)) = (x, y, sink) else { unreachable!() };
        let read = |m: &Module| {
            let Op::Call(_, args) = &m.insts[si as usize].op else { unreachable!() };
            args[1]
        };
        let before: Vec<u64> = EDGES
            .iter()
            .flat_map(|&a| EDGES.iter().map(move |&c| (a, c)))
            .map(|(a, c)| eval(&s.m, read(&s.m), &HashMap::from([(xi, u64::from(a)), (yi, u64::from(c))])))
            .collect();
        let folds = s.m.xr3_combine();
        let after: Vec<u64> = EDGES
            .iter()
            .flat_map(|&a| EDGES.iter().map(move |&c| (a, c)))
            .map(|(a, c)| eval(&s.m, read(&s.m), &HashMap::from([(xi, u64::from(a)), (yi, u64::from(c))])))
            .collect();
        assert_eq!(before, after, "{folds:?}");
        assert!(!s.m.blocks.iter().flat_map(|b| &b.body).any(|&i| m_is_i64(&s.m, i)) || folds.narrowed == 0, "no 64-bit op left once narrowed");
        folds
    }

    fn m_is_i64(m: &Module, i: u32) -> bool {
        m.int_bits(m.insts[i as usize].ty) == Some(64)
    }

    fn i64t(s: &mut Shader) -> crate::emit::bitcode::Ty {
        s.m.int(64)
    }

    /// `zext x | zext y << 32`: the pair as the lowering builds it.
    fn pair(s: &mut Shader, b: usize, x: V, y: V) -> V {
        let t = i64t(s);
        let lo = s.m.cast(b, Cast::ZExt, x, t);
        let hi = s.m.cast(b, Cast::ZExt, y, t);
        let k32 = s.m.int_const(t, 32);
        let hs = s.m.bin(b, Bin::Shl, hi, k32);
        s.m.bin(b, Bin::Or, lo, hs)
    }

    fn trunc(s: &mut Shader, b: usize, v: V) -> V {
        let t = s.t.i32;
        s.m.cast(b, Cast::Trunc, v, t)
    }

    #[test]
    fn a_pair_shifted_left_then_truncated_narrows() {
        // trunc((zext lo | (zext(lo >> 31) << 32)) << 2): the sign-extended address times 4.
        let f = check(|s, b, x, _| {
            let k31 = s.m.i32(31);
            let sign = s.m.bin(b, Bin::AShr, x, k31);
            let p = pair(s, b, x, sign);
            let t = i64t(s);
            let k2 = s.m.int_const(t, 2);
            let sh = s.m.bin(b, Bin::Shl, p, k2);
            trunc(s, b, sh)
        });
        assert_eq!(f.narrowed, 1);
        assert!(f.fewer > 0, "{f:?}");
    }

    #[test]
    fn the_high_half_of_a_shift_narrows() {
        // trunc(lshr(shl(zext x, 6), 32)) == x >> 26, and trunc(shl(zext x, 40)) == 0.
        for (k, back) in [(6, 32), (0, 32), (31, 32), (40, 0), (8, 40)] {
            let f = check(|s, b, x, _| {
                let t = i64t(s);
                let z = s.m.cast(b, Cast::ZExt, x, t);
                let kk = s.m.int_const(t, k);
                let sh = s.m.bin(b, Bin::Shl, z, kk);
                let kb = s.m.int_const(t, back);
                let r = s.m.bin(b, Bin::LShr, sh, kb);
                trunc(s, b, r)
            });
            assert_eq!(f.narrowed, 1, "{k} {back}");
        }
    }

    #[test]
    fn sign_extensions_add_sub_mul_and_logic_narrow() {
        for s_amt in [0, 1, 31, 32, 33, 63] {
            let f = check(|s, b, x, y| {
                let t = i64t(s);
                let sx = s.m.cast(b, Cast::SExt, x, t);
                let k = s.m.int_const(t, s_amt);
                let r = s.m.bin(b, Bin::LShr, sx, k);
                let _ = y;
                trunc(s, b, r)
            });
            assert_eq!(f.narrowed, 1, "sext >> {s_amt}");
        }
        for op in [Bin::Add, Bin::Sub, Bin::Mul, Bin::And, Bin::Or, Bin::Xor] {
            let f = check(|s, b, x, y| {
                let t = i64t(s);
                let a = s.m.cast(b, Cast::SExt, x, t);
                let c = s.m.cast(b, Cast::ZExt, y, t);
                let r = s.m.bin(b, op, a, c);
                let k = s.m.int_const(t, 0x1_0000_0003);
                let r = s.m.bin(b, op, r, k);
                trunc(s, b, r)
            });
            assert_eq!(f.narrowed, 1, "{op:?}");
        }
    }

    #[test]
    fn what_needs_the_high_bits_or_is_a_funnel_stays() {
        // The high half of a 64-bit product (carries) stays.
        let f = check(|s, b, x, y| {
            let t = i64t(s);
            let a = s.m.cast(b, Cast::ZExt, x, t);
            let c = s.m.cast(b, Cast::ZExt, y, t);
            let p = s.m.bin(b, Bin::Mul, a, c);
            let k = s.m.int_const(t, 32);
            let r = s.m.bin(b, Bin::LShr, p, k);
            trunc(s, b, r)
        });
        assert_eq!(f.narrowed, 0);
        // A sum's high half stays.
        let f = check(|s, b, x, y| {
            let t = i64t(s);
            let a = s.m.cast(b, Cast::ZExt, x, t);
            let c = s.m.cast(b, Cast::ZExt, y, t);
            let p = s.m.bin(b, Bin::Add, a, c);
            let k = s.m.int_const(t, 32);
            let r = s.m.bin(b, Bin::LShr, p, k);
            trunc(s, b, r)
        });
        assert_eq!(f.narrowed, 0);
        // The pair shifted right by 8: a funnel shift, left as it is.
        let f = check(|s, b, x, y| {
            let p = pair(s, b, x, y);
            let t = i64t(s);
            let k = s.m.int_const(t, 8);
            let r = s.m.bin(b, Bin::LShr, p, k);
            trunc(s, b, r)
        });
        assert_eq!(f.narrowed, 0);
        // ... but by 40 (the high word alone) it narrows.
        let f = check(|s, b, x, y| {
            let p = pair(s, b, x, y);
            let t = i64t(s);
            let k = s.m.int_const(t, 8);
            let r = s.m.bin(b, Bin::LShr, p, k);
            let k = s.m.int_const(t, 32);
            let r = s.m.bin(b, Bin::LShr, r, k);
            trunc(s, b, r)
        });
        assert_eq!(f.narrowed, 1);
    }

    #[test]
    fn a_compare_of_a_select_of_constants_is_its_condition() {
        for (p, k1, k2, k) in [
            (pred::EQ, 1, 0, 1),
            (pred::EQ, 1, 0, 0),
            (pred::NE, 1, 0, 0),
            (pred::NE, 7, 7, 7),
            (pred::EQ, 7, 7, 7),
            (pred::EQ, 6, 9, 3),
            (pred::NE, 0xffff_ffff, 0, 0),
        ] {
            let f = check(|s, b, x, y| {
                let c = s.m.cmp(b, pred::SLT, x, y);
                let (a, z) = (s.m.i32(k1), s.m.i32(k2));
                let sel = s.m.select(b, c, a, z);
                let kk = s.m.i32(k);
                s.m.cmp(b, p, kk, sel)
            });
            assert_eq!(f.cmp_select, 1, "{p} {k1} {k2} {k}: {f:?}");
        }
    }

    #[test]
    fn a_sign_bit_test_is_a_signed_compare() {
        for p in [pred::EQ, pred::NE] {
            let f = check(|s, b, x, _| {
                let k = s.m.i32(31);
                let sh = s.m.bin(b, Bin::LShr, x, k);
                let z = s.m.i32(0);
                s.m.cmp(b, p, z, sh)
            });
            assert_eq!(f.sign_test, 1);
        }
        // `lshr x, 30` is not a sign test.
        let f = check(|s, b, x, _| {
            let k = s.m.i32(30);
            let sh = s.m.bin(b, Bin::LShr, x, k);
            let z = s.m.i32(0);
            s.m.cmp(b, pred::NE, sh, z)
        });
        assert_eq!(f.sign_test, 0);
    }

    #[test]
    fn an_operation_on_a_select_of_constants_folds_into_it() {
        for op in [Bin::Add, Bin::Sub, Bin::Mul, Bin::And, Bin::Or, Bin::Xor, Bin::Shl, Bin::LShr, Bin::AShr] {
            for left in [false, true] {
                let f = check(|s, b, x, y| {
                    let c = s.m.cmp(b, pred::IULT, x, y);
                    let (a, z) = (s.m.i32(0xffff_fff9), s.m.i32(3));
                    let sel = s.m.select(b, c, a, z);
                    let k = s.m.i32(if left { 0x8000_0003 } else { 5 });
                    if left { s.m.bin(b, op, k, sel) } else { s.m.bin(b, op, sel, k) }
                });
                // A shift by 0xfffffff9 has no defined value: not folded.
                let shift_by_big = left && matches!(op, Bin::Shl | Bin::LShr | Bin::AShr);
                assert_eq!(f.op_select, u32::from(!shift_by_big), "{op:?} left {left}");
            }
        }
        // A select read twice stays (the fold would add one).
        let f = check(|s, b, x, y| {
            let c = s.m.cmp(b, pred::IULT, x, y);
            let (a, z) = (s.m.i32(1), s.m.i32(3));
            let sel = s.m.select(b, c, a, z);
            let k = s.m.i32(5);
            let r = s.m.bin(b, Bin::Add, sel, k);
            s.m.bin(b, Bin::Xor, r, sel)
        });
        assert_eq!(f.op_select, 0);
    }

    #[test]
    fn floats_are_never_touched() {
        // A legacy product's guard select (`select(a == 0, 0, a * b)`) and a float compare stay
        // byte for byte.
        let mut s = Shader::new(false);
        let b = s.entry;
        let f32t = s.t.f32;
        let void = s.t.void;
        let k0 = s.m.i32(0);
        let a = s.op(b, "loadInput.f32", Attr::ReadNone, f32t, 4, &[k0]);
        let c = s.op(b, "loadInput.f32", Attr::ReadNone, f32t, 4, &[k0]);
        let zero = s.m.f32(0);
        let mul = s.m.bin(b, Bin::Mul, a, c);
        let z = s.m.cmp(b, pred::OEQ, a, zero);
        let sel = s.m.select(b, z, zero, mul);
        let _ = s.op(b, "sink.f32", Attr::NoUnwind, void, 0, &[sel]);
        s.m.terminate(b, Term::Ret);
        let before = s.m.write();
        assert_eq!(s.m.xr3_combine(), Folds::default());
        assert_eq!(before, s.m.write());
    }

    /// The NVIDIA / off path: with the switch off, set on another card, or for another program,
    /// the module is byte for byte as before.
    #[test]
    fn the_off_path_leaves_the_module_byte_for_byte() {
        let make = || {
            let mut s = Shader::new(false);
            let b = s.entry;
            let i32t = s.t.i32;
            let void = s.t.void;
            let k0 = s.m.i32(0);
            let x = s.op(b, "threadId.i32", Attr::ReadNone, i32t, 93, &[k0]);
            let t = s.m.int(64);
            let z = s.m.cast(b, Cast::ZExt, x, t);
            let k = s.m.int_const(t, 2);
            let sh = s.m.bin(b, Bin::Shl, z, k);
            let r = s.m.cast(b, Cast::Trunc, sh, i32t);
            let _ = s.op(b, "sink.i32", Attr::NoUnwind, void, 0, &[r]);
            s.m.terminate(b, Term::Ret);
            s
        };
        for (amd, sel, hash) in [(false, Sel::All, P), (false, Sel::Programs(vec![P]), P), (true, Sel::Off, P), (true, Sel::Programs(vec![P]), P ^ 1)] {
            let mut s = make();
            let before = s.m.write();
            test_host(amd, || {
                test_sel(sel.clone(), || {
                    let _h = crate::emit::by_hash::enter_hash(hash);
                    run_scoped(&mut s.m);
                })
            });
            assert_eq!(before, s.m.write(), "off: amd {amd}, {sel:?}");
        }
        let mut s = make();
        let before = s.m.write();
        test_host(true, || {
            test_sel(Sel::All, || {
                let _h = crate::emit::by_hash::enter_hash(P);
                run_scoped(&mut s.m);
            })
        });
        assert_ne!(before, s.m.write(), "on");
        assert!(!s.m.blocks.iter().flat_map(|b| &b.body).any(|&i| m_is_i64(&s.m, i)));
    }
}
