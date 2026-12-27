//! The AMD speed plan's sc-gpu-07 counter (`translator-tune` lane; `research/speed-plan/exec/
//! gate-a2-census-b.md`, "sc-gpu-07"): how often a whole wave of program a53a has `m == 0` at its
//! big legacy-product selects (`CMAC_AMD_WAVE_SKIP_COUNT`, an AMD host only, off unless set).
//!
//! What it is for [measured by A2 in a53a's DXIL]: three of a53a's selects are the legacy-product
//! zero guard `select(m == 0, 0, m * f(...))` whose `f(...)` is a cone of 342 pure ALU operations
//! that nothing else reads. A wave in which every running lane has `m == 0` throws that cone
//! away; a wave-skip form (`if (WaveActiveAnyTrue(m != 0)) { cone }`, the exact select kept
//! inside) would save it there. Whether that ever pays depends on how often whole waves have
//! `m == 0` (a53a runs as wave64 on the card, where fewer waves are whole), so this counts that
//! first and changes nothing else. The skip itself waits for the count.
//!
//! The sites ([`Module::wave_count_sites`]): after the clean-up, every select `select(c, 0.0, x)`
//! whose `x` is a float product whose exclusive cone (the pure operations only it reads, it
//! included) holds at least [`MIN_CONE`] operations, in block order. In a53a the three cones of
//! 342 are the only arms of that size (A2: the next arms are 20-68 operations).
//!
//! What a counted site gets, at the end of the select's block (the same lanes run there, and the
//! select's condition is made before it): `first = WaveIsFirstLane()`, `all = WaveActiveAllTrue(c)`
//! and four atomic adds into the counter buffer at view-heap slot [`count_slot`] (the slot after
//! the loop report's): each lane adds 1 (lanes), `c` (lanes with `m == 0`), `first` (waves) and
//! `first && all` (waves in which every lane has `m == 0`). The address is the same for every lane,
//! so the driver may add a wave's values in one atomic. Nothing the program computes or writes
//! changes: the adds read the condition and write only the counter buffer, which no title view
//! shows. Its timing does change (wave operations and atomics in a53a), so a counting run is a
//! counting run, not a timed one.
//!
//! Safety of the slot: the host reserves it in every view heap only with the switch on
//! (`cmac-gpu` `amd_speed::translator_tune::wave_count::fixed_slots`, which calls [`set_reserved`])
//! and shows the buffer there; a view heap that does not show it keeps it null, where the adds do
//! nothing. A translation counts only once the host has reserved it ([`takes`]), so with the
//! descriptor hook not in, nothing is counted.
//!
//! Keys: nothing for any program with the switch off, on another card (NVIDIA), before the host
//! reserved the slot, and for every program but a53a. A program the switch takes has its tag,
//! this file's code, [`MIN_CONE`] and the slot in its own rules digest ([`feed`], from
//! `by_hash::rules_digest_with_scoped`), and the pass counts only in a translation whose digest
//! was made so on this thread ([`ARMED_HERE`]), so a stock key never holds a counting translation.
//!
//! Black box: each lowering that counts tells `cmac-gpu` ([`set_note`], [`WaveCountNote`]), which
//! logs "wave skip count: ..." and records events 722 and 723.
//!
//! 2026-12-26 (the WSK fix, `research/speed-plan/exec/wsk-fix.md`): the first counting flight read 0
//! at every site with a53a running. Two changes, both on the switch's path alone:
//! - The host now says the slot is reserved when it starts (`cmac-gpu` `wave_count::start`), not
//!   when the first view heap is made: compute pipelines are made before that heap [measured: 57 to
//!   256 of them in each of the four tries], and a key made in that window was the stock key, so a
//!   warm cache could serve a53a's stock translation with the switch on. [`keyed`] counts the keys
//!   made with the count, so a run that finds a53a in the cache still says which key it took.
//! - A counted translation also counts at its entry ([`ENTRY`], [`count_entry`]: lanes and waves
//!   that start a53a), so a report tells "the adds do not reach the buffer" (entry 0) from "a53a
//!   runs but never reaches the counted selects" (entry above 0, sites 0).

use super::super::{Bin, Cast, Module, Op, TypeDef, V, for_each_operand};
use super::{Effect, effect};
use crate::emit::amd_speed::Switch;
use crate::emit::bitcode::Attr;
use crate::emit::shader::{Shader, flags};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// The switch: count a53a's whole-wave `m == 0` at its big legacy-product selects, on an AMD host.
pub const WAVE_COUNT: &str = "CMAC_AMD_WAVE_SKIP_COUNT";

static COUNT: Switch = Switch::new(WAVE_COUNT);

/// The program (`by_hash::hash`): a53a, the compute program A2 found the cones in.
pub const PROGRAM: u64 = 0xa53a_7977_fe76_2268;

/// The fewest operations in a product's exclusive cone for its select to be counted.
pub const MIN_CONE: usize = 256;

/// The sites counted at most (more found are told, not counted).
pub const SITES: usize = 4;

/// Dwords a site counts: lanes, lanes with `m == 0`, waves, waves whose every lane has `m == 0`.
pub const CELLS: usize = 4;

/// The row of the counter buffer after the sites': lanes (cell 0) and waves (cell 2) at the entry
/// of a counted translation; cells 1 and 3 stay 0.
pub const ENTRY: usize = SITES;

/// Dwords of the counter buffer: the sites' rows, then the entry's.
pub const DWORDS: u32 = ((SITES + 1) * CELLS) as u32;

/// The rules digest's tag of the program while the switch takes it ("AMDWC" 1).
const TAG: u64 = 0x414d_4457_4300_0001;

/// The view-heap slot of the counter buffer: the slot after the loop report's
/// (`emit::loop_report_slot`), the same in every shader translated under one limit.
pub fn count_slot() -> u32 {
    crate::emit::loop_report_slot() + 1
}

/// Whether the host has reserved [`count_slot`] in its view heaps (set once, never cleared).
static RESERVED: AtomicBool = AtomicBool::new(false);

/// The host reserved [`count_slot`] in its view heaps (`cmac-gpu`, with the switch on).
pub fn set_reserved() {
    RESERVED.store(true, Relaxed);
}

#[cfg(test)]
thread_local! {
    /// A test's answer for "set" on this thread (else the environment's).
    static TEST_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// A test's answer for "reserved" on this thread (else [`RESERVED`]).
    static TEST_RESERVED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// The program whose rules digest [`feed`] last made on this thread with the switch taking it
    /// (0: the last one it made did not).
    static ARMED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// For tests: runs `f` with the switch set (`asked`) or not and the slot reserved or not.
#[cfg(test)]
pub(crate) fn test_with<R>(asked: bool, reserved: bool, f: impl FnOnce() -> R) -> R {
    let was = (TEST_ASKED.replace(Some(asked)), TEST_RESERVED.replace(Some(reserved)));
    let r = f();
    TEST_ASKED.set(was.0);
    TEST_RESERVED.set(was.1);
    r
}

fn asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = TEST_ASKED.get() {
        return asked;
    }
    COUNT.asked()
}

fn reserved() -> bool {
    #[cfg(test)]
    if let Some(r) = TEST_RESERVED.get() {
        return r;
    }
    RESERVED.load(Relaxed)
}

/// Whether the program `hash` is counted, with the switch set (`asked`), the host AMD's (`amd`)
/// and the slot reserved (`reserved`) or not. Pure.
pub const fn takes_for(asked: bool, amd: bool, reserved: bool, hash: u64) -> bool {
    super::super::super::amd_speed::on_for(asked, amd) && reserved && hash == PROGRAM
}

/// [`takes_for`] for this process.
pub fn takes(hash: u64) -> bool {
    hash == PROGRAM && takes_for(asked(), crate::emit::amd_speed::host_amd(), reserved(), hash)
}

/// The rules digest of the program `hash`: the tag, this file's code, [`MIN_CONE`] and the slot,
/// only while [`takes`] says so; nothing (the digest as it was) otherwise.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if hash != PROGRAM {
        return false;
    }
    let on = takes(hash);
    ARMED_HERE.set(if on { hash } else { 0 });
    if !on {
        return false;
    }
    KEYED.fetch_add(1, Relaxed);
    f.u64(TAG);
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_wave_count.rs")).as_bytes()).as_bytes());
    f.usize(MIN_CONE);
    f.u32(count_slot());
    true
}

/// One counted select: its block, the select, its condition and its product's cone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::emit) struct Site {
    pub block: usize,
    pub select: u32,
    pub cond: V,
    pub cone: usize,
}

impl Module {
    /// Every select `select(c, 0.0, x)` whose `x` is a float product with an exclusive cone of at
    /// least `min` pure operations, in block order. Reads the module; changes nothing.
    pub(in crate::emit) fn wave_count_sites(&self, min: usize) -> Vec<Site> {
        let n = self.insts.len();
        let mut uses = vec![0u32; n];
        let count = |v: V, uses: &mut Vec<u32>| {
            if let V::Inst(i) = v
                && let Some(u) = uses.get_mut(i as usize)
            {
                *u += 1;
            }
        };
        for b in &self.blocks {
            for &i in b.phis.iter().chain(&b.body) {
                for_each_operand(&self.insts[i as usize].op, |v| count(v, &mut uses));
            }
            if let Some(super::super::Term::CondBr(c, _, _)) = b.term {
                count(c, &mut uses);
            }
        }
        let pure = |i: u32| match &self.insts[i as usize].op {
            Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
            Op::Call(f, _) => matches!(effect(&self.funcs[*f as usize]), Effect::Pure),
            _ => false,
        };
        let mut sites = Vec::new();
        for (block, b) in self.blocks.iter().enumerate() {
            for &i in &b.body {
                let Op::Select(c, t, x) = self.insts[i as usize].op else { continue };
                if self.float_k(t) != Some(0.0) {
                    continue;
                }
                let V::Inst(j) = x else { continue };
                let inst = &self.insts[j as usize];
                if !matches!(inst.op, Op::Bin(Bin::Mul, ..)) || !matches!(self.types[inst.ty.0 as usize], TypeDef::Float) {
                    continue;
                }
                let cone = self.exclusive_cone(j, &uses, &pure);
                if cone >= min {
                    sites.push(Site { block, select: i, cond: c, cone });
                }
            }
        }
        sites
    }

    /// The pure operations only `root` reads (through others of them), `root` included.
    fn exclusive_cone(&self, root: u32, uses: &[u32], pure: &impl Fn(u32) -> bool) -> usize {
        let mut left: super::super::FxHashMap<u32, u32> = Default::default();
        let mut stack = vec![root];
        let mut size = 0;
        while let Some(i) = stack.pop() {
            size += 1;
            for_each_operand(&self.insts[i as usize].op, |v| {
                let V::Inst(k) = v else { return };
                if k == root || !pure(k) {
                    return;
                }
                let r = left.entry(k).or_insert(uses[k as usize]);
                // (a value read twice by the cone is counted down twice: its uses are counted so)
                *r = r.saturating_sub(1);
                if *r == 0 {
                    stack.push(k);
                }
            });
        }
        size
    }
}

/// What the pass did in one lowering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    /// Sites found (at most [`SITES`] of them counted).
    pub found: usize,
    /// Their cones, in order (0 past the last).
    pub cones: [u32; SITES],
}

/// Keys of a53a made with the count in this process ([`feed`]; a key that finds its entry in the
/// cache is counted too).
static KEYED: AtomicU64 = AtomicU64::new(0);

/// Keys of a53a made with the count so far: above 0 with no lowering, a53a's counted translation
/// came from the cache; 0 with the switch on, no key took the count.
pub fn keyed() -> u64 {
    KEYED.load(Relaxed)
}

/// After the clean-up (`Shader::finish`, after `Module::optimise`, so no pass sees the adds): in a
/// translation [`feed`] armed for a53a, the counters at each site and at the entry. Nothing for
/// any other translation (the module as it was).
pub(in crate::emit) fn run_scoped(s: &mut Shader) {
    let hash = crate::emit::by_hash::current_hash();
    if hash != PROGRAM || ARMED_HERE.get() != hash {
        return;
    }
    let counted = count_sites(s);
    count_entry(s);
    let lowerings = LOWERINGS.fetch_add(1, Relaxed) + 1;
    tell(&WaveCountNote { program: hash, counted, lowerings });
}

/// The counters at each site of `s` ([`Module::wave_count_sites`]), whatever the program.
pub(in crate::emit) fn count_sites(s: &mut Shader) -> Counted {
    let sites = s.m.wave_count_sites(MIN_CONE);
    let mut counted = Counted { found: sites.len(), ..Counted::default() };
    if sites.is_empty() {
        return counted;
    }
    let (i1t, i32t) = (s.t.i1, s.t.i32);
    for (k, site) in sites.iter().take(SITES).enumerate() {
        counted.cones[k] = site.cone as u32;
        let b = site.block;
        let first = s.op(b, "waveIsFirstLane", Attr::NoUnwind, i1t, 110, &[]);
        let all = s.op(b, "waveAllTrue", Attr::NoUnwind, i1t, 114, &[site.cond]);
        let whole = s.m.bin(b, Bin::And, first, all);
        let slot = s.m.i32(count_slot());
        let (no, no2) = (s.m.bool(false), s.m.bool(false));
        let h = s.op(b, "createHandleFromHeap", Attr::ReadNone, s.t.handle, 218, &[slot, no, no2]);
        // (a raw buffer, writable, as the loop report's)
        let h = s.annotate(b, h, 11 | 0x1000, 0);
        let one = s.m.i32(1);
        let zero_lanes = s.m.cast(b, Cast::ZExt, site.cond, i32t);
        let waves = s.m.cast(b, Cast::ZExt, first, i32t);
        let whole = s.m.cast(b, Cast::ZExt, whole, i32t);
        let (add, iu) = (s.m.i32(0), s.m.undef(i32t));
        for (cell, v) in [one, zero_lanes, waves, whole].into_iter().enumerate() {
            let byte = s.m.i32(((k * CELLS + cell) * 4) as u32);
            s.op(b, "atomicBinOp.i32", Attr::NoUnwind, i32t, 78, &[h, add, byte, iu, iu, v]);
        }
    }
    s.flags |= flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS;
    counted
}

/// The entry's row ([`ENTRY`]) at the end of the entry block, which every lane that starts the
/// program runs: each lane adds 1 (lanes) and `WaveIsFirstLane()` (waves).
pub(in crate::emit) fn count_entry(s: &mut Shader) {
    let (b, i1t, i32t) = (s.entry, s.t.i1, s.t.i32);
    let first = s.op(b, "waveIsFirstLane", Attr::NoUnwind, i1t, 110, &[]);
    let slot = s.m.i32(count_slot());
    let (no, no2) = (s.m.bool(false), s.m.bool(false));
    let h = s.op(b, "createHandleFromHeap", Attr::ReadNone, s.t.handle, 218, &[slot, no, no2]);
    // (a raw buffer, writable, as the sites')
    let h = s.annotate(b, h, 11 | 0x1000, 0);
    let one = s.m.i32(1);
    let waves = s.m.cast(b, Cast::ZExt, first, i32t);
    let (add, iu) = (s.m.i32(0), s.m.undef(i32t));
    for (cell, v) in [(0usize, one), (2, waves)] {
        let byte = s.m.i32(((ENTRY * CELLS + cell) * 4) as u32);
        s.op(b, "atomicBinOp.i32", Attr::NoUnwind, i32t, 78, &[h, add, byte, iu, iu, v]);
    }
    s.flags |= flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS;
}

/// The case of the shared key test (`amd_speed::key_test`, the next plan's risk-5): a53a, the
/// host's slot reserved.
#[cfg(test)]
pub(in crate::emit) fn key_case() -> crate::emit::amd_speed::key_test::Case {
    crate::emit::amd_speed::key_test::Case {
        switch: WAVE_COUNT,
        programs: &[PROGRAM],
        feed,
        with: |amd, asked, f| crate::emit::amd_speed::test_host(amd, || test_with(asked, true, || f())),
        source: include_str!("tt_wave_count.rs"),
    }
}

// ---- the black box (told to `cmac-gpu`) ----

/// One lowering of a53a that counts, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveCountNote {
    pub program: u64,
    pub counted: Counted,
    /// Lowerings that counted in this process so far (retries included).
    pub lowerings: u64,
}

static LOWERINGS: AtomicU64 = AtomicU64::new(0);
static NOTE: OnceLock<fn(&WaveCountNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&WaveCountNote)) {
    let _ = NOTE.set(note);
}

/// Lowerings that counted so far.
pub fn lowerings() -> u64 {
    LOWERINGS.load(Relaxed)
}

fn tell(n: &WaveCountNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::pred;
    use super::*;

    #[test]
    fn only_a53a_is_counted_asked_on_an_amd_host_with_the_slot_reserved() {
        assert!(takes_for(true, true, true, PROGRAM));
        assert!(!takes_for(false, true, true, PROGRAM), "unset");
        assert!(!takes_for(true, false, true, PROGRAM), "another card (NVIDIA)");
        assert!(!takes_for(true, true, false, PROGRAM), "the host has not reserved the slot");
        assert!(!takes_for(true, true, true, PROGRAM ^ 1), "another program");
        assert!(!takes_for(true, true, true, 0), "outside a translation");
        for amd in [false, true] {
            for asked in [false, true] {
                for reserved in [false, true] {
                    crate::emit::amd_speed::test_host(amd, || {
                        test_with(asked, reserved, || {
                            assert_eq!(takes(PROGRAM), amd && asked && reserved, "amd {amd}, asked {asked}, reserved {reserved}");
                            assert!(!takes(PROGRAM ^ 1));
                        })
                    });
                }
            }
        }
    }

    #[test]
    fn the_key_moves_only_for_a53a_with_the_switch_on_an_amd_host() {
        // (2026-12-27, the next plan's risk-5: the shared key test first; then the slot and the
        // latch, this switch's own.)
        crate::emit::amd_speed::key_test::check(&key_case());
        let digest = |hash: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed(hash, &mut f);
            (fed, f.finish_for_tests(), ARMED_HERE.get())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        // (Only this test makes a key with the count, so the tally moves here alone.)
        let keyed_before = keyed();
        for (amd, asked, reserved) in [(false, false, false), (false, true, true), (true, false, true), (true, true, false)] {
            crate::emit::amd_speed::test_host(amd, || {
                test_with(asked, reserved, || {
                    assert_eq!(digest(PROGRAM), (false, empty, 0), "off: amd {amd}, asked {asked}, reserved {reserved}");
                })
            });
        }
        assert_eq!(keyed(), keyed_before, "off: no key is told as counted");
        crate::emit::amd_speed::test_host(true, || {
            test_with(true, true, || {
                let (fed, d, armed) = digest(PROGRAM);
                assert!(fed && d != empty && armed == PROGRAM, "on: keyed and armed");
                assert_eq!(keyed(), keyed_before + 1, "on: the key is told as counted");
                assert_eq!(digest(PROGRAM ^ 1), (false, empty, PROGRAM), "another program: not keyed, the latch untouched");
                // An off digest of a53a afterwards takes the latch back.
                test_with(false, true, || assert_eq!(digest(PROGRAM), (false, empty, 0)));
            })
        });
    }

    /// A compute shader: block 0 reads two floats `a`, `b` from user data, makes `m = a * b` and
    /// the product `m * f` where `f` is a chain of `chain` float operations of `b`, then
    /// `select(m == 0, 0, m * f)`, and stores it.
    fn shader(chain: usize) -> Shader {
        let mut s = Shader::new(false);
        s.threads = Some([64, 1, 1]);
        let b = s.entry;
        let pa = s.m.global("a", s.t.f32, 3);
        let px = s.m.global("x", s.t.f32, 3);
        let a = s.m.load(b, pa);
        let x = s.m.load(b, px);
        let m = s.m.bin(b, Bin::Mul, a, x);
        let mut f = x;
        let one = s.m.f32(1.0f32.to_bits());
        for _ in 0..chain {
            f = s.m.bin(b, Bin::Add, f, one);
        }
        let p = s.m.bin(b, Bin::Mul, m, f);
        let zero = s.m.f32(0);
        let c = s.m.cmp(b, pred::OEQ, m, zero);
        let r = s.m.select(b, c, zero, p);
        s.m.store(b, pa, r);
        s
    }

    #[test]
    fn a_long_cone_is_a_site_and_a_short_one_is_not() {
        let s = shader(MIN_CONE);
        let sites = s.m.wave_count_sites(MIN_CONE);
        assert_eq!(sites.len(), 1);
        // the chain and the product (the casts of `x` are read by `m` too: not exclusive)
        assert_eq!(sites[0].cone, MIN_CONE + 1);
        let s = shader(MIN_CONE - 2);
        assert!(s.m.wave_count_sites(MIN_CONE).is_empty(), "a cone of MIN_CONE - 1");
    }

    #[test]
    fn a_counted_site_adds_its_four_cells_and_the_flags() {
        let mut s = shader(MIN_CONE);
        let before = s.m.listing();
        let counted = count_sites(&mut s);
        assert_eq!(counted.found, 1);
        assert_eq!(counted.cones[0], MIN_CONE as u32 + 1);
        let after = s.m.listing();
        assert_ne!(before, after);
        assert_eq!(calls(&s.m, "atomicBinOp"), 4);
        assert_eq!((calls(&s.m, "waveIsFirstLane"), calls(&s.m, "waveAllTrue"), calls(&s.m, "createHandleFromHeap")), (1, 1, 1));
        assert_eq!(s.flags & (flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS), flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS);
    }

    fn calls(m: &Module, name: &str) -> usize {
        m.blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&i| matches!(&m.insts[i as usize].op, Op::Call(f, _) if m.funcs[*f as usize].name.contains(name)))
            .count()
    }

    /// The WSK fix: the entry's row is two adds at the entry block, past the sites' rows, and the
    /// counting survives the whole clean-up (`finish` adds it after `optimise`; this runs every
    /// pass over it anyway, so a pass order change could not drop it either).
    #[test]
    fn the_entry_row_adds_two_cells_and_the_counting_survives_the_clean_up() {
        assert_eq!(ENTRY, SITES);
        assert_eq!(DWORDS as usize, (SITES + 1) * CELLS, "the sites' rows, then the entry's");
        let mut s = shader(MIN_CONE);
        let b = s.entry;
        if s.m.blocks[b].term.is_none() {
            s.m.terminate(b, super::super::super::Term::Ret);
        }
        let counted = count_sites(&mut s);
        count_entry(&mut s);
        assert_eq!(counted.found, 1);
        assert_eq!(calls(&s.m, "atomicBinOp"), CELLS + 2, "a site's four cells and the entry's two");
        assert_eq!(calls(&s.m, "waveIsFirstLane"), 2);
        s.m.optimise(super::super::ALL);
        assert_eq!(calls(&s.m, "atomicBinOp"), CELLS + 2, "no pass drops an add (atomics are writes)");
        assert!(calls(&s.m, "waveAllTrue") >= 1, "the whole-wave test stays: an add reads it");
        assert_eq!(s.flags & (flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS), flags::WAVE_OPS | flags::RESOURCE_HEAP | flags::RAW_BUFFERS);
    }

    /// The WSK fix: an armed a53a translation counts at its sites and at its entry; an unarmed one
    /// (switch off, NVIDIA, another program) gets neither.
    #[test]
    fn an_armed_translation_counts_at_its_entry_too() {
        let adds = |hash: u64, armed: u64| {
            let mut s = shader(MIN_CONE);
            let _h = crate::emit::by_hash::enter_hash(hash);
            let was = ARMED_HERE.replace(armed);
            run_scoped(&mut s);
            ARMED_HERE.set(was);
            calls(&s.m, "atomicBinOp")
        };
        assert_eq!(adds(PROGRAM, PROGRAM), CELLS + 2);
        assert_eq!(adds(PROGRAM, 0), 0, "not armed: nothing");
        assert_eq!(adds(PROGRAM ^ 1, PROGRAM ^ 1), 0, "another program: nothing");
    }

    /// The NVIDIA / off path: a translation not armed by [`feed`] is left as it was, byte for
    /// byte, whatever the program, the host or the switch; an armed a53a translation counts.
    #[test]
    fn the_off_path_leaves_the_module_as_it_was() {
        let listing = |hash: u64, armed: u64| {
            let mut s = shader(MIN_CONE);
            let _h = crate::emit::by_hash::enter_hash(hash);
            let was = ARMED_HERE.replace(armed);
            run_scoped(&mut s);
            ARMED_HERE.set(was);
            (s.m.listing(), s.flags)
        };
        let stock = {
            let s = shader(MIN_CONE);
            (s.m.listing(), s.flags)
        };
        assert_eq!(listing(PROGRAM, 0), stock, "a53a, not armed (switch off, NVIDIA, or no slot)");
        assert_eq!(listing(PROGRAM ^ 1, PROGRAM ^ 1), stock, "another program");
        assert_eq!(listing(PROGRAM ^ 1, PROGRAM), stock, "another program, a53a's latch");
        assert_ne!(listing(PROGRAM, PROGRAM), stock, "a53a, armed: counted");
        // With the switch off on any host, feed never arms.
        for amd in [false, true] {
            crate::emit::amd_speed::test_host(amd, || {
                test_with(false, true, || {
                    let mut f = crate::emit::by_hash::Feed::for_tests();
                    assert!(!feed(PROGRAM, &mut f));
                    assert_eq!(ARMED_HERE.get(), 0);
                })
            });
        }
        crate::emit::amd_speed::test_host(false, || {
            test_with(true, true, || {
                let mut f = crate::emit::by_hash::Feed::for_tests();
                assert!(!feed(PROGRAM, &mut f), "NVIDIA with the switch set");
                assert_eq!(ARMED_HERE.get(), 0);
            })
        });
    }
}
