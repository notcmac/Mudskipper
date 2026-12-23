// cmac-key:sibling-begin
// cmac-key:new-work-begin const-learn
//! Learned constants written into a program's own translation (the learning plan's C1, under
//! `CMAC_CONST_LEARN`'s part; 2026-12-23).
//!
//! The host learns constant dwords a hot program reads from its table constant views that never
//! change while the title plays ([`KnownField`]: the view's place in its table, the byte in the
//! view, the 32 bits). This pass makes a **specialised** translation of that program with those
//! dwords written in, and the host runs it only where a guard ([`guard_word`]) found every
//! written dword equal to the live bytes; else the original runs.
//!
//! **Where it sits.** The file is `emit/new_work/const_spec.rs`, a child of `emit::bitcode` (for
//! the module's insides) by a `#[path]` line there. Two one-line hooks, added by the merge (not by
//! this lane, which leaves `lower.rs` and `shader.rs` alone), feed it:
//!
//! - [`note`], in `Lower::smem`'s table-constant path right after the fixed-offset
//!   `extract` (`lower.rs`, `let x = self.s.m.extract(c, row, (byte >> 2) & 3);`): which IR value
//!   is which dword. The lowering is otherwise unchanged, so every ABI field of the translation
//!   (`constant_reads`, `root_cbvs`, `user_data`, ...) is the original's;
//! - [`substitute_scoped`], in `Shader::finish` before `fold_mesh` and the clean-up: the
//!   substitution itself ([`substitute`]).
//!
//! Neither does anything outside a learned-constant scope ([`translate_const`]), and the scope
//! does nothing unless the part is on ([`crate::emit::NEW_WORK_CONST_LEARN`], said by
//! `cmac-gpu`'s `new_work` resolver). C1 is the same pass on both makers; an NVIDIA card holds
//! the part off (`NOT_YET_ON_NVIDIA`) until a tester turns it on.
//!
//! **Policy: integer work and compares only** (design-c1 §4.3). A learned dword is written in
//! only where every use of it (followed through the values made from it) is integer work, a
//! branch or select condition, an address or index, a store of the same bits, or, directly, a
//! bitcast to f32 whose every use is an ordered or unordered compare against a float constant,
//! with both the learned float and the constant zero or normal. Anything else (float arithmetic,
//! int-to-float conversions, a float `dx.op`, an unknown call) leaves the dword a load
//! ([`Refusal::FloatUse`]). Division and remainder, and a shift by an amount that is not masked to
//! 0..=31, are refused too ([`Refusal::Undefined`]): with a constant there, a driver's compiler may
//! fold what DXIL leaves undefined differently from what the card does at run time.
//!
//! **Why it is exact.** The written value is the instruction `or K, 0`, exactly the 32 bits the
//! load gives whenever the guard passed; integer operations are total and wrap (the writer emits
//! no `nsw`/`nuw`); the compares are exact IEEE for zero and normal operands; a constant
//! condition removes only the path not taken, and is wave-uniform. No float arithmetic ever sees
//! a learned value, so neither our clean-up's float folds nor a driver's can differ.
//!
//! **Refused here, before any translation:** the part off, no field, more than [`MAX_FIELDS`], a
//! field not on a dword or two values for one place, a request before the shader cache's key
//! has read the parts, and (at the pass) a program in a tuned scope (B and C1 never change one
//! translation together, review C §6.5). A waterfall (per-lane) constant load is never written
//! ([`Refusal::PerLane`]).
//!
//! **Keys.** [`rules_for_const`] is the program's stock digest with the known set and this part's
//! code ([`crate::new_work_code`] of [`crate::NewWorkPart::ConstLearn`]) fed in, so each set is
//! its own cache entry and nothing else's key moves on either maker.
//!
//! **Black box.** Each specialised translation asked for is counted ([`counts`]) and told to the
//! host's note ([`set_note`]) for event 864 `const_specialize`; a [`ConstNote`] carries counts
//! only, never a learned value (a test pins it).
//!
//! Switch: none of its own. `CMAC_CONST_LEARN` (held in `NOT_YET_ON_AMD` and
//! `NOT_YET_ON_NVIDIA`; Gate 0 judged C1 no-go by its 2 ms cap, and the owner chose to build it
//! as written) turns the part on; it is folded into `CMAC_TUNE` once both makers have it on, or
//! removed with this file if Gate C drops C1 (plan §2.2).

use super::{Bin, Cast, Const, Module, Op, Term, TypeDef, V, for_each_operand};
use crate::ShaderError;
use crate::emit::HostShader;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The tag that opens [`rules_for_const`]'s digest.
const CONST_TAG: &[u8] = b"cmac const learn 1";

/// The most fields one known set may hold.
pub const MAX_FIELDS: usize = 256;

/// One learned dword: the table constant view at root parameter `slot`, dword `dword` of its
/// table (`Lower::table_place`), its byte `byte` from the view's start, and its 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KnownField {
    pub slot: u8,
    pub dword: u32,
    pub byte: u32,
    pub bits: u32,
}

impl KnownField {
    fn place(&self) -> (u8, u32, u32) {
        (self.slot, self.dword, self.byte)
    }
}

/// A program's learned dwords, sorted by place, one value per place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Known(Vec<KnownField>);

impl Known {
    /// The set of `fields`: sorted, an exact repeat dropped. [`Refusal::Unaligned`] for a byte not
    /// on a dword, [`Refusal::Conflict`] for two values at one place, [`Refusal::TooMany`] past
    /// [`MAX_FIELDS`].
    pub fn new(fields: impl IntoIterator<Item = KnownField>) -> Result<Known, Refusal> {
        let mut all: Vec<KnownField> = fields.into_iter().collect();
        if all.iter().any(|f| !f.byte.is_multiple_of(4)) {
            return Err(Refusal::Unaligned);
        }
        all.sort_unstable();
        all.dedup();
        if all.windows(2).any(|w| w[0].place() == w[1].place()) {
            return Err(Refusal::Conflict);
        }
        if all.len() > MAX_FIELDS {
            return Err(Refusal::TooMany);
        }
        Ok(Known(all))
    }

    pub fn fields(&self) -> &[KnownField] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The index of the field at a place.
    fn find(&self, slot: u8, dword: u32, byte: u32) -> Option<usize> {
        self.0.binary_search_by(|f| f.place().cmp(&(slot, dword, byte))).ok()
    }
}

/// Why a specialised translation was not made, or a field not written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The part is off for this translation (`CMAC_CONST_LEARN`).
    PartOff,
    /// No field.
    Empty,
    /// More fields than [`MAX_FIELDS`].
    TooMany,
    /// A field's byte is not on a dword.
    Unaligned,
    /// Two values for one place.
    Conflict,
    /// Asked before the shader cache's key read the parts (`build()` first).
    KeyNotRead,
    /// The program is in a tuned scope (B): B and C1 never change one translation together.
    Tuned,
    /// The translation failed.
    TranslationFailed,
    /// No field was written in: the specialised translation would be the original.
    NothingWritten,
    /// A field: no fixed-offset load of it in the program.
    NotFound,
    /// A field: a waterfall loop's load, each lane's own view.
    PerLane,
    /// A field: its site is not the one-dword extract the lowering makes (a defence).
    NotExtract,
    /// A field: a use the policy keeps away from learned values (float arithmetic, a conversion
    /// to float, a float or unknown call).
    FloatUse,
    /// A field: a float compare where the learned float or the constant is subnormal, infinite
    /// or NaN.
    OddFloat,
    /// A field: a division, a remainder or an unmasked shift amount.
    Undefined,
}

impl Refusal {
    pub const ALL: [Refusal; 15] = [
        Refusal::PartOff,
        Refusal::Empty,
        Refusal::TooMany,
        Refusal::Unaligned,
        Refusal::Conflict,
        Refusal::KeyNotRead,
        Refusal::Tuned,
        Refusal::TranslationFailed,
        Refusal::NothingWritten,
        Refusal::NotFound,
        Refusal::PerLane,
        Refusal::NotExtract,
        Refusal::FloatUse,
        Refusal::OddFloat,
        Refusal::Undefined,
    ];

    /// Its code in event 864's `why` lane: 1.. by [`Refusal::ALL`]'s order (0 none).
    pub fn code(self) -> u16 {
        Refusal::ALL.iter().position(|r| *r == self).expect("every refusal is listed") as u16 + 1
    }

    /// Whether it is about one field (the translation may still be made with the others).
    pub const fn of_a_field(self) -> bool {
        matches!(
            self,
            Refusal::NotFound
                | Refusal::PerLane
                | Refusal::NotExtract
                | Refusal::FloatUse
                | Refusal::OddFloat
                | Refusal::Undefined
        )
    }

    pub const fn words(self) -> &'static str {
        match self {
            Refusal::PartOff => "learned constants are off",
            Refusal::Empty => "no field",
            Refusal::TooMany => "too many fields",
            Refusal::Unaligned => "a field not on a dword",
            Refusal::Conflict => "two values for one place",
            Refusal::KeyNotRead => "before the shader cache's key",
            Refusal::Tuned => "a tuned program",
            Refusal::TranslationFailed => "the translation failed",
            Refusal::NothingWritten => "nothing written in",
            Refusal::NotFound => "no fixed-offset load of it",
            Refusal::PerLane => "a per-lane load",
            Refusal::NotExtract => "not the lowering's extract",
            Refusal::FloatUse => "a float or unknown use",
            Refusal::OddFloat => "a subnormal, infinite or NaN compare",
            Refusal::Undefined => "a division or an unmasked shift",
        }
    }
}

/// A place in a module where the lowering extracted a known field (`Module::learned_sites`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Site {
    /// The `extract` instruction.
    inst: u32,
    /// The field's index in the scope's [`Known`].
    field: u16,
    /// A waterfall loop's load.
    per_lane: bool,
}

/// What became of one field in a scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FieldState {
    /// At least one of its sites was written in: the guard must check it.
    written: bool,
    /// The first refusal of one of its sites.
    refusal: Option<Refusal>,
}

/// A learned-constant scope: the program it is bound to and its known set.
struct Scope {
    program: u64,
    known: Known,
    states: Vec<FieldState>,
    /// The program was in a tuned scope at the pass.
    tuned: bool,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Puts the scope that was back when dropped (also on unwinding).
struct Restore(Option<Scope>);

impl Drop for Restore {
    fn drop(&mut self) {
        let was = self.0.take();
        SCOPE.with(|s| *s.borrow_mut() = was);
    }
}

/// What a scope ended with: the field states and whether the program was tuned.
struct Ended {
    states: Vec<FieldState>,
    tuned: bool,
}

/// Runs `f` with `known` as the learned set of the program whose hash is `program`.
fn with_scope<R>(program: u64, known: &Known, f: impl FnOnce() -> R) -> (R, Ended) {
    let scope = Scope { program, known: known.clone(), states: vec![FieldState::default(); known.len()], tuned: false };
    let was = SCOPE.with(|s| s.borrow_mut().replace(scope));
    let restore = Restore(was);
    let r = f();
    let ended = SCOPE.with(|s| s.borrow_mut().take()).map_or(Ended { states: Vec::new(), tuned: false }, |s| Ended {
        states: s.states,
        tuned: s.tuned,
    });
    drop(restore);
    (r, ended)
}

/// Whether `scope` takes effect here: the part on and its program the one being emitted.
fn live(scope: &Scope) -> bool {
    crate::emit::new_work_on(crate::emit::NEW_WORK_CONST_LEARN) && scope.program == crate::emit::by_hash::current_hash()
}

// ---- the hooks (`lower.rs`, `shader.rs`; added by the merge) ----

/// The lowering's hook (`Lower::smem`, the table-constant path, right after the fixed-offset
/// `extract`): `x` is the dword at byte `byte` of the table constant view at `place`
/// (`Lower::table_place`), `per_lane` that the view is a waterfall loop's. Notes it in `m` when a
/// live scope knows that place; nothing otherwise.
// (Unused until the merge adds the `lower.rs` hook; remove the allow then.)
#[allow(dead_code)]
pub(crate) fn note(m: &mut Module, x: V, place: Option<(u8, u32)>, byte: u32, per_lane: bool) {
    let (Some((slot, dword)), V::Inst(inst)) = (place, x) else {
        return;
    };
    SCOPE.with(|s| {
        let s = s.borrow();
        let Some(scope) = s.as_ref().filter(|s| live(s)) else {
            return;
        };
        if let Some(field) = scope.known.find(slot, dword, byte) {
            m.learned_sites.push(Site { inst, field: field as u16, per_lane });
        }
    });
}

/// `Shader::finish`'s hook (before `fold_mesh` and the clean-up): writes in the known fields
/// noted in `m` where the policy allows, and tells the scope. Nothing outside a live scope; the
/// noted sites are taken either way.
// (Unused until the merge adds the `shader.rs` hook; remove the allow then.)
#[allow(dead_code)]
pub(crate) fn substitute_scoped(m: &mut Module) {
    let sites = std::mem::take(&mut m.learned_sites);
    if sites.is_empty() {
        return;
    }
    let tuned = crate::emit::tune::current().is_some();
    SCOPE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(scope) = s.as_mut().filter(|s| live(s)) else {
            return;
        };
        if tuned {
            scope.tuned = true;
            return;
        }
        for (field, r) in substitute(m, &sites, &scope.known) {
            let state = &mut scope.states[field];
            match r {
                Ok(()) => state.written = true,
                Err(why) => {
                    state.refusal.get_or_insert(why);
                }
            }
        }
    });
}

// ---- the pass ----

/// Who reads an instruction's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Inst(u32),
    /// A block's conditional branch.
    Branch,
}

/// The readers of every placed instruction's result.
fn readers(m: &Module) -> HashMap<u32, Vec<Use>> {
    let mut users: HashMap<u32, Vec<Use>> = HashMap::new();
    for block in &m.blocks {
        for &i in block.phis.iter().chain(&block.body) {
            for_each_operand(&m.insts[i as usize].op, |v| {
                if let V::Inst(d) = v {
                    users.entry(d).or_default().push(Use::Inst(i));
                }
            });
        }
        if let Some(Term::CondBr(V::Inst(d), _, _)) = block.term {
            users.entry(d).or_default().push(Use::Branch);
        }
    }
    users
}

fn is_int(m: &Module, i: u32) -> bool {
    matches!(m.types[m.insts[i as usize].ty.0 as usize], TypeDef::Int(_))
}

fn is_f32(m: &Module, i: u32) -> bool {
    matches!(m.types[m.insts[i as usize].ty.0 as usize], TypeDef::Float)
}

/// Whether f32 `bits` are zero or normal (not subnormal, infinite or NaN).
fn zero_or_normal(bits: u32) -> bool {
    let exp = bits >> 23 & 0xff;
    let mantissa = bits & 0x7f_ffff;
    match exp {
        0 => mantissa == 0,
        0xff => false,
        _ => true,
    }
}

/// The bits of `v` if it is an f32 constant.
fn float_const(m: &Module, v: V) -> Option<u32> {
    match v {
        V::Const(c) => match m.consts[c as usize].1 {
            Const::Float(bits) if matches!(m.types[m.consts[c as usize].0.0 as usize], TypeDef::Float) => Some(bits),
            _ => None,
        },
        _ => None,
    }
}

/// `dx.op` opcodes of pure integer work: their integer result carries the learned bits on.
/// Bfrev 30, Countbits 31, FirstbitLo/Hi/SHi 32-34, IMax/IMin/UMax/UMin 37-40, IMul/UMul 41-42,
/// UAddc/USubb 44-45, IMad/UMad 48-49, Ibfe/Ubfe/Bfi 51-53, WaveReadLaneAt 117,
/// WaveReadLaneFirst 118.
const INT_OPS: &[i64] = &[30, 31, 32, 33, 34, 37, 38, 39, 40, 41, 42, 44, 45, 48, 49, 51, 52, 53, 117, 118];

/// `dx.op` opcodes where a learned dword may be an address, an index or a stored value (the
/// result is no function of it but the memory's): CreateHandle 57, CBufferLoadLegacy 59,
/// TextureLoad 66, TextureStore 67, BufferLoad 68, BufferStore 69, GetDimensions 72,
/// AtomicBinOp 78, AtomicCompareExchange 79, RawBufferLoad 139, RawBufferStore 140,
/// CreateHandleFromBinding 217, CreateHandleFromHeap 218.
const ADDRESS_OPS: &[i64] = &[57, 59, 66, 67, 68, 69, 72, 78, 79, 139, 140, 217, 218];

/// Whether a `dx.op` name has an integer overload (`.i1`, `.i8`, `.i16`, `.i32`, `.i64`).
fn int_overload(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, o)| matches!(o, "i1" | "i8" | "i16" | "i32" | "i64"))
}

/// Whether the shift amount `amount` is masked to 0..=31 (`and x, k` with `k <= 31`).
fn masked_amount(m: &Module, amount: V) -> bool {
    if let Some(k) = m.int_value(amount) {
        return (0..=31).contains(&k);
    }
    let V::Inst(i) = amount else {
        return false;
    };
    match m.insts[i as usize].op {
        Op::Bin(Bin::And, a, b) => [a, b].iter().any(|&k| m.int_value(k).is_some_and(|k| (0..=31).contains(&k))),
        _ => false,
    }
}

/// The policy's verdict on writing `bits` in at `site` (design-c1 §4.3): `Ok` when every use of
/// the value, followed through what is made of it, is integer work, a condition, an address or
/// a stored value, or (directly) a zero-or-normal compare against a zero-or-normal constant.
fn verdict(m: &Module, users: &HashMap<u32, Vec<Use>>, site: u32, bits: u32) -> Result<(), Refusal> {
    let mut carried = vec![site];
    let mut seen = std::collections::HashSet::from([site]);
    let mut push = |i: u32, carried: &mut Vec<u32>| {
        if seen.insert(i) {
            carried.push(i);
        }
    };
    while let Some(v) = carried.pop() {
        let value = V::Inst(v);
        for &u in users.get(&v).map_or(&[][..], Vec::as_slice) {
            let Use::Inst(j) = u else {
                continue; // a branch condition
            };
            match &m.insts[j as usize].op {
                Op::Bin(op, a, b) => {
                    if !is_int(m, j) {
                        return Err(Refusal::FloatUse);
                    }
                    match op {
                        Bin::UDiv | Bin::SDiv | Bin::URem => return Err(Refusal::Undefined),
                        Bin::Shl | Bin::LShr | Bin::AShr if *b == value && !masked_amount(m, *b) => {
                            return Err(Refusal::Undefined);
                        }
                        _ => {}
                    }
                    let _ = a;
                    push(j, &mut carried);
                }
                Op::Cast(Cast::Trunc | Cast::ZExt | Cast::SExt, _) => push(j, &mut carried),
                Op::Cast(Cast::Bitcast, _) if is_int(m, j) => push(j, &mut carried),
                Op::Cast(Cast::Bitcast, _) if is_f32(m, j) && v == site => {
                    // Read as a float only by compares against a float constant.
                    for &w in users.get(&j).map_or(&[][..], Vec::as_slice) {
                        let Use::Inst(k) = w else {
                            return Err(Refusal::FloatUse);
                        };
                        let Op::Cmp(p, x, y) = m.insts[k as usize].op else {
                            return Err(Refusal::FloatUse);
                        };
                        let other = if x == V::Inst(j) { y } else { x };
                        if !(1..=14).contains(&p) {
                            return Err(Refusal::FloatUse);
                        }
                        let Some(k_bits) = float_const(m, other) else {
                            return Err(Refusal::FloatUse);
                        };
                        if !zero_or_normal(bits) || !zero_or_normal(k_bits) {
                            return Err(Refusal::OddFloat);
                        }
                        push(k, &mut carried);
                    }
                }
                Op::Cast(..) => return Err(Refusal::FloatUse),
                Op::Cmp(p, _, _) if *p >= 32 => push(j, &mut carried),
                Op::Cmp(..) => return Err(Refusal::FloatUse),
                Op::Select(c, t, f) => {
                    if *t == value || *f == value {
                        push(j, &mut carried);
                    }
                    let _ = c;
                }
                Op::Phi(_) | Op::Extract(..) => push(j, &mut carried),
                Op::Call(f, args) => {
                    let name = &m.funcs[*f as usize].name;
                    let opcode = args.first().and_then(|&o| m.int_value(o));
                    let Some(opcode) = opcode.filter(|_| name.starts_with("dx.op.")) else {
                        return Err(Refusal::FloatUse);
                    };
                    if args.first() == Some(&value) {
                        return Err(Refusal::FloatUse);
                    }
                    if INT_OPS.contains(&opcode) && int_overload(name) {
                        push(j, &mut carried);
                    } else if !ADDRESS_OPS.contains(&opcode) {
                        return Err(Refusal::FloatUse);
                    }
                }
                // An address, a stored value, an atomic's operand: the same bits.
                Op::Gep(..) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => {}
                Op::Load(_) => return Err(Refusal::FloatUse),
            }
        }
    }
    Ok(())
}

/// Writes the known fields in at `sites` of `m` where the policy allows: each allowed site's
/// `extract` becomes `or K, 0`, exactly the field's bits. The verdict of each site, by field.
pub(crate) fn substitute(m: &mut Module, sites: &[Site], known: &Known) -> Vec<(usize, Result<(), Refusal>)> {
    let users = readers(m);
    let mut out = Vec::with_capacity(sites.len());
    for site in sites {
        let field = usize::from(site.field);
        let Some(f) = known.fields().get(field).copied() else {
            continue;
        };
        let at = site.inst as usize;
        let is_extract = m.insts.get(at).is_some_and(|i| {
            matches!(i.op, Op::Extract(_, n) if n == (f.byte >> 2) & 3)
                && matches!(m.types[i.ty.0 as usize], TypeDef::Int(32))
        });
        let r = if site.per_lane {
            Err(Refusal::PerLane)
        } else if !is_extract {
            Err(Refusal::NotExtract)
        } else {
            verdict(m, &users, site.inst, f.bits)
        };
        if r.is_ok() {
            let (k, zero) = (m.i32(f.bits), m.i32(0));
            m.insts[at].op = Op::Bin(Bin::Or, k, zero);
        }
        out.push((field, r));
    }
    out
}

// ---- the guard (the host's `Step::ConstGuard`, at the submission) ----

/// The guard's word for one dispatch: 1 when every written field's live dword equals its bits
/// (`live` gives the dword at a field's place, `None` when it cannot be read), else 0, as with no
/// field at all. The word starts at 0 on the card, so the original runs whenever this is not 1.
pub fn guard_word(written: &[KnownField], mut live: impl FnMut(&KnownField) -> Option<u32>) -> u64 {
    let all = !written.is_empty() && written.iter().all(|f| live(f) == Some(f.bits));
    u64::from(all)
}

/// The dword at byte `byte` of a view's bytes `view` (little-endian), `None` past its end or off
/// a dword.
pub fn view_dword(view: &[u8], byte: u32) -> Option<u32> {
    if !byte.is_multiple_of(4) {
        return None;
    }
    let at = usize::try_from(byte).ok()?;
    let b = view.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

// ---- the black box (event 864 `const_specialize`) ----

/// One specialised translation asked for, for the host's note: counts only, never a learned
/// value or a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstNote {
    /// The program's hash (`by_hash`'s).
    pub program: u64,
    /// Fields asked for.
    pub known: u16,
    /// Fields written in.
    pub written: u16,
    /// Fields not written, by the first field refusal ([`Refusal::ALL`]'s order).
    pub refused: [u16; Refusal::ALL.len()],
    /// Not made (why in `refusal`).
    pub failed: bool,
    pub refusal: Option<Refusal>,
}

/// The counts since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConstCounts {
    /// Specialised translations made.
    pub made: u64,
    /// Fields written in them.
    pub fields: u64,
    /// Not made, by [`Refusal::ALL`]'s order.
    pub refused: [u64; Refusal::ALL.len()],
}

static MADE: AtomicU64 = AtomicU64::new(0);
static FIELDS: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; Refusal::ALL.len()] = [const { AtomicU64::new(0) }; Refusal::ALL.len()];
static NOTE: OnceLock<fn(&ConstNote)> = OnceLock::new();

/// The host's note for each specialised translation asked for (once; later calls are ignored).
pub fn set_note(note: fn(&ConstNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> ConstCounts {
    ConstCounts {
        made: MADE.load(Relaxed),
        fields: FIELDS.load(Relaxed),
        refused: std::array::from_fn(|i| REFUSED[i].load(Relaxed)),
    }
}

#[cfg(test)]
thread_local! {
    /// The notes this thread made while a test collects them.
    static TEST_NOTES: RefCell<Option<Vec<ConstNote>>> = const { RefCell::new(None) };
}

fn tell(note: ConstNote) {
    match note.refusal {
        Some(r) if note.failed => {
            REFUSED[r.code() as usize - 1].fetch_add(1, Relaxed);
        }
        _ => {
            MADE.fetch_add(1, Relaxed);
            FIELDS.fetch_add(u64::from(note.written), Relaxed);
        }
    }
    #[cfg(test)]
    TEST_NOTES.with(|n| {
        if let Some(all) = n.borrow_mut().as_mut() {
            all.push(note);
        }
    });
    if let Some(f) = NOTE.get() {
        f(&note);
    }
}

// ---- the API (`emit::translate_const`, `emit::rules_for_const`) ----

/// A specialised translation made.
#[derive(Clone, Debug)]
pub struct Specialized {
    pub shader: HostShader,
    /// What the guard must check, exactly: every field written in at any site.
    pub written: Vec<KnownField>,
    /// The fields left as loads, with the first reason.
    pub refused: Vec<(KnownField, Refusal)>,
}

/// A specialised translation not made.
#[derive(Debug)]
pub struct ConstRefused {
    pub refusal: Refusal,
    /// The fields' own refusals, where the translation ran.
    pub refused: Vec<(KnownField, Refusal)>,
    pub error: Option<ShaderError>,
}

/// Why `known` cannot be translated at all here, before any translation: `on` the part,
/// `key_read` whether the shader cache's key has read the parts.
fn refused_before(known: &Known, on: bool, key_read: bool) -> Option<Refusal> {
    if known.is_empty() {
        Some(Refusal::Empty)
    } else if !on {
        Some(Refusal::PartOff)
    } else if !key_read {
        Some(Refusal::KeyNotRead)
    } else {
        None
    }
}

/// The hash the translator knows a container by, if it parses.
fn program_of(container: &[u8]) -> Result<u64, ShaderError> {
    crate::dxbc::Container::parse(container).map(|c| crate::emit::by_hash::hash(&c))
}

/// The fields written and refused at the end of a scope.
fn split(known: &Known, states: &[FieldState]) -> (Vec<KnownField>, Vec<(KnownField, Refusal)>) {
    let mut written = Vec::new();
    let mut refused = Vec::new();
    for (f, s) in known.fields().iter().zip(states.iter().copied().chain(std::iter::repeat(FieldState::default()))) {
        if s.written {
            written.push(*f);
        } else {
            refused.push((*f, s.refusal.unwrap_or(Refusal::NotFound)));
        }
    }
    (written, refused)
}

fn note_of(program: u64, known: &Known, written: usize, refused: &[(KnownField, Refusal)], refusal: Option<Refusal>) -> ConstNote {
    let mut by = [0u16; Refusal::ALL.len()];
    for (_, r) in refused {
        let n = &mut by[r.code() as usize - 1];
        *n = n.saturating_add(1);
    }
    ConstNote {
        program,
        known: known.len() as u16,
        written: written as u16,
        refused: by,
        failed: refusal.is_some(),
        refusal,
    }
}

/// [`crate::emit::translate`] of `container` with `known` written in where the policy allows:
/// the specialised sibling of the program, or why there is none. An error, never the original
/// under another name, where the part is off, the shader cache's key has not read the parts,
/// the program is tuned, or no field was written in. Its key is [`rules_for_const`]'s. Told to
/// the note ([`set_note`]) and counted.
pub fn translate_const(container: &[u8], known: &Known) -> Result<Specialized, ConstRefused> {
    const_with(container, known, crate::emit::new_work_read())
}

fn const_with(container: &[u8], known: &Known, key_read: bool) -> Result<Specialized, ConstRefused> {
    let program = program_of(container).unwrap_or(0);
    let refuse = |refusal: Refusal, refused: Vec<(KnownField, Refusal)>, error: Option<ShaderError>| {
        tell(note_of(program, known, 0, &refused, Some(refusal)));
        Err(ConstRefused { refusal, refused, error })
    };
    let on = crate::emit::new_work_on(crate::emit::NEW_WORK_CONST_LEARN);
    if let Some(why) = refused_before(known, on, key_read) {
        return refuse(why, Vec::new(), None);
    }
    if let Err(e) = program_of(container) {
        return refuse(Refusal::TranslationFailed, Vec::new(), Some(e));
    }
    let (made, ended) = with_scope(program, known, || crate::emit::translate(container));
    let (written, refused) = split(known, &ended.states);
    let shader = match made {
        Ok(shader) => shader,
        Err(e) => return refuse(Refusal::TranslationFailed, refused, Some(e)),
    };
    if ended.tuned {
        return refuse(Refusal::Tuned, refused, None);
    }
    if written.is_empty() {
        return refuse(Refusal::NothingWritten, refused, None);
    }
    tell(note_of(program, known, written.len(), &refused, None));
    Ok(Specialized { shader, written, refused })
}

/// The digest of the translation [`translate_const`] makes of a program whose stock digest is
/// `stock`: the tag, the stock digest, each field and this part's code.
fn const_digest(stock: &[u8; 32], known: &Known) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(CONST_TAG);
    hash.update(stock);
    hash.update(&(known.len() as u64).to_le_bytes());
    for f in known.fields() {
        hash.update(&[f.slot]);
        hash.update(&f.dword.to_le_bytes());
        hash.update(&f.byte.to_le_bytes());
        hash.update(&f.bits.to_le_bytes());
    }
    hash.update(crate::new_work_code(crate::NewWorkPart::ConstLearn));
    *hash.finalize().as_bytes()
}

/// [`crate::emit::rules_for`] of the translation [`translate_const`] makes: the program's stock
/// digest with the known set and this part's code fed in. Where the set cannot take effect (the
/// part off, no field, a container that does not parse) it is the stock digest: key a
/// specialised entry only by a translation [`translate_const`] made.
pub fn rules_for_const(container: &[u8], known: &Known) -> [u8; 32] {
    let stock = crate::emit::rules_for(container);
    let on = crate::emit::new_work_on(crate::emit::NEW_WORK_CONST_LEARN);
    if !on || known.is_empty() || program_of(container).is_err() {
        return stock;
    }
    const_digest(&stock, known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::opt::MODULE;
    use crate::emit::bitcode::{Attr, pred};
    use crate::emit::shader::Shader;
    use crate::emit::{NEW_WORK_CONST_LEARN, NEW_WORK_LDS_TRIM, NEW_WORK_TUNE, by_hash, with_new_work};

    /// The program hash the tests' scopes are bound to.
    const HASH: u64 = 0x7e57_0000_0000_c001;
    /// The table place of the tests' view: root parameter 1, dword 0.
    const PLACE: (u8, u32) = (1, 0);

    fn field(byte: u32, bits: u32) -> KnownField {
        KnownField { slot: PLACE.0, dword: PLACE.1, byte, bits }
    }

    fn known(fields: &[KnownField]) -> Known {
        Known::new(fields.iter().copied()).expect("a valid set")
    }

    /// A module with one 16-byte row of a raw view loaded (as `Lower::constants_row` does) in
    /// the entry block.
    struct Kit {
        s: Shader,
        b: usize,
        h: V,
        row: V,
    }

    fn kit() -> Kit {
        let mut s = Shader::new(false);
        let b = s.entry;
        let h = s.m.undef(s.t.handle);
        let at = s.m.i32(0);
        let row = s.raw_buffer_load_i32(b, h, at, 15, 4, true);
        Kit { s, b, h, row }
    }

    impl Kit {
        /// The dword at `byte` of the row, noted (in whatever scope is live).
        fn dword(&mut self, byte: u32) -> V {
            let x = self.s.m.extract(self.b, self.row, (byte >> 2) & 3);
            note(&mut self.s.m, x, Some(PLACE), byte, false);
            x
        }

        /// Stores `v` to the view (a raw store of one dword) in `block`.
        fn store(&mut self, block: usize, v: V) {
            let (zero, undef) = (self.s.m.i32(0), self.s.m.undef(self.s.t.i32));
            let mask = self.s.m.i8(1);
            let align = self.s.m.i32(4);
            let void = self.s.t.void;
            self.s.op(block, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[self.h, zero, undef, v, undef, undef, undef, mask, align]);
        }

        /// The op of instruction `v`.
        fn op(&self, v: V) -> &Op {
            let V::Inst(i) = v else { panic!("not an instruction") };
            &self.s.m.insts[i as usize].op
        }

        /// Whether `v` was written in as `bits` (`or K, 0`).
        fn written_as(&self, v: V, bits: u32) -> bool {
            matches!(*self.op(v), Op::Bin(Bin::Or, k, z)
                if self.s.m.int_value(k).map(|k| k as u32) == Some(bits) && self.s.m.int_value(z) == Some(0))
        }

        fn is_extract(&self, v: V) -> bool {
            matches!(self.op(v), Op::Extract(..))
        }
    }

    /// Runs `f` inside a live scope of `fields` for [`HASH`], with the part on, and returns what
    /// the scope ended with.
    fn scoped<R>(fields: &[KnownField], f: impl FnOnce() -> R) -> (R, Vec<KnownField>, Vec<(KnownField, Refusal)>) {
        let k = known(fields);
        with_new_work(NEW_WORK_CONST_LEARN, || {
            let _h = by_hash::enter_hash(HASH);
            let (r, ended) = with_scope(HASH, &k, f);
            let (written, refused) = split(&k, &ended.states);
            (r, written, refused)
        })
    }

    /// `if (x == 1) store 10 else store 20`, with `x` the dword at byte 4; finished by the hook.
    fn branch_on(bits: u32) -> (Kit, V, usize, usize, Vec<KnownField>, Vec<(KnownField, Refusal)>) {
        let ((k, x, then, other), written, refused) = scoped(&[field(4, bits)], || {
            let mut k = kit();
            let x = k.dword(4);
            let one = k.s.m.i32(1);
            let c = k.s.m.cmp(k.b, pred::EQ, x, one);
            let (then, other, join) = (k.s.m.new_block(), k.s.m.new_block(), k.s.m.new_block());
            k.s.m.terminate(k.b, Term::CondBr(c, then, other));
            let (ten, twenty) = (k.s.m.i32(10), k.s.m.i32(20));
            k.store(then, ten);
            k.store(other, twenty);
            k.s.m.terminate(then, Term::Br(join));
            k.s.m.terminate(other, Term::Br(join));
            k.s.m.terminate(join, Term::Ret);
            substitute_scoped(&mut k.s.m);
            (k, x, then, other)
        });
        (k, x, then, other, written, refused)
    }

    /// The constants stored by raw stores anywhere in the module.
    fn stored(m: &Module) -> Vec<i64> {
        let mut out = Vec::new();
        for block in &m.blocks {
            for &i in &block.body {
                if let Op::Call(f, args) = &m.insts[i as usize].op
                    && m.funcs[*f as usize].name.contains("rawBufferStore")
                    && let Some(k) = args.get(4).and_then(|&v| m.int_value(v))
                {
                    out.push(k);
                }
            }
        }
        out.sort_unstable();
        out
    }

    // ---- the set ----

    #[test]
    fn a_known_set_is_sorted_and_refuses_what_cannot_be_checked() {
        let k = Known::new([field(8, 2), field(0, 1), field(8, 2)]).unwrap();
        assert_eq!(k.fields(), &[field(0, 1), field(8, 2)]);
        assert_eq!(k.find(PLACE.0, PLACE.1, 8), Some(1));
        assert_eq!(k.find(PLACE.0, PLACE.1, 4), None);
        assert_eq!(Known::new([field(2, 1)]), Err(Refusal::Unaligned));
        assert_eq!(Known::new([field(0, 1), field(0, 2)]), Err(Refusal::Conflict));
        let many = (0..=MAX_FIELDS as u32).map(|i| field(4 * i, i));
        assert_eq!(Known::new(many), Err(Refusal::TooMany));
        assert!(Known::new((0..MAX_FIELDS as u32).map(|i| field(4 * i, i))).is_ok());
        let codes: Vec<u16> = Refusal::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes, (1..=Refusal::ALL.len() as u16).collect::<Vec<u16>>());
        assert!(Refusal::ALL.iter().all(|r| !r.words().is_empty()));
    }

    // ---- the scope ----

    /// With no scope, the part off, another program's scope, or another part on, the hooks note
    /// and change nothing: the module is the original's.
    #[test]
    fn outside_a_live_scope_the_hooks_change_nothing() {
        let build = || {
            let mut k = kit();
            let x = k.dword(4);
            let one = k.s.m.i32(1);
            k.s.m.cmp(k.b, pred::EQ, x, one);
            let noted = k.s.m.learned_sites.len();
            substitute_scoped(&mut k.s.m);
            (noted, k.s.m.listing())
        };
        let (none, stock) = build();
        assert_eq!(none, 0);
        let k = known(&[field(4, 1)]);
        for (bits, program) in [(0, HASH), (NEW_WORK_LDS_TRIM | NEW_WORK_TUNE, HASH), (NEW_WORK_CONST_LEARN, HASH + 1)] {
            let (noted, listing) = with_new_work(bits, || {
                let _h = by_hash::enter_hash(HASH);
                with_scope(program, &k, build).0
            });
            assert_eq!((noted, &listing), (0, &stock), "parts {bits:#x}, program {program:#x}");
        }
        // Live: noted, and written in.
        let ((noted, listing), written, _) = scoped(&[field(4, 1)], build);
        assert_eq!((noted, written), (1, vec![field(4, 1)]));
        assert_ne!(listing, stock);
    }

    /// The scope is put back after a panic inside it.
    #[test]
    fn the_scope_is_restored_on_unwinding() {
        let k = known(&[field(0, 1)]);
        let r = std::panic::catch_unwind(|| with_scope(HASH, &k, || panic!("inside")));
        assert!(r.is_err());
        assert!(SCOPE.with(|s| s.borrow().is_none()));
    }

    // ---- the policy ----

    /// An integer field feeding a compare and a branch is written in with its exact bits, and
    /// the clean-up then removes the branch, keeping the side the bits choose.
    #[test]
    fn an_integer_field_is_written_with_its_exact_bits() {
        for bits in [0u32, 1, 0x8000_0000, 0xffff_ffff] {
            let (mut k, x, _, _, written, refused) = branch_on(bits);
            assert!(k.written_as(x, bits), "{bits:#x}: {:?}", k.op(x));
            assert_eq!((written, refused), (vec![field(4, bits)], vec![]), "{bits:#x}");
            k.s.m.optimise(MODULE);
            assert!(matches!(k.s.m.term(k.b), Some(Term::Br(_)) | Some(Term::Ret)), "{bits:#x}: the branch is gone");
            let want = if bits == 1 { 10 } else { 20 };
            assert_eq!(stored(&k.s.m), [want], "{bits:#x}");
            k.s.m.write();
        }
    }

    /// In one row with known and unknown dwords, only the known ones change.
    #[test]
    fn only_the_known_dwords_of_a_row_change() {
        let ((k, xs), written, _) = scoped(&[field(0, 5), field(8, 7)], || {
            let mut k = kit();
            let xs: Vec<V> = (0..4).map(|d| k.dword(4 * d)).collect();
            let mut sum = xs[0];
            for &x in &xs[1..] {
                sum = k.s.m.bin(k.b, Bin::Add, sum, x);
            }
            k.store(k.b, sum);
            substitute_scoped(&mut k.s.m);
            (k, xs)
        });
        assert_eq!(written, vec![field(0, 5), field(8, 7)]);
        assert!(k.written_as(xs[0], 5) && k.written_as(xs[2], 7));
        assert!(k.is_extract(xs[1]) && k.is_extract(xs[3]));
    }

    /// Each use the policy keeps away from learned values leaves the dword a load.
    #[test]
    fn float_work_and_odd_compares_are_refused() {
        let one_f = 1.0f32.to_bits();
        let cases: [(&str, u32, Refusal); 9] = [
            ("fmul", one_f, Refusal::FloatUse),
            ("sitofp", 3, Refusal::FloatUse),
            ("fcmp subnormal", 1, Refusal::OddFloat),
            ("fcmp nan", 0x7fc0_0000, Refusal::OddFloat),
            ("fcmp inf", 0x7f80_0000, Refusal::OddFloat),
            ("fcmp against a subnormal constant", one_f, Refusal::OddFloat),
            ("fcmp against a runtime value", one_f, Refusal::FloatUse),
            ("half", 0x3c00_3c00, Refusal::FloatUse),
            ("bitcast after integer work", one_f, Refusal::FloatUse),
        ];
        for (case, bits, want) in cases {
            let ((k, x), written, refused) = scoped(&[field(4, bits)], || {
                let mut k = kit();
                let x = k.dword(4);
                let f32t = k.s.t.f32;
                let b = k.b;
                let two = k.s.m.f32(2.0f32.to_bits());
                match case {
                    "fmul" => {
                        let f = k.s.m.cast(b, Cast::Bitcast, x, f32t);
                        k.s.m.bin(b, Bin::Mul, f, two);
                    }
                    "sitofp" => {
                        k.s.m.cast(b, Cast::SiToFp, x, f32t);
                    }
                    "fcmp against a subnormal constant" => {
                        let f = k.s.m.cast(b, Cast::Bitcast, x, f32t);
                        let tiny = k.s.m.f32(1);
                        k.s.m.cmp(b, pred::OLT, f, tiny);
                    }
                    "fcmp against a runtime value" => {
                        let f = k.s.m.cast(b, Cast::Bitcast, x, f32t);
                        let y = k.s.m.extract(b, k.row, 0);
                        let g = k.s.m.cast(b, Cast::Bitcast, y, f32t);
                        k.s.m.cmp(b, pred::OLT, f, g);
                    }
                    "half" => {
                        let sixteen = k.s.m.i32(16);
                        let hi = k.s.m.bin(b, Bin::LShr, x, sixteen);
                        k.s.op(b, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[hi]);
                    }
                    "bitcast after integer work" => {
                        let mask = k.s.m.i32(0x7fff_ffff);
                        let a = k.s.m.bin(b, Bin::And, x, mask);
                        let f = k.s.m.cast(b, Cast::Bitcast, a, f32t);
                        k.s.m.cmp(b, pred::OLT, f, two);
                    }
                    _ => {
                        let f = k.s.m.cast(b, Cast::Bitcast, x, f32t);
                        k.s.m.cmp(b, pred::OLT, f, two);
                    }
                }
                substitute_scoped(&mut k.s.m);
                (k, x)
            });
            assert!(k.is_extract(x), "{case}: left a load");
            assert_eq!((written, refused), (vec![], vec![(field(4, bits), want)]), "{case}");
        }
    }

    /// A normal or zero float compared with a normal constant is written in.
    #[test]
    fn a_normal_float_compare_is_written() {
        for bits in [1.5f32.to_bits(), 0, (-0.0f32).to_bits(), f32::MIN_POSITIVE.to_bits()] {
            let ((k, x), written, _) = scoped(&[field(4, bits)], || {
                let mut k = kit();
                let x = k.dword(4);
                let f32t = k.s.t.f32;
                let f = k.s.m.cast(k.b, Cast::Bitcast, x, f32t);
                let two = k.s.m.f32(2.0f32.to_bits());
                let c = k.s.m.cmp(k.b, pred::OGE, f, two);
                let (ten, twenty) = (k.s.m.i32(10), k.s.m.i32(20));
                let v = k.s.m.select(k.b, c, ten, twenty);
                k.store(k.b, v);
                substitute_scoped(&mut k.s.m);
                (k, x)
            });
            assert!(k.written_as(x, bits), "{bits:#x}");
            assert_eq!(written, vec![field(4, bits)]);
        }
    }

    /// What DXIL leaves undefined is refused; a masked shift amount is not.
    #[test]
    fn division_and_unmasked_shifts_are_refused() {
        for (case, want) in [("udiv", Some(Refusal::Undefined)), ("shl", Some(Refusal::Undefined)), ("masked shl", None)] {
            let ((k, x), written, refused) = scoped(&[field(4, 3)], || {
                let mut k = kit();
                let x = k.dword(4);
                let b = k.b;
                let y = k.s.m.extract(b, k.row, 0);
                let v = match case {
                    "udiv" => k.s.m.bin(b, Bin::UDiv, y, x),
                    "shl" => k.s.m.bin(b, Bin::Shl, y, x),
                    _ => {
                        let mask = k.s.m.i32(31);
                        let a = k.s.m.bin(b, Bin::And, x, mask);
                        k.s.m.bin(b, Bin::Shl, y, a)
                    }
                };
                k.store(b, v);
                substitute_scoped(&mut k.s.m);
                (k, x)
            });
            match want {
                Some(why) => {
                    assert!(k.is_extract(x), "{case}");
                    assert_eq!(refused, vec![(field(4, 3), why)], "{case}");
                }
                None => {
                    assert!(k.written_as(x, 3), "{case}");
                    assert_eq!(written, vec![field(4, 3)], "{case}");
                }
            }
        }
    }

    /// Integer `dx.op`s, conditions, phis, stores and indices carry the bits on and are allowed.
    #[test]
    fn integer_ops_conditions_and_addresses_are_written() {
        let ((k, x), written, refused) = scoped(&[field(12, 9)], || {
            let mut k = kit();
            let x = k.dword(12);
            let b = k.b;
            let i32t = k.s.t.i32;
            let cap = k.s.m.i32(4);
            let low = k.s.op(b, "binary.i32", Attr::ReadNone, i32t, 40, &[x, cap]);
            let first = k.s.op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[low]);
            let zero = k.s.m.i32(0);
            let c = k.s.m.cmp(b, pred::NE, first, zero);
            let y = k.s.m.extract(b, k.row, 0);
            let sel = k.s.m.select(b, c, y, x);
            let next = k.s.m.new_block();
            k.s.m.terminate(b, Term::Br(next));
            let phi = k.s.m.phi(next, i32t);
            k.s.m.set_phi(phi, vec![(sel, b)]);
            let ff = k.s.m.i32(0);
            let f = k.s.m.bool(false);
            let h = k.s.op(next, "createHandleFromHeap", Attr::ReadNone, k.s.t.handle, 218, &[phi, f, f]);
            let row = k.s.raw_buffer_load_i32(next, h, ff, 15, 4, true);
            let got = k.s.m.extract(next, row, 0);
            k.store(next, got);
            k.store(next, phi);
            k.s.m.terminate(next, Term::Ret);
            substitute_scoped(&mut k.s.m);
            (k, x)
        });
        assert_eq!((written, refused), (vec![field(12, 9)], vec![]));
        assert!(k.written_as(x, 9));
    }

    /// A per-lane load, a site that is not the lowering's extract and a field never loaded are
    /// refused each with its reason.
    #[test]
    fn per_lane_odd_sites_and_missing_fields_are_refused() {
        let ((k, a, c), written, refused) = scoped(&[field(0, 1), field(4, 2), field(8, 3)], || {
            let mut k = kit();
            let a = k.s.m.extract(k.b, k.row, 0);
            note(&mut k.s.m, a, Some(PLACE), 0, true);
            // Byte 4's site, but an extract of another dword.
            let c = k.s.m.extract(k.b, k.row, 3);
            note(&mut k.s.m, c, Some(PLACE), 4, false);
            // Byte 8 at another place: not noted.
            let d = k.s.m.extract(k.b, k.row, 2);
            note(&mut k.s.m, d, Some((PLACE.0 + 1, PLACE.1)), 8, false);
            note(&mut k.s.m, d, None, 8, false);
            for v in [a, c, d] {
                k.store(k.b, v);
            }
            assert_eq!(k.s.m.learned_sites.len(), 2);
            substitute_scoped(&mut k.s.m);
            assert!(k.s.m.learned_sites.is_empty(), "the sites are taken");
            (k, a, c)
        });
        assert!(written.is_empty() && k.is_extract(a) && k.is_extract(c));
        assert_eq!(refused, vec![
            (field(0, 1), Refusal::PerLane),
            (field(4, 2), Refusal::NotExtract),
            (field(8, 3), Refusal::NotFound),
        ]);
    }

    /// B and C1 never change one translation: in a tuned scope nothing is written in.
    #[test]
    fn a_tuned_program_is_refused() {
        let knobs = crate::emit::AmdKnobs { declared_wave: Some(crate::emit::DeclaredWave::W32), ..Default::default() };
        let ((k, x), tuned) = crate::emit::tune::test_host(true, true, || {
            with_new_work(NEW_WORK_CONST_LEARN | NEW_WORK_TUNE, || {
                let _h = by_hash::enter_hash(HASH);
                let kn = known(&[field(4, 1)]);
                let (r, ended) = with_scope(HASH, &kn, || {
                    crate::emit::tune::with_scope(HASH, knobs, || {
                        let mut k = kit();
                        let x = k.dword(4);
                        k.store(k.b, x);
                        substitute_scoped(&mut k.s.m);
                        (k, x)
                    })
                });
                (r, ended.tuned)
            })
        });
        assert!(tuned && k.is_extract(x));
    }

    // ---- the guard ----

    #[test]
    fn the_guard_passes_only_when_every_written_dword_matches() {
        let written = [field(0, 0x1122_3344), field(8, 0xdead_beef)];
        let mut view = vec![0u8; 16];
        view[0..4].copy_from_slice(&0x1122_3344u32.to_le_bytes());
        view[8..12].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        let read = |v: &[u8]| {
            let v = v.to_vec();
            move |f: &KnownField| view_dword(&v, f.byte)
        };
        assert_eq!(guard_word(&written, read(&view)), 1);
        for at in 0..16 {
            let mut one = view.clone();
            one[at] ^= 1;
            let want = u64::from(!(0..4).contains(&at) && !(8..12).contains(&at));
            assert_eq!(guard_word(&written, read(&one)), want, "byte {at} differs");
        }
        assert_eq!(guard_word(&written, read(&view[..10])), 0, "a dword past the view's end");
        assert_eq!(guard_word(&written, |_| None), 0, "a read that failed");
        assert_eq!(guard_word(&[], |_| Some(0)), 0, "nothing to check: the original");
        assert_eq!(view_dword(&view, 2), None);
        assert_eq!(view_dword(&view, u32::MAX - 3), None);
    }

    // ---- keys and the API ----

    #[test]
    fn each_set_has_its_own_key_and_the_stock_key_stays() {
        let stock = [7u8; 32];
        let a = const_digest(&stock, &known(&[field(0, 1)]));
        let b = const_digest(&stock, &known(&[field(0, 2)]));
        let c = const_digest(&stock, &known(&[field(4, 1)]));
        let other = const_digest(&[8u8; 32], &known(&[field(0, 1)]));
        assert!(a != b && a != c && b != c && a != other && a != stock);
        // Where the set cannot take effect, the stock digest (a container that does not parse
        // has the stock "no rules").
        let k = known(&[field(0, 1)]);
        let none = crate::emit::rules_for(&[]);
        for bits in [0, NEW_WORK_CONST_LEARN] {
            with_new_work(bits, || {
                assert_eq!(rules_for_const(&[], &k), none);
                assert_eq!(rules_for_const(&[], &Known::default()), none);
            });
        }
    }

    #[test]
    fn a_set_that_cannot_take_effect_is_refused_before_any_translation() {
        let k = known(&[field(0, 1)]);
        assert_eq!(refused_before(&Known::default(), true, true), Some(Refusal::Empty));
        assert_eq!(refused_before(&k, false, true), Some(Refusal::PartOff));
        assert_eq!(refused_before(&k, true, false), Some(Refusal::KeyNotRead));
        assert_eq!(refused_before(&k, true, true), None);
        TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
        let before = counts();
        let r = with_new_work(0, || const_with(&[], &k, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_none()), (Refusal::PartOff, true));
        let r = with_new_work(NEW_WORK_CONST_LEARN, || const_with(&[], &k, false)).unwrap_err();
        assert_eq!(r.refusal, Refusal::KeyNotRead);
        let r = with_new_work(NEW_WORK_CONST_LEARN, || const_with(&[], &k, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_some()), (Refusal::TranslationFailed, true));
        let notes = TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap();
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().all(|n| n.failed && n.known == 1 && n.written == 0));
        let after = counts();
        let at = Refusal::PartOff.code() as usize - 1;
        assert!(after.refused[at] > before.refused[at]);
    }

    /// The black box's note carries counts only: no learned value or place reaches it.
    #[test]
    fn the_note_carries_no_learned_value() {
        let bits = 0x5eed_c0de_u32;
        let k = known(&[field(4, bits), KnownField { slot: 9, dword: 0x77, byte: 0x4440, bits: bits ^ 1 }]);
        let (written, refused) = split(&k, &[FieldState { written: true, refusal: None }, FieldState {
            written: false,
            refusal: Some(Refusal::FloatUse),
        }]);
        let note = note_of(HASH, &k, written.len(), &refused, None);
        assert_eq!((note.known, note.written, note.refused[Refusal::FloatUse.code() as usize - 1]), (2, 1, 1));
        let text = format!("{note:?}");
        for value in [bits, bits ^ 1, 0x77, 0x4440] {
            for form in [format!("{value}"), format!("{value:x}"), format!("{value:#x}")] {
                assert!(!text.contains(&form), "{form} in {text}");
            }
        }
        // Its fields: one hash, counts and a refusal; nothing as wide as a dword but the hash.
        let ConstNote { program: _, known: _, written: _, refused: _, failed: _, refusal: _ } = note;
    }

    /// This file keys C1 alone: it is a new-work source, in C1's digest, and in no other part's.
    #[test]
    fn this_file_keys_the_learned_constants_alone() {
        let me = include_str!("const_spec.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let parts = crate::NewWorkPart::ALL.map(|p| *crate::new_work_code(p));
        assert!(parts[1] != parts[0] && parts[1] != parts[2]);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
