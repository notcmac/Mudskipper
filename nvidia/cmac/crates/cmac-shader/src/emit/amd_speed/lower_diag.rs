//! The next plan's lowering diagnostics (`research/next-plan/PLAN.md` 2c, wave N1, 2026-12-27):
//! offline only, never shipped, never flown, in no key.
//!
//! # nvref-5 (+ pipe-1): the lowering-feature ablation
//!
//! Where do the extra registers of the programs other than 39f0 come from? The pass words cannot
//! move them, so they are made in lowering or structuring. One switch per lowering feature takes
//! that feature out of the translation ([`Feature`], `CMAC_DIAG_NO_<FEATURE>`), so a translate with
//! one switch at a time, then RGA, says which feature holds the gap (the sweep:
//! `claude-tools/next-plan/ablate_nvref5.py`). None of the forms is exact: a translation made with
//! one is wrong by design and is only ever counted, never run.
//!
//! - `CMAC_DIAG_NO_EXEC_GUARDS`: no per-instruction EXEC guard (`lower.rs` `guard`: the
//!   `select(exec, new, old)` that keeps the old value live, and the `if` around a store).
//! - `CMAC_DIAG_NO_LOOP_CAPS`: no loop counter (`LOOP_LIMIT`) on any loop header: pipe-1's probe.
//! - `CMAC_DIAG_NO_FIRST_LANE`: no translator-made `waveReadLaneFirst` (the heap index's in a
//!   pixel program, `shader.rs`; a scalar load's per-lane address term, `lower.rs` `smem`).
//! - `CMAC_DIAG_NO_MOVREL_TREES`: `v_movrels_b32` reads its first register, no select tree
//!   (`lower/perm.rs` `indexed_read`).
//! - `CMAC_DIAG_NO_HEAP_CLAMPS`: no `UMin` of a view heap index with the heap's last slot
//!   (`shader.rs` `heap_handle`) and no title-limit clamp (`lower.rs`). Only the clamps: the
//!   first-lane read and the non-uniform marking stay as they are (`FirstLane` is its own
//!   switch), and a sampler index keeps its 2,047 clamp.
//! - The plan's sixth feature, "`ResRet` aggregates held across joins", has no switch: the lowering
//!   extracts each `ResRet` dword in the block of its load (`lower.rs`, `extract(c, r, k)` after each
//!   `bufferLoad`/`rawBufferLoad`/`textureLoad`) [read in code], so no aggregate it makes crosses a
//!   join; one that does would come from the bitcode passes (`bitcode/opt.rs`), which this does not
//!   take apart. Open: a read of the saved DXIL for `phi %dx.types.ResRet` settles it.
//!
//! Where it is read: [`off`] is true only in a diagnostics build (`--features diagnostics`), in
//! the offline translator (`cmac translate --host`, which calls [`set_offline`]), with the switch
//! set to an on word. In play (any build) nothing is read, so a translation it changes is never
//! kept under a key. Its hooks lie in `// cmac-key:new-work-begin diag` regions inside sibling
//! regions ([`crate::NEW_WORK_DIAG`]), which no digest takes; this file is in
//! [`crate::amd_speed_sources`] (no key).
//!
//! # uniform-3 step 1 (+ mem-4 step 1): why `alike` proves no site
//!
//! K6 (`CMAC_AMD_SCALAR_READS`) asks `alike` whether each computed scalar-load address is the same
//! in every lane; on 5cf00dc39042edaf it proved 0 of 72. In a diagnostics build, each site `alike`
//! does not hold is followed back to the first value `alike` struck, and the rule that struck it
//! is counted ([`Strike`]): a join behind a lane branch, a loop left at different rounds, a guard,
//! an LDS input, a per-lane source (thread ids, `v_mbcnt`, interpolation), a lane operation where
//! the lanes had parted, a whole-wave section. It changes no translation, so it runs wherever K6
//! runs in a diagnostics build (offline or in play) and needs no offline flag. Each program's line
//! ([`StrikeTally::line`]) goes to the host's note ([`set_note`]: the offline translate prints it,
//! `cmac-gpu` logs it and keeps the black box's meta `shader.lowering_diag`).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------------------------
// nvref-5: the ablation switches

/// A lowering feature an ablation switch takes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    ExecGuards,
    LoopCaps,
    FirstLane,
    MovrelTrees,
    HeapClamps,
}

impl Feature {
    pub const ALL: [Feature; 5] =
        [Feature::ExecGuards, Feature::LoopCaps, Feature::FirstLane, Feature::MovrelTrees, Feature::HeapClamps];

    /// Its switch.
    pub const fn switch(self) -> &'static str {
        match self {
            Feature::ExecGuards => "CMAC_DIAG_NO_EXEC_GUARDS",
            Feature::LoopCaps => "CMAC_DIAG_NO_LOOP_CAPS",
            Feature::FirstLane => "CMAC_DIAG_NO_FIRST_LANE",
            Feature::MovrelTrees => "CMAC_DIAG_NO_MOVREL_TREES",
            Feature::HeapClamps => "CMAC_DIAG_NO_HEAP_CLAMPS",
        }
    }

    /// Its short name (the sweep's column).
    pub const fn name(self) -> &'static str {
        match self {
            Feature::ExecGuards => "exec-guards",
            Feature::LoopCaps => "loop-caps",
            Feature::FirstLane => "first-lane",
            Feature::MovrelTrees => "movrel-trees",
            Feature::HeapClamps => "heap-clamps",
        }
    }
}

/// Set by the offline translator alone (`cmac translate --host`).
static OFFLINE: AtomicBool = AtomicBool::new(false);

/// The offline translator says it is the process (`cmac translate --host`): the ablation switches
/// are read from then on, in a diagnostics build. Never called in play.
pub fn set_offline() {
    OFFLINE.store(true, Relaxed);
}

/// Whether the switches are read here: a diagnostics build (`diagnostics`) and the offline
/// translator (`offline`). Pure.
pub const fn read_for(diagnostics: bool, offline: bool) -> bool {
    diagnostics && offline
}

/// The features taken out, given each switch's value (`value`) where they are read (`read`). Pure.
pub fn taken_out(read: bool, value: impl Fn(&str) -> Option<String>) -> Vec<Feature> {
    if !read {
        return Vec::new();
    }
    Feature::ALL.into_iter().filter(|f| super::value_on(value(f.switch()).as_deref())).collect()
}

#[cfg(test)]
thread_local! {
    /// A test's features taken out (else none: no other test's translation changes).
    static TEST_OFF: std::cell::RefCell<Vec<Feature>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `f` with `features` taken out, on this thread (tests).
#[cfg(test)]
pub(crate) fn with_off<R>(features: &[Feature], f: impl FnOnce() -> R) -> R {
    let was = TEST_OFF.replace(features.to_vec());
    let r = f();
    TEST_OFF.set(was);
    r
}

/// The features taken out in this process (read once, at the first ask after [`set_offline`]).
pub fn taken() -> &'static [Feature] {
    static READ: OnceLock<Vec<Feature>> = OnceLock::new();
    if !OFFLINE.load(Relaxed) {
        return &[];
    }
    READ.get_or_init(|| taken_out(read_for(cfg!(feature = "diagnostics"), true), |n| std::env::var(n).ok()))
}

/// Whether `feature` is taken out of this translation: a diagnostics build's offline translate
/// with its switch on. False in play, always.
pub fn off(feature: Feature) -> bool {
    #[cfg(test)]
    {
        TEST_OFF.with_borrow(|t| t.contains(&feature))
    }
    #[cfg(not(test))]
    {
        taken().contains(&feature)
    }
}

/// cfg-3 gate 3 (2026-12-27): the console loop headers whose cap a value of
/// `CMAC_DIAG_NO_LOOP_CAPS` names (`b:12,40`: those blocks alone); `None`: every header (any other
/// on word). Pure.
pub fn cap_blocks(value: Option<&str>) -> Option<Vec<usize>> {
    let list = value?.trim().strip_prefix("b:")?;
    Some(list.split([',', ' ', ';']).filter_map(|w| w.trim().parse().ok()).collect())
}

/// How a loop's cap leaves (`lower.rs` `exit`): pipe-3's split (2026-12-27, wave N3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapKind {
    /// An unconditional back edge: the cap is a second way out, to the program's end (`abort_block`).
    Abort,
    /// A conditional back edge: the cap is folded into the loop's own test (`cond & ok`).
    Folded,
}

/// The cap kind a value of `CMAC_DIAG_NO_LOOP_CAPS` names (`k:abort`, `k:folded`): those caps
/// alone; `None` for any other value. Pure.
pub fn cap_kind(value: Option<&str>) -> Option<CapKind> {
    match value?.trim().strip_prefix("k:")?.trim() {
        "abort" => Some(CapKind::Abort),
        "folded" => Some(CapKind::Folded),
        _ => None,
    }
}

/// Whether a cap is taken out, given the switch's value: a `b:` list names headers, a `k:` kind
/// names one kind of cap, anything else every cap. Pure.
pub fn cap_named(value: Option<&str>, block: usize, kind: CapKind) -> bool {
    if let Some(blocks) = cap_blocks(value) {
        return blocks.contains(&block);
    }
    match value.map(str::trim).filter(|v| v.starts_with("k:")) {
        Some(_) => cap_kind(value) == Some(kind),
        None => true,
    }
}

/// Whether the cap of the loop at console block `block` is taken out of this translation
/// ([`Feature::LoopCaps`] taken out, and the switch names the block, its kind, or names none). In a
/// diagnostics build's offline translate, each capped header is told on stderr (the program, the
/// block, its kind, taken out or kept), so the sweep can name the blocks. False in play, always.
pub fn cap_taken_out(program: u64, block: usize, kind: CapKind) -> bool {
    if !off(Feature::LoopCaps) {
        return false;
    }
    #[cfg(test)]
    let value: Option<String> = None;
    #[cfg(not(test))]
    let value = {
        static READ: OnceLock<Option<String>> = OnceLock::new();
        READ.get_or_init(|| std::env::var(Feature::LoopCaps.switch()).ok()).clone()
    };
    let out = cap_named(value.as_deref(), block, kind);
    if cfg!(feature = "diagnostics") && OFFLINE.load(Relaxed) {
        eprintln!(
            "loop cap ablation: program {program:016x} header block {block} ({kind:?}): {}",
            if out { "taken out" } else { "kept" }
        );
    }
    out
}

/// The offline run's line about the ablation, `None` with nothing taken out.
pub fn ablation_line(taken: &[Feature]) -> Option<String> {
    (!taken.is_empty()).then(|| {
        let names: Vec<&str> = taken.iter().map(|f| f.name()).collect();
        format!(
            "lowering ablation (nvref-5, CMAC_DIAG_NO_*; not exact, offline only, never run): taken out: {}",
            names.join(", ")
        )
    })
}

// ---------------------------------------------------------------------------------------------
// uniform-3 step 1: the rule that struck each K6 site

/// Why `alike` does not hold a value: the first rule that struck it (or what holds it back).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Strike {
    /// A join (phi) the lanes may reach by different edges: behind a branch lanes took apart.
    JoinBehindLaneBranch,
    /// Carried out of a loop the lanes leave at different rounds.
    LoopEscape,
    /// A guarded write whose guard is not alike (or whose old value is not).
    Guard,
    /// An LDS (or `ds_bpermute`) input.
    LdsInput,
    /// A per-lane source: a lane's own input (thread ids), `v_mbcnt`, an interpolation, a
    /// relative move, a DPP/SDWA form, a lane-mask-as-data VALU.
    PerLaneSource,
    /// A lane operation (first-lane or lane read, a mask operation as data, a ballot) where the
    /// lanes of the wave had parted.
    LanesApart,
    /// Inside a whole-wave section, by its shape.
    WaveSection,
    /// Any other (a chain `alike` gave no reason for).
    Other,
}

impl Strike {
    pub const ALL: [Strike; 8] = [
        Strike::JoinBehindLaneBranch,
        Strike::LoopEscape,
        Strike::Guard,
        Strike::LdsInput,
        Strike::PerLaneSource,
        Strike::LanesApart,
        Strike::WaveSection,
        Strike::Other,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Strike::JoinBehindLaneBranch => "join behind a lane branch",
            Strike::LoopEscape => "loop escape",
            Strike::Guard => "guard",
            Strike::LdsInput => "LDS input",
            Strike::PerLaneSource => "per-lane source",
            Strike::LanesApart => "lane op where lanes parted",
            Strike::WaveSection => "wave section",
            Strike::Other => "other",
        }
    }
}

/// One program's K6 sites by what struck them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StrikeTally {
    /// Computed-address sites seen.
    pub sites: u32,
    /// Held (read through the first lane).
    pub held: u32,
    /// The rest, by the first rule that struck their address ([`Strike::ALL`]'s order).
    pub by: [u32; 8],
}

impl StrikeTally {
    /// A site held, or struck for `why`.
    pub fn add(&mut self, why: Option<Strike>) {
        self.sites += 1;
        match why {
            None => self.held += 1,
            Some(s) => self.by[s as usize] += 1,
        }
    }

    /// The most frequent rule and its count (the first in [`Strike::ALL`]'s order on a tie).
    pub fn top(&self) -> Option<(Strike, u32)> {
        let mut best: Option<(Strike, u32)> = None;
        for s in Strike::ALL {
            let n = self.by[s as usize];
            if n > 0 && best.is_none_or(|b| n > b.1) {
                best = Some((s, n));
            }
        }
        best
    }

    /// The uniform-3 gate (PLAN.md 2c): step 2 only if half the sites (or 10 or more) fail for
    /// one reason; an exact rule must also carry it (a reader's call, not this count's).
    pub fn gate_open(&self) -> bool {
        self.top().is_some_and(|(_, n)| n * 2 >= self.sites || n >= 10)
    }

    /// The program's line.
    pub fn line(&self, program: u64) -> String {
        let by: Vec<String> = Strike::ALL
            .into_iter()
            .filter(|&s| self.by[s as usize] > 0)
            .map(|s| format!("{} {}", s.name(), self.by[s as usize]))
            .collect();
        let top = self.top().map_or_else(|| "none".to_owned(), |(s, n)| format!("{} ({n} of {})", s.name(), self.sites));
        format!(
            "alike strikes (uniform-3 step 1, K6 sites) {program:016x}: sites {}, held {}; struck by: {}; top {top}; step 2 gate {}",
            self.sites,
            self.held,
            if by.is_empty() { "none".to_owned() } else { by.join(", ") },
            if self.gate_open() { "open (one reason has half the sites or 10+)" } else { "closed" }
        )
    }
}

static NOTE: OnceLock<fn(u64, &StrikeTally, &str)> = OnceLock::new();

/// Who is told of each program's tally (the offline translate prints it; `cmac-gpu` logs it and
/// keeps the black box's meta). Once; later calls are ignored.
pub fn set_note(note: fn(u64, &StrikeTally, &str)) {
    let _ = NOTE.set(note);
}

/// The programs' last tallies, by hash (a lowering again replaces its program's).
static TALLIES: Mutex<Vec<(u64, StrikeTally)>> = Mutex::new(Vec::new());

/// A program's lowering finished with `tally` (`lower.rs`, a diagnostics build with K6 on it):
/// kept and told, unless it is the same as last time.
pub(crate) fn finished(program: u64, tally: StrikeTally) {
    {
        let mut all = TALLIES.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter_mut().find(|t| t.0 == program) {
            Some(t) if t.1 == tally => return,
            Some(t) => t.1 = tally.clone(),
            None => all.push((program, tally.clone())),
        }
    }
    if let Some(note) = NOTE.get() {
        note(program, &tally, &tally.line(program));
    }
}

thread_local! {
    /// The tally of the lowering running on this thread (`None`: not counting).
    static CURRENT: std::cell::RefCell<Option<StrikeTally>> = const { std::cell::RefCell::new(None) };
}

/// A lowering starts (`lower.rs`, at K6's set-up): counting while `count` (a diagnostics build and
/// K6 takes the program), else not; any earlier lowering's tally is dropped.
pub(crate) fn begin_program(count: bool) {
    CURRENT.set(count.then(StrikeTally::default));
}

/// Whether this thread's lowering counts its K6 sites.
pub(crate) fn counting() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

/// A K6 site of this thread's lowering: held (`None`) or struck for `why`.
pub(crate) fn site(why: Option<Strike>) {
    CURRENT.with_borrow_mut(|t| {
        if let Some(t) = t {
            t.add(why);
        }
    });
}

/// This thread's lowering of `program` finished: its tally kept and told ([`finished`]), if it
/// counted.
pub(crate) fn end_program(program: u64) {
    if let Some(t) = CURRENT.take() {
        finished(program, t);
    }
}

/// Each program's last tally.
pub fn tallies() -> Vec<(u64, StrikeTally)> {
    TALLIES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cfg-3 gate 3: a `b:` list names the headers alone; any other on word names every header;
    /// with the feature not taken out no cap is.
    #[test]
    fn a_block_list_names_the_caps_taken_out() {
        assert_eq!(cap_blocks(Some("b:12,40")), Some(vec![12, 40]));
        assert_eq!(cap_blocks(Some(" b:7 ")), Some(vec![7]));
        assert_eq!(cap_blocks(Some("b:")), Some(vec![]));
        assert_eq!(cap_blocks(Some("1")), None);
        assert_eq!(cap_blocks(None), None);
        assert!(!cap_taken_out(1, 12, CapKind::Abort), "not taken out: every cap stays");
        with_off(&[Feature::LoopCaps], || assert!(cap_taken_out(1, 12, CapKind::Folded), "no list: every cap"));
    }

    /// pipe-3's probe: `k:abort` / `k:folded` name one kind of cap; a `b:` list names headers
    /// whatever their kind; any other on word names every cap.
    #[test]
    fn a_kind_names_the_caps_taken_out() {
        assert_eq!(cap_kind(Some("k:abort")), Some(CapKind::Abort));
        assert_eq!(cap_kind(Some(" k:folded ")), Some(CapKind::Folded));
        assert_eq!(cap_kind(Some("k:other")), None);
        assert_eq!(cap_kind(Some("1")), None);
        assert!(cap_named(Some("k:abort"), 3, CapKind::Abort));
        assert!(!cap_named(Some("k:abort"), 3, CapKind::Folded));
        assert!(cap_named(Some("k:folded"), 3, CapKind::Folded));
        assert!(!cap_named(Some("k:nonsense"), 3, CapKind::Abort), "an unknown kind names no cap");
        assert!(cap_named(Some("b:3"), 3, CapKind::Folded) && !cap_named(Some("b:4"), 3, CapKind::Abort));
        assert!(cap_named(Some("1"), 3, CapKind::Abort) && cap_named(None, 3, CapKind::Folded));
    }

    #[test]
    fn the_switches_are_read_only_offline_in_a_diagnostics_build() {
        let all_on = |_: &str| Some("1".to_owned());
        assert!(taken_out(read_for(false, true), all_on).is_empty(), "a release build: never");
        assert!(taken_out(read_for(true, false), all_on).is_empty(), "in play: never");
        assert!(taken_out(read_for(false, false), all_on).is_empty());
        assert_eq!(taken_out(read_for(true, true), all_on), Feature::ALL.to_vec());
        let one = |n: &str| (n == "CMAC_DIAG_NO_LOOP_CAPS").then(|| "1".to_owned());
        assert_eq!(taken_out(true, one), vec![Feature::LoopCaps]);
        for word in ["", "0", "off", "no", "false"] {
            assert!(taken_out(true, |_| Some(word.to_owned())).is_empty(), "{word:?}");
        }
        // In tests (and so in play) nothing is taken out unless a test says so.
        assert!(Feature::ALL.iter().all(|&f| !off(f)));
        with_off(&[Feature::HeapClamps], || {
            assert!(off(Feature::HeapClamps));
            assert!(!off(Feature::ExecGuards));
        });
        assert!(!off(Feature::HeapClamps));
    }

    #[test]
    fn switches_are_distinct_and_out_of_every_key_list() {
        let mut names: Vec<&str> = Feature::ALL.iter().map(|f| f.switch()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Feature::ALL.len());
        for n in names {
            assert!(n.starts_with("CMAC_DIAG_NO_"), "{n}");
            assert!(!crate::SWITCHES.contains(&n), "{n}: in the keys' switches");
            assert!(!crate::LATER_SWITCHES.contains(&n), "{n}: a later switch");
            assert!(!n.starts_with(super::super::PREFIX), "{n}: not an AMD lane switch");
        }
        assert_eq!(ablation_line(&[]), None);
        let l = ablation_line(&[Feature::LoopCaps, Feature::ExecGuards]).unwrap();
        assert!(l.ends_with("taken out: loop-caps, exec-guards"), "{l}");
    }

    /// Every hook of this file in the translator lies in a `diag` new-work region inside a sibling
    /// region, so no digest takes it (`lib.rs` `diag_lines_are_in_no_digest`).
    #[test]
    fn every_hook_is_in_a_diag_region() {
        let keyed = crate::sources().iter().chain(crate::scoped_sources()).copied();
        let begin = format!("{} {}", crate::NEW_WORK[0], crate::NEW_WORK_DIAG);
        let mut hooks = 0;
        for source in keyed {
            let (mut sibling, mut diag) = (false, false);
            for line in source.lines() {
                let t = line.trim();
                if t == crate::SIBLING[0] {
                    sibling = true;
                } else if t == crate::SIBLING[1] {
                    assert!(!diag, "a sibling region ends inside a diag region");
                    sibling = false;
                } else if t == begin {
                    assert!(sibling, "a diag region outside a sibling region");
                    diag = true;
                } else if t.starts_with(crate::NEW_WORK[0]) {
                    assert!(!diag, "a new-work region begins inside a diag region");
                } else if t == crate::NEW_WORK[1] {
                    diag = false;
                } else if !t.starts_with("//") && t.contains("lower_diag::") {
                    assert!(diag, "a lowering diagnostics hook outside a diag region: {t}");
                    hooks += 1;
                }
            }
        }
        assert!(hooks >= 8, "the hooks are found ({hooks})");
    }

    #[test]
    fn the_tally_counts_names_the_top_reason_and_its_gate() {
        let mut t = StrikeTally::default();
        assert_eq!(t.top(), None);
        assert!(!t.gate_open());
        for _ in 0..40 {
            t.add(Some(Strike::JoinBehindLaneBranch));
        }
        for _ in 0..20 {
            t.add(Some(Strike::LdsInput));
        }
        for _ in 0..12 {
            t.add(Some(Strike::PerLaneSource));
        }
        assert_eq!((t.sites, t.held), (72, 0));
        assert_eq!(t.top(), Some((Strike::JoinBehindLaneBranch, 40)));
        assert!(t.gate_open(), "40 of 72 is over half");
        let l = t.line(0x5cf0_0dc3_9042_edaf);
        assert!(l.contains("5cf00dc39042edaf: sites 72, held 0"), "{l}");
        assert!(l.contains("top join behind a lane branch (40 of 72)"), "{l}");
        // 9 of 30 for one reason, under half and under 10: closed; 10 of 30: open.
        let mut u = StrikeTally::default();
        for k in 0..30 {
            u.add(match k % 3 {
                0 if k < 27 => Some(Strike::Guard),
                1 => Some(Strike::LoopEscape),
                2 => Some(Strike::Other),
                _ => None,
            });
        }
        assert_eq!(u.by[Strike::Guard as usize], 9);
        assert_eq!(u.held, 1);
        assert_eq!(u.top(), Some((Strike::LoopEscape, 10)));
        assert!(u.gate_open());
        u.by[Strike::LoopEscape as usize] = 9;
        u.by[Strike::Other as usize] = 9;
        assert!(!u.gate_open());
        // A tie goes to the first in order.
        assert_eq!(u.top(), Some((Strike::LoopEscape, 9)));
    }

    #[test]
    fn a_lowering_counts_only_when_begun_so() {
        let p = 0xfeed_0000_0000_0002;
        begin_program(false);
        assert!(!counting());
        site(Some(Strike::Guard));
        end_program(p);
        assert!(tallies().iter().all(|t| t.0 != p), "not counting: nothing kept");
        begin_program(true);
        assert!(counting());
        site(Some(Strike::LdsInput));
        site(None);
        end_program(p);
        assert!(!counting());
        let mine: Vec<_> = tallies().into_iter().filter(|t| t.0 == p).map(|t| t.1).collect();
        assert_eq!(mine.len(), 1);
        assert_eq!((mine[0].sites, mine[0].held, mine[0].by[Strike::LdsInput as usize]), (2, 1, 1));
    }

    #[test]
    fn a_lowering_again_replaces_the_programs_tally() {
        let p = 0xfeed_0000_0000_0001;
        let mut a = StrikeTally::default();
        a.add(Some(Strike::Guard));
        finished(p, a.clone());
        a.add(None);
        finished(p, a.clone());
        let mine: Vec<_> = tallies().into_iter().filter(|t| t.0 == p).collect();
        assert_eq!(mine, vec![(p, a)]);
    }
}
