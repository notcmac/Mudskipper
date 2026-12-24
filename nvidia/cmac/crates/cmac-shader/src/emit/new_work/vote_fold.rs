// cmac-key:sibling-begin
// cmac-key:new-work-begin vote-fold
//! The wave-vote fold on an AMD card (`CMAC_VOTE_FOLD`; 2026-12-23, lighting fix #4 of
//! `research/one-engine/lighting-2/deep/final.md`, design-biggest D2).
//!
//! A console branch the whole wave takes as one (`s_cbranch_vccz` and the like, the structurer's
//! `wide` branches) is lowered, where the host's wave is the console's, as the wave's own vote:
//! `waveAllTrue(mine)` or `waveAnyTrue(mine)` of the lane's condition (`Lower::wave_wide`). A
//! vote is a convergent call, which the host compiler may not thread or duplicate: in the big
//! lighting program the joins in front of the 9 votes stay mega-joins of 179-222 predecessors,
//! where its structurer builds the edge-id ladders, copy blocks and first-lane reads that
//! spill.
//!
//! Where [`super::alike`] proves the condition's every atom the same in every lane of the
//! console wave at the branch, this emits the condition itself, a plain branch.
//!
//! Exact, the same values on every input the fold touches:
//! - the fold is taken only on the path `wave_wide` already takes with no exchange, no halves,
//!   the console's lanes and console mask data: one host wave is exactly one console wave, so
//!   the vote's active set is the console wave's running lanes;
//! - `alike`'s contract (`alike.rs`, [`super::alike::Alike::holds`]): a value it holds is the
//!   same in every lane of the console wave that reads it at that block, from the same round of
//!   every loop around its writer. The condition is a function of its atoms
//!   ([`crate::structure::Atom`]); every atom must be a compare's lane bit or an SCC value that
//!   `alike` holds ([`condition_alike`]): an EXEC phi, an opaque or constant mask, a quad atom
//!   is never taken. The compare's own EXEC is part of the condition (`structure.rs`: a
//!   compare's mask is `exec & Lane`), so it is held to the same rule;
//! - so `mine` is one value `c` in every running lane, and code runs only with a lane running:
//!   `waveAllTrue(c) = waveAnyTrue(c) = c`. The branch goes the same way in every lane as
//!   before, and nothing else in the program changes (the shader's flags and `WaveSize` stay).
//! - `alike` judges the wide branches as taken together (`st.wide`), which the fold keeps: the
//!   first lane to see a different condition would need an earlier value not alike, which the
//!   greatest fixed point has struck already (`alike.rs`'s module comment).
//!
//! AMD only: [`armed`] needs the host to be AMD's (`lower::host_is_amd`); an NVIDIA card never
//! computes the proof nor folds. Off unless the switch names it: `CMAC_VOTE_FOLD=1` folds in
//! every program it can, `CMAC_VOTE_FOLD=39f0e9aeb156a61c,...` (program hashes, as `by_hash` and
//! the logs name them) only in those; unset, empty, `0`, `off`, `false`, `no` or an unreadable
//! value: off. Held in `NOT_YET_ON_AMD` too (`cmac-hle` `settings::groups`).
//!
//! Keys: this file is a new-work source of its own part (`NewWorkPart::VoteFold`); the lines
//! it adds to `lower.rs` lie in new-work regions tagged `vote-fold` inside sibling regions, so
//! no stock, sibling, feature or other part's digest moves. While it is armed, [`key`] (its code,
//! `alike.rs`'s code and the switch's programs) goes into the shader cache's keys.
//!
//! Black box: each program it surveys is told to the host's note ([`set_note`]), with its wave
//! votes and how many fold, again only when a later lowering of it (a retry) changes those, and
//! the totals count each program's latest lowering; `cmac-gpu` logs it, records a `log_event`
//! and keeps the meta `shader.vote_fold` / `shader.vote_fold.counts`.
//!
//! Plan (`AGENTS.md`: "becomes default or removed"): `CMAC_VOTE_FOLD` stays a by-hash tester
//! switch until the RGA gate on `39f0e9aeb156a61c` (more than 30% fewer `v_cmp_ne_i32 vcc` and
//! `v_readfirstlane`, and less scratch or fewer VGPRs) and one noon off/on drive with a picdiff
//! pass; then `1` becomes the AMD default (its line leaves `NOT_YET_ON_AMD`) and the switch is
//! removed two releases later. If the gate fails, the switch and this file are removed.

use crate::ir::Value;
use crate::structure::Atom;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_VOTE_FOLD";

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// No fold (unset, an off word, or a value it cannot read).
    Off,
    /// Every program it can fold.
    All,
    /// Only these programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the fold may run in the program `hash`.
    pub fn takes(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::All => true,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset).
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else { return Switch::Off };
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::Off;
    }
    if ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::All;
    }
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if !hex.is_empty() && hex.len() <= 16 => list.push(h),
            // (one word it cannot read: the whole value is off, never a guess)
            _ => return Switch::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Switch::Off } else { Switch::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation folds).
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
        static SWITCH_READ: OnceLock<Switch> = OnceLock::new();
        SWITCH_READ.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref())).clone()
    }
}

/// Whether the fold is armed in this process: an AMD host and the switch not off. (In tests the
/// switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || super::lower::host_is_amd(), &switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`) with the switch as `switch`: never on
/// another maker's card, whatever the switch says.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the fold runs in the program `hash` ([`armed`], and the switch takes it).
pub(crate) fn takes(hash: u64) -> bool {
    armed() && switch().takes(hash)
}

/// Whether a condition whose atoms are `atoms` is the same in every lane where every value
/// `holds` says is: each atom a compare's lane bit or an SCC value that holds. Any other atom
/// (an EXEC or mask phi, a mask it cannot see into, a constant mask, a quad's) is not.
pub(crate) fn condition_alike(atoms: &[Atom], holds: impl Fn(Value) -> bool) -> bool {
    atoms.iter().all(|atom| match *atom {
        Atom::Uniform(v) | Atom::Lane(v) => holds(v),
        _ => false,
    })
}

/// What the shader cache's keys take in for the fold: `None` unless [`armed`] (the keys are then
/// the ones they were), else its code, `alike.rs`'s and the programs the switch takes.
pub fn key() -> Option<[u8; 32]> {
    armed().then(|| key_for(&switch()))
}

/// [`key`] for the switch as `switch`.
pub fn key_for(switch: &Switch) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac vote fold 1\n");
    hash.update(crate::new_work_code(crate::NewWorkPart::VoteFold));
    hash.update(crate::baseline_code_of(include_str!("../alike.rs")).as_bytes());
    match switch {
        Switch::Off => hash.update(&[0]),
        Switch::All => hash.update(&[1]),
        Switch::Programs(list) => {
            hash.update(&[2]);
            for h in list {
                hash.update(&h.to_le_bytes());
            }
            &mut hash
        }
    };
    *hash.finalize().as_bytes()
}

/// The programs surveyed since the start, and their votes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoteFoldCounts {
    /// Programs the fold looked at (armed, the switch taking them, one host wave a console wave).
    pub programs: u64,
    /// Their wave votes (wide branches).
    pub votes: u64,
    /// Of those, folded to the condition itself.
    pub folded: u64,
}

/// One program the fold looked at, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoteFoldNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    /// Its wave votes.
    pub votes: u32,
    /// Of those, the ones whose condition `alike` proves the same in every lane.
    pub folded: u32,
    /// [`counts`] with this lowering counted (in place of the program's earlier one).
    pub counts: VoteFoldCounts,
}

static NOTE: OnceLock<fn(&VoteFoldNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&VoteFoldNote)) {
    let _ = NOTE.set(note);
}

/// The programs surveyed since the start ([`Survey`]).
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The counts so far.
pub fn counts() -> VoteFoldCounts {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.counts).unwrap_or_default()
}

/// The programs surveyed: each program's latest lowering, and the totals of those.
#[derive(Default)]
struct Survey {
    /// By program hash (not 0): its votes and folds as last lowered.
    seen: HashMap<u64, (u32, u32)>,
    counts: VoteFoldCounts,
}

impl Survey {
    /// Takes in the program `program`'s lowering with `votes` wave votes of which `folded`
    /// fold: whether it is news to tell. A program lowered again (a retry with more of its
    /// branches taken by the whole wave) replaces what its last lowering counted, so the totals
    /// are those of its latest lowering, not its first try's; the same numbers again are no
    /// news. A hash of 0 (outside a translation) is counted each time.
    fn take(&mut self, program: u64, votes: u32, folded: u32) -> bool {
        let before = if program == 0 { None } else { self.seen.insert(program, (votes, folded)) };
        match before {
            Some(was) if was == (votes, folded) => return false,
            Some((v, f)) => {
                self.counts.votes -= u64::from(v);
                self.counts.folded -= u64::from(f);
            }
            None => self.counts.programs += 1,
        }
        self.counts.votes += u64::from(votes);
        self.counts.folded += u64::from(folded);
        true
    }
}

/// The program `program` has `votes` wave votes of which `folded` fold: counted by its latest
/// lowering ([`Survey::take`]) and told whenever that changes what was told.
pub(crate) fn survey(program: u64, votes: u32, folded: u32) {
    let counts = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, votes, folded) {
            return;
        }
        s.counts
    };
    if let Some(note) = NOTE.get() {
        note(&VoteFoldNote { program, votes, folded, counts });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_says_one_or_programs() {
        for off in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("FALSE"), Some("no"), Some("maybe"), Some("39f0,zz")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        for all in ["1", "on", "TRUE", "yes", " 1 "] {
            assert_eq!(parse(Some(all)), Switch::All, "{all}");
        }
        let list = parse(Some("0x39f0e9aeb156a61c, 48e74d16;39f0e9aeb156a61c"));
        assert_eq!(list, Switch::Programs(vec![0x48e7_4d16, 0x39f0_e9ae_b156_a61c]));
        assert!(list.takes(0x39f0_e9ae_b156_a61c) && list.takes(0x48e7_4d16) && !list.takes(0x1234));
        assert!(Switch::All.takes(0) && !Switch::Off.takes(0));
        // (more than 16 hex digits is no program hash)
        assert_eq!(parse(Some("139f0e9aeb156a61c")), Switch::Off);
    }

    /// A program lowered again counts by its latest lowering: the totals are never the first
    /// try's plus the retry's, and the same numbers again are not told twice.
    #[test]
    fn a_program_lowered_again_counts_by_its_latest_lowering() {
        let mut s = Survey::default();
        assert!(s.take(7, 2, 0));
        assert!(s.take(7, 9, 4), "a retry with more wide branches is news");
        assert!(!s.take(7, 9, 4), "the same again is not");
        assert!(s.take(8, 1, 1));
        assert_eq!(s.counts, VoteFoldCounts { programs: 2, votes: 10, folded: 5 });
        assert!(s.take(7, 3, 1), "fewer after all");
        assert_eq!(s.counts, VoteFoldCounts { programs: 2, votes: 4, folded: 2 });
        assert!(s.take(0, 1, 0) && s.take(0, 1, 0), "outside a translation: each time");
        assert_eq!(s.counts, VoteFoldCounts { programs: 4, votes: 6, folded: 2 });
    }

    #[test]
    fn a_condition_is_alike_only_if_every_atom_is_a_held_bit_or_scc() {
        let held = |v: Value| v.0 < 10;
        assert!(condition_alike(&[], held), "a constant condition");
        assert!(condition_alike(&[Atom::Lane(Value(1)), Atom::Uniform(Value(2))], held));
        assert!(!condition_alike(&[Atom::Lane(Value(1)), Atom::Lane(Value(11))], held));
        for other in [Atom::Phi(Value(1)), Atom::Quad(Value(1)), Atom::QuadLive(Value(1)), Atom::Opaque(Value(1), Value(2)), Atom::Constant(5)] {
            assert!(!condition_alike(&[other], held), "{other:?}");
        }
    }

    #[test]
    fn not_armed_off_and_the_key_follows_the_switch() {
        assert!(!armed() && key().is_none(), "off by default");
        for s in [Switch::Off, Switch::All, Switch::Programs(vec![7])] {
            assert!(!armed_for(false, &s), "never on another maker's card: {s:?}");
            assert_eq!(armed_for(true, &s), s != Switch::Off, "{s:?}");
        }
        with_switch(Switch::Programs(vec![7]), || {
            assert!(armed() && takes(7) && !takes(8));
            assert_eq!(key(), Some(key_for(&Switch::Programs(vec![7]))));
        });
        assert_ne!(key_for(&Switch::All), key_for(&Switch::Programs(vec![7])));
        assert_ne!(key_for(&Switch::Programs(vec![7])), key_for(&Switch::Programs(vec![8])));
    }

    /// The pin: the fold's hooks are `vote-fold` regions inside sibling regions of the keyed
    /// sources (`lower.rs` and `emit/mod.rs`, five and one), and taking them out leaves every
    /// stock code (`code_of`) as it is; the AMD code key and an NVIDIA card's new-work key do not
    /// take the fold's part. (`tests/nv_new_work_stock.rs` pins the sibling code without the
    /// new-work lines, `tests/key_baseline.rs` and `tests/rr_raw_stock.rs` the stock keys.)
    #[test]
    fn the_hooks_move_no_stock_or_nvidia_key() {
        const BEGIN: &str = "// cmac-key:new-work-begin vote-fold";
        let strip = |source: &str| -> String {
            let mut inside = false;
            let mut out = String::new();
            for line in source.split_inclusive('\n') {
                inside |= line.trim() == BEGIN;
                if !inside {
                    out.push_str(line);
                }
                inside &= line.trim() != crate::NEW_WORK[1];
            }
            out
        };
        let mut hooks = Vec::new();
        for source in crate::sources() {
            let regions = source.lines().filter(|l| l.trim() == BEGIN).count();
            if regions > 0 {
                hooks.push(regions);
            }
            // every hook line in a sibling region
            let mut sibling = false;
            let mut inside = false;
            for line in source.lines().map(str::trim) {
                sibling |= line == crate::SIBLING[0];
                inside |= line == BEGIN;
                assert!(!inside || sibling, "a vote-fold line outside a sibling region: {line}");
                inside &= line != crate::NEW_WORK[1];
                sibling &= line != crate::SIBLING[1];
            }
            assert_eq!(crate::code_of(source), crate::code_of(&strip(source)));
        }
        hooks.sort_unstable();
        assert_eq!(hooks, [1, 5], "emit/mod.rs's module line; lower.rs's field, survey, field init, fold and test");
        for bits in [0, super::super::NEW_WORK_LDS_TRIM, NewWorkBit::ALL] {
            assert_eq!(super::super::nv_new_work_key_for(true, bits), None);
            assert_eq!(super::super::nv_new_work_key_for(false, bits | NewWorkBit::FOLD), super::super::nv_new_work_key_for(false, bits));
            assert_eq!(super::super::amd_code_key_for(bits | NewWorkBit::FOLD), super::super::amd_code_key_for(bits));
        }
    }

    /// The fold's part's bit and every bit of `emit::set_new_work`'s word.
    struct NewWorkBit;
    impl NewWorkBit {
        const FOLD: u8 = crate::NewWorkPart::VoteFold.bit();
        const ALL: u8 = super::super::NEW_WORK_TRANSLATOR | super::super::NEW_WORK_LIBRARY;
    }

    /// The fold's own file keys its part alone: a new-work source, in no stock or sibling list,
    /// and its digest is no other part's.
    #[test]
    fn this_file_keys_the_vote_fold_alone() {
        let me = include_str!("vote_fold.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let mine = crate::new_work_code(crate::NewWorkPart::VoteFold);
        for part in crate::NewWorkPart::ALL.into_iter().filter(|&p| p != crate::NewWorkPart::VoteFold) {
            assert_ne!(mine, crate::new_work_code(part), "{part:?}");
        }
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
