//! Translator phase 3 follow-up (2026-12-28, `research/translator/phase3/reopt.md`): empty
//! forwarding blocks removed as LLVM's `simplifycfg` removes them (`CMAC_AMD_XR3_FORWARDERS`).
//! Off by default but on an AMD RDNA 3 card (the phase 3 default list, 2026-12-28,
//! `amd_speed::AMD_DEFAULT_VALUES_RDNA3`); an AMD host only.
//!
//! A forwarder is a block that holds nothing but an unconditional branch (no phi, no
//! instruction). The translator's own `simplify_cfg` (`bitcode::opt`) keeps two kinds on
//! purpose [read in code]: a conditional branch's arm into a target with more than one way in
//! (it keeps critical-edge splitters, i.e. dedicated loop exits and preheaders, for its own
//! later passes; phase 3's `can_single_thread`), and one in front of a target with phis unless
//! its one predecessor ends in a conditional branch that does not leave a loop (phase 4). LLVM
//! 3.7's `TryToSimplifyUncondBranchFromEmptyBlock` (what dxc's `-simplifycfg` runs) removes
//! both: every predecessor branches straight to the target, and the target's phis take the
//! forwarder's value from each of them. It refuses only where a predecessor already branches to
//! the target with a different value in one of its phis (the value would depend on the edge,
//! which a phi cannot tell apart). RGA gfx1100 shows the driver allocates fewer registers
//! without them [measured, reopt.md: `-simplifycfg` alone 144 -> 108 VGPRs on 982f, 144 -> 96
//! on 8cb2].
//!
//! Exact by construction: no instruction is made, moved or changed; only branch targets and the
//! phis' incoming blocks. A forwarder holds no wave operation or barrier, and the blocks that do
//! keep the same paths through them (each path loses only the empty block), so what reaches each
//! value and each wave operation is as before. DXIL has no structured merge marks (the driver
//! builds its own structure from the plain graph, as it does for dxc's own output, which has run
//! the same fold). A predecessor whose two arms then reach the same target becomes one
//! unconditional branch (as LLVM folds it), its duplicate phi entries kept as one.
//!
//! Runs last in `Shader`'s finishing, after every clean-up and after `single_latches` (so no
//! later pass reads the changed graph), in a program the switch takes on an AMD host only. A
//! loop's one latch block, when empty, goes too, and the loop then has several back edges, as
//! LLVM's output has: that is the form that gave the driver its registers back on 982f (the latch
//! forwarder is the one that matters there [measured, RGA gfx1100, 2026-12-28]). The AMD
//! driver on Windows takes it; dxil-spirv (vkd3d-proton, Linux) wants one latch, so the switch is
//! not for that route.
//!
//! Keys: a program this takes has the tag and this file's code in its own rules digest
//! ([`feed`], from `by_hash::rules_digest_with_scoped`); no other program's key, and no key on
//! another card or with the switch off, moves. A child of `bitcode::opt` for `Module`'s own
//! fields, as `tt_fma_fuse` is.

use super::super::{Module, Op, Term, successors};
use crate::emit::shader::Shader;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch: `1` (or any on word) every program, else a list of program hashes (16 hex digits,
/// separated by commas or spaces); unset, an off word or anything it cannot read: off.
pub const SWITCH: &str = "CMAC_AMD_XR3_FORWARDERS";

/// The rules digest's tag of a program this takes ("XFWD" 1).
const TAG: u64 = 0x5846_5744_0000_0001;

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

/// The programs the shared key test names (any two hashes: the switch takes any program).
#[cfg(test)]
pub(crate) const KEY_TEST_PROGRAMS: [u64; 2] = [0x3a08_7a87_f2a2_ad3c, 0xda22_b2ad_fd4f_76d3];

/// The switch as this process has it (the environment read once; never read off an AMD host).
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

/// [`takes_for`] in this process (the switch is not read at all on another maker's card).
pub fn takes(hash: u64) -> bool {
    crate::emit::amd_speed::host_amd() && sel().takes(hash)
}

/// Whether the switch is armed in this process: an AMD host and on.
pub fn armed() -> bool {
    crate::emit::amd_speed::host_amd() && sel() != Sel::Off
}

/// The hook last in `Shader`'s finishing (after the clean-up and every later pass): in a program
/// this takes, every empty forwarder LLVM's `simplifycfg` would remove is removed, counted and
/// told. Nothing in any other program, with the switch off or on another card.
pub(in crate::emit) fn run_scoped(s: &mut Shader) {
    let program = crate::emit::by_hash::current_hash();
    if !takes(program) {
        return;
    }
    let removed = s.m.fold_forwarders();
    let left = s.m.forwarders();
    survey(program, removed, left);
}

impl Module {
    /// The reached blocks (not the entry) that hold nothing but an unconditional branch to another
    /// block.
    pub(in crate::emit) fn forwarders(&self) -> u32 {
        let reached = self.reached();
        (1..self.blocks.len()).filter(|&e| reached[e] && self.forwarder(e).is_some()).count() as u32
    }

    /// `e`'s target where `e` is an empty forwarder: not the entry, no phi, no instruction, an
    /// unconditional branch to a block other than itself and the entry.
    fn forwarder(&self, e: usize) -> Option<usize> {
        let b = &self.blocks[e];
        match b.term {
            Some(Term::Br(t)) if e != 0 && t != 0 && t != e && b.phis.is_empty() && b.body.is_empty() => Some(t),
            _ => None,
        }
    }

    /// Every empty forwarder removed where LLVM 3.7's `TryToSimplifyUncondBranchFromEmptyBlock`
    /// removes it: each predecessor branches straight to the target, whose phis take the
    /// forwarder's value from it; refused where a predecessor already branches to the target with
    /// another value in one of its phis. A predecessor whose arms then both reach the target
    /// becomes an unconditional branch. How many were removed.
    pub(in crate::emit) fn fold_forwarders(&mut self) -> u32 {
        let n = self.blocks.len();
        if n <= 1 {
            return 0;
        }
        let mut removed = 0u32;
        // One removal at a time, the predecessors made again after each (a removal changes them).
        let mut refused = vec![false; n];
        loop {
            let reached = self.reached();
            // Predecessors with one entry per edge.
            let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
            for b in 0..n {
                if reached[b] {
                    for &s in successors(self.blocks[b].term).iter() {
                        preds[s].push(b);
                    }
                }
            }
            let next = (1..n).find_map(|e| {
                if !reached[e] || refused[e] || preds[e].is_empty() {
                    return None;
                }
                let t = self.forwarder(e)?;
                Some((e, t))
            });
            let Some((e, t)) = next else {
                break;
            };
            if !self.fold_forwarder(e, t, &preds[e]) {
                refused[e] = true;
                continue;
            }
            removed += 1;
        }
        removed
    }

    /// One forwarder `e` (to `t`, entered by the edges `from`) removed, or `false` and nothing
    /// changed where a predecessor already enters `t` with another value in one of its phis.
    fn fold_forwarder(&mut self, e: usize, t: usize, from: &[usize]) -> bool {
        let mut distinct: Vec<usize> = from.to_vec();
        distinct.sort_unstable();
        distinct.dedup();
        // Each phi of `t`: the value it takes from `e`; a predecessor that already enters `t`
        // must give the same (LLVM's `CanPropagatePredecessorsForPHIs`).
        let mut values = Vec::with_capacity(self.blocks[t].phis.len());
        for &phi in &self.blocks[t].phis {
            let Op::Phi(incoming) = &self.insts[phi as usize].op else {
                return false;
            };
            let Some(&(v, _)) = incoming.iter().find(|&&(_, b)| b == e) else {
                return false;
            };
            if incoming.iter().any(|&(w, b)| distinct.contains(&b) && w != v) {
                return false;
            }
            values.push(v);
        }
        for &p in &distinct {
            let edges = from.iter().filter(|&&q| q == p).count();
            self.blocks[p].term = match self.blocks[p].term {
                Some(Term::Br(_)) => Some(Term::Br(t)),
                Some(Term::CondBr(c, a, b)) => {
                    Some(Term::CondBr(c, if a == e { t } else { a }, if b == e { t } else { b }))
                }
                other => other,
            };
            for (k, &phi) in self.blocks[t].phis.iter().enumerate() {
                if let Op::Phi(incoming) = &mut self.insts[phi as usize].op {
                    incoming.extend(std::iter::repeat_n((values[k], p), edges));
                }
            }
        }
        for &phi in &self.blocks[t].phis {
            if let Op::Phi(incoming) = &mut self.insts[phi as usize].op {
                incoming.retain(|&(_, b)| b != e);
            }
        }
        self.blocks[e].term = None;
        // Both arms of a predecessor now reach `t`: one unconditional branch, one entry each.
        for &p in &distinct {
            if let Some(Term::CondBr(_, a, b)) = self.blocks[p].term
                && a == t
                && b == t
            {
                self.blocks[p].term = Some(Term::Br(t));
                for &phi in &self.blocks[t].phis {
                    if let Op::Phi(incoming) = &mut self.insts[phi as usize].op {
                        let mut kept = false;
                        incoming.retain(|&(_, b)| {
                            if b != p {
                                return true;
                            }
                            !std::mem::replace(&mut kept, true)
                        });
                    }
                }
            }
        }
        true
    }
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
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_forwarders.rs")).as_bytes()).as_bytes());
    if !ARMED.swap(true, Relaxed) {
        tell(&FwdNote { program: hash, kind: FwdKind::Armed, removed: 0, left: 0, counts: counts() });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// What a [`FwdNote`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwdKind {
    /// A program was keyed with the switch on (once a process).
    Armed,
    /// A program's finished module had its forwarders removed (again whenever a later
    /// translation of it changes its count).
    Removed,
}

impl FwdKind {
    /// Its number in event 727's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            FwdKind::Armed => 0,
            FwdKind::Removed => 1,
        }
    }
}

/// The programs taken since the start (each by its latest translation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FwdCounts {
    pub armed: bool,
    pub programs: u64,
    /// Forwarders removed.
    pub removed: u64,
    /// Forwarders left (refused: a conflicting phi value).
    pub left: u64,
    /// Translations taken (retries included).
    pub runs: u64,
}

/// One thing the form did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwdNote {
    pub program: u64,
    pub kind: FwdKind,
    /// The translation's forwarders removed (0 for [`FwdKind::Armed`]).
    pub removed: u32,
    /// The translation's forwarders left.
    pub left: u32,
    pub counts: FwdCounts,
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, (u32, u32)>,
    runs: u64,
}

impl Survey {
    fn counts(&self) -> FwdCounts {
        FwdCounts {
            armed: ARMED.load(Relaxed),
            programs: self.seen.len() as u64,
            removed: self.seen.values().map(|&(r, _)| u64::from(r)).sum(),
            left: self.seen.values().map(|&(_, l)| u64::from(l)).sum(),
            runs: self.runs,
        }
    }
}

static ARMED: AtomicBool = AtomicBool::new(false);
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);
static NOTE: OnceLock<fn(&FwdNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&FwdNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> FwdCounts {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(s) => s.counts(),
        None => FwdCounts { armed: ARMED.load(Relaxed), ..FwdCounts::default() },
    }
}

fn survey(program: u64, removed: u32, left: u32) {
    let (changed, counts) = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        s.runs += 1;
        let changed = s.seen.insert(program, (removed, left)) != Some((removed, left));
        (changed, s.counts())
    };
    if changed {
        tell(&FwdNote { program, kind: FwdKind::Removed, removed, left, counts });
    }
}

fn tell(n: &FwdNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::amd_speed::test_host;
    use crate::emit::bitcode::{Attr, Cast, V, pred};

    const P: u64 = 0x3a08_7a87_f2a2_ad3c;

    #[test]
    fn the_switch_reads_all_a_list_or_off() {
        assert_eq!(parse(None), Sel::Off);
        for off in ["", " ", "0", "off", "OFF", "false", "no"] {
            assert_eq!(parse(Some(off)), Sel::Off, "{off:?}");
        }
        for all in ["1", "on", "true", "yes", "all"] {
            assert_eq!(parse(Some(all)), Sel::All, "{all}");
        }
        assert_eq!(parse(Some("da22b2adfd4f76d3, 3a087a87f2a2ad3c 3a087a87f2a2ad3c")), Sel::Programs(vec![P, 0xda22_b2ad_fd4f_76d3]));
        assert_eq!(parse(Some("3a087a87f2a2ad3c, zz")), Sel::Off, "one word it cannot read");
        assert_eq!(parse(Some("3a087a87f2a2ad3caa")), Sel::Off, "too long");
        assert_eq!(parse(Some("3a087a87f2a2")), Sel::Off, "a short hash");
        assert!(!Sel::All.takes(0), "outside a translation");
    }

    #[test]
    fn it_takes_programs_only_on_an_amd_host() {
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            assert!(takes_for(&sel, true, P));
            assert!(!takes_for(&sel, false, P), "another card (NVIDIA)");
        }
        assert!(!takes_for(&Sel::Off, true, P), "unset");
        assert!(!takes_for(&Sel::Programs(vec![P]), true, P ^ 1), "another program");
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
            test_host(amd, || {
                test_sel(sel.clone(), || assert_eq!(digest(P), (false, empty), "off: amd {amd}, {sel:?}"));
            });
        }
        test_host(true, || {
            test_sel(Sel::Programs(vec![P]), || {
                let (fed, d) = digest(P);
                assert!(fed && d != empty, "on: keyed");
                assert_eq!(digest(P), (true, d), "the same twice");
                assert_eq!(digest(P ^ 1), (false, empty), "another program");
            });
        });
    }

    // ---- the pass ----

    fn phi_of(m: &Module, v: V) -> Vec<(V, usize)> {
        let V::Inst(i) = v else { panic!("not a phi") };
        match &m.insts[i as usize].op {
            Op::Phi(inc) => {
                let mut inc = inc.clone();
                inc.sort_by_key(|&(_, b)| b);
                inc
            }
            _ => panic!("not a phi"),
        }
    }

    /// A compute program: `entry` reads two values and branches on them; the kinds of forwarder
    /// the translator's own clean-up keeps, each with the target's phi (or none):
    /// - `e1`: a conditional arm into a target `t1` with two ways in (no phi): a critical-edge
    ///   splitter.
    /// - `e2`: entered by two blocks (`a` and `b`, both conditional) into `t2` with a phi that
    ///   neither enters directly.
    /// - `e3`: entered by `c`, which also enters its target `t3` directly with another value in
    ///   `t3`'s phi: LLVM refuses it, so must this.
    struct Kit {
        s: Shader,
        e: [usize; 3],
        t: [usize; 3],
        phis: [V; 2],
        blocks: [usize; 4],
    }

    fn kit() -> Kit {
        let mut s = Shader::new(false);
        s.threads = Some([1, 1, 1]);
        s.user_data = 1;
        let ud = s.user_data_handle();
        let (entry, si32, sf32) = (s.entry, s.t.i32, s.t.f32);
        let cbuf_ret = s.m.named_struct("dx.types.CBufRet.f32", vec![sf32; 4]);
        let (k0, k1, k2, k4) = (s.m.i32(0), s.m.i32(1), s.m.i32(2), s.m.i32(4));
        let cb = s.op(entry, "cbufferLoadLegacy.f32", Attr::ReadOnly, cbuf_ret, 59, &[ud, k0]);
        let x = s.m.extract(entry, cb, 0);
        let xi = s.m.cast(entry, Cast::Bitcast, x, si32);
        let y = s.m.extract(entry, cb, 1);
        let yi = s.m.cast(entry, Cast::Bitcast, y, si32);
        let c0 = s.m.cmp(entry, pred::IULT, xi, yi);
        let c1 = s.m.cmp(entry, pred::EQ, xi, k1);
        let c2 = s.m.cmp(entry, pred::EQ, yi, k2);
        let blocks: Vec<usize> = (0..10).map(|_| s.m.new_block()).collect();
        let [a, b, c, e1, e2, e3, t1, t2, t3, x1] = blocks[..] else { unreachable!() };
        let store = |s: &mut Shader, at: usize, v: V| {
            let uav = s.heap_handle(at, k0, false, false, (11 | 0x1000, 0));
            let (undef, undef_f, mask) = (s.m.undef(si32), s.m.undef(sf32), s.m.i8(1));
            let vf = s.m.cast(at, Cast::Bitcast, v, sf32);
            let void = s.t.void;
            s.op(at, "rawBufferStore.f32", Attr::NoUnwind, void, 140, &[uav, k0, undef, vf, undef_f, undef_f, undef_f, mask, k4]);
        };
        // entry -> a | x1; x1 stores and goes to t1; a -> e1 | b; e1 -> t1 (t1 has two ways in).
        s.m.terminate(entry, Term::CondBr(c0, a, x1));
        store(&mut s, x1, xi);
        s.m.terminate(x1, Term::Br(t1));
        s.m.terminate(a, Term::CondBr(c1, e1, b));
        s.m.terminate(e1, Term::Br(t1));
        // t1 stores, then -> b | e2; b -> e2 | c; e2 -> t2 (phi: xi from e2, yi from c).
        store(&mut s, t1, yi);
        s.m.terminate(t1, Term::CondBr(c2, b, e2));
        s.m.terminate(b, Term::CondBr(c1, e2, c));
        s.m.terminate(e2, Term::Br(t2));
        // c -> e3 | t3, t3's phi: k1 from e3, k2 from c (LLVM keeps e3).
        s.m.terminate(c, Term::CondBr(c2, e3, t3));
        s.m.terminate(e3, Term::Br(t3));
        let p3 = s.m.phi(t3, si32);
        s.m.set_phi(p3, vec![(k1, e3), (k2, c)]);
        store(&mut s, t3, p3);
        s.m.terminate(t3, Term::Br(t2));
        let p2 = s.m.phi(t2, si32);
        s.m.set_phi(p2, vec![(xi, e2), (p3, t3)]);
        store(&mut s, t2, p2);
        s.m.terminate(t2, Term::Ret);
        Kit { s, e: [e1, e2, e3], t: [t1, t2, t3], phis: [p2, p3], blocks: [a, b, c, x1] }
    }

    #[test]
    fn llvm_s_forwarders_go_and_the_conflicting_one_stays() {
        let mut k = kit();
        let [e1, e2, e3] = k.e;
        let [t1, t2, t3] = k.t;
        let [a, b, c, _] = k.blocks;
        let m = &mut k.s.m;
        assert_eq!(m.forwarders(), 3);
        assert_eq!(m.fold_forwarders(), 2);
        assert_eq!(m.forwarders(), 1, "e3 stays");
        let reached = m.reached();
        assert!(!reached[e1] && !reached[e2] && reached[e3]);
        assert!(matches!(m.blocks[a].term, Some(Term::CondBr(_, x, y)) if x == t1 && y == b));
        assert!(matches!(m.blocks[b].term, Some(Term::CondBr(_, x, y)) if x == t2 && y == c));
        assert!(matches!(m.blocks[t1].term, Some(Term::CondBr(_, x, y)) if x == b && y == t2));
        assert!(matches!(m.blocks[c].term, Some(Term::CondBr(_, x, y)) if x == e3 && y == t3));
        let xi = phi_of(m, k.phis[0]).iter().find(|&&(_, f)| f == b).unwrap().0;
        assert_eq!(phi_of(m, k.phis[0]), {
            let mut v = vec![(xi, b), (xi, t1), (k.phis[1], t3)];
            v.sort_by_key(|&(_, f)| f);
            v
        });
        assert_eq!(phi_of(m, k.phis[1]).len(), 2, "t3's phi as it was");
        assert_eq!(m.fold_forwarders(), 0, "nothing left");
        m.single_latches();
        m.write();
    }

    #[test]
    fn a_predecessor_whose_arms_both_reach_the_target_becomes_one_branch() {
        let mut k = kit();
        let [_, e2, _] = k.e;
        let [t1, t2, _] = k.t;
        // t1 -> e2 | e2 (both arms through the forwarder) and b -> e2 too.
        let m = &mut k.s.m;
        let Some(Term::CondBr(c, _, _)) = m.blocks[t1].term else { unreachable!() };
        m.blocks[t1].term = Some(Term::CondBr(c, e2, e2));
        m.fold_forwarders();
        assert!(matches!(m.blocks[t1].term, Some(Term::Br(x)) if x == t2));
        let inc = phi_of(m, k.phis[0]);
        assert_eq!(inc.iter().filter(|&&(_, f)| f == t1).count(), 1, "one entry for one edge");
        m.write();
    }

    /// The whole finishing with the switch on, on an AMD host, for the program: the module passes
    /// dxil.dll's validator (where the Windows SDK has one) and has fewer forwarders than off.
    /// Off, another card or another program: the container byte for byte as before.
    #[test]
    fn the_finished_program_validates_and_the_off_path_is_byte_for_byte() {
        let finish = |amd: bool, sel: Sel, hash: u64| {
            let s = kit().s;
            test_host(amd, || {
                test_sel(sel, || {
                    let _h = crate::emit::by_hash::enter_hash(hash);
                    s.finish()
                })
            })
        };
        let base_other = finish(false, Sel::Off, P);
        let base = finish(true, Sel::Off, P);
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            assert_eq!(finish(false, sel.clone(), P), base_other, "another card (NVIDIA): {sel:?}");
        }
        assert_eq!(finish(true, Sel::Programs(vec![P]), P ^ 1), base, "another program");
        for sel in [Sel::All, Sel::Programs(vec![P])] {
            let mut on = finish(true, sel.clone(), P);
            assert_ne!(on, base, "{sel:?}: a forwarder removed");
            #[cfg(windows)]
            if let Some(path) = crate::emit::validator::Validator::default_path() {
                let mut v = crate::emit::validator::Validator::load(Some(&path)).expect("dxil.dll loads");
                v.validate(&mut on).unwrap();
                let mut off = base.clone();
                v.validate(&mut off).unwrap();
            }
        }
    }
}
