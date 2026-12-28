// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Scalar reads at the console's scalar-load sites on an AMD card, by program
//! (`CMAC_AMD_SCALAR_READS`; 2026-12-25, the cut plan's P11-K6, plan step 3.14).
//!
//! The console reads a buffer with `s_buffer_load_dword*` at an offset in a scalar register.
//! The structurer gives every lane its own copy of the scalar registers (`alike.rs`), so the
//! lowering's address is a per-lane value, and where it passes a join behind a branch the lanes
//! took differently (or a value the host compiler cannot see through) the host compiler cannot
//! prove it the same in every lane: it emits a per-lane `buffer_load` (VMEM, a VGPR per dword,
//! `vmcnt` waits) where the console had one scalar load. In the local-light gathers
//! (GatherRaymarchedLocalLightsClassified*, 9c15f00bc28065f6 first) RGA counts 53 such per-lane
//! loads against none on the console.
//!
//! Where [`super::alike`] proves every console scalar the address is made of (the load's
//! `soffset` register and its descriptor's computed offset, `Source::Built`'s `dynamic`) the
//! same in every lane of the console wave at the load's block, the lowering reads the address
//! through `waveReadLaneFirst` (`lower.rs` `smem`), so the host compiler sees a wave-uniform
//! address and may use a scalar load.
//!
//! Exact, the same value in every lane that runs the load:
//! - it is taken only where one host wave is one console wave (`lower.rs`: no exchange, no
//!   halves, no local waves, a compute program whose declared wave is the
//!   console's or a wave32 console wave on a host of 32-lane waves, as `UNIFORM_FIRST`'s own
//!   test), so the lanes the host runs at the load are lanes of that one console wave in that
//!   block;
//! - `alike`'s contract ([`super::alike::Alike::holds`]): a value it holds at block `b` is the
//!   same in every lane of the console wave that reads it in `b`, from the same round of every
//!   loop around its writer. Every console value the address is made of is held at the load's
//!   block; the rest of the address is constants of the code and the host's root words (the
//!   view bias, the same for the whole dispatch). So the address is one value `a` in every
//!   lane that runs the load, and `waveReadLaneFirst(a) = a` for any non-empty set of running
//!   lanes (code runs only with a lane running). The load reads the same bytes in every lane as
//!   before and writes the same registers; nothing else in the program changes;
//! - a value `alike` does not hold, a constant address (already uniform) and every load of
//!   another kind keep their stock lowering. It never removes a first-lane read (that is
//!   `UNIFORM_FIRST`'s, off on AMD's `0x7f`), so no other first-lane read of the program moves.
//!
//! What it does not prove: what amdxc makes of it (a scalar load, or the per-lane one still).
//! That is RGA's to show program by program; only the programs it showed better are named on the
//! switch (`docs/environment-variables.md`).
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`). Off unless
//! the switch names programs: 16 hex digits each, apart by commas, semicolons or spaces. Unset,
//! empty, `0`, `off`, `false`, `no` or any word it cannot read: off.
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`, no part bit of
//! its own: the bits are all taken); its hooks in `emit/mod.rs`, `lower.rs` and `by_hash.rs` lie
//! in `tune` new-work regions inside sibling regions. A program the switch takes keys its own
//! rules digest with this file's tag, the tuning part's code and `alike.rs` ([`feed`]); every
//! other program's key, and every key an NVIDIA card makes, stays as it was.
//!
//! Black box: each program it takes is told to the host's note ([`set_note`]) with its scalar
//! loads at a computed address, how many read the address through the first lane and how many
//! were left; `cmac-gpu` logs it, records event 987 `amd_scalar_reads` and keeps the meta
//! `shader.amd_scalar_reads` / `shader.amd_scalar_reads.counts`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_SCALAR_READS";

/// The rules digest's tag for a program the switch takes ([`feed`]; "SCLRD" 1).
const TAG: u64 = 0x5343_4c52_4400_0001;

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
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
            // (a short hash or a word it cannot read: the whole value is off, never a guess)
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

/// Whether the switch is armed in this process: an AMD host and the switch not off. (In tests
/// the switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the program `hash` is translated with first-lane scalar reads ([`armed`], and the
/// switch names it).
pub fn takes(hash: u64) -> bool {
    // (2026-12-28, to-do 11: a tuned scope's uniform-reads knob for this program, AMD only)
    if let Some(on) = crate::emit::tune::scalar_reads_here(hash) {
        return on;
    }
    hash != 0 && armed() && switch().names(hash)
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag, the tuning part's
/// code (this file and its hooks) and `alike.rs`, only for a program the switch takes; nothing
/// (and the digest as it was) for every other program.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("../alike.rs")).as_bytes()).as_bytes());
    true
}

// ---- the black box ----

/// What one lowering of a program did at its scalar buffer loads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScalarReadCounts {
    /// `s_buffer_load_dword*` lowered at an address the code computes (not a constant).
    pub sites: u32,
    /// Of those, read through the first lane (every console value of the address alike there).
    pub first_lane: u32,
    /// Of those, left as they were (a value `alike` does not hold there).
    pub left: u32,
    /// Whether `alike` ran at all for the program (false: no proof, every site left).
    pub proved: bool,
}

/// The programs taken since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScalarReadTotals {
    pub programs: u64,
    pub sites: u64,
    pub first_lane: u64,
    pub left: u64,
}

/// One program taken, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScalarReadNote {
    pub program: u64,
    pub counts: ScalarReadCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: ScalarReadTotals,
}

static NOTE: OnceLock<fn(&ScalarReadNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&ScalarReadNote)) {
    let _ = NOTE.set(note);
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, ScalarReadCounts>,
    totals: ScalarReadTotals,
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell.
    fn take(&mut self, program: u64, c: ScalarReadCounts) -> bool {
        let t = &mut self.totals;
        match self.seen.insert(program, c) {
            Some(was) if was == c => return false,
            Some(was) => {
                t.sites -= u64::from(was.sites);
                t.first_lane -= u64::from(was.first_lane);
                t.left -= u64::from(was.left);
            }
            None => t.programs += 1,
        }
        t.sites += u64::from(c.sites);
        t.first_lane += u64::from(c.first_lane);
        t.left += u64::from(c.left);
        true
    }
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> ScalarReadTotals {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.totals).unwrap_or_default()
}

/// Each program taken, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, ScalarReadCounts)> {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, ScalarReadCounts)> =
        guard.as_ref().map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

/// A program's lowering, as `lower.rs` finished it: counted, and told when it is news.
pub(crate) fn survey(program: u64, counts: ScalarReadCounts) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, counts) {
            return;
        }
        s.totals
    };
    if let Some(note) = NOTE.get() {
        note(&ScalarReadNote { program, counts, totals });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: u64 = 0x9c15_f00b_c280_65f6;

    #[test]
    fn the_switch_names_programs_and_anything_else_is_off() {
        assert_eq!(parse(None), Switch::Off);
        for off in ["", " ", "0", "off", "NO", "false"] {
            assert_eq!(parse(Some(off)), Switch::Off, "{off:?}");
        }
        assert_eq!(parse(Some("9c15f00bc28065f6, 0x6697dff15287e544;9c15f00bc28065f6")), Switch::Programs(vec![0x6697_dff1_5287_e544, P]));
        // a short hash, a word that is no number, the zero hash, `1`: the whole value is off
        for bad in ["9c15", "9c15f00bc28065f6,x", "0000000000000000", "1", "all"] {
            assert_eq!(parse(Some(bad)), Switch::Off, "{bad:?}");
        }
        assert!(parse(Some("9c15f00bc28065f6")).names(P));
        assert!(!parse(Some("9c15f00bc28065f6")).names(P + 1));
    }

    #[test]
    fn only_an_amd_host_is_armed() {
        let on = parse(Some("9c15f00bc28065f6"));
        assert!(armed_for(true, &on));
        assert!(!armed_for(false, &on), "never on another maker's card");
        assert!(!armed_for(true, &Switch::Off));
    }

    #[test]
    fn unset_takes_nothing_and_keys_nothing() {
        assert!(!takes(P));
        let mut f = crate::emit::by_hash::Feed::for_tests();
        assert!(!feed(P, &mut f));
        with_switch(parse(Some("9c15f00bc28065f6")), || {
            assert!(takes(P));
            assert!(!takes(P + 1));
            let mut f = crate::emit::by_hash::Feed::for_tests();
            assert!(feed(P, &mut f));
            let mut g = crate::emit::by_hash::Feed::for_tests();
            assert!(!feed(P + 1, &mut g));
        });
    }

    #[test]
    fn a_later_lowering_replaces_the_programs_counts() {
        let mut s = Survey::default();
        let a = ScalarReadCounts { sites: 10, first_lane: 6, left: 4, proved: true };
        assert!(s.take(P, a));
        assert!(!s.take(P, a), "the same numbers again are no news");
        let b = ScalarReadCounts { sites: 10, first_lane: 8, left: 2, proved: true };
        assert!(s.take(P, b));
        assert_eq!(s.totals, ScalarReadTotals { programs: 1, sites: 10, first_lane: 8, left: 2 });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
