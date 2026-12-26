// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Group memory that nothing reads, dropped on an AMD card, by program (`CMAC_AMD_DEAD_LDS`;
//! 2026-12-25, the cut plan's X15, merging lighting K10 and phase 11 K11g).
//!
//! The site-translated ray tracers (3592426e3e9142d8, f22a76fcb967ee59, 36f04a4ed0ad1d9b,
//! b58eb3ca6ee46427, f607780aa8e502d0, 0873f80dd84a3c5c) keep the console's walk-stack array,
//! `lds = [512 x i32]` in address space 3, but the host's ray queries walk the tree with their
//! own stack, so the translation only ever stores `-1` into it: no load, no atomic. The AMD
//! driver still gives every group those 2,048 bytes beside its own traversal stack (RGA
//! `USED_LDS` 4,096 against 2,048), which can hold the program to fewer waves a SIMD.
//!
//! Where this takes a program, after the clean-up ([`Module::strip_dead_lds`]): if every use of
//! the group memory global is an element pointer `getelementptr lds, 0, i` and every use of
//! such a pointer is the address of a `store` (never its value), the stores and the pointers go
//! and the declaration with them (the validator refuses an unused one). Any load, atomic,
//! compare-exchange, a pointer stored as a
//! value, passed to a call, selected, cast, used as a branch condition or named by metadata
//! keeps the module as it was ([`Kept`]). This is the narrow pass the plan asks for, not the
//! automatic trim (`CMAC_LDS_AUTO_TRIM`, which lost the card once and stays held): it runs only
//! where nothing can read the memory at all.
//!
//! Exact: group memory is private to the group, starts undefined, and no host or other program
//! sees it. With no load and no atomic of it in the program, no value any thread computes, and
//! so no bit the program writes to a buffer, image or output, depends on what the stores put
//! there. The stores have no other effect: they are not volatile, they order nothing (every
//! barrier stays where it is, and a barrier's memory fence over group memory with no reader
//! orders nothing either), and the addresses they used are in the array (a store past its end is
//! the console's undefined case, which this does not create: the array is not read). The
//! driver's own ray-query stack is its own allocation, not this array. No picture change.
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`) and the
//! switch to name the program: `CMAC_AMD_DEAD_LDS=3592426e3e9142d8,f607780aa8e502d0` (16 hex
//! digits each, as `by_hash` and the logs name them; `,`, `;` or spaces between), or `all` (also
//! `1`, `on`, `true`, `yes`). Unset, empty, `0`, `off`, `false`, `no`, or a value with any word it
//! cannot read: off (the default, on every card).
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`; no part bit is
//! left, as `guard_sel` does); its hooks in `opt.rs`, `shader.rs`, `by_hash.rs` and `emit/mod.rs`
//! lie in `tune` new-work regions inside sibling regions. A program the switch takes keys its own
//! rules digest with [`TAG`] and the part's code ([`feed`]); every other program's key, and every
//! key an NVIDIA card makes, stays as it was.
//!
//! Black box: each program it takes is told to the host's note ([`set_note`]) with what it did,
//! again only when a later lowering changes that; `cmac-gpu` logs it, records event 989
//! `dead_lds` and keeps the meta `shader.dead_lds` / `shader.dead_lds.counts`.

use super::super::{MdDef, Module, Op, Term, TypeDef, V, for_each_operand, map_operands};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_DEAD_LDS";

/// The rules digest's tag of a program this takes ("DEADLD", version 1).
const TAG: u64 = 0x4445_4144_4c44_0001;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Not taken anywhere (unset, an off word, or a value it cannot read).
    Off,
    /// Every program.
    All,
    /// Only these programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the switch names the program `hash`.
    pub fn takes(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::All => true,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset, off).
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else { return Switch::Off };
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::Off;
    }
    if ["all", "1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::All;
    }
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
            // (one word it cannot read: the whole value is off, never a guess)
            _ => return Switch::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Switch::Off } else { Switch::Programs(list) }
}

/// The AMD default (2026-12-26, the cut plan's batch 2 short-track flights): the 6 programs whose group memory is dead (0.40 -> 0.35 ms a frame summed, on both tracks).
pub const AMD_DEFAULT: &str = "0873f80dd84a3c5c,3592426e3e9142d8,36f04a4ed0ad1d9b,b58eb3ca6ee46427,f22a76fcb967ee59,f607780aa8e502d0";

/// [`parse`], with the switch unset (`None`) [`AMD_DEFAULT`] in its place: any value set, an off
/// word too, is [`parse`]'s.
pub fn parse_with_default(value: Option<&str>) -> Switch {
    match value {
        None => parse(Some(AMD_DEFAULT)),
        Some(_) => parse(value),
    }
}

/// Whether this process takes [`AMD_DEFAULT`] (the switch unset; never in tests).
pub fn from_default() -> bool {
    !cfg!(test) && std::env::var_os(SWITCH).is_none()
}

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation changes).
    static TEST_SWITCH: std::cell::RefCell<Switch> = const { std::cell::RefCell::new(Switch::Off) };
}

/// Runs `f` with the switch as `switch` on this thread, on an AMD host (tests).
#[cfg(test)]
pub(crate) fn with_switch<R>(switch: Switch, f: impl FnOnce() -> R) -> R {
    let before = TEST_SWITCH.replace(switch);
    let r = f();
    TEST_SWITCH.set(before);
    r
}

/// The switch as this process has it (read once).
pub fn switch() -> Switch {
    #[cfg(test)]
    {
        TEST_SWITCH.with_borrow(Clone::clone)
    }
    #[cfg(not(test))]
    {
        static READ: OnceLock<Switch> = OnceLock::new();
        READ.get_or_init(|| parse_with_default(std::env::var(SWITCH).ok().as_deref())).clone()
    }
}

/// Whether the switch is armed in this process: an AMD host and the switch not off. (In tests
/// the switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the program `hash` is taken ([`armed`], and the switch names it).
pub fn takes(hash: u64) -> bool {
    hash != 0 && armed() && switch().takes(hash)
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

// ---- the pass ----

/// Why the group memory was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kept {
    /// Not a compute program (left in v1).
    NotCompute,
    /// No group memory declared.
    NoArray,
    /// The program reads it (a load).
    Read,
    /// The program has an atomic or compare-exchange on it.
    Atomic,
    /// The array or an element pointer is used other than as a store's address.
    Escapes,
    /// Nothing is stored either (the array is already unused; nothing to do).
    NoStore,
}

impl Kept {
    /// Its words in the log.
    pub const fn words(self) -> &'static str {
        match self {
            Kept::NotCompute => "not compute",
            Kept::NoArray => "no group memory",
            Kept::Read => "it is read",
            Kept::Atomic => "an atomic on it",
            Kept::Escapes => "a pointer use not known",
            Kept::NoStore => "nothing stored",
        }
    }

    /// Its code in the black box's event (1 up; 0 dropped).
    pub const fn code(self) -> u64 {
        match self {
            Kept::NotCompute => 1,
            Kept::NoArray => 2,
            Kept::Read => 3,
            Kept::Atomic => 4,
            Kept::Escapes => 5,
            Kept::NoStore => 6,
        }
    }
}

/// What a strip did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Strip {
    /// Dwords declared before (after: none).
    pub dwords: u32,
    /// Stores dropped.
    pub stores: u32,
    /// Element pointers dropped.
    pub pointers: u32,
}

impl Module {
    /// The group memory global, `lds` in address space 3 (as `lds_trim` finds it).
    fn dead_lds_global(&self) -> Option<usize> {
        self.globals.iter().position(|g| g.space == 3 && g.name == "lds")
    }

    /// The pass: the group memory's stores and element pointers dropped and the declaration
    /// removed, where nothing but stores uses it. On any `Err` the module is as it was.
    pub(in crate::emit) fn strip_dead_lds(&mut self) -> Result<Strip, Kept> {
        let n = self.dead_lds_global().ok_or(Kept::NoArray)?;
        let lds = V::Global(n as u32);
        let arr = self.globals[n].ty;
        let TypeDef::Array(dwords, _) = self.types[arr.0 as usize] else { return Err(Kept::Escapes) };
        if self.mds.iter().any(|md| matches!(md, MdDef::Value(_, v) if *v == lds)) {
            return Err(Kept::Escapes);
        }
        let ids: Vec<u32> = self.blocks.iter().flat_map(|b| b.phis.iter().chain(&b.body)).copied().collect();
        // Every use of the global: an element pointer `getelementptr lds, 0, i` of the array's own
        // type.
        let mut geps: Vec<u32> = Vec::new();
        for &i in &ids {
            let op = &self.insts[i as usize].op;
            if let Op::Gep(ty, p, idx) = op
                && *p == lds
            {
                let zero = idx.first().and_then(|&z| self.int_k(z)).is_some_and(|(_, k)| k == 0);
                if *ty != arr || idx.len() != 2 || !zero || idx[1] == lds {
                    return Err(Kept::Escapes);
                }
                geps.push(i);
                continue;
            }
            let mut uses = false;
            for_each_operand(op, |v| uses |= v == lds);
            if uses {
                return Err(Kept::Escapes);
            }
        }
        geps.sort_unstable();
        let is_gep = |v: V| matches!(v, V::Inst(j) if geps.binary_search(&j).is_ok());
        // Every use of an element pointer: a store's address, never its value.
        let mut stores: Vec<u32> = Vec::new();
        for &i in &ids {
            match self.insts[i as usize].op {
                Op::Load(p) if is_gep(p) => return Err(Kept::Read),
                Op::AtomicRmw(_, p, _) | Op::CmpXchg(p, _, _) if is_gep(p) => return Err(Kept::Atomic),
                Op::Store(p, v) if is_gep(p) => {
                    if is_gep(v) {
                        return Err(Kept::Escapes);
                    }
                    stores.push(i);
                }
                ref op => {
                    let mut any = false;
                    for_each_operand(op, |v| any |= is_gep(v));
                    if any {
                        return Err(Kept::Escapes);
                    }
                }
            }
        }
        for b in &self.blocks {
            if let Some(Term::CondBr(c, ..)) = b.term
                && (c == lds || is_gep(c))
            {
                return Err(Kept::Escapes);
            }
        }
        if stores.is_empty() {
            return Err(Kept::NoStore);
        }
        stores.sort_unstable();
        // (the pointers are read by the stores alone, so both go; a pointer of a store's value
        // was refused above)
        for b in &mut self.blocks {
            b.body.retain(|i| stores.binary_search(i).is_err() && geps.binary_search(i).is_err());
        }
        // And the declaration nothing names any more (the validator refuses an internal
        // declaration nothing uses: "Internal declaration 'lds' is unused"); the globals after it
        // move up, as `mesh_fold` does it.
        self.globals.remove(n);
        let g = n as u32;
        let renumber = |v: &mut V| {
            if let V::Global(x) = *v
                && x > g
            {
                *v = V::Global(x - 1);
            }
        };
        for inst in &mut self.insts {
            map_operands(&mut inst.op, renumber);
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, v) = md {
                renumber(v);
            }
        }
        for b in &mut self.blocks {
            if let Some(Term::CondBr(c, ..)) = &mut b.term {
                renumber(c);
            }
        }
        self.nonfinite_cache = None;
        Ok(Strip { dwords, stores: stores.len() as u32, pointers: geps.len() as u32 })
    }
}

impl crate::emit::shader::Shader {
    /// The cut plan's X15, after the clean-up: in a program [`takes`] names, a compute program's
    /// group memory that nothing reads dropped. `None`: not taken.
    pub(in crate::emit) fn dead_lds(&mut self) -> Option<Result<Strip, Kept>> {
        let hash = crate::emit::by_hash::current_hash();
        if !takes(hash) {
            return None;
        }
        let compute = self.host_threads().is_some() && !self.pixel && self.mesh.is_none();
        let made = if compute { self.m.strip_dead_lds() } else { Err(Kept::NotCompute) };
        if made.is_ok() {
            // (none declared any more, as `CMAC_MESH_FOLD` leaves it)
            self.drop_lds();
        }
        survey(hash, made);
        Some(made)
    }
}

// ---- the black box ----

/// The programs taken since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeadLdsTotals {
    /// Programs taken.
    pub programs: u64,
    /// Of them, programs whose group memory was dropped.
    pub stripped: u64,
    /// Dwords no longer declared, summed.
    pub dwords: u64,
    /// Stores dropped, summed.
    pub stores: u64,
}

/// One program taken, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadLdsNote {
    /// The program's hash.
    pub program: u64,
    pub outcome: Result<Strip, Kept>,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: DeadLdsTotals,
}

static NOTE: OnceLock<fn(&DeadLdsNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&DeadLdsNote)) {
    let _ = NOTE.set(note);
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, Result<Strip, Kept>>,
    totals: DeadLdsTotals,
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> DeadLdsTotals {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.totals).unwrap_or_default()
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell (a first lowering, or another
    /// outcome than the program's last).
    fn take(&mut self, program: u64, made: Result<Strip, Kept>) -> bool {
        let t = &mut self.totals;
        match self.seen.insert(program, made) {
            Some(was) if was == made => return false,
            Some(Ok(was)) => {
                t.stripped -= 1;
                t.dwords -= u64::from(was.dwords);
                t.stores -= u64::from(was.stores);
            }
            Some(Err(_)) => {}
            None => t.programs += 1,
        }
        if let Ok(s) = made {
            t.stripped += 1;
            t.dwords += u64::from(s.dwords);
            t.stores += u64::from(s.stores);
        }
        true
    }
}

fn survey(program: u64, made: Result<Strip, Kept>) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, made) {
            return;
        }
        s.totals
    };
    #[cfg(test)]
    TEST_NOTES.with(|n| {
        if let Some(list) = n.borrow_mut().as_mut() {
            list.push(DeadLdsNote { program, outcome: made, totals });
        }
    });
    if let Some(note) = NOTE.get() {
        note(&DeadLdsNote { program, outcome: made, totals });
    }
}

#[cfg(test)]
thread_local! {
    /// A test's notes on its thread (`None`: not collected).
    static TEST_NOTES: std::cell::RefCell<Option<Vec<DeadLdsNote>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Bin, Cast, pred};
    use super::*;

    /// 2026-12-26: unset is the AMD default (the 6 programs); any value set wins.
    #[test]
    fn unset_is_the_amd_default_and_a_value_wins() {
        let Switch::Programs(list) = parse_with_default(None) else { panic!("the default names programs") };
        assert_eq!(list.len(), 6);
        assert!(parse_with_default(None).takes(0x3592_426e_3e91_42d8));
        assert_eq!(parse_with_default(Some("off")), Switch::Off);
        assert_eq!(parse_with_default(Some("f22a76fcb967ee59")), parse(Some("f22a76fcb967ee59")));
        assert!(!from_default(), "tests run on with_switch's switch");
    }

    #[test]
    fn the_switch_is_off_unless_it_names_whole_hashes() {
        for off in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("No"), Some("3592426e3e9142d8,zz"), Some("3592426e")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        for all in ["all", "1", "ON", "true", "yes"] {
            assert_eq!(parse(Some(all)), Switch::All, "{all}");
        }
        let s = parse(Some("f607780aa8e502d0; 0x3592426e3e9142d8 f607780aa8e502d0"));
        assert_eq!(s, Switch::Programs(vec![0x3592_426e_3e91_42d8, 0xf607_780a_a8e5_02d0]));
        assert!(s.takes(0x3592_426e_3e91_42d8) && !s.takes(0x0873_f80d_d84a_3c5c));
        assert!(!armed_for(false, &Switch::All), "never on another maker's card");
        assert!(armed_for(true, &s) && !armed_for(true, &Switch::Off));
    }

    /// A module with `dwords` of group memory, its entry block and the global.
    fn module(dwords: u32) -> (Module, usize, V) {
        let mut m = Module::default();
        let i32t = m.int(32);
        let arr = m.array(dwords, i32t);
        let lds = m.global("lds", arr, 3);
        let entry = m.new_block();
        (m, entry, lds)
    }

    fn text(m: &Module) -> String {
        let globals: Vec<_> = m.globals.iter().map(|g| (g.ty, g.ptr)).collect();
        format!("{:?} {:?} {:?} {} {}", m.insts, m.blocks, globals, m.consts.len(), m.types.len())
    }

    /// The ops left in the blocks that touch the group memory.
    fn lds_ops(m: &Module) -> usize {
        m.blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Gep(_, V::Global(_), _) | Op::Store(..)))
            .count()
    }

    fn void_call(m: &mut Module, b: usize, args: &[V]) {
        let (i32t, void) = (m.int(32), m.void());
        let mut params = vec![i32t];
        params.extend(args.iter().map(|&a| m.type_of(a)));
        let ty = m.func_ty(void, params);
        let f = m.function("dx.op.odd", ty, Some(Attr::NoUnwind), false);
        let op = m.i32(999);
        let mut all = vec![op];
        all.extend_from_slice(args);
        m.call(b, f, all);
    }

    /// The console's dead walk stack: stores of -1 at constant and computed indices, nothing
    /// else. They go, the array becomes one dword; the other code stays.
    #[test]
    fn a_store_only_array_is_dropped() {
        let (mut m, b, lds) = module(512);
        let (minus, zero, k31) = (m.i32(-1i32 as u32), m.i32(0), m.i32(31));
        for at in [zero, k31] {
            let p = m.element(b, lds, at);
            m.store(b, p, minus);
        }
        let i32t = m.int(32);
        let x = m.undef(i32t);
        let at = m.bin(b, Bin::And, x, k31);
        let p = m.element(b, lds, at);
        m.store(b, p, minus);
        m.terminate(b, Term::Ret);
        let kept_before = m.blocks[b].body.len() - lds_ops(&m);
        let s = m.strip_dead_lds().expect("dropped");
        assert_eq!(s, Strip { dwords: 512, stores: 3, pointers: 3 });
        assert_eq!(lds_ops(&m), 0);
        assert_eq!(m.blocks[b].body.len(), kept_before, "only the stores and their pointers went");
        assert!(m.globals.is_empty(), "the declaration goes too");
    }

    /// A global after the group memory moves up, and what names it follows.
    #[test]
    fn a_later_global_is_renumbered() {
        let (mut m, b, lds) = module(512);
        let k = m.i32(7);
        let table = m.constant_global("table", k);
        assert_eq!(table, V::Global(1));
        let (zero, minus) = (m.i32(0), m.i32(-1i32 as u32));
        let p = m.element(b, lds, zero);
        m.store(b, p, minus);
        let x = m.load(b, table);
        let i32t = m.int(32);
        let undef = m.undef(i32t);
        let sum = m.bin(b, Bin::Add, x, undef);
        m.terminate(b, Term::Ret);
        m.strip_dead_lds().expect("dropped");
        assert_eq!(m.globals.len(), 1);
        assert_eq!(m.globals[0].name, "table");
        let V::Inst(s) = sum else { unreachable!() };
        let V::Inst(l) = x else { unreachable!() };
        assert!(matches!(m.insts[l as usize].op, Op::Load(V::Global(0))));
        assert!(matches!(m.insts[s as usize].op, Op::Bin(Bin::Add, V::Inst(_), _)));
    }

    /// Any read, atomic or pointer use it does not know keeps the module as it was.
    #[test]
    fn any_other_use_keeps_the_module() {
        for case in 0..8 {
            let (mut m, b, lds) = module(512);
            let (zero, one, minus) = (m.i32(0), m.i32(1), m.i32(-1i32 as u32));
            let p = m.element(b, lds, zero);
            m.store(b, p, minus);
            let q = m.element(b, lds, one);
            let want = match case {
                0 => {
                    m.load(b, q);
                    Kept::Read
                }
                1 => {
                    m.atomic(b, super::super::super::Rmw::UMax, q, one);
                    Kept::Atomic
                }
                2 => {
                    m.cmpxchg(b, q, zero, one);
                    Kept::Atomic
                }
                3 => {
                    let slot = m.element(b, lds, one);
                    m.store(b, slot, p);
                    Kept::Escapes
                }
                4 => {
                    let c = m.cmp(b, pred::EQ, zero, one);
                    let r = m.select(b, c, p, q);
                    m.store(b, r, one);
                    Kept::Escapes
                }
                5 => {
                    let f32t = m.float();
                    let fp = m.ptr_in(f32t, 3);
                    let c = m.cast(b, Cast::Bitcast, q, fp);
                    m.load(b, c);
                    Kept::Escapes
                }
                6 => {
                    void_call(&mut m, b, &[lds]);
                    Kept::Escapes
                }
                _ => {
                    void_call(&mut m, b, &[q]);
                    Kept::Escapes
                }
            };
            m.terminate(b, Term::Ret);
            let before = text(&m);
            assert_eq!(m.strip_dead_lds(), Err(want), "case {case}");
            assert_eq!(text(&m), before, "case {case}");
        }
    }

    #[test]
    fn no_array_or_no_store_is_left() {
        let mut m = Module::default();
        let b = m.new_block();
        m.terminate(b, Term::Ret);
        assert_eq!(m.strip_dead_lds(), Err(Kept::NoArray));
        let (mut m, b, _) = module(512);
        m.terminate(b, Term::Ret);
        let before = text(&m);
        assert_eq!(m.strip_dead_lds(), Err(Kept::NoStore));
        assert_eq!(text(&m), before);
    }

    /// A compute program of 32 threads: the dead walk stack written with -1 at `tid & 7`, a
    /// barrier, and its thread id written to a buffer. 512 dwords declared.
    fn shader_program() -> crate::emit::shader::Shader {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([32, 1, 1]);
        s.wave_size = Some(32);
        s.lds_dwords = 512;
        let b = s.entry;
        let h = s.root_uav_handle(1);
        let (i32t, void) = (s.t.i32, s.t.void);
        let zero = s.m.i32(0);
        let t = s.op(b, "threadIdInGroup.i32", Attr::ReadNone, i32t, 95, &[zero]);
        let lds = s.lds();
        let (seven, minus) = (s.m.i32(7), s.m.i32(-1i32 as u32));
        let at = s.m.bin(b, Bin::And, t, seven);
        let p = s.m.element(b, lds, at);
        s.m.store(b, p, minus);
        let mode = s.m.i32(9);
        s.op(b, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
        let four = s.m.i32(4);
        let off = s.m.bin(b, Bin::Mul, t, four);
        let undef = s.m.undef(i32t);
        let write = s.m.i8(1);
        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[h, off, undef, t, undef, undef, undef, write, four]);
        s.m.terminate(b, Term::Ret);
        s
    }

    fn finish_with(switch: Switch) -> (Vec<u8>, Vec<DeadLdsNote>) {
        TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
        // (a hash of its own, so another test's survey never hides this one's note)
        let bytes = with_switch(switch, || {
            let _hash = crate::emit::by_hash::enter_hash(0x0de4_d1d5_0000_0001);
            shader_program().finish()
        });
        let notes = TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap_or_default();
        (bytes, notes)
    }

    /// Off, or a switch naming another program, the bytes are the same and nothing is told; on,
    /// the program changes, is told, and passes the validator (where `dxil.dll` is found).
    #[test]
    fn off_is_byte_identical_and_on_drops() {
        let (off, notes) = finish_with(Switch::Off);
        assert!(notes.is_empty());
        let (other, notes) = finish_with(Switch::Programs(vec![0x3592_426e_3e91_42d8]));
        assert_eq!((other, notes.len()), (off.clone(), 0), "another program's entry changes nothing");
        let (on, notes) = finish_with(Switch::All);
        let [note] = &notes[..] else { panic!("one note: {notes:?}") };
        assert_eq!(note.outcome, Ok(Strip { dwords: 512, stores: 1, pointers: 1 }));
        assert_ne!(on, off);
        let default = crate::emit::validator::Validator::default_path();
        match crate::emit::validator::Validator::load(default.as_deref()) {
            Ok(mut v) => {
                for bytes in [off, on] {
                    let mut copy = bytes.clone();
                    v.validate(&mut copy).expect("DXIL validation failed");
                }
            }
            Err(err) => assert!(!(cfg!(windows) && default.is_some()), "dxil.dll at {default:?} did not load: {err}"),
        }
    }

    /// Only a program the switch takes feeds its digest.
    #[test]
    fn only_a_taken_program_is_keyed() {
        let p = 0xf607_780a_a8e5_02d0;
        with_switch(Switch::Off, || assert!(!takes(p)));
        with_switch(Switch::Programs(vec![p]), || {
            assert!(takes(p) && !takes(0x0873_f80d_d84a_3c5c) && !takes(0));
        });
    }

    /// The pass's own file is a source of the tuning's part alone.
    #[test]
    fn this_file_keys_the_tuning_part_alone() {
        let me = include_str!("dead_lds.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
    }

    #[test]
    fn the_survey_tells_news_only() {
        let mut s = Survey::default();
        let done = Ok(Strip { dwords: 512, stores: 8, pointers: 8 });
        assert!(s.take(1, done));
        assert!(!s.take(1, done));
        assert!(s.take(2, Err(Kept::Read)));
        assert_eq!(s.totals, DeadLdsTotals { programs: 2, stripped: 1, dwords: 512, stores: 8 });
        assert!(s.take(1, Err(Kept::Escapes)));
        assert_eq!(s.totals, DeadLdsTotals { programs: 2, stripped: 0, dwords: 0, stores: 0 });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
