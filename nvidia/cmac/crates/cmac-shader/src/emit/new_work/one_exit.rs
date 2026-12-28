// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Divergent loops with one exit on an AMD card, by program (`CMAC_AMD_ONE_EXIT`; 2026-12-25,
//! the cut plan's P11-K9, "guard-ladder single exit").
//!
//! The per-lane structure (`structure::structure`) gives each lane its own way out of a loop
//! at every place the console takes it out of EXEC. A loop of several such places is a loop of
//! several exits, each with its own exit phis: amdxc's structurizer then builds the flow blocks
//! and the copies (A06: 205 / 259 / 248 in-loop `v_mov` in 982f / 5772 / d997, against 3 / 6 / 4
//! on the console). The console itself runs such a loop as one wave with one exit: a lane that
//! is done only leaves EXEC, every later instruction of the round runs under EXEC, and the wave
//! leaves once EXEC is empty.
//!
//! This switch translates the programs it names in that form: the mask branches
//! ([`crate::structure::Structured::wave_any`]) of their loops are made wave-wide
//! ([`crate::structure::structure_wide`], [`wide_blocks`]), through the translator's existing
//! wave-wide rounds (`emit::widen_with`). A wave-wide branch goes as the console's goes, one
//! decision for the wave (`Lower::wave_wide`); past it EXEC is a guard on every vector
//! instruction (a VGPR write is `select(exec, new, old)`, a store or atomic runs under the
//! guard), as on the console. The loop's way out is then the wave's, one per loop.
//!
//! **Exactness** (no bit the program writes changes): the wave-wide form is the console's own
//! semantics of the same instructions, used as an exact form already (`lane_pairs`, the IEEE
//! retry, `by_hash::Rule::WaveWide`):
//! - one host wave is one console wave on an AMD card (`WaveLaneCountMax` 64; the lowering's
//!   console-lane form declares the console's `WaveSize`, 32 or 64, so a wave32 program runs in
//!   waves of 32), so a wave-wide decision is taken over exactly the console wave's lanes (the
//!   hook refuses a host of 32-lane waves for a wave64 program); [`wide_blocks`]
//!   names only branches the console takes on a lane mask, and the rounds refuse a group barrier
//!   inside a wide region of a group of several waves (`barrier_in_wide`);
//! - a lane out of EXEC runs no store, atomic or output (they are guarded), and each VGPR it
//!   holds keeps its old value through the guarded selects; a lane in EXEC computes the same
//!   operations on the same operands as the per-lane form. So every value a lane writes and
//!   every value it leaves the loop with is the same;
//! - floats: the same operations on the same operands; no fast-maths flag is added;
//! - the iteration limit (`lower::LOOP_LIMIT`, a host guard against data not mirrored yet, not
//!   a console behaviour) counts the wave's rounds in place of the lane's. A wave reaches it only
//!   with a lane still in the loop at the limit (1 << 12 in compute), where the per-lane form
//!   would also abort that lane; only data that already hangs the console's own loop gets there.
//!
//! What it does not prove: what amdxc makes of it (more guarded selects, fewer copies). That is
//! RGA's to show program by program, and only the programs it showed better are named in
//! `docs/environment-variables.md`.
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`). Off unless
//! the switch names programs: `<16 hex digits>[=<form>]`, apart by commas, semicolons or spaces;
//! the form is `loop` (the mask branches inside loops, the default), `exit` (only those that
//! leave a loop or go back to its header: the round's decisions, an if inside the loop stays
//! per lane) or `all` (every mask branch). Since the host wave is the console's, a wave32 console
//! program is declared `WaveSize` 32 in this form (amdxc may pick wave64 for the per-lane form).
//! RGA (gfx1100, 2026-12-25) showed `exit` better only on 982f3cccd5c04294 and
//! d9978c76c746d809. Any word it cannot read turns the whole switch off. A program the form cannot take
//! (a wave-wide round refused, or a wave size other than the console's) is translated as before.
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`, no part bit of
//! its own); its hooks in `emit/mod.rs` and `by_hash.rs` lie in `tune` new-work regions inside
//! sibling regions. A program the switch takes keys its own rules digest with its form and this
//! part's code ([`feed`]); every other program's key, and every key an NVIDIA card makes, stays.
//!
//! Black box: each program taken, or refused, is told to the host's note ([`set_note`]);
//! `cmac-gpu` logs it, records event 986 `one_exit` and keeps the meta `shader.one_exit` /
//! `shader.one_exit.counts`.

use crate::structure::{LaneExit, Structured};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_ONE_EXIT";

/// The rules digest's tag for a program the switch takes ([`feed`]; "ONEEXT" 1).
const TAG: u64 = 0x4f4e_4545_5854_0001;

/// Form: the mask branches inside loops.
pub const FORM_LOOP: u8 = 1;
/// Form: every mask branch of the program.
pub const FORM_ALL: u8 = 2;
/// Form: the mask branches that leave a loop or go back to its header.
pub const FORM_EXIT: u8 = 3;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Nothing (unset, an off word, or a value it cannot read).
    Off,
    /// These programs and their forms (sorted by program, no repeats).
    Programs(Vec<(u64, u8)>),
}

impl Switch {
    /// The form for the program `hash`, if the switch names it.
    pub fn form(&self, hash: u64) -> Option<u8> {
        match self {
            Switch::Off => None,
            Switch::Programs(list) => list
                .binary_search_by_key(&hash, |p| p.0)
                .ok()
                .map(|i| list[i].1),
        }
    }
}

/// A form's word, for the logs.
pub fn form_text(form: u8) -> &'static str {
    match form {
        FORM_LOOP => "loop",
        FORM_ALL => "all",
        FORM_EXIT => "exit",
        _ => "?",
    }
}

/// [`Switch`] for a value of the switch (`None`: unset).
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else {
        return Switch::Off;
    };
    if v.is_empty()
        || ["0", "off", "false", "no"]
            .iter()
            .any(|w| v.eq_ignore_ascii_case(w))
    {
        return Switch::Off;
    }
    let mut list: Vec<(u64, u8)> = Vec::new();
    for item in v
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        let (hash, form) = match item.split_once('=') {
            Some((h, f)) if f.eq_ignore_ascii_case("loop") => (h, FORM_LOOP),
            Some((h, f)) if f.eq_ignore_ascii_case("all") => (h, FORM_ALL),
            Some((h, f)) if f.eq_ignore_ascii_case("exit") => (h, FORM_EXIT),
            Some(_) => return Switch::Off,
            None => (item, FORM_LOOP),
        };
        let hex = hash
            .strip_prefix("0x")
            .or_else(|| hash.strip_prefix("0X"))
            .unwrap_or(hash);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 && h != 0 => {
                // (a program named twice: the first entry stands)
                if !list.iter().any(|p| p.0 == h) {
                    list.push((h, form));
                }
            }
            _ => return Switch::Off,
        }
    }
    list.sort_unstable_by_key(|p| p.0);
    if list.is_empty() {
        Switch::Off
    } else {
        Switch::Programs(list)
    }
}

/// The AMD default (2026-12-26, the cut plan's batch 2 short-track flights): d997 in the exit form (0.019 -> 0.009 ms a frame on both tracks); 982f is left out, its exit form measured +0.027 ms slower.
pub const AMD_DEFAULT: &str = "d9978c76c746d809=exit";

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
        READ.get_or_init(|| parse_with_default(std::env::var(SWITCH).ok().as_deref()))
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

/// The form the program `hash` is translated with, if the switch takes it ([`armed`]).
pub fn takes(hash: u64) -> Option<u8> {
    // (2026-12-28, to-do 11: a tuned scope's one-exit knob for this program, AMD only)
    if let Some(form) = crate::emit::tune::one_exit_here(hash) {
        return Some(form);
    }
    if hash == 0 || !armed() {
        return None;
    }
    switch().form(hash)
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag, the form and the
/// tuning part's code, only for a program the switch takes; nothing (and the digest as it was)
/// for every other program.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    let Some(form) = takes(hash) else {
        return false;
    };
    f.u64(TAG);
    f.u8(form);
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

// ---- the branches made wave-wide ----

fn succs(e: &LaneExit) -> Vec<usize> {
    match *e {
        LaneExit::Jump(t) => vec![t],
        LaneExit::Branch { taken, not_taken, .. } => vec![taken, not_taken],
        LaneExit::End | LaneExit::Indirect => Vec::new(),
    }
}

/// Per block, whether it lies in the body of some loop of `exits` (a natural loop of a back edge
/// found from block 0; the control flow is reducible).
pub(crate) fn in_loops(exits: &[LaneExit]) -> Vec<bool> {
    let mut body = vec![false; exits.len()];
    for (_, l) in loops(exits) {
        for (b, s) in l.into_iter().enumerate() {
            body[b] |= s;
        }
    }
    body
}

/// Each back edge's loop: its header and, per block, whether the block is in its body.
fn loops(exits: &[LaneExit]) -> Vec<(usize, Vec<bool>)> {
    let n = exits.len();
    let mut preds = vec![Vec::new(); n];
    for (b, e) in exits.iter().enumerate() {
        for s in succs(e) {
            if s < n {
                preds[s].push(b);
            }
        }
    }
    // Depth-first from block 0: an edge to a block on the stack is a back edge.
    let (mut state, mut back) = (vec![0u8; n], Vec::new());
    if n > 0 {
        let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
        state[0] = 1;
        while let Some(&mut (b, ref mut k)) = stack.last_mut() {
            let s = succs(&exits[b]);
            if *k < s.len() {
                let t = s[*k];
                *k += 1;
                if t >= n {
                    continue;
                }
                match state[t] {
                    0 => {
                        state[t] = 1;
                        stack.push((t, 0));
                    }
                    1 => back.push((b, t)),
                    _ => {}
                }
            } else {
                state[b] = 2;
                stack.pop();
            }
        }
    }
    back.into_iter()
        .map(|(latch, header)| {
            let mut seen = vec![false; n];
            seen[header] = true;
            let mut work = vec![latch];
            while let Some(b) = work.pop() {
                if std::mem::replace(&mut seen[b], true) {
                    continue;
                }
                work.extend(preds[b].iter().copied());
            }
            for (b, s) in seen.iter_mut().enumerate() {
                *s &= state[b] != 0;
            }
            (header, seen)
        })
        .collect()
}

/// Per block, whether its branch leaves a loop it is in or goes back to that loop's header:
/// the decisions that end or go on with a round.
pub(crate) fn exits_or_latches(exits: &[LaneExit]) -> Vec<bool> {
    let mut out = vec![false; exits.len()];
    for (header, body) in loops(exits) {
        for (b, e) in exits.iter().enumerate() {
            if body[b] && succs(e).into_iter().any(|s| s >= body.len() || !body[s] || s == header) {
                out[b] = true;
            }
        }
    }
    out
}

/// The blocks whose closing branch the form makes wave-wide: every branch the console takes on
/// a lane mask ([`Structured::wave_any`]), inside a loop for [`FORM_LOOP`], anywhere for
/// [`FORM_ALL`], and for [`FORM_EXIT`] only those inside a loop that leave it or go back to its
/// header ([`exits_or_latches`]). Sorted.
pub fn wide_blocks(st: &Structured, form: u8) -> Vec<usize> {
    let keep = match form {
        FORM_EXIT => exits_or_latches(&st.exits),
        _ => in_loops(&st.exits),
    };
    (0..st.exits.len())
        .filter(|&b| st.wave_any.get(b).copied().flatten().is_some())
        .filter(|&b| matches!(st.exits[b], LaneExit::Branch { .. }))
        .filter(|&b| form == FORM_ALL || keep[b])
        .collect()
}

// ---- the black box ----

/// What happened to one program the switch names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Translated in the one-exit form, with this many branches wave-wide.
    Taken { wide: u32 },
    /// Translated as before: no mask branch to widen, or the form refused (a round's error or a
    /// wave size other than the console's).
    Kept { wide: u32 },
}

/// One program the switch names, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneExitNote {
    /// The program's hash.
    pub program: u64,
    /// Its form ([`form_text`]).
    pub form: u8,
    pub outcome: Outcome,
    /// [`counts`] with this program counted (in place of its earlier lowering).
    pub counts: OneExitCounts,
}

/// The programs named since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OneExitCounts {
    /// Programs translated in the one-exit form.
    pub taken: u64,
    /// Programs kept as before.
    pub kept: u64,
    /// Branches made wave-wide over the taken programs.
    pub wide: u64,
}

static NOTE: OnceLock<fn(&OneExitNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&OneExitNote)) {
    let _ = NOTE.set(note);
}

static SEEN: Mutex<Option<HashMap<u64, Outcome>>> = Mutex::new(None);

/// The counts so far.
pub fn counts() -> OneExitCounts {
    let guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    tally(guard.as_ref())
}

/// Each program named, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, Outcome)> {
    let guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, Outcome)> =
        guard.as_ref().map(|m| m.iter().map(|(&h, &o)| (h, o)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

fn tally(seen: Option<&HashMap<u64, Outcome>>) -> OneExitCounts {
    let mut c = OneExitCounts::default();
    for o in seen.into_iter().flat_map(|m| m.values()) {
        match *o {
            Outcome::Taken { wide } => {
                c.taken += 1;
                c.wide += u64::from(wide);
            }
            Outcome::Kept { .. } => c.kept += 1,
        }
    }
    c
}

/// Takes in one program's outcome; the note hears of a first lowering or a changed one.
pub(in crate::emit) fn survey(program: u64, form: u8, outcome: Outcome) {
    let (news, counts) = {
        let mut guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        let news = map.insert(program, outcome) != Some(outcome);
        (news, tally(Some(map)))
    };
    if news && let Some(note) = NOTE.get() {
        note(&OneExitNote {
            program,
            form,
            outcome,
            counts,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-26: unset is the AMD default (d997 in the exit form, 982f not named); any value set wins.
    #[test]
    fn unset_is_the_amd_default_and_a_value_wins() {
        let d = parse_with_default(None);
        assert_eq!(d, Switch::Programs(vec![(0xd997_8c76_c746_d809, FORM_EXIT)]));
        assert_eq!(parse_with_default(Some("982f3cccd5c04294")), parse(Some("982f3cccd5c04294")));
        for off in ["0", "off", ""] {
            assert_eq!(parse_with_default(Some(off)), Switch::Off, "{off:?}");
        }
        assert!(!from_default(), "tests run on with_switch's switch");
    }

    #[test]
    fn the_switch_reads_programs_and_forms_and_nothing_else() {
        assert_eq!(parse(None), Switch::Off);
        assert_eq!(parse(Some("off")), Switch::Off);
        assert_eq!(parse(Some("")), Switch::Off);
        assert_eq!(
            parse(Some("d9978c76c746d809, 982f3cccd5c04294=all;577248728544d74b=loop")),
            Switch::Programs(vec![
                (0x5772_4872_8544_d74b, FORM_LOOP),
                (0x982f_3ccc_d5c0_4294, FORM_ALL),
                (0xd997_8c76_c746_d809, FORM_LOOP),
            ])
        );
        // (a short hash, an unknown form: the whole value is off)
        assert_eq!(parse(Some("982f3cccd5c04294,982f")), Switch::Off);
        assert_eq!(parse(Some("982f3cccd5c04294=ladder")), Switch::Off);
        assert_eq!(parse(Some("0000000000000000")), Switch::Off);
    }

    #[test]
    fn never_armed_on_another_makers_card() {
        let s = parse(Some("982f3cccd5c04294"));
        assert!(armed_for(true, &s));
        assert!(!armed_for(false, &s));
        assert!(!armed_for(true, &Switch::Off));
    }

    #[test]
    fn only_a_named_program_is_taken_and_keyed() {
        let h = 0x982f_3ccc_d5c0_4294;
        // Off (every test thread's default, as an unset switch or another maker's card): nothing.
        assert_eq!(takes(h), None);
        let mut f = crate::emit::by_hash::Feed::for_tests();
        assert!(!feed(h, &mut f));
        with_switch(parse(Some("982f3cccd5c04294=exit")), || {
            assert_eq!(takes(h), Some(FORM_EXIT));
            assert_eq!(takes(0xd997_8c76_c746_d809), None);
            let mut f = crate::emit::by_hash::Feed::for_tests();
            assert!(feed(h, &mut f));
            assert!(!feed(0xd997_8c76_c746_d809, &mut f));
        });
    }

    #[test]
    fn loop_bodies_are_the_natural_loops() {
        use crate::structure::Bool;
        let br = |taken, not_taken| LaneExit::Branch {
            when: Bool::TRUE,
            taken,
            not_taken,
        };
        // 0 -> 1 (header) -> 2 -> {3, 4}; 3 -> {1 (latch back), 5}; 4 -> 5 (an early exit);
        // 5 -> end.
        let exits = vec![LaneExit::Jump(1), LaneExit::Jump(2), br(3, 4), br(1, 5), LaneExit::Jump(5), LaneExit::End];
        assert_eq!(in_loops(&exits), vec![false, true, true, true, false, false]);
        // The early exit (2) and the latch (3) end or go on with a round; the header does not.
        assert_eq!(exits_or_latches(&exits), vec![false, false, true, true, false, false]);
        // No back edge: no loop.
        let straight = vec![br(1, 2), LaneExit::Jump(2), LaneExit::End];
        assert_eq!(in_loops(&straight), vec![false; 3]);
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
