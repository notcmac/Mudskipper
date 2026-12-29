// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! 2026-12-28 (the translator plan's phase 3b, RDNA 3 forms, item 1: the wave size per program;
//! `CMAC_AMD_XR3B_WAVE`). An AMD host only, off unless the switch names the program (or says
//! `all`).
//!
//! A compute program the console ran in waves of 32 declares no `WaveSize` when it has no code
//! that reads other lanes and no one-wave group memory (`lower.rs`, the compute block): the driver
//! then picks the size, and for a group of more than 32 threads the AMD driver picks 64 (189 of
//! 189 such programs [measured, cut plan K14]). One host wave then holds two console waves, and
//! the driver allocates registers for 64 lanes (982f: 89 VGPRs at wave32 on the console, 136 at
//! wave64 here; 8cb2: 48 and 141). This form declares the console's own wave, 32, for such a
//! program, before the body is lowered, so the lowering's group shape and thread ids follow it
//! (`Shader::flat_group`: an 8x8 group is declared as one row of 64 and each thread takes its
//! place from its flat index, the path the console-lane wave32 programs take already).
//!
//! **Exactness** (no bit the program writes changes): the lowering declared no size because the
//! program has no width-dependent code (no lane reads, permutes, DPP, `v_mbcnt`, lane masks as
//! numbers or wave-wide branches; `console_lanes`), so each lane computes the same values at
//! either width; per-lane float operations do not depend on the wave. The only wave operation such
//! a program can hold is a first-lane read (`v_readfirstlane_b32`), which at wave32 reads the
//! console wave's own first lane (at wave64 it reads the first lane of two console waves, the same
//! only where the value is alike over both): the form is the console's arrangement, at least as
//! exact as today's. Group memory and barriers are the console's (its group was two waves of 32);
//! a program whose threads hand each other data through memory keeps its globally coherent views
//! (`CMAC_COHERENT_VIEWS`, on on AMD), which is what two waves on the two CUs of a WGP need.
//! Refused (translated as before): not a compute program, a console wave of 64, a size the
//! lowering declared already, a group of at most 32 threads (the driver picks 32 already) or not a
//! whole number of 32-lane waves, and a host whose widest wave is not 64.
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`); its hook in
//! `lower.rs` lies in an existing `tune` new-work region, its feed in `rules_for`'s. A program the
//! switch takes keys its own rules digest with the tag and this part's code ([`feed`]); every
//! other program's key, and every key on another maker's card, stays.
//!
//! Black box: each program the switch takes is told to the host's note ([`set_note`]): `cmac-gpu`
//! logs it, a `log_event` (target `cmac_shader::console_wave`) and the meta
//! `shader.amd_xr3b_wave` / `shader.amd_xr3b_wave.counts`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_XR3B_WAVE";

/// The rules digest's tag for a program the switch takes ([`feed`]; "XR3BWV" 1).
const TAG: u64 = 0x5852_3342_5756_0001;

/// The console's wave this form declares.
const CONSOLE_WAVE: u32 = 32;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Nothing (unset, an off word, or a value it cannot read).
    Off,
    /// Every program (`all`).
    All,
    /// These programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the switch names the program `hash`.
    pub fn names(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::All => hash != 0,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset). A short hash or any word it cannot read
/// turns it off.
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
    let mut list: Vec<u64> = Vec::new();
    for item in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = item.strip_prefix("0x").or_else(|| item.strip_prefix("0X")).unwrap_or(item);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => list.push(h),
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

/// Whether the program `hash` is translated with the form ([`armed`] and named).
pub fn takes(hash: u64) -> bool {
    hash != 0 && armed() && switch().names(hash)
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

// ---- the decision ----

/// Why a program the switch takes keeps the lowering's wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Not a compute program (the driver ignores the tag on a pixel program; mesh and vertex
    /// programs never declare one).
    NotCompute,
    /// The console ran it in waves of 64.
    ConsoleWave64,
    /// The lowering declared a size already (code tied to the console's wave).
    Declared,
    /// A group of at most 32 threads (one wave of 32 already), or not a whole number of 32-lane
    /// waves.
    Group,
    /// The host's widest wave is not 64.
    Host,
}

impl Kept {
    /// The reason's code (the black box's word).
    pub fn code(self) -> u64 {
        match self {
            Kept::NotCompute => 1,
            Kept::ConsoleWave64 => 2,
            Kept::Declared => 3,
            Kept::Group => 4,
            Kept::Host => 5,
        }
    }

    /// The reason, for the logs.
    pub fn words(self) -> &'static str {
        match self {
            Kept::NotCompute => "not a compute program",
            Kept::ConsoleWave64 => "a console wave of 64",
            Kept::Declared => "a wave size declared already",
            Kept::Group => "a group of one wave of 32 or less, or not whole waves of 32",
            Kept::Host => "a host whose widest wave is not 64",
        }
    }
}

/// The wave the program declares under the form: the console's 32, or why not. `compute` a
/// compute program (no mesh, no pixel), `console_wave64` the console's wave, `declared` the
/// lowering's own declaration, `threads` the group, `host_max_wave` the host's widest wave. Pure.
pub fn decide(compute: bool, console_wave64: bool, declared: Option<u32>, threads: [u32; 3], host_max_wave: u32) -> Result<u32, Kept> {
    let group: u64 = threads.iter().map(|&t| u64::from(t)).product();
    if !compute {
        Err(Kept::NotCompute)
    } else if console_wave64 {
        Err(Kept::ConsoleWave64)
    } else if declared.is_some() {
        Err(Kept::Declared)
    } else if group <= u64::from(CONSOLE_WAVE) || group % u64::from(CONSOLE_WAVE) != 0 {
        Err(Kept::Group)
    } else if host_max_wave != 64 {
        Err(Kept::Host)
    } else {
        Ok(CONSOLE_WAVE)
    }
}

// ---- the black box ----

/// One program the switch takes, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsoleWaveNote {
    /// The program's hash.
    pub program: u64,
    /// The declared wave, or why the lowering's stands.
    pub outcome: Result<u32, Kept>,
    /// [`counts`] with this program counted (in place of its earlier lowering).
    pub counts: ConsoleWaveCounts,
}

/// The programs the switch took since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleWaveCounts {
    /// Programs declared at the console's wave.
    pub declared: u64,
    /// Programs kept as the lowering made them.
    pub kept: u64,
}

static NOTE: OnceLock<fn(&ConsoleWaveNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&ConsoleWaveNote)) {
    let _ = NOTE.set(note);
}

static SEEN: Mutex<Option<HashMap<u64, Result<u32, Kept>>>> = Mutex::new(None);

/// The counts so far.
pub fn counts() -> ConsoleWaveCounts {
    let guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    tally(guard.as_ref())
}

/// Each program taken, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, Result<u32, Kept>)> {
    let guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<_> = guard.as_ref().map(|m| m.iter().map(|(&h, &o)| (h, o)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p: &(u64, _)| p.0);
    list
}

fn tally(seen: Option<&HashMap<u64, Result<u32, Kept>>>) -> ConsoleWaveCounts {
    let mut c = ConsoleWaveCounts::default();
    for o in seen.into_iter().flat_map(|m| m.values()) {
        match o {
            Ok(_) => c.declared += 1,
            Err(_) => c.kept += 1,
        }
    }
    c
}

/// Takes in one program's outcome; the note hears of a first lowering or a changed one. With
/// `all`, a program refused as not compute or as a console wave of 64 is not counted (every
/// pixel program would be).
pub(in crate::emit) fn survey(program: u64, outcome: Result<u32, Kept>) {
    if *switch() == Switch::All && matches!(outcome, Err(Kept::NotCompute | Kept::ConsoleWave64 | Kept::Declared)) {
        return;
    }
    let (news, counts) = {
        let mut guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        let news = map.insert(program, outcome) != Some(outcome);
        (news, tally(Some(map)))
    };
    if news && let Some(note) = NOTE.get() {
        note(&ConsoleWaveNote { program, outcome, counts });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_all_or_programs_and_nothing_else() {
        assert_eq!(parse(None), Switch::Off);
        for off in ["", "0", "off", "OFF", "no", "false"] {
            assert_eq!(parse(Some(off)), Switch::Off, "{off:?}");
        }
        assert_eq!(parse(Some("all")), Switch::All);
        assert_eq!(
            parse(Some("982f3cccd5c04294, 8cb27ccf2d50c606;982f3cccd5c04294")),
            Switch::Programs(vec![0x8cb2_7ccf_2d50_c606, 0x982f_3ccc_d5c0_4294])
        );
        // (a short hash, a word, a zero hash: the whole value is off)
        assert_eq!(parse(Some("982f3cccd5c04294,982f")), Switch::Off);
        assert_eq!(parse(Some("982f3cccd5c04294=exit")), Switch::Off);
        assert_eq!(parse(Some("0000000000000000")), Switch::Off);
    }

    #[test]
    fn never_armed_on_another_makers_card() {
        let s = parse(Some("982f3cccd5c04294"));
        assert!(armed_for(true, &s));
        assert!(!armed_for(false, &s));
        assert!(!armed_for(false, &Switch::All));
        assert!(!armed_for(true, &Switch::Off));
    }

    #[test]
    fn only_a_named_program_is_taken_and_keyed() {
        let h = 0x982f_3ccc_d5c0_4294;
        assert!(!takes(h));
        let mut f = crate::emit::by_hash::Feed::for_tests();
        assert!(!feed(h, &mut f));
        with_switch(parse(Some("982f3cccd5c04294")), || {
            assert!(takes(h));
            assert!(!takes(0x8cb2_7ccf_2d50_c606));
            let mut f = crate::emit::by_hash::Feed::for_tests();
            assert!(feed(h, &mut f));
            assert!(!feed(0x8cb2_7ccf_2d50_c606, &mut f));
        });
        with_switch(Switch::All, || {
            assert!(takes(h) && takes(0x8cb2_7ccf_2d50_c606));
            assert!(!takes(0));
        });
    }

    /// Only an undeclared console-wave32 compute program of whole 32-lane waves over one wave, on a
    /// host whose widest wave is 64, is declared 32.
    #[test]
    fn the_console_wave_is_declared_only_where_nothing_depends_on_the_width() {
        assert_eq!(decide(true, false, None, [8, 8, 1], 64), Ok(32));
        assert_eq!(decide(true, false, None, [64, 1, 1], 64), Ok(32));
        assert_eq!(decide(true, false, None, [16, 16, 1], 64), Ok(32));
        assert_eq!(decide(false, false, None, [8, 8, 1], 64), Err(Kept::NotCompute));
        assert_eq!(decide(true, true, None, [8, 8, 1], 64), Err(Kept::ConsoleWave64));
        assert_eq!(decide(true, false, Some(32), [8, 8, 1], 64), Err(Kept::Declared));
        assert_eq!(decide(true, false, Some(64), [8, 8, 1], 64), Err(Kept::Declared));
        assert_eq!(decide(true, false, None, [8, 4, 1], 64), Err(Kept::Group));
        assert_eq!(decide(true, false, None, [6, 7, 1], 64), Err(Kept::Group));
        assert_eq!(decide(true, false, None, [8, 8, 1], 32), Err(Kept::Host));
        assert_eq!(decide(true, false, None, [8, 8, 1], 0), Err(Kept::Host));
        let codes: Vec<u64> = [Kept::NotCompute, Kept::ConsoleWave64, Kept::Declared, Kept::Group, Kept::Host].map(Kept::code).to_vec();
        assert_eq!(codes, vec![1, 2, 3, 4, 5]);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
