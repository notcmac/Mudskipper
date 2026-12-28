// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! The pixel helper-select fold on an AMD card, by program (`CMAC_AMD_HELPER_OWN`; 2026-12-28,
//! order 66 roadmap row 7, "uniform-1": T03-P2 = T04-P5 = T13-P3, counted once; the SM 6.7
//! route is not taken).
//!
//! In a pixel program the lowering gives every `v_readfirstlane` the form
//! `select(isHelperLane(), own, waveReadLaneFirst(own))` (`lower.rs` `helper_reads_own`): a
//! helper lane takes its own value, because host wave operations leave helper lanes out and a
//! waterfall loop would otherwise spin to the loop limit in them. amdxc cannot see through
//! `isHelperLane`, so the select is a per-lane value even where `own` is the same in every lane,
//! and what reads it (the light loop's record addresses in the TL family: 1cd9 38 per-lane
//! loads against 12, map-uniform F10 [measured]) stays per lane.
//!
//! This pass replaces each such select by `own` where `wave_uniform_set` proves `own` the same in
//! every live lane of the host wave, and only where the select's false arm is exactly
//! `waveReadLaneFirst(own)` (opcode 118, unguarded: the wave64 exchange and the guarded
//! first-lane forms are other shapes and are left as they are). A select whose `own` is a
//! constant goes the same way (T04-P5's "first-lane read of a constant"). The first-lane read and
//! the helper test it leaves unread are dropped by the clean-up after it (`DEAD`).
//!
//! **Exactness** (no bit the program writes changes):
//! - a helper lane got `own` before and gets `own` now: the same instruction, the same operands;
//! - a lane that is not a helper got `waveReadLaneFirst(own)`, the value of `own` in the first
//!   live lane of its host wave; `own` is the same in every such lane (the proof), so that value
//!   is its own `own`;
//! - the proof is the clean-up's own (`Module::wave_uniform_set`: operands, joins behind lane
//!   branches, values that leave a loop with a lane branch); what it calls uniform it calls so
//!   across the lanes a wave operation sees, which are the lanes this needs;
//! - only the select goes: the read the lowering puts in front of a heap index (`keep_rlf`, the
//!   amdxc guard of #151/#636) is another instruction and is never touched.
//!
//! What it does not prove: what amdxc makes of it (fewer per-lane loads, SGPR room 98-102 of
//! 106). That is RGA's and an AMD driver compile's to show program by program.
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`); the switch
//! names `all` or program hashes (16 hex digits, commas, semicolons or spaces). Off unless set;
//! any word it cannot read turns it off.
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`, no part bit of
//! its own); its hooks in `shader.rs`, `opt.rs`, `by_hash.rs` and `emit/mod.rs` lie in `tune`
//! new-work regions inside sibling regions. A program the switch takes keys its own rules digest
//! with this part's code ([`feed`]); every other program's key, and every key an NVIDIA card
//! makes, stays as it was.
//!
//! Black box: each program it looks at is told to the host's note ([`set_note`]) with its helper
//! selects found, folded and kept (again only when a later lowering changes those); `cmac-gpu`
//! logs it, records event 997 `amd_helper_own` and keeps the meta `shader.amd_helper_own` /
//! `shader.amd_helper_own.counts`.

use super::super::{Module, Op, V};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_HELPER_OWN";

/// The rules digest's tag for a program the switch takes ([`feed`]; "HLPOWN" 1).
const TAG: u64 = 0x484c_504f_574e_0001;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Nothing folded (unset, an off word, or a value it cannot read).
    Off,
    /// Every program.
    All,
    /// Only these programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the pass may run in the program `hash`.
    pub fn names(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::All => true,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset): `all`, or program hashes of 16 hex
/// digits (an optional `0x`) apart by commas, semicolons or spaces.
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else {
        return Switch::Off;
    };
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::Off;
    }
    if v.eq_ignore_ascii_case("all") {
        return Switch::All;
    }
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 => list.push(h),
            // (a short prefix or a word it cannot read: the whole value is off, never a guess)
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
        READ.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref())).clone()
    }
}

/// Whether the pass is armed in this process: an AMD host and the switch not off. (In tests the
/// switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the pass runs in the program `hash` ([`armed`], and the switch names it).
pub fn takes(hash: u64) -> bool {
    // (2026-12-28, to-do 11: a tuned scope's uniform-reads knob for this program, AMD only)
    if let Some(on) = crate::emit::tune::helper_own_here(hash) {
        return on;
    }
    armed() && switch().names(hash)
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag and the tuning part's
/// code, only where the pass runs in it; nothing (and the digest as it was) for every other.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

// ---- the pass ----

/// What the pass did in one program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelperOwnCounts {
    /// Helper selects found: `select(isHelperLane(), x, y)`.
    pub sites: u32,
    /// Folded to `x`: `y` is `waveReadLaneFirst(x)` and `x` is the same in every live lane.
    pub folded: u32,
    /// Kept: the shape, but `x` not proved the same in every lane.
    pub not_uniform: u32,
    /// Kept: another shape (a guarded or wave64 first-lane read in the false arm).
    pub other: u32,
}

/// Whether `v` is a call of `dx.op.<name>` with the opcode `code` as its first argument.
fn dx_call<'m>(m: &'m Module, v: V, name: &str, code: u64) -> Option<&'m [V]> {
    let V::Inst(i) = v else { return None };
    let Op::Call(f, args) = &m.insts[i as usize].op else {
        return None;
    };
    let full = m.funcs.get(*f as usize)?.name.as_str();
    let short = full.strip_prefix("dx.op.")?;
    (short.split('.').next() == Some(name) && args.first().and_then(|&k| m.int_k(k)) == Some((32, code)))
        .then_some(args.as_slice())
}

/// Folds the module's helper selects that the proof allows; what it found and did.
pub(super) fn fold(m: &mut Module) -> HelperOwnCounts {
    let mut counts = HelperOwnCounts::default();
    // the helper selects, in block order (none: the uniform proof is not run)
    let mut found: Vec<(u32, V, V)> = Vec::new();
    for blk in &m.blocks {
        for &i in &blk.body {
            if let Op::Select(c, t, f) = m.insts[i as usize].op
                && dx_call(m, c, "isHelperLane", 221).is_some()
            {
                found.push((i, t, f));
            }
        }
    }
    counts.sites = found.len() as u32;
    if found.is_empty() {
        return counts;
    }
    let uni = m.wave_uniform_set();
    let is_u = |v: V| match v {
        V::Const(_) | V::Global(_) | V::Func(_) => true,
        V::Inst(i) => uni[i as usize],
    };
    let mut repl: Vec<Option<V>> = vec![None; m.insts.len()];
    for &(sel, own, first) in &found {
        let rlf_of_own = dx_call(m, first, "waveReadLaneFirst", 118).is_some_and(|a| a.len() == 2 && a[1] == own);
        if !rlf_of_own {
            counts.other += 1;
        } else if !is_u(own) {
            counts.not_uniform += 1;
        } else {
            counts.folded += 1;
            repl[sel as usize] = Some(own);
        }
    }
    if counts.folded > 0 {
        for blk in &mut m.blocks {
            blk.body.retain(|&i| repl[i as usize].is_none());
        }
        m.rewrite_values(&repl);
        for v in &mut m.class_inputs {
            *v = super::resolve(&repl, *v);
        }
    }
    counts
}

/// The pass in `Shader::finish`, before the clean-up: only in a program the switch takes, on an
/// AMD host; told to the survey by the program's hash.
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    let hash = crate::emit::by_hash::current_hash();
    if !takes(hash) {
        return;
    }
    let counts = fold(m);
    survey(hash, counts);
}

// ---- the black box ----

/// The programs looked at since the start, and their helper selects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelperOwnTotals {
    /// Programs the pass looked at.
    pub programs: u64,
    /// Their helper selects found.
    pub sites: u64,
    /// Folded.
    pub folded: u64,
    /// Kept, not proved uniform.
    pub not_uniform: u64,
    /// Kept, another shape.
    pub other: u64,
}

/// One program the pass looked at, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperOwnNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub counts: HelperOwnCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: HelperOwnTotals,
}

static NOTE: OnceLock<fn(&HelperOwnNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&HelperOwnNote)) {
    let _ = NOTE.set(note);
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> HelperOwnTotals {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.totals).unwrap_or_default()
}

/// Each program looked at, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, HelperOwnCounts)> {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, HelperOwnCounts)> =
        guard.as_ref().map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, HelperOwnCounts>,
    totals: HelperOwnTotals,
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell. A program lowered again
    /// replaces what its last lowering counted; the same numbers again are no news. A hash of 0
    /// (outside a translation) is counted each time.
    fn take(&mut self, program: u64, c: HelperOwnCounts) -> bool {
        let before = if program == 0 { None } else { self.seen.insert(program, c) };
        let t = &mut self.totals;
        match before {
            Some(was) if was == c => return false,
            Some(was) => {
                t.sites -= u64::from(was.sites);
                t.folded -= u64::from(was.folded);
                t.not_uniform -= u64::from(was.not_uniform);
                t.other -= u64::from(was.other);
            }
            None => t.programs += 1,
        }
        t.sites += u64::from(c.sites);
        t.folded += u64::from(c.folded);
        t.not_uniform += u64::from(c.not_uniform);
        t.other += u64::from(c.other);
        true
    }
}

fn survey(program: u64, counts: HelperOwnCounts) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, counts) {
            return;
        }
        s.totals
    };
    if let Some(note) = NOTE.get() {
        note(&HelperOwnNote { program, counts, totals });
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Term, Ty};
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_says_all_or_whole_hashes() {
        for off in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("no"), Some("1"), Some("1cd9"), Some("1cd9000000000000,zz")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        assert_eq!(parse(Some(" ALL ")), Switch::All);
        let list = parse(Some("0x1cd9000000000001, 60aa000000000002;1cd9000000000001"));
        assert_eq!(list, Switch::Programs(vec![0x1cd9_0000_0000_0001, 0x60aa_0000_0000_0002]));
        assert!(list.names(0x1cd9_0000_0000_0001) && !list.names(0x1234));
        for s in [Switch::Off, Switch::All, Switch::Programs(vec![7])] {
            assert!(!armed_for(false, &s), "never on another maker's card: {s:?}");
            assert_eq!(armed_for(true, &s), s != Switch::Off);
        }
        assert!(!armed() && !takes(0), "off by default");
        with_switch(Switch::Programs(vec![7]), || assert!(takes(7) && !takes(8)));
        with_switch(Switch::All, || assert!(takes(7) && takes(0)));
    }

    /// A pixel-like `main`: an input nothing knows anything about, and the lowering's helper
    /// select over a value `own` ([`helper_select`]).
    struct Kit {
        m: Module,
        b: usize,
        i32t: Ty,
        store: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let ts = m.func_ty(void, vec![i32t, i32t]);
        m.ptr(ts);
        let store = m.function("dx.op.bufferStore.i32", ts, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit { m, b, i32t, store }
    }

    impl Kit {
        /// A per-lane value (a buffer read at a constant: not known alike in every lane).
        fn lane_value(&mut self, n: u32) -> V {
            let (b, i32t) = (self.b, self.i32t);
            let k = self.m.i32(n);
            self.m.emit_dx_op(b, "bufferLoad.i32", Attr::ReadOnly, i32t, 68, &[k])
        }

        /// `waveReadLaneFirst(x)`.
        fn first(&mut self, x: V) -> V {
            let (b, i32t) = (self.b, self.i32t);
            self.m.emit_dx_op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[x])
        }

        /// The lowering's `helper_reads_own(own, first)`.
        fn helper_select(&mut self, own: V, first: V) -> V {
            let b = self.b;
            let i1 = self.m.int(1);
            let h = self.m.emit_dx_op(b, "isHelperLane.i1", Attr::ReadOnly, i1, 221, &[]);
            self.m.select(b, h, own, first)
        }

        /// A value alike in every lane made from a first-lane read: `first(x) + 1`.
        fn alike(&mut self, x: V) -> V {
            let b = self.b;
            let f = self.first(x);
            let one = self.m.i32(1);
            self.m.bin(b, crate::emit::bitcode::Bin::Add, f, one)
        }

        fn keep(&mut self, v: V) {
            let (b, store) = (self.b, self.store);
            let k = self.m.i32(0);
            self.m.call(b, store, vec![k, v]);
        }

        /// What the stores read, in order.
        fn stored(&self) -> Vec<V> {
            self.m.blocks[self.b]
                .body
                .iter()
                .filter_map(|&i| match &self.m.insts[i as usize].op {
                    Op::Call(f, args) if self.m.funcs[*f as usize].name == "dx.op.bufferStore.i32" => args.get(1).copied(),
                    _ => None,
                })
                .collect()
        }
    }

    /// A select over a value alike in every lane is folded to it; one over a per-lane value, and
    /// one whose false arm is not the read of its own value, are kept.
    #[test]
    fn only_a_uniform_own_with_its_own_first_lane_read_is_folded() {
        let mut k = kit();
        let x = k.lane_value(1);
        let own_u = k.alike(x);
        let f_u = k.first(own_u);
        let s_u = k.helper_select(own_u, f_u);
        k.keep(s_u);
        let own_l = k.lane_value(2);
        let f_l = k.first(own_l);
        let s_l = k.helper_select(own_l, f_l);
        k.keep(s_l);
        let other = k.lane_value(3);
        let f_o = k.first(other);
        let s_o = k.helper_select(own_u, f_o);
        k.keep(s_o);
        let seven = k.m.i32(7);
        let f_k = k.first(seven);
        let s_k = k.helper_select(seven, f_k);
        k.keep(s_k);
        let b = k.b;
        k.m.terminate(b, Term::Ret);
        let c = fold(&mut k.m);
        assert_eq!(c, HelperOwnCounts { sites: 4, folded: 2, not_uniform: 1, other: 1 });
        assert_eq!(k.stored(), vec![own_u, s_l, s_o, seven]);
        let V::Inst(su) = s_u else { unreachable!() };
        assert!(!k.m.blocks[b].body.contains(&su), "the folded select is out of its block");
    }

    /// A chain: a select over a folded select's value is folded too, to the first value.
    #[test]
    fn a_select_over_a_folded_one_reads_the_first_value() {
        let mut k = kit();
        let x = k.lane_value(1);
        let own = k.alike(x);
        let f1 = k.first(own);
        let s1 = k.helper_select(own, f1);
        let f2 = k.first(s1);
        let s2 = k.helper_select(s1, f2);
        k.keep(s2);
        let b = k.b;
        k.m.terminate(b, Term::Ret);
        let c = fold(&mut k.m);
        assert_eq!((c.sites, c.folded), (2, 2));
        assert_eq!(k.stored(), vec![own]);
    }

    /// After the fold the AMD clean-up word (`0x7f`) drops the first-lane read and the helper
    /// test nothing reads any more; without a helper select nothing changes at all.
    #[test]
    fn the_clean_up_drops_what_the_fold_left_unread() {
        let mut k = kit();
        let x = k.lane_value(1);
        let own = k.alike(x);
        let f = k.first(own);
        let s = k.helper_select(own, f);
        k.keep(s);
        let b = k.b;
        k.m.terminate(b, Term::Ret);
        let before = k.m.blocks[b].body.len();
        fold(&mut k.m);
        k.m.optimise(crate::emit::AMD_SHADER_OPT & crate::emit::bitcode::opt::MODULE);
        let names: Vec<&str> = k.m.blocks[b]
            .body
            .iter()
            .filter_map(|&i| match &k.m.insts[i as usize].op {
                Op::Call(f, _) => Some(k.m.funcs[*f as usize].name.as_str()),
                _ => None,
            })
            .collect();
        assert!(!names.iter().any(|n| n.starts_with("dx.op.isHelperLane")), "{names:?}");
        assert_eq!(names.iter().filter(|n| n.starts_with("dx.op.waveReadLaneFirst")).count(), 1, "only alike's own read: {names:?}");
        assert!(k.m.blocks[b].body.len() < before);

        let mut none = kit();
        let v = none.lane_value(1);
        none.keep(v);
        let b = none.b;
        none.m.terminate(b, Term::Ret);
        let len = none.m.blocks[b].body.len();
        assert_eq!(fold(&mut none.m), HelperOwnCounts::default());
        assert_eq!(none.m.blocks[b].body.len(), len);
    }

    /// The pass in a translation runs only where the switch takes the program (off: nothing).
    #[test]
    fn run_scoped_does_nothing_with_the_switch_off() {
        let mut k = kit();
        let x = k.lane_value(1);
        let own = k.alike(x);
        let f = k.first(own);
        let s = k.helper_select(own, f);
        k.keep(s);
        let b = k.b;
        k.m.terminate(b, Term::Ret);
        run_scoped(&mut k.m);
        assert_eq!(k.stored(), vec![s], "off by default");
        with_switch(Switch::All, || run_scoped(&mut k.m));
        assert_eq!(k.stored(), vec![own]);
    }

    /// The survey counts a program once and replaces its numbers when it is lowered again.
    #[test]
    fn the_survey_replaces_a_program_lowered_again() {
        let mut s = Survey::default();
        let a = HelperOwnCounts { sites: 4, folded: 2, not_uniform: 1, other: 1 };
        assert!(s.take(9, a));
        assert!(!s.take(9, a));
        assert!(s.take(9, HelperOwnCounts { sites: 4, folded: 3, not_uniform: 0, other: 1 }));
        assert_eq!(s.totals, HelperOwnTotals { programs: 1, sites: 4, folded: 3, not_uniform: 0, other: 1 });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
