//! Waste hunt #11 (2026-12-29, `research/wastehunt/list.md`): forwarding blocks that hold phis
//! removed as LLVM's `simplifycfg` removes them (`CMAC_AMD_XR3_60AA`). Since 2026-12-29 (waste hunt
//! defaults on for amd) 60aa by default on an AMD RDNA 3 card (`amd_speed::AMD_DEFAULT_VALUES_RDNA3`;
//! a value set wins whole, an off word turns it off); an AMD host only; a list of program hashes
//! (or `1` / `all`).
//!
//! `CMAC_AMD_XR3_FORWARDERS` (`tt_forwarders`) removes the forwarders that hold nothing but an
//! unconditional branch. LLVM 3.7's `TryToSimplifyUncondBranchFromEmptyBlock` (what dxc's
//! `-simplifycfg` runs) also removes a block that holds phis and the branch, and nothing else:
//! each of its predecessors then branches straight to the target, and each of the target's phis
//! takes, from each such predecessor, the value the removed block's phi took from it (or the
//! value it took from the block itself, when that was not one of the block's phis). The block's
//! phis go with it. The translator's one-latch form (`single_latches`) makes exactly such blocks:
//! a loop's one latch gathers the back edges and holds a phi per value the loop carries; in the
//! tiled-lighting pixel program 60aa there are 12 of them with 79 phis [measured, 2026-12-29].
//!
//! Refused, as LLVM refuses (nothing changed): where a predecessor already enters the target
//! with another value in one of its phis than the one the removed block would give it
//! (`CanPropagatePredecessorsForPHIs`); and where one of the block's phis is read anywhere but by
//! a phi of the target along the block's own edge (LLVM 3.7 refuses that whenever the target has
//! more than one way in; this refuses it always, which only keeps a block LLVM might take).
//!
//! Exact by construction: no instruction is made, moved or changed; only branch targets and the
//! phis' (value, block) entries. Every path keeps the same blocks less the removed one, which
//! holds no operation, and every phi of the target takes, along each path, the value it took
//! along that path before (the removed phi's value from the same predecessor). Float and `dx.op`
//! census: equal by construction (the IDxcOptimizer harness's `-simplifycfg` alone on 60aa: every
//! float op, compare predicate, conversion and `dx.op` by opcode equal, all three forms
//! [measured]). RGA gfx1100 (60aa, stub VS): `-simplifycfg` alone 242/252 -> 189/192 VGPRs
//! (3 -> 4 waves a SIMD) in the plain, quad and first-lane (`0xc00000`) forms [measured].
//!
//! A loop whose latch goes has several back edges, as LLVM's output (and `CMAC_AMD_XR3_FORWARDERS`'
//! output) has: the AMD driver on Windows takes it; dxil-spirv (vkd3d-proton, Linux) wants one
//! latch, so the switch is not for that route.
//!
//! Runs last in `Shader`'s finishing, after `tt_forwarders` (whatever that switch left: the
//! empty forwarders are this one's too), in a program the switch takes on an AMD host only.
//! Keys: a program this takes has the tag and this file's code in its own rules digest
//! ([`feed`]); no other program's key, and no key on another card or with the switch off, moves.

use super::super::{Module, Op, Term, V, for_each_operand, successors};
use super::tt_forwarders::{Sel, parse as parse_sel};
use crate::emit::shader::Shader;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch: a list of program hashes (16 hex digits, separated by commas or spaces), or `1`
/// (any on word) for every program; unset, an off word or anything it cannot read: off.
pub const SWITCH: &str = "CMAC_AMD_XR3_60AA";

/// The rules digest's tag of a program this takes ("X60A" 1).
const TAG: u64 = 0x5836_3041_0000_0001;

/// The switch's value read (pure), as `CMAC_AMD_XR3_FORWARDERS` reads its own.
pub fn parse(value: Option<&str>) -> Sel {
    parse_sel(value)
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

/// For tests: the switch asked for [`KEY_TEST_PROGRAMS`] (`asked`) or off, on this thread.
#[cfg(test)]
pub(crate) fn test_asked<R>(asked: bool, f: impl FnOnce() -> R) -> R {
    test_sel(if asked { Sel::Programs(KEY_TEST_PROGRAMS.to_vec()) } else { Sel::Off }, f)
}

/// The programs the shared key test names (any two hashes: the switch takes any program).
#[cfg(test)]
pub(crate) const KEY_TEST_PROGRAMS: [u64; 2] = [0x60aa_3af5_24b8_e3d4, 0xda22_b2ad_fd4f_76d3];

/// The switch as this process has it (the environment read once; never read off an AMD host).
pub fn sel() -> Sel {
    #[cfg(test)]
    {
        TEST_SEL.with_borrow(|s| s.clone().unwrap_or(Sel::Off))
    }
    #[cfg(not(test))]
    {
        // (2026-12-29: the AMD RDNA 3 default value 60aa, `amd_speed::default_value`; one parse
        // per answer, as the phase 3 switches read theirs)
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

/// The hook last in `Shader`'s finishing (after `tt_forwarders`): in a program this takes, every
/// forwarder (empty or holding only phis) LLVM's `simplifycfg` would remove is removed, counted
/// and told. Nothing in any other program, with the switch off or on another card.
pub(in crate::emit) fn run_scoped(s: &mut Shader) {
    let program = crate::emit::by_hash::current_hash();
    if !takes(program) {
        return;
    }
    let (removed, phis) = s.m.fold_phi_forwarders();
    let left = s.m.phi_forwarders();
    survey(program, removed, phis, left);
}

impl Module {
    /// The reached blocks (not the entry) that hold nothing but phis and an unconditional branch
    /// to another block (phis or none).
    pub(in crate::emit) fn phi_forwarders(&self) -> u32 {
        let reached = self.reached();
        (1..self.blocks.len()).filter(|&e| reached[e] && self.phi_forwarder(e).is_some()).count() as u32
    }

    /// `e`'s target where `e` holds nothing but phis (or none) and an unconditional branch to a
    /// block other than itself and the entry; `e` is not the entry.
    fn phi_forwarder(&self, e: usize) -> Option<usize> {
        let b = &self.blocks[e];
        match b.term {
            Some(Term::Br(t)) if e != 0 && t != 0 && t != e && b.body.is_empty() => Some(t),
            _ => None,
        }
    }

    /// Every forwarder (empty or holding only phis) removed where LLVM 3.7's
    /// `TryToSimplifyUncondBranchFromEmptyBlock` removes it, one at a time, the predecessors made
    /// again after each. How many were removed, and how many of their phis went with them.
    pub(in crate::emit) fn fold_phi_forwarders(&mut self) -> (u32, u32) {
        let n = self.blocks.len();
        if n <= 1 {
            return (0, 0);
        }
        let (mut removed, mut phis) = (0u32, 0u32);
        let mut refused = vec![false; n];
        loop {
            let reached = self.reached();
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
                Some((e, self.phi_forwarder(e)?))
            });
            let Some((e, t)) = next else {
                break;
            };
            let held = self.blocks[e].phis.len() as u32;
            if !self.fold_phi_forwarder(e, t, &preds[e], &reached) {
                refused[e] = true;
                continue;
            }
            removed += 1;
            phis += held;
        }
        (removed, phis)
    }

    /// Whether every read of `e`'s phis is by a phi of `t` along `e`'s own edge (in the reached
    /// blocks: phis, bodies and branch conditions).
    fn phis_read_only_by_target(&self, e: usize, t: usize, reached: &[bool]) -> bool {
        let own: Vec<u32> = self.blocks[e].phis.clone();
        if own.is_empty() {
            return true;
        }
        let is_own = |v: V| matches!(v, V::Inst(i) if own.contains(&i));
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.phis {
                if let Op::Phi(inc) = &self.insts[i as usize].op
                    && inc.iter().any(|&(v, from)| is_own(v) && !(b == t && from == e))
                {
                    return false;
                }
            }
            for &i in &blk.body {
                let mut read = false;
                for_each_operand(&self.insts[i as usize].op, |v| read |= is_own(v));
                if read {
                    return false;
                }
            }
            if let Some(Term::CondBr(c, _, _)) = blk.term
                && is_own(c)
            {
                return false;
            }
        }
        true
    }

    /// One forwarder `e` (to `t`, entered by the edges `from`) removed, or `false` and nothing
    /// changed (a conflicting phi value, or one of `e`'s phis read elsewhere).
    fn fold_phi_forwarder(&mut self, e: usize, t: usize, from: &[usize], reached: &[bool]) -> bool {
        if !self.phis_read_only_by_target(e, t, reached) {
            return false;
        }
        let mut distinct: Vec<usize> = from.to_vec();
        distinct.sort_unstable();
        distinct.dedup();
        // The value `e`'s phi `v` (or any other value `v`) gives along the edge from `p`.
        let own = self.blocks[e].phis.clone();
        let along = |m: &Module, v: V, p: usize| -> Option<V> {
            match v {
                V::Inst(i) if own.contains(&i) => match &m.insts[i as usize].op {
                    Op::Phi(inc) => inc.iter().find(|&&(_, b)| b == p).map(|&(w, _)| w),
                    _ => None,
                },
                other => Some(other),
            }
        };
        // Each phi of `t`: what it takes from `e`, per predecessor of `e`; a predecessor that
        // already enters `t` must give the same (LLVM's `CanPropagatePredecessorsForPHIs`).
        let mut values: Vec<Vec<V>> = Vec::with_capacity(self.blocks[t].phis.len());
        for &phi in &self.blocks[t].phis {
            let Op::Phi(incoming) = &self.insts[phi as usize].op else {
                return false;
            };
            let Some(&(v, _)) = incoming.iter().find(|&&(_, b)| b == e) else {
                return false;
            };
            let mut per = Vec::with_capacity(distinct.len());
            for &p in &distinct {
                let Some(w) = along(self, v, p) else {
                    return false;
                };
                if incoming.iter().any(|&(x, b)| b == p && x != w) {
                    return false;
                }
                per.push(w);
            }
            values.push(per);
        }
        for (j, &p) in distinct.iter().enumerate() {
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
                    incoming.extend(std::iter::repeat_n((values[k][j], p), edges));
                }
            }
        }
        for &phi in &self.blocks[t].phis {
            if let Op::Phi(incoming) = &mut self.insts[phi as usize].op {
                incoming.retain(|&(_, b)| b != e);
            }
        }
        self.blocks[e].term = None;
        self.blocks[e].phis.clear();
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
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_xr3_60aa.rs")).as_bytes()).as_bytes());
    if !ARMED.swap(true, Relaxed) {
        tell(&X60Note { program: hash, kind: X60Kind::Armed, removed: 0, phis: 0, left: 0, counts: counts() });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// What a [`X60Note`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X60Kind {
    /// A program was keyed with the switch on (once a process).
    Armed,
    /// A program's finished module had its forwarders removed (again whenever a later
    /// translation of it changes its counts).
    Removed,
}

impl X60Kind {
    /// Its number in event 913's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            X60Kind::Armed => 0,
            X60Kind::Removed => 1,
        }
    }
}

/// The programs taken since the start (each by its latest translation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct X60Counts {
    pub armed: bool,
    pub programs: u64,
    /// Forwarders removed (empty ones and those holding phis).
    pub removed: u64,
    /// Phis that went with them.
    pub phis: u64,
    /// Forwarders left (refused).
    pub left: u64,
    /// Translations taken (retries included).
    pub runs: u64,
}

/// One thing the form did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct X60Note {
    pub program: u64,
    pub kind: X60Kind,
    /// The translation's forwarders removed (0 for [`X60Kind::Armed`]).
    pub removed: u32,
    /// Their phis.
    pub phis: u32,
    /// The translation's forwarders left.
    pub left: u32,
    pub counts: X60Counts,
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, (u32, u32, u32)>,
    runs: u64,
}

impl Survey {
    fn counts(&self) -> X60Counts {
        X60Counts {
            armed: ARMED.load(Relaxed),
            programs: self.seen.len() as u64,
            removed: self.seen.values().map(|&(r, _, _)| u64::from(r)).sum(),
            phis: self.seen.values().map(|&(_, p, _)| u64::from(p)).sum(),
            left: self.seen.values().map(|&(_, _, l)| u64::from(l)).sum(),
            runs: self.runs,
        }
    }
}

static ARMED: AtomicBool = AtomicBool::new(false);
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);
static NOTE: OnceLock<fn(&X60Note)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&X60Note)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> X60Counts {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(s) => s.counts(),
        None => X60Counts { armed: ARMED.load(Relaxed), ..X60Counts::default() },
    }
}

fn survey(program: u64, removed: u32, phis: u32, left: u32) {
    let (changed, counts) = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        s.runs += 1;
        let changed = s.seen.insert(program, (removed, phis, left)) != Some((removed, phis, left));
        (changed, s.counts())
    };
    if changed {
        tell(&X60Note { program, kind: X60Kind::Removed, removed, phis, left, counts });
    }
}

fn tell(n: &X60Note) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::amd_speed::test_host;
    use crate::emit::bitcode::{Attr, Bin, Cast, pred};

    const P: u64 = 0x60aa_3af5_24b8_e3d4;

    #[test]
    fn the_switch_reads_a_list_all_or_off_and_60aa_is_the_amd_rdna3_default() {
        assert_eq!(parse(None), Sel::Off);
        for off in ["", "0", "off", "no"] {
            assert_eq!(parse(Some(off)), Sel::Off, "{off:?}");
        }
        assert_eq!(parse(Some("all")), Sel::All);
        assert_eq!(parse(Some("60aa3af524b8e3d4")), Sel::Programs(vec![P]));
        assert_eq!(parse(Some("60aa")), Sel::Off, "a short word turns it off");
        // (2026-12-29, waste hunt defaults on for amd: 60aa unset on an AMD RDNA 3 card alone.)
        for (amd, rdna3) in [(false, false), (false, true), (true, false)] {
            assert_eq!(crate::emit::amd_speed::default_value_for(SWITCH, amd, rdna3), None, "off by default");
        }
        let default = crate::emit::amd_speed::default_value_for(SWITCH, true, true);
        assert_eq!(parse(default), Sel::Programs(vec![P]));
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

    /// A compute program with a loop whose one latch `l` holds a phi (the translator's one-latch
    /// form): `entry` -> `h`; `h` (phi `ph`: k0 from entry, `pl` from `l`) -> `a` | `b`; `a` and
    /// `b` -> `l` (phi `pl`: x from `a`, y from `b`); `l` -> `h`; the loop leaves from `b` to `x`
    /// too (`b` -> `l` | `x`). And a join `j` entered by `c` directly and through a phi-holding
    /// forwarder `f` that gives `j`'s phi another value than `c` does: refused.
    struct Kit {
        s: Shader,
        latch: usize,
        header: usize,
        arms: [usize; 2],
        ph: V,
        pl: V,
        vals: [V; 2],
        refused: usize,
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
        let blocks: Vec<usize> = (0..8).map(|_| s.m.new_block()).collect();
        let [h, a, b, l, xb, c, f, j] = blocks[..] else { unreachable!() };
        let store = |s: &mut Shader, at: usize, v: V| {
            let uav = s.heap_handle(at, k0, false, false, (11 | 0x1000, 0));
            let (undef, undef_f, mask) = (s.m.undef(si32), s.m.undef(sf32), s.m.i8(1));
            let vf = s.m.cast(at, Cast::Bitcast, v, sf32);
            let void = s.t.void;
            s.op(at, "rawBufferStore.f32", Attr::NoUnwind, void, 140, &[uav, k0, undef, vf, undef_f, undef_f, undef_f, mask, k4]);
        };
        s.m.terminate(entry, Term::Br(h));
        let ph = s.m.phi(h, si32);
        let ah = s.m.bin(h, Bin::Add, ph, k1);
        let ch = s.m.cmp(h, pred::IULT, ah, xi);
        s.m.terminate(h, Term::CondBr(ch, a, b));
        let va = s.m.bin(a, Bin::Add, ah, xi);
        s.m.terminate(a, Term::Br(l));
        let vb = s.m.bin(b, Bin::Add, ah, yi);
        let cbx = s.m.cmp(b, pred::IULT, vb, k2);
        s.m.terminate(b, Term::CondBr(cbx, l, xb));
        let pl = s.m.phi(l, si32);
        s.m.set_phi(pl, vec![(va, a), (vb, b)]);
        s.m.terminate(l, Term::Br(h));
        s.m.set_phi(ph, vec![(k0, entry), (pl, l)]);
        store(&mut s, xb, vb);
        // xb -> c | f; c -> j | f; f (phi: k1 from xb, k2 from c) -> j; j's phi: pf from f, k0 from c.
        let cx = s.m.cmp(xb, pred::EQ, vb, k1);
        s.m.terminate(xb, Term::CondBr(cx, c, f));
        let cc = s.m.cmp(c, pred::EQ, vb, k2);
        s.m.terminate(c, Term::CondBr(cc, j, f));
        let pf = s.m.phi(f, si32);
        s.m.set_phi(pf, vec![(k1, xb), (k2, c)]);
        s.m.terminate(f, Term::Br(j));
        let pj = s.m.phi(j, si32);
        s.m.set_phi(pj, vec![(pf, f), (k0, c)]);
        store(&mut s, j, pj);
        s.m.terminate(j, Term::Ret);
        Kit { s, latch: l, header: h, arms: [a, b], ph, pl, vals: [va, vb], refused: f }
    }

    #[test]
    fn the_phi_latch_goes_and_the_conflicting_forwarder_stays() {
        let mut k = kit();
        let (l, h, [a, b]) = (k.latch, k.header, k.arms);
        let m = &mut k.s.m;
        assert_eq!(m.phi_forwarders(), 2);
        assert_eq!(m.forwarders(), 0, "neither is an empty forwarder (tt_forwarders leaves both)");
        assert_eq!(m.fold_phi_forwarders(), (1, 1));
        let reached = m.reached();
        assert!(!reached[l] && reached[k.refused]);
        assert!(m.blocks[l].phis.is_empty());
        assert!(matches!(m.blocks[a].term, Some(Term::Br(x)) if x == h));
        assert!(matches!(m.blocks[b].term, Some(Term::CondBr(_, x, _)) if x == h));
        let entry = 0;
        let k0 = phi_of(m, k.ph).iter().find(|&&(_, f)| f == entry).unwrap().0;
        assert_eq!(phi_of(m, k.ph), {
            let mut v = vec![(k0, entry), (k.vals[0], a), (k.vals[1], b)];
            v.sort_by_key(|&(_, f)| f);
            v
        });
        let _ = k.pl;
        assert_eq!(m.fold_phi_forwarders(), (0, 0), "nothing left");
        assert_eq!(m.phi_forwarders(), 1, "the refused one");
        m.write();
    }

    #[test]
    fn a_phi_read_outside_the_target_keeps_its_block() {
        let mut k = kit();
        let l = k.latch;
        // A store in the header reads the latch's phi directly (not along the latch's edge).
        let m = &mut k.s.m;
        let h = k.header;
        let extra = m.bin(h, Bin::Add, k.pl, k.pl);
        let _ = extra;
        assert_eq!(m.fold_phi_forwarders(), (0, 0));
        assert!(m.reached()[l]);
    }

    /// The whole finishing with the switch on, on an AMD host, for the program: the module passes
    /// dxil.dll's validator (where the Windows SDK has one) and differs from off. Off, another
    /// card or another program: the container byte for byte as before.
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
            assert_ne!(on, base, "{sel:?}: the latch removed");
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
