// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Loop-invariant arithmetic out of loops on an AMD card, by program (`CMAC_AMD_GATHER_HOIST`;
//! 2026-12-25, the cut plan's P11-K1 route (a), the phase-11 final gathers).
//!
//! An AMD card's pass word (`0x7f`, `emit::AMD_SHADER_OPT`) runs no `HOIST`. The 2026-12-23 trial of
//! the whole word `0x20007f` on every program was slower and changed the picture
//! (`research/one-engine/perf/tried-ledger.md`), so this switch never turns the whole pass on. For
//! each program it names it adds `HOIST` to that program's pass word ([`passes_here`], read by
//! `emit::shader_opt` inside the program's translation only) and narrows what the pass may move:
//!
//! - **loop invariants** (`Module::hoist_loop_invariant`): only arithmetic ([`arithmetic`]): the
//!   integer, float, compare, select, cast, extract and address operations, and `dx.op` calls the
//!   module declares `ReadNone` that make no handle. A read of memory (a constant table's element,
//!   a constant buffer's row, a host table read, a size query) and a handle stay in the loop
//!   ([`loop_take`] refuses them; they are counted as kept);
//! - **branch handles** (`Module::hoist_heap_handles`): not run at all ([`skip_handles`]).
//!
//! The RGA gate on gfx1100 (2026-12-25, offline, with `CMAC_AMD_PROMOTE_CBVS`'s AMD default):
//! Gather_Classified_3 `915ed81ea580a276` goes from 238 to 216 VGPRs, 6 to 7 waves a SIMD (the
//! plan's first register step for it), 189 instructions moved and 18 reads or handles kept; the
//! whole stock `HOIST` gives the same 216. The other three gathers gain no wave from it (8bbc
//! stays at 192 VGPRs with 102 more instructions, a3d1 at 144 with 46 more, 982f 8 fewer; the
//! whole stock pass took a3d1 to 157, a wave less, by its reads), so the switch is for 915e
//! alone (`docs/environment-variables.md`).
//!
//! **Exactness** (no bit the program writes changes):
//! - What moves is the stock pass's choice and its argument stands
//!   (`Module::hoist_loop_invariant`'s comment): an instruction moves only to the one block that
//!   dominates the loop and branches to its header and nowhere else, so it runs before the loop
//!   exactly when the loop is entered; only if every operand is made outside the loop, so it gives
//!   the same value on every pass; and only if `Module::is_hoistable_pure` says it reads nothing
//!   a store can change and asks nothing of the other lanes (no wave, quad or derivative
//!   operation, no phi). An integer division or remainder moves only from the header, where it
//!   ran on every pass anyway.
//! - This switch only takes away from that set: what is left is arithmetic on values, never a
//!   read of memory nor a handle. Such an operation is a function of its operands alone; with the
//!   same operands it gives the same bits wherever it is placed. Its users are the same
//!   instructions with the same operand, so every value they compute is the one they computed.
//! - Lanes or passes that did not compute the value before (an instruction from a block of the
//!   loop that runs only on some paths, or a loop entered but left before that block) now compute
//!   it and never read it: arithmetic has no effect, and no fault (divisions are kept as above).
//! - Floats: the module carries no fast-maths flags on an AMD card (`FAST_FP` and
//!   `FAST_MUL_LEGACY` are never named in its pass word, and this switch adds `HOIST` alone), so the
//!   driver may not contract a moved multiply with an add in the loop, nor reassociate across the
//!   move: the same IEEE operations run on the same operands. Both were measured on gfx1100
//!   (2026-12-25): a DXIL multiply and add with no flags compile to `v_mul_f32` + `v_add_f32`
//!   (with `fast`, to `v_fma`), and 915e's code has as many float multiplies, adds and fused
//!   multiply-adds after the move as before (602, 372, 478, counting dual-issue halves); its
//!   DXIL has the same 609 `fmul`, 200 `fadd` and 492 `dx.op.tertiary` mads, none `fast`.
//!
//! What it does not prove: what amdxc makes of the longer live ranges. RGA shows it program by
//! program, and only the program it showed better is named on the switch.
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`). Off unless the
//! switch names programs: whole hashes of 16 hex digits, apart by commas, semicolons or spaces. Any
//! word it cannot read turns the whole switch off.
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`, no part bit of
//! its own: the bits are all taken), as `guard_sel.rs` is; its hooks in `emit/mod.rs`
//! (`shader_opt`, the exports), `opt.rs` (the module line, the loop hook beside the tuning's hoist
//! budget, the branch-handle hook), `shader.rs` and `by_hash.rs` lie in `tune` new-work regions
//! inside sibling regions. A program the switch takes keys its own rules digest with this part's
//! code ([`feed`]); every other program's key, and every key an NVIDIA card makes, stays as it was.
//!
//! Stacks with `CMAC_AMD_GUARD_SELECTS`: each adds its own bits to the word the other gives
//! (`passes_here`), so a program both name runs both.
//!
//! Black box: each program it takes is told to the host's note ([`set_note`]) with what moved and
//! what was kept; `cmac-gpu` logs it, records event 985 `gather_hoist` and keeps the meta
//! `shader.gather_hoist` / `shader.gather_hoist.counts`.

use super::super::{Attr, Module, Op};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_GATHER_HOIST";

/// The rules digest's tag for a program the switch takes ([`feed`]; "GTHHST" 1).
const TAG: u64 = 0x4754_4848_5354_0001;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Nothing (unset, an off word, or a value it cannot read).
    Off,
    /// These programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the switch names the program `hash`.
    pub fn names(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset).
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else {
        return Switch::Off;
    };
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::Off;
    }
    let mut list: Vec<u64> = Vec::new();
    for item in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = item.strip_prefix("0x").or_else(|| item.strip_prefix("0X")).unwrap_or(item);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
            // (a short hash or a word it cannot read: the whole value is off)
            _ => return Switch::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Switch::Off } else { Switch::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation changes).
    static TEST_SWITCH: std::cell::RefCell<Option<&'static Switch>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with the switch as `switch` on this thread, on an AMD host (tests).
#[cfg(test)]
pub(crate) fn with_switch<R>(switch: Switch, f: impl FnOnce() -> R) -> R {
    let leaked: &'static Switch = Box::leak(Box::new(switch));
    let before = TEST_SWITCH.replace(Some(leaked));
    let r = f();
    TEST_SWITCH.set(before);
    r
}

/// The switch as this process has it (read once).
pub fn switch() -> &'static Switch {
    #[cfg(test)]
    {
        static OFF: Switch = Switch::Off;
        TEST_SWITCH.with_borrow(|s| s.unwrap_or(&OFF))
    }
    #[cfg(not(test))]
    {
        static READ: OnceLock<Switch> = OnceLock::new();
        READ.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref()))
    }
}

/// Whether the switch is armed in this process: an AMD host and the switch not off. (In tests the
/// switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the program `hash` is translated with the narrowed hoist ([`armed`]).
pub fn takes(hash: u64) -> bool {
    hash != 0 && armed() && switch().names(hash)
}

/// Whether the program being translated on this thread is one the switch takes.
fn here() -> bool {
    takes(crate::emit::by_hash::current_hash())
}

// ---- the pass word (`emit::shader_opt`) ----

thread_local! {
    /// While the process word is read for a program's own ([`passes_here`]).
    static IN_BASE: Cell<bool> = const { Cell::new(false) };
}

/// The pass word of a program the switch takes on the word `base`: `HOIST` added. Only adds: every
/// bit of `base` stays.
pub fn pass_word(base: u32) -> u32 {
    base | super::HOIST
}

/// `emit::shader_opt`'s answer inside the translation of a program the switch takes: the word it
/// had without this switch (another switch's own word included) with `HOIST` ([`pass_word`]).
/// `None` everywhere else (no program entered yet, another program, the switch off, another
/// maker's card), after one thread-local read and the switch's (read once).
pub(in crate::emit) fn passes_here() -> Option<u32> {
    if IN_BASE.get() || !here() {
        return None;
    }
    let base = crate::scope::with_cell(&IN_BASE, true, crate::emit::shader_opt);
    Some(pass_word(base))
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag and the tuning part's
/// code, only for a program the switch takes; nothing (and the digest as it was) for every other.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

// ---- the hooks in the clean-up (`bitcode::opt`) ----

/// Whether the instruction `id` of `m` is arithmetic on values: an integer, float, compare,
/// select, cast, extract or address operation, or a call of a `dx.op` the module declares
/// `ReadNone` that makes no handle. Never a read of memory, a store, an atomic, a phi or a handle.
pub(in crate::emit) fn arithmetic(m: &Module, id: u32) -> bool {
    match &m.insts[id as usize].op {
        Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) | Op::Gep(..) => true,
        Op::Call(f, _) => {
            let func = &m.funcs[*f as usize];
            func.attr == Some(Attr::ReadNone) && !func.name.starts_with("dx.op.createHandle") && func.name != "dx.op.annotateHandle"
        }
        Op::Phi(_) | Op::Load(_) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
    }
}

thread_local! {
    /// The program the sets below are of, and what [`loop_take`] let move and kept in it.
    static SEEN: RefCell<(u64, HashSet<u32>, HashSet<u32>)> = RefCell::new((0, HashSet::new(), HashSet::new()));
}

/// `Module::hoist_loop_invariant`'s question for an instruction it would move out of a loop:
/// whether it may. Always yes in a program the switch does not take (the stock pass, as before).
/// In one it takes, yes only for [`arithmetic`]; each instruction is counted once, as moved or
/// kept.
pub(in crate::emit) fn loop_take(m: &Module, id: u32) -> bool {
    if !here() {
        return true;
    }
    let take = arithmetic(m, id);
    let hash = crate::emit::by_hash::current_hash();
    SEEN.with_borrow_mut(|(h, moved, kept)| {
        if *h != hash {
            *h = hash;
            moved.clear();
            kept.clear();
        }
        if take {
            moved.insert(id);
        } else {
            kept.insert(id);
        }
    });
    take
}

/// Whether `Module::hoist_heap_handles` is left out: in a program the switch takes, always.
pub(in crate::emit) fn skip_handles() -> bool {
    here()
}

/// After the clean-up (`Shader::finish`): the program's note, in a program the switch takes.
pub(in crate::emit) fn run_scoped() {
    let hash = crate::emit::by_hash::current_hash();
    if !takes(hash) {
        return;
    }
    let counts = SEEN.with_borrow_mut(|(h, moved, kept)| {
        let c = if *h == hash {
            HoistCounts { moved: moved.len() as u32, kept: kept.difference(moved).count() as u32 }
        } else {
            HoistCounts::default()
        };
        *h = 0;
        moved.clear();
        kept.clear();
        c
    });
    survey(hash, counts);
}

// ---- the black box ----

/// What the narrowed hoist did in one program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HoistCounts {
    /// Loop-invariant arithmetic moved before its loop.
    pub moved: u32,
    /// Loop invariants the stock pass would have moved and this switch kept (reads, handles).
    pub kept: u32,
}

/// The programs taken since the start, and what moved in them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HoistTotals {
    /// Programs taken.
    pub programs: u64,
    /// Instructions moved.
    pub moved: u64,
    /// Instructions kept.
    pub kept: u64,
}

/// One program taken, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoistNote {
    /// The program's hash.
    pub program: u64,
    pub counts: HoistCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: HoistTotals,
}

static NOTE: OnceLock<fn(&HoistNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&HoistNote)) {
    let _ = NOTE.set(note);
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, HoistCounts>,
    totals: HoistTotals,
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> HoistTotals {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.totals).unwrap_or_default()
}

/// Each program taken, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, HoistCounts)> {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, HoistCounts)> =
        guard.as_ref().map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell (a first lowering, or other
    /// numbers than the program's last).
    fn take(&mut self, program: u64, c: HoistCounts) -> bool {
        let t = &mut self.totals;
        match self.seen.insert(program, c) {
            Some(was) if was == c => return false,
            Some(was) => {
                t.moved -= u64::from(was.moved);
                t.kept -= u64::from(was.kept);
            }
            None => t.programs += 1,
        }
        t.moved += u64::from(c.moved);
        t.kept += u64::from(c.kept);
        true
    }
}

fn survey(program: u64, counts: HoistCounts) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, counts) {
            return;
        }
        s.totals
    };
    if let Some(note) = NOTE.get() {
        note(&HoistNote { program, counts, totals });
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Bin, Term, V, pred};
    use super::super::{ALL, HOIST, REUSE};
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_names_whole_hashes() {
        for off in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("all"), Some("915e"), Some("915ed81ea580a276,zz"), Some("0000000000000000")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        let s = parse(Some("0x915ed81ea580a276; 8bbcbda6008eaa37 915ed81ea580a276"));
        assert_eq!(s, Switch::Programs(vec![0x8bbc_bda6_008e_aa37, 0x915e_d81e_a580_a276]));
        assert!(s.names(0x915e_d81e_a580_a276) && !s.names(1));
        for s in [Switch::Off, Switch::Programs(vec![7])] {
            assert!(!armed_for(false, &s), "never on another maker's card: {s:?}");
            assert_eq!(armed_for(true, &s), s != Switch::Off);
        }
        assert!(!armed() && !takes(7), "off by default");
        assert_eq!(pass_word(0x7f), 0x7f | HOIST);
        assert_eq!(pass_word(0x7f | HOIST), 0x7f | HOIST);
    }

    /// A loop whose header uses values of the preheader in three ways: a float
    /// multiply and an integer add of two values made before the loop (arithmetic), a read of a
    /// constant buffer's row at an index made before the loop, and a uniform heap handle of a literal slot; and
    /// one multiply of the loop's counter (variant). The preheader, the header and every value.
    fn program() -> (Module, usize, usize, [V; 5]) {
        let mut m = Module::default();
        let (i1t, i32t, f32t, void) = (m.int(1), m.int(32), m.float(), m.void());
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let reads = m.function("dx.op.cbufferLoadLegacy.i32", fty, Some(Attr::ReadOnly), false);
        let sty = m.func_ty(void, vec![i32t, i32t, i32t]);
        m.ptr(sty);
        let writes = m.function("dx.op.bufferStore.i32", sty, Some(Attr::NoUnwind), false);
        let heap_ty = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
        let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let gid_ty = m.func_ty(i32t, vec![i32t]);
        let gid = m.function("dx.op.groupId.i32", gid_ty, Some(Attr::ReadNone), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let pre = m.new_block();
        let hdr = m.new_block();
        let exit = m.new_block();
        let (zero, one, four, k5) = (m.i32(0), m.i32(1), m.i32(4), m.i32(5));
        let (k218, f_false) = (m.i32(218), m.bool(false));
        let a = m.call(pre, gid, vec![zero]);
        let b = m.call(pre, gid, vec![one]);
        let fa = m.cast(pre, super::super::super::Cast::Bitcast, a, f32t);
        let fb = m.cast(pre, super::super::super::Cast::Bitcast, b, f32t);
        m.terminate(pre, Term::Br(hdr));
        let iv = m.phi(hdr, i32t);
        let fmul = m.bin(hdr, Bin::Mul, fa, fb);
        let iadd = m.bin(hdr, Bin::Add, a, b);
        let read = m.call(hdr, reads, vec![k5, a]);
        let handle = m.call(hdr, heap, vec![k218, one, f_false, f_false]);
        let var = m.bin(hdr, Bin::Mul, iv, iadd);
        let fbits = m.cast(hdr, super::super::super::Cast::Bitcast, fmul, i32t);
        let sum = m.bin(hdr, Bin::Add, var, fbits);
        let sum = m.bin(hdr, Bin::Add, sum, read);
        m.call(hdr, writes, vec![handle, iv, sum]);
        let next = m.bin(hdr, Bin::Add, iv, one);
        m.set_phi(iv, vec![(zero, pre), (next, hdr)]);
        let cond = m.cmp(hdr, pred::IULT, next, four);
        m.terminate(hdr, Term::CondBr(cond, hdr, exit));
        m.terminate(exit, Term::Ret);
        (m, pre, hdr, [fmul, iadd, read, handle, var])
    }

    fn in_block(m: &Module, b: usize, v: V) -> bool {
        matches!(v, V::Inst(i) if m.blocks[b].body.contains(&i))
    }

    const HASH: u64 = 0x915e_d81e_a580_a276;

    /// The stock pass (no switch, or another program): every invariant moves, the read and the
    /// handle with the arithmetic. Under the switch: only the arithmetic moves, the read and the
    /// handle stay where they were, the variant multiply stays, and each moved instruction is the
    /// same operation on the same operands (the module's instructions are compared before and
    /// after: only blocks change).
    #[test]
    fn only_arithmetic_leaves_the_loop_and_it_is_the_same_operation() {
        let stock = |hash: u64, switch: Switch| {
            with_switch(switch, || {
                let _h = crate::emit::by_hash::enter_hash(hash);
                let (mut m, pre, hdr, vals) = program();
                m.optimise(REUSE | HOIST);
                (m, pre, hdr, vals)
            })
        };
        for (hash, switch) in [(HASH, Switch::Off), (1, Switch::Programs(vec![HASH]))] {
            let (m, pre, _, [fmul, iadd, read, handle, var]) = stock(hash, switch);
            for v in [fmul, iadd, read, handle] {
                assert!(in_block(&m, pre, v), "stock: {v:?} moves");
            }
            assert!(!in_block(&m, pre, var));
        }
        with_switch(Switch::Programs(vec![HASH]), || {
            let _h = crate::emit::by_hash::enter_hash(HASH);
            let (before, ..) = program();
            let (mut m, pre, hdr, [fmul, iadd, read, handle, var]) = program();
            m.optimise(REUSE | HOIST);
            assert!(in_block(&m, pre, fmul) && in_block(&m, pre, iadd), "the arithmetic moves");
            for v in [read, handle, var] {
                assert!(in_block(&m, hdr, v), "{v:?} stays in the loop");
            }
            for v in [fmul, iadd] {
                let V::Inst(i) = v else { unreachable!() };
                assert_eq!(format!("{:?}", m.insts[i as usize]), format!("{:?}", before.insts[i as usize]), "the same operation");
            }
            run_scoped();
            assert_eq!(programs(), vec![(HASH, HoistCounts { moved: 3, kept: 2 })]);
            assert_eq!(totals(), HoistTotals { programs: 1, moved: 3, kept: 2 });
            m.write();
        });
    }

    /// The branch-handle hoist is left out in a program the switch takes, and runs in any other.
    #[test]
    fn branch_handles_are_left_out_only_where_the_switch_takes_the_program() {
        with_switch(Switch::Programs(vec![HASH]), || {
            {
                let _h = crate::emit::by_hash::enter_hash(HASH);
                assert!(skip_handles());
                assert!(passes_here().is_some_and(|w| w & HOIST != 0));
            }
            let _h = crate::emit::by_hash::enter_hash(2);
            assert!(!skip_handles());
            assert_eq!(passes_here(), None);
        });
        let _h = crate::emit::by_hash::enter_hash(HASH);
        assert!(!skip_handles() && passes_here().is_none(), "off: nothing");
        assert_ne!(ALL & HOIST, 0);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
