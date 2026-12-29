// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Guarded-write selects on an AMD card, by program (`CMAC_AMD_GUARD_SELECTS`; 2026-12-25, the
//! cut plan's X7, merging lighting K7/K8 and phase 11 K7/K15).
//!
//! The lowering writes every VGPR a console instruction writes under a lane guard as
//! `select(g, new, old)` (`lower.rs` `write_placed`). An AMD card's pass word (`0x7f`,
//! `emit::AMD_SHADER_OPT`) runs none of the clean-up's passes that take such selects apart. This
//! switch gives one program at a time two ways to do it:
//!
//! 1. **The pass bits** (forms `g`, `s`, `i`; `gs` is all three, the guard side of the tuning's
//!    `OPT_SETS[3]`): the program's pass word is the process word with `GUARDS` (2048, and `DEAD`,
//!    which it needs), `SELECTS` (`1 << 18`) and `INT_RANGE` (128) added
//!    ([`passes_here`], read by `emit::shader_opt` inside the program's translation only). The
//!    passes are the clean-up's own, with their own arguments and tests (`bitcode/opt.rs`); this
//!    file adds no pass code for them.
//! 2. **Same-guard if-regions** (form `if`, [`if_regions`]): in one block, the selects of one guard
//!    `g` (at least [`MIN_SELECTS`]) become phis at the join of `if (g) { ... }`, and the arithmetic
//!    that only feeds their `new` arms moves into the `then` block, so the lanes and waves without
//!    `g` neither compute it nor pay a `v_cndmask` per write. The A04 RGA micro-test measured
//!    144 such selects as 462 VALU / 55 VGPRs and as one if-region 352 VALU / 38 VGPRs.
//!
//! **Exactness of the if-region** (no bit the program writes changes):
//! - The block is split in three, keeping every instruction's operands:
//!   - *before* the branch, every instruction that reads no select of the group (and nothing
//!     read after the join);
//!   - *then*, the moved set `S`: arithmetic only ([`sinkable`]: no store, atomic, barrier,
//!     wave or quad operation, derivative, implicit-derivative sample or handle; a read of memory
//!     only in a block without a write), each read only by other members of `S` or as the `new`
//!     arm of a select of the group;
//!   - *after* the join, the rest: what reads a select of the group, and every ordered
//!     instruction (memory, wave, barrier, output) from the first one that has to go after.
//! - Where `g` holds, the phi takes the `then` edge's value: the select's `new` arm, computed
//!   from the same operands in the same order (a select of the group that `S` reads is its
//!   `new` arm there, which is what the select gave where `g` holds). Where `g` fails, the phi
//!   takes the select's `old` arm, from before the branch. So each phi equals its select in every
//!   lane, and everything after the join reads the same values.
//! - A lane without `g` does not run `S`: but nothing outside `S` and the `new` arms reads `S`,
//!   and those arms are not taken in such a lane. Arithmetic has no effect to lose (LLVM's
//!   undefined cases, a division by zero or a wide shift, only become rarer).
//! - Ordered instructions keep their order: those before the branch all come before every one
//!   after the join, as in the block ([`plan`]'s `forced`); none is in `S`. Wave and quad
//!   operations run before the branch or after the join, where every lane of the block runs
//!   them as before, and read the same values there.
//! - Floats: the same operations on the same operands give the same bits; the module carries
//!   no fast-maths flags on an AMD card (`FAST_FP` is never named in its pass word), so the
//!   driver may not contract an operation in `then` with one outside it either.
//!
//! What it does not prove: what amdxc makes of the new branches (its structurizer may build
//! ladders, or if-convert a region back). That is RGA's to show program by program, and only the
//! programs it showed better are named on the switch (`docs/environment-variables.md`).
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`). Off unless
//! the switch names programs: `<16 hex digits>[=<form>]`, apart by commas, semicolons or spaces;
//! the form is one or more of `g`, `s`, `i`, `gs` and `if` joined by `+` (`gs` when left out).
//! Any word it cannot read turns the whole switch off.
//!
//! The AMD default (2026-12-25, the cut plan's chain 10): with the switch unset an AMD host takes
//! [`AMD_DEFAULT`], the 14 programs and forms RGA showed better (also on top of the AMD defaults
//! of promoted constant views and the native half form). The Benchmark flight measured about
//! 0.06 ms a frame less card time (a3d1 0.080 -> 0.062 ms, 915e -0.010, a53a -0.008), and the
//! fixed-exposure pictures were the same within noise against the second default flight. Any
//! value set wins (`0`/`off`: none).
//!
//! Keys: this file is a new-work source of the tuning's part (`NewWorkPart::Tune`, no part bit of
//! its own: the bits are all taken); its hooks in `emit/mod.rs` (`shader_opt`), `opt.rs`,
//! `shader.rs` and `by_hash.rs` lie in `tune` new-work regions inside sibling regions. A program
//! the switch takes keys its own rules digest with its form and this part's code ([`feed`]);
//! every other program's key, and every key an NVIDIA card makes, stays as it was.
//!
//! Black box: each program it takes is told to the host's note ([`set_note`]) with its form and
//! what the if-regions did; `cmac-gpu` logs it, records event 982 `guard_selects` and keeps the
//! meta `shader.guard_selects` / `shader.guard_selects.counts`.

use super::super::{Module, Op, Term, V, for_each_operand, map_operands, successors};
use super::{Effect, effect};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_GUARD_SELECTS";

/// The rules digest's tag for a program the switch takes ([`feed`]; "GRDSEL" 1).
const TAG: u64 = 0x4752_4453_454c_0001;

/// Form bit: the clean-up's `GUARDS` (with `DEAD`).
pub const FORM_GUARDS: u8 = 1;
/// Form bit: the clean-up's `SELECTS`.
pub const FORM_SELECTS: u8 = 2;
/// Form bit: the clean-up's `INT_RANGE`.
pub const FORM_INT_RANGE: u8 = 4;
/// Form bit: same-guard if-regions ([`if_regions`]).
pub const FORM_IF: u8 = 8;
/// `gs`: the guard side of the tuning's pass sets (`tune::OPT_SETS[3]` less AMD's word).
pub const FORM_GS: u8 = FORM_GUARDS | FORM_SELECTS | FORM_INT_RANGE;
/// The form bits that change the pass word.
const FORM_PASSES: u8 = FORM_GS;

/// The fewest selects of one guard in one block that become an if-region: below this the branch
/// costs about what the selects do, and fold_simple_diamonds / amdxc fold small ones back
/// (lighting K7).
pub const MIN_SELECTS: usize = 5;

/// The most rounds over the blocks (a round's new blocks are looked at in the next).
const ROUNDS: usize = 8;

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

/// A form's words (`g+s+i+if`), for the logs.
pub fn form_text(form: u8) -> String {
    let mut words = Vec::new();
    for (bit, word) in [
        (FORM_GUARDS, "g"),
        (FORM_SELECTS, "s"),
        (FORM_INT_RANGE, "i"),
        (FORM_IF, "if"),
    ] {
        if form & bit != 0 {
            words.push(word);
        }
    }
    words.join("+")
}

fn parse_form(text: &str) -> Option<u8> {
    let mut form = 0;
    for word in text.split('+') {
        form |= match word.trim().to_ascii_lowercase().as_str() {
            "g" => FORM_GUARDS,
            "s" => FORM_SELECTS,
            "i" => FORM_INT_RANGE,
            "gs" => FORM_GS,
            "if" => FORM_IF,
            _ => return None,
        };
    }
    Some(form)
}

/// 2026-12-25 (the cut plan's chain 10). The programs and forms an AMD host takes with the switch
/// unset.
pub const AMD_DEFAULT: &str = "a53a7977fe762268=gs,0926a680fc26dcba=gs+if,17e736204a05a105=gs+if,\
71883e40620a567a=gs+if,34fb51b8a0312e82=gs+if,8bbcbda6008eaa37=gs+if,915ed81ea580a276=gs+if,15c34c906ac8b908=gs,\
a3d1a26ad0c8c2cd=gs,9a33a94e28209a2f=s,11276d0c8bbe180a=gs,130d3d04172e5456=gs+if,ccb2ef0f61223a15=gs,\
b084beb3ae6e27e3=g";

/// [`parse`], with the switch unset (`None`) [`AMD_DEFAULT`] in its place: any value set, an off
/// word too, is [`parse`]'s.
pub fn parse_with_default(value: Option<&str>) -> Switch {
    match value {
        None => parse(Some(AMD_DEFAULT)),
        Some(_) => parse(value),
    }
}

/// Whether this process's switch is the AMD default (unset; false in tests, whose switch is
/// [`with_switch`]'s).
pub fn from_default() -> bool {
    !cfg!(test) && std::env::var_os(SWITCH).is_none()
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
            Some((h, f)) => (h, parse_form(f)),
            None => (item, Some(FORM_GS)),
        };
        let hex = hash
            .strip_prefix("0x")
            .or_else(|| hash.strip_prefix("0X"))
            .unwrap_or(hash);
        match (u64::from_str_radix(hex, 16), form) {
            (Ok(h), Some(f)) if hex.len() == 16 && h != 0 => {
                // (a program named twice: the first entry stands, as `CMAC_TUNE_FORCE` does)
                if !list.iter().any(|p| p.0 == h) {
                    list.push((h, f));
                }
            }
            // (a short hash, an unknown form or a word it cannot read: the whole value is off)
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
        // (2026-12-28, phase 3 bundle: one per answer of the widening, whose RDNA 3 default is asked
        // each call)
        static READ: [OnceLock<Switch>; 2] = [const { OnceLock::new() }; 2];
        let wide = wide_asked();
        // (2026-12-29, round 2 item 3: `CMAC_AMD_XR2_GUARD`'s list joins the default too, read once.)
        READ[usize::from(wide)].get_or_init(|| parse_with_extra(std::env::var(SWITCH).ok().as_deref(), wide, xr2_guard()))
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
    // (2026-12-28, to-do 11: a tuned scope's guard-select knob for this program, AMD only)
    if let Some(form) = crate::emit::tune::guard_form_here(hash) {
        return form;
    }
    if hash == 0 || !armed() {
        return None;
    }
    // (2026-12-29, round 2 item 3: `CMAC_AMD_XR2_GUARD=all` gives every program the default leaves
    // out the `gs` form, while `CMAC_AMD_GUARD_SELECTS` is unset.)
    switch().form(hash).or_else(|| xr2_all_armed().then_some(FORM_GS))
}

// ---- the pass word (`emit::shader_opt`) ----

thread_local! {
    /// While the process word is read for a program's own ([`passes_here`]).
    static IN_BASE: Cell<bool> = const { Cell::new(false) };
}

/// The pass word of a form on the process word `base`: the form's passes added (and `DEAD`
/// with `GUARDS`, which does nothing without it). Only adds: every bit of `base` stays.
pub fn pass_word(form: u8, base: u32) -> u32 {
    use super::{DEAD, GUARDS, INT_RANGE, SELECTS};
    let mut w = base;
    if form & FORM_GUARDS != 0 {
        w |= GUARDS | DEAD;
    }
    if form & FORM_SELECTS != 0 {
        w |= SELECTS;
    }
    if form & FORM_INT_RANGE != 0 {
        w |= INT_RANGE;
    }
    w
}

/// `emit::shader_opt`'s answer inside the translation of a program the switch takes with a pass
/// form: the process word with the form's passes ([`pass_word`]). `None` everywhere else (no
/// program entered yet, another program, the switch off, another maker's card), after one
/// thread-local read and the switch's (read once). Where no hash is entered yet
/// (`resource::track`) the process word stands; the form adds no bit that is read there.
pub(in crate::emit) fn passes_here() -> Option<u32> {
    if IN_BASE.get() {
        return None;
    }
    let form = takes(crate::emit::by_hash::current_hash())?;
    if form & FORM_PASSES == 0 {
        return None;
    }
    let base = crate::scope::with_cell(&IN_BASE, true, crate::emit::shader_opt);
    Some(pass_word(form, base))
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): the tag, the form, the fewest
/// selects and the tuning part's code, only for a program the switch takes; nothing (and the
/// digest as it was) for every other program.
///
/// 2026-12-28 (round 1, lane guard): with `CMAC_AMD_XR1_MED3_TRIM` armed ([`med3_trim_armed`]),
/// every program's digest also takes [`MED3_TAG`] and the part's code (the trim may reach any
/// program with a non-IEEE med3); unset, or on another maker's card, nothing more is fed.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    let mut any = false;
    if let Some(form) = takes(hash) {
        f.u64(TAG);
        f.u8(form);
        f.usize(MIN_SELECTS);
        f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
        any = true;
    }
    if hash != 0 && med3_trim_armed() {
        f.u64(MED3_TAG);
        f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
        any = true;
    }
    any
}

// ---- round 1 of the translator plan, lane guard (2026-12-28) ----
//
// Two AMD-only switches, both off unless set to an on word (`1`, `on`, `true`, `yes`):
//
// - `CMAC_AMD_XR1_GUARD_WIDE` (X7 widening): with `CMAC_AMD_GUARD_SELECTS` unset, the AMD default
//   list is [`AMD_DEFAULT`] and [`WIDE`] (programs RGA showed better offline). A value set for
//   `CMAC_AMD_GUARD_SELECTS` still wins whole, as before. Exact by the same proof as every X7 form
//   (the module doc); what amdxc makes of it is RGA's and the flight's to show.
// - `CMAC_AMD_XR1_MED3_TRIM`: the non-IEEE med3 (`Lower::med3`) drops its NaN select where the
//   operands are `med3(x, k1, k2)` or `med3(k1, x, k2)` with constants `k1 < k2`, both finite and
//   normal or zero ([`med3_nan_select_identity`]). Proof: where an operand is NaN it can only be
//   `x`. Under the host rule that today's form already relies on (a NaN operand of FMin/FMax gives
//   the other operand), lo = FMin(x,k1) = k1, FMax(x,k1) = k1, t = FMin(k1,k2) = k1,
//   median = FMax(k1,k1) = k1 and least = FMin(k1,k2) = k1. Under IEEE-mode quieting of a
//   signalling x (FMin/FMax give qNaN(x)): t = k2, median = FMax(qNaN,k2) = k2 and
//   least = FMin(qNaN,k2) = k2. So in every NaN lane median == least and the select is the
//   identity; in every other lane it already chose median. Strict `k1 < k2` and no subnormal
//   constant keep FMin(k1,k2) one value (no +-0 tie, also after a denormal flush). Tested on every
//   NaN `x` and, `#[ignore]`d, on all 2^32 `x` (`tests::med3_*`). Not proven: a host whose FMin
//   and FMax follow different NaN rules from each other (none known).

/// The X7 widening switch.
pub const WIDE_SWITCH: &str = "CMAC_AMD_XR1_GUARD_WIDE";

/// The med3 NaN-select trim switch.
pub const MED3_SWITCH: &str = "CMAC_AMD_XR1_MED3_TRIM";

/// The rules digest's tag of the med3 trim ([`feed`]; "XR1MED" 1).
const MED3_TAG: u64 = 0x5852_314d_4544_0001;

/// 2026-12-28 (round 1, lane guard). The programs and forms [`WIDE_SWITCH`] adds to
/// [`AMD_DEFAULT`] (none of them is in it): of the top-40 guard-select programs RGA (gfx1100) could
/// build, those 1.5% or more fewer VALU with no VGPR allocation step, not already running the pass
/// set through a forced word (fd46, 59b1) and not latency-bound (the TL pixels 60aa, 1cd9, a9a0).
pub const WIDE: &str =
    "46539424133f9b74=gs,f0c91b4d2578f5bf=gs,940c2635dc1312f4=gs+if,2dc364df5d3278b8=gs,43e24028d4a1faef=gs";

/// Whether a switch's value is an on word (`1`, `on`, `true`, `yes`; unset and anything else off).
pub fn on_word(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)))
}

/// [`parse_with_default`] with the widening (`wide`): unset, [`AMD_DEFAULT`] and [`WIDE`]; any
/// value set is [`parse`]'s, whatever `wide` says. `wide` false is [`parse_with_default`].
pub fn parse_with_wide(value: Option<&str>, wide: bool) -> Switch {
    match value {
        None if wide => parse(Some(&format!("{AMD_DEFAULT},{WIDE}"))),
        _ => parse_with_default(value),
    }
}

// ---- round 2 of the translator plan, item 3 (2026-12-29): guard selects past the X7 widening ----
//
// `CMAC_AMD_XR2_GUARD` (AMD only, off unless set): with `CMAC_AMD_GUARD_SELECTS` unset, the programs
// it names join the default list ([`AMD_DEFAULT`], and [`WIDE`] while the widening is on), each with
// its form (`gs` when left out, as [`parse`] reads them); `all` gives every program the list leaves
// out the `gs` form ([`takes`]); an on word alone names [`XR2_GUARD_LIST`]. A program already in
// the list keeps its form there. A value set for `CMAC_AMD_GUARD_SELECTS` still wins whole. Exact by
// the same proof as every X7 form (the module doc: the clean-up's own passes, and the if-region's
// phi argument); what amdxc makes of it is RGA's and the flight's to show. Keyed as every program
// the switch takes ([`feed`]: its form and this part's code).

/// The round 2 guard switch.
pub const XR2_SWITCH: &str = "CMAC_AMD_XR2_GUARD";

/// 2026-12-29 (round 2 item 3's RGA gate, gfx1100): the programs and forms an on word alone adds,
/// each a clean G5 pass on every form of it a run makes (plain, quad, the forced tuned sibling):
/// fewer instructions, and VGPRs, VGPR allocation, SGPRs and scratch not higher in any form; none
/// of them is in [`AMD_DEFAULT`] or [`WIDE`]. Taken out as G5 exceptions only the user can grant
/// (name them by hand): 17af (VGPRs plain 91 -> 92, tuned 59 -> 60; allocation unchanged) and 48e7
/// (SGPRs plain 96 -> 100).
pub const XR2_GUARD_LIST: &str = "\
    1cd9bc634417a981=gs,\
    271a87c54ac648a5=gs,\
    4cde906781d9b043=gs,\
    60aa3af524b8e3d4=gs,\
    9938c251a313fe28=gs,\
    b58eb3ca6ee46427=gs";

/// What [`XR2_SWITCH`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Xr2Guard {
    /// Unset, an off word or a value it cannot read.
    Off,
    /// `all`: every program the list leaves out, form `gs`.
    All,
    /// These programs and forms (as [`parse`] reads a list).
    Programs(Vec<(u64, u8)>),
}

/// [`XR2_SWITCH`]'s value (`None`: unset) as an [`Xr2Guard`] (pure): `all`; an on word alone,
/// [`XR2_GUARD_LIST`]; else a list as [`parse`] reads one (any word it cannot read: off).
pub fn parse_xr2_guard(value: Option<&str>) -> Xr2Guard {
    let Some(v) = value.map(str::trim) else { return Xr2Guard::Off };
    if v.eq_ignore_ascii_case("all") {
        return Xr2Guard::All;
    }
    let list = if on_word(Some(v)) { XR2_GUARD_LIST } else { v };
    match parse(Some(list)) {
        Switch::Off => Xr2Guard::Off,
        Switch::Programs(p) => Xr2Guard::Programs(p),
    }
}

/// [`XR2_SWITCH`] as this process's environment sets it (read once; whatever the host: the guard
/// switch itself is armed on an AMD host alone, [`armed`]).
pub fn xr2_guard() -> &'static Xr2Guard {
    #[cfg(test)]
    {
        static OFF: Xr2Guard = Xr2Guard::Off;
        &OFF
    }
    #[cfg(not(test))]
    {
        static READ: OnceLock<Xr2Guard> = OnceLock::new();
        READ.get_or_init(|| parse_xr2_guard(std::env::var(XR2_SWITCH).ok().as_deref()))
    }
}

/// [`parse_with_wide`] with round 2's list (`xr2`): unset, the default list ([`AMD_DEFAULT`], then
/// [`WIDE`] while `wide`), then each program `xr2` names that is not in it yet; any value set is
/// [`parse`]'s, whatever `wide` and `xr2` say (pure).
pub fn parse_with_extra(value: Option<&str>, wide: bool, xr2: &Xr2Guard) -> Switch {
    let base = parse_with_wide(value, wide);
    let (None, Xr2Guard::Programs(extra), Switch::Programs(mut list)) = (value, xr2, base.clone()) else {
        return base;
    };
    for &(h, f) in extra {
        if list.binary_search_by_key(&h, |p| p.0).is_err() {
            list.push((h, f));
            list.sort_unstable_by_key(|p| p.0);
        }
    }
    Switch::Programs(list)
}

/// The programs and forms [`XR2_SWITCH`] adds to a default list `base` (pure; none for `all`, which
/// names none, or while off).
pub fn xr2_added(base: &Switch, xr2: &Xr2Guard) -> Vec<(u64, u8)> {
    let Xr2Guard::Programs(extra) = xr2 else { return Vec::new() };
    extra.iter().copied().filter(|&(h, _)| base.form(h).is_none()).collect()
}

/// Whether `all` gives the programs the list leaves out the `gs` form in this process: asked,
/// `CMAC_AMD_GUARD_SELECTS` unset and an AMD host (never in tests: their switch is [`with_switch`]'s).
pub fn xr2_all_armed() -> bool {
    matches!(xr2_guard(), Xr2Guard::All) && from_default() && crate::emit::lower::host_is_amd()
}

/// Whether [`XR2_SWITCH`] adds programs in this process: set to a list or `all`, `CMAC_AMD_GUARD_SELECTS`
/// unset and an AMD host.
pub fn xr2_guard_armed() -> bool {
    *xr2_guard() != Xr2Guard::Off && from_default() && (cfg!(test) || crate::emit::lower::host_is_amd())
}

#[cfg(test)]
thread_local! {
    /// A test's widening and med3 trim on its thread (else off).
    static TEST_XR1: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// Runs `f` with the widening and the med3 trim as given on this thread (tests; an AMD host).
#[cfg(test)]
pub(crate) fn with_xr1<R>(wide: bool, med3: bool, f: impl FnOnce() -> R) -> R {
    let before = TEST_XR1.replace((wide, med3));
    let r = f();
    TEST_XR1.set(before);
    r
}

/// Whether [`WIDE_SWITCH`] is set to an on word (read once; whatever the host).
pub fn wide_asked() -> bool {
    #[cfg(test)]
    {
        TEST_XR1.get().0
    }
    #[cfg(not(test))]
    {
        on_word_or_default(WIDE_SWITCH)
    }
}

/// Whether the widening adds its programs in this process: asked, an AMD host, and
/// `CMAC_AMD_GUARD_SELECTS` unset (a value set wins whole).
pub fn wide_armed() -> bool {
    wide_asked() && from_default() && (cfg!(test) || crate::emit::lower::host_is_amd())
}

/// Whether [`MED3_SWITCH`] is set to an on word (read once; whatever the host).
pub fn med3_trim_asked() -> bool {
    #[cfg(test)]
    {
        TEST_XR1.get().1
    }
    #[cfg(not(test))]
    {
        on_word_or_default(MED3_SWITCH)
    }
}

/// 2026-12-28 (phase 3 bundle): whether `name` ([`WIDE_SWITCH`] or [`MED3_SWITCH`]) says an on
/// word: the environment's value where set (read once), else its AMD RDNA 3 default
/// (`amd_speed::default_value`, asked each call).
#[cfg(not(test))]
fn on_word_or_default(name: &'static str) -> bool {
    static READ: [OnceLock<Option<bool>>; 2] = [const { OnceLock::new() }; 2];
    let set = READ[usize::from(name == MED3_SWITCH)].get_or_init(|| std::env::var(name).ok().map(|v| on_word(Some(&v))));
    set.unwrap_or_else(|| on_word(crate::emit::amd_speed::default_value(name)))
}

/// [`med3_trim_armed`] on a host that is AMD's or not: never on another maker's card.
pub fn med3_trim_armed_for(amd: bool, asked: bool) -> bool {
    amd && asked
}

/// Whether the med3 trim runs in this process: asked and an AMD host (in tests the switch alone).
pub fn med3_trim_armed() -> bool {
    med3_trim_armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), med3_trim_asked())
}

/// Whether a constant is one the trim takes: finite, and normal or a zero (no subnormal, which a
/// host may flush).
fn plain_constant(k: f32) -> bool {
    k.is_finite() && (k == 0.0 || k.is_normal())
}

/// Whether the NaN select of a non-IEEE med3 with these operands (`Some` a constant, `None` not
/// one) is the identity (the switch's proof above): the third a constant `k2`, exactly one of the
/// first two a constant `k1`, both [`plain_constant`], and `k1 < k2`.
pub fn med3_nan_select_identity(k: [Option<f32>; 3]) -> bool {
    let [first, second, Some(k2)] = k else {
        return false;
    };
    let k1 = match (first, second) {
        (Some(k1), None) | (None, Some(k1)) => k1,
        _ => return false,
    };
    plain_constant(k1) && plain_constant(k2) && k1 < k2
}

/// One lowering's non-IEEE med3 sites and the NaN selects it dropped (`Lower::med3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Med3Counts {
    /// Non-IEEE med3 sites lowered.
    pub sites: u32,
    /// Of them, NaN selects dropped.
    pub trimmed: u32,
}

/// `Some` (zero counts) for a lowering when the trim is armed, else `None` (the lowering's field).
pub(in crate::emit) fn med3_counts() -> Option<Med3Counts> {
    med3_trim_armed().then(Med3Counts::default)
}

/// The med3 trim's totals since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Med3Totals {
    /// Programs lowered with the trim armed.
    pub programs: u64,
    /// Non-IEEE med3 sites in them.
    pub sites: u64,
    /// NaN selects dropped.
    pub trimmed: u64,
}

/// One program lowered with the trim armed, for the host's note ([`set_med3_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Med3Note {
    /// The program's hash.
    pub program: u64,
    pub counts: Med3Counts,
    /// [`med3_totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: Med3Totals,
}

static MED3_NOTE: OnceLock<fn(&Med3Note)> = OnceLock::new();

/// Who is told of each program the trim lowered (`cmac-gpu`). Once; later calls are ignored.
pub fn set_med3_note(note: fn(&Med3Note)) {
    let _ = MED3_NOTE.set(note);
}

#[derive(Default)]
struct Med3Survey {
    seen: HashMap<u64, Med3Counts>,
    totals: Med3Totals,
}

static MED3_SURVEY: Mutex<Option<Med3Survey>> = Mutex::new(None);

/// The med3 trim's totals so far.
pub fn med3_totals() -> Med3Totals {
    MED3_SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.totals).unwrap_or_default()
}

/// Each program lowered with the trim armed and a non-IEEE med3, as last lowered (by hash).
pub fn med3_programs() -> Vec<(u64, Med3Counts)> {
    let guard = MED3_SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, Med3Counts)> =
        guard.as_ref().map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect()).unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

/// A lowering's counts, at its end (`Lower`): told when news (a first lowering with a med3 site,
/// or other numbers than the program's last).
pub(in crate::emit) fn med3_survey(program: u64, c: Med3Counts) {
    if c.sites == 0 {
        return;
    }
    let totals = {
        let mut guard = MED3_SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Med3Survey::default);
        let t = &mut s.totals;
        match s.seen.insert(program, c) {
            Some(was) if was == c => return,
            Some(was) => {
                t.sites -= u64::from(was.sites);
                t.trimmed -= u64::from(was.trimmed);
            }
            None => t.programs += 1,
        }
        t.sites += u64::from(c.sites);
        t.trimmed += u64::from(c.trimmed);
        s.totals
    };
    if let Some(note) = MED3_NOTE.get() {
        note(&Med3Note { program, counts: c, totals });
    }
}

// ---- the if-regions ----

/// What the if-regions did in one module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IfCounts {
    /// If-regions made.
    pub regions: u32,
    /// Selects that became phis.
    pub selects: u32,
    /// Instructions moved into the `then` blocks.
    pub sunk: u32,
}

/// Where an instruction of the block goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// Before the branch.
    Before,
    /// Into the `then` block.
    Sunk,
    /// A select of the group: a phi at the join.
    Select,
    /// After the join.
    After,
}

/// The derivative operations of `dx.op.unary.f32` (DerivCoarseX/Y, DerivFineX/Y): their result
/// depends on the quad's other lanes.
const DERIVATIVES: std::ops::RangeInclusive<u64> = 83..=86;

/// The `dx.op` reads that take derivatives of their own (implicit level of detail).
const IMPLICIT_DERIVATIVES: [&str; 5] = [
    "sample.",
    "sampleBias.",
    "sampleCmp.",
    "sampleCmpBias.",
    "calculateLOD",
];

/// Whether instruction `i` may move into a `then` block: a value of arithmetic alone (or a read of
/// memory where the block writes none, `reads`), the same in every lane that runs it whoever
/// else runs.
fn sinkable(m: &Module, i: u32, reads: bool) -> bool {
    match &m.insts[i as usize].op {
        Op::Bin(..)
        | Op::Cast(..)
        | Op::Cmp(..)
        | Op::Select(..)
        | Op::Extract(..)
        | Op::Gep(..) => true,
        Op::Load(_) => reads,
        Op::Call(f, args) => {
            let func = &m.funcs[*f as usize];
            let name = func.name.strip_prefix("dx.op.").unwrap_or(&func.name);
            if !func.name.starts_with("dx.op.") || name.contains("Handle") {
                return false;
            }
            match effect(func) {
                Effect::Pure => {
                    let code = args.first().and_then(|&a| m.int_k(a)).map(|k| k.1);
                    !(name.starts_with("unary.") && code.is_some_and(|c| DERIVATIVES.contains(&c)))
                }
                Effect::Reads => reads && !IMPLICIT_DERIVATIVES.iter().any(|p| name.starts_with(p)),
                Effect::Lanes | Effect::Writes => false,
            }
        }
        Op::Phi(_) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
    }
}

/// Whether instruction `i` must keep its place among the block's other such instructions: it
/// reads or writes memory, or reads other lanes, or has any other effect.
fn ordered(m: &Module, i: u32) -> bool {
    match &m.insts[i as usize].op {
        Op::Load(_) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
        Op::Call(f, _) => effect(&m.funcs[*f as usize]) != Effect::Pure,
        _ => false,
    }
}

/// Whether instruction `i` writes memory or has an effect of its own (not a read).
fn writes(m: &Module, i: u32) -> bool {
    match &m.insts[i as usize].op {
        Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
        Op::Call(f, _) => matches!(
            effect(&m.funcs[*f as usize]),
            Effect::Writes | Effect::Lanes
        ),
        _ => false,
    }
}

/// Who reads each instruction: the instructions of block bodies, and whether a phi, a branch or
/// one of the module's own lists reads it (`pinned`: it may not move), and the selects the
/// module lists as legacy or class products (`fixed`: they stay selects).
struct Readers {
    by: Vec<Vec<u32>>,
    pinned: Vec<bool>,
    fixed: Vec<bool>,
}

fn readers(m: &Module) -> Readers {
    let n = m.insts.len();
    let mut by = vec![Vec::new(); n];
    let mut pinned = vec![false; n];
    for blk in &m.blocks {
        for &p in &blk.phis {
            for_each_operand(&m.insts[p as usize].op, |v| {
                if let V::Inst(x) = v {
                    pinned[x as usize] = true;
                }
            });
        }
        for &i in &blk.body {
            for_each_operand(&m.insts[i as usize].op, |v| {
                if let V::Inst(x) = v {
                    by[x as usize].push(i);
                }
            });
        }
        if let Some(Term::CondBr(V::Inst(x), ..)) = blk.term {
            pinned[x as usize] = true;
        }
    }
    for v in &m.class_inputs {
        if let V::Inst(x) = *v {
            pinned[x as usize] = true;
        }
    }
    let mut fixed = vec![false; n];
    for &x in m.legacy.iter().chain(&m.class_products) {
        pinned[x as usize] = true;
        fixed[x as usize] = true;
    }
    Readers { by, pinned, fixed }
}

/// One if-region to make: the block, its guard and each body instruction's class.
struct Plan {
    block: usize,
    guard: V,
    class: Vec<Class>,
}

impl Plan {
    fn count(&self, c: Class) -> usize {
        self.class.iter().filter(|&&x| x == c).count()
    }
}

/// The classes of block `b`'s body for the guard `g`, if at least [`MIN_SELECTS`] selects of it
/// can become phis. Starts with every select of `g` and every [`sinkable`] instruction, and takes
/// out what breaks a rule until nothing does (the two sets only shrink, so it ends).
fn plan(m: &Module, r: &Readers, b: usize, g: V) -> Option<Plan> {
    let body = &m.blocks[b].body;
    let n = body.len();
    let pos: HashMap<u32, usize> = body.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let at = |v: V| match v {
        V::Inst(x) => pos.get(&x).copied(),
        _ => None,
    };
    let reads = !body.iter().any(|&i| writes(m, i));
    let mut class: Vec<Class> = body
        .iter()
        .map(|&i| match &m.insts[i as usize].op {
            // (the guard is read by the branch: it stays before it)
            _ if V::Inst(i) == g => Class::Before,
            Op::Select(c, ..) if *c == g && !r.fixed[i as usize] => Class::Select,
            _ if sinkable(m, i, reads) => Class::Sunk,
            _ => Class::Before,
        })
        .collect();
    let arms = |k: usize| match &m.insts[body[k] as usize].op {
        Op::Select(_, t, f) => (*t, *f),
        _ => unreachable!("a select of the group"),
    };
    loop {
        // What goes after the join: what reads a select of the group or a value after the join,
        // and every ordered instruction from the first one that goes after.
        let mut forced = false;
        for k in 0..n {
            if matches!(class[k], Class::Sunk | Class::Select) {
                continue;
            }
            let i = body[k];
            let mut late = false;
            for_each_operand(&m.insts[i as usize].op, |v| {
                late |= at(v).is_some_and(|p| matches!(class[p], Class::Select | Class::After));
            });
            let ord = ordered(m, i);
            if late || (ord && forced) {
                class[k] = Class::After;
                forced |= ord;
            } else {
                class[k] = Class::Before;
            }
        }
        if at(g).is_some_and(|p| class[p] != Class::Before) {
            return None;
        }
        let mut changed = false;
        // A select's arms as each edge gives them: the `then` edge's may be a moved value, the
        // other edge's must be there before the branch: neither may come after the join. (A moved
        // value as the `old` arm is taken out of the moved set below, as it is read outside it.)
        for k in 0..n {
            if class[k] != Class::Select {
                continue;
            }
            let (t, f) = (
                resolve(m, &class, &pos, arms(k).0, true),
                resolve(m, &class, &pos, arms(k).1, false),
            );
            let bad_t = at(t).is_some_and(|p| class[p] == Class::After);
            let bad_f = at(f).is_some_and(|p| class[p] == Class::After);
            if bad_t || bad_f {
                class[k] = Class::Before;
                changed = true;
            }
        }
        // A moved value: read only inside the region (by moved values, or as the `new` arm of a
        // select of the group), and reading nothing from after the join.
        for k in 0..n {
            if class[k] != Class::Sunk {
                continue;
            }
            let i = body[k];
            let mut ok = !r.pinned[i as usize];
            for_each_operand(&m.insts[i as usize].op, |v| {
                ok &= !at(v).is_some_and(|p| class[p] == Class::After);
            });
            if ok {
                ok = r.by[i as usize].iter().all(|&u| match pos.get(&u) {
                    Some(&p) if class[p] == Class::Sunk => true,
                    Some(&p) if class[p] == Class::Select => {
                        let Op::Select(c, t, f) = &m.insts[u as usize].op else {
                            return false;
                        };
                        *t == V::Inst(i) && *c != V::Inst(i) && *f != V::Inst(i)
                    }
                    _ => false,
                });
            }
            if !ok {
                class[k] = Class::Before;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let p = Plan {
        block: b,
        guard: g,
        class,
    };
    (p.count(Class::Select) >= MIN_SELECTS).then_some(p)
}

/// What a select of the group stands for on one edge (`then`: its `new` arm, else its `old`),
/// through selects of the group in that arm.
fn resolve(m: &Module, class: &[Class], pos: &HashMap<u32, usize>, mut v: V, then: bool) -> V {
    while let V::Inst(x) = v {
        match (pos.get(&x), &m.insts[x as usize].op) {
            (Some(&p), Op::Select(_, t, f)) if class[p] == Class::Select => {
                v = if then { *t } else { *f }
            }
            _ => break,
        }
    }
    v
}

/// Makes the if-region of `p`. The block keeps its phis and what goes before; a new `then`
/// block takes the moved values (reading each select of the group as its `new` arm); a new join
/// block takes the selects, made phis of the two edges, what goes after, and the block's old
/// end, and its successors' phis are told they come from the join.
fn apply(m: &mut Module, p: &Plan) -> IfCounts {
    let b = p.block;
    let body = std::mem::take(&mut m.blocks[b].body);
    let pos: HashMap<u32, usize> = body.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let (then, join) = (m.new_block(), m.new_block());
    let mut before = Vec::new();
    let mut sunk = Vec::new();
    let mut after = Vec::new();
    let mut phis = Vec::new();
    for (k, &i) in body.iter().enumerate() {
        match p.class[k] {
            Class::Before => before.push(i),
            Class::Sunk => sunk.push(i),
            Class::Select => phis.push(i),
            Class::After => after.push(i),
        }
    }
    // The selects' values on each edge, before any is made a phi.
    let edges: Vec<(u32, V, V)> = phis
        .iter()
        .map(|&s| {
            let Op::Select(_, t, f) = &m.insts[s as usize].op else {
                unreachable!()
            };
            (
                s,
                resolve(m, &p.class, &pos, *t, true),
                resolve(m, &p.class, &pos, *f, false),
            )
        })
        .collect();
    let in_then: HashMap<u32, V> = edges.iter().map(|&(s, t, _)| (s, t)).collect();
    for &i in &sunk {
        map_operands(&mut m.insts[i as usize].op, |v| {
            if let V::Inst(x) = *v
                && let Some(&t) = in_then.get(&x)
            {
                *v = t;
            }
        });
    }
    for &(s, t, f) in &edges {
        m.insts[s as usize].op = Op::Phi(vec![(t, then), (f, b)]);
    }
    let end = m.blocks[b].term.take();
    for s in successors(end).iter().copied().collect::<Vec<_>>() {
        for k in 0..m.blocks[s].phis.len() {
            let phi = m.blocks[s].phis[k];
            if let Op::Phi(incoming) = &mut m.insts[phi as usize].op {
                for e in incoming.iter_mut().filter(|e| e.1 == b) {
                    e.1 = join;
                }
            }
        }
    }
    let counts = IfCounts {
        regions: 1,
        selects: phis.len() as u32,
        sunk: sunk.len() as u32,
    };
    m.blocks[b].body = before;
    m.blocks[b].term = Some(Term::CondBr(p.guard, then, join));
    m.blocks[then].body = sunk;
    m.blocks[then].term = Some(Term::Br(join));
    m.blocks[join].phis = phis;
    m.blocks[join].body = after;
    m.blocks[join].term = end;
    // (the join runs every lane of the block again, so the quad too; the `then` block does not)
    if m.whole_quad.contains(&b) {
        m.whole_quad.insert(join);
    }
    counts
}

/// Same-guard if-regions over the module (form `if`): in each block reached, the guard with the
/// most selects that make a [`plan`], over [`ROUNDS`] rounds (the new blocks of one round are
/// looked at in the next).
pub(in crate::emit) fn if_regions(m: &mut Module) -> IfCounts {
    let mut total = IfCounts::default();
    for _ in 0..ROUNDS {
        let r = readers(m);
        let reached = m.reached();
        let blocks = m.blocks.len();
        let mut made = false;
        for b in 0..blocks {
            if !reached[b] || m.blocks[b].term.is_none() {
                continue;
            }
            // The guards of the block's selects, the most selects first (then the first seen).
            let mut guards: Vec<(V, usize, usize)> = Vec::new();
            for (k, &i) in m.blocks[b].body.iter().enumerate() {
                if let Op::Select(c, ..) = &m.insts[i as usize].op
                    && matches!(c, V::Inst(_))
                    && !r.fixed[i as usize]
                {
                    match guards.iter_mut().find(|e| e.0 == *c) {
                        Some(e) => e.1 += 1,
                        None => guards.push((*c, 1, k)),
                    }
                }
            }
            guards.retain(|e| e.1 >= MIN_SELECTS);
            guards.sort_by_key(|e| (std::cmp::Reverse(e.1), e.2));
            if let Some(p) = guards.iter().find_map(|e| plan(m, &r, b, e.0)) {
                let c = apply(m, &p);
                total.regions += c.regions;
                total.selects += c.selects;
                total.sunk += c.sunk;
                made = true;
            }
        }
        if !made {
            break;
        }
    }
    total
}

/// The pass in `Shader::finish`, after the clean-up: only in a program the switch takes, on an
/// AMD host; told to the survey by the program's hash (with what the if-regions did, nothing
/// for a pass form alone).
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    let hash = crate::emit::by_hash::current_hash();
    let Some(form) = takes(hash) else {
        return;
    };
    let counts = if form & FORM_IF != 0 {
        if_regions(m)
    } else {
        IfCounts::default()
    };
    survey(hash, form, counts);
}

// ---- the black box ----

/// The programs taken since the start, and what the if-regions did in them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GuardSelTotals {
    /// Programs taken.
    pub programs: u64,
    /// If-regions made.
    pub regions: u64,
    /// Selects made phis.
    pub selects: u64,
    /// Instructions moved.
    pub sunk: u64,
}

/// One program taken, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardSelNote {
    /// The program's hash.
    pub program: u64,
    /// Its form ([`form_text`]).
    pub form: u8,
    pub counts: IfCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: GuardSelTotals,
}

static NOTE: OnceLock<fn(&GuardSelNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&GuardSelNote)) {
    let _ = NOTE.set(note);
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, IfCounts>,
    totals: GuardSelTotals,
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> GuardSelTotals {
    SURVEY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| s.totals)
        .unwrap_or_default()
}

/// Each program taken, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, IfCounts)> {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, IfCounts)> = guard
        .as_ref()
        .map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect())
        .unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell (a first lowering, or other
    /// numbers than the program's last).
    fn take(&mut self, program: u64, c: IfCounts) -> bool {
        let t = &mut self.totals;
        match self.seen.insert(program, c) {
            Some(was) if was == c => return false,
            Some(was) => {
                t.regions -= u64::from(was.regions);
                t.selects -= u64::from(was.selects);
                t.sunk -= u64::from(was.sunk);
            }
            None => t.programs += 1,
        }
        t.regions += u64::from(c.regions);
        t.selects += u64::from(c.selects);
        t.sunk += u64::from(c.sunk);
        true
    }
}

fn survey(program: u64, form: u8, counts: IfCounts) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, counts) {
            return;
        }
        s.totals
    };
    if let Some(note) = NOTE.get() {
        note(&GuardSelNote {
            program,
            form,
            counts,
            totals,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Bin, Cast, Ty, TypeDef, pred};
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_names_whole_hashes_and_known_forms() {
        for off in [
            None,
            Some(""),
            Some(" "),
            Some("0"),
            Some("off"),
            Some("all"),
            Some("a53a"),
            Some("a53a7977fe762268=x"),
            Some("a53a7977fe762268=gs+"),
            Some("a53a7977fe762268,zz"),
            Some("0000000000000000"),
        ] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        let s = parse(Some(
            "0xa53a7977fe762268=gs+if, 9a33a94e28209a2f=s;8bbcbda6008eaa37 a53a7977fe762268=g",
        ));
        assert_eq!(
            s,
            Switch::Programs(vec![
                (0x8bbc_bda6_008e_aa37, FORM_GS),
                (0x9a33_a94e_2820_9a2f, FORM_SELECTS),
                (0xa53a_7977_fe76_2268, FORM_GS | FORM_IF),
            ])
        );
        assert_eq!(s.form(0x9a33_a94e_2820_9a2f), Some(FORM_SELECTS));
        assert_eq!(s.form(1), None);
        assert_eq!(form_text(FORM_GS | FORM_IF), "g+s+i+if");
        for s in [Switch::Off, Switch::Programs(vec![(7, FORM_GS)])] {
            assert!(
                !armed_for(false, &s),
                "never on another maker's card: {s:?}"
            );
            assert_eq!(armed_for(true, &s), s != Switch::Off);
        }
        assert!(!armed() && takes(7).is_none(), "off by default");
    }

    /// 2026-12-25 (the cut plan's chain 10): unset is the AMD default's 14 programs with their
    /// forms; any value set wins, an off word taking none.
    #[test]
    fn unset_is_the_amd_default_and_a_value_wins() {
        let d = parse_with_default(None);
        let Switch::Programs(list) = &d else { panic!("the default names programs") };
        assert_eq!(list.len(), 14);
        assert_eq!(d.form(0xa3d1_a26a_d0c8_c2cd), Some(FORM_GS));
        assert_eq!(d.form(0x8bbc_bda6_008e_aa37), Some(FORM_GS | FORM_IF));
        assert_eq!(d.form(0x9a33_a94e_2820_9a2f), Some(FORM_SELECTS));
        assert!(!armed_for(false, &d), "never on another maker's card");
        for off in ["", "0", "off"] {
            assert_eq!(parse_with_default(Some(off)), Switch::Off, "{off:?}");
        }
        assert!(!from_default(), "tests run on with_switch's switch");
    }

    /// The pass word only adds the form's passes (DEAD with GUARDS), never takes a bit away;
    /// `gs` on AMD's word is the tuning's guard-side set.
    #[test]
    fn the_pass_word_adds_the_forms_passes_only() {
        use super::super::super::opt::{DEAD, GUARDS, INT_RANGE, SELECTS};
        let amd = crate::emit::AMD_SHADER_OPT;
        assert_eq!(pass_word(FORM_GS, amd), crate::emit::tune::OPT_SETS[3]);
        assert_eq!(pass_word(FORM_GUARDS, 0), GUARDS | DEAD);
        assert_eq!(pass_word(FORM_SELECTS, amd), amd | SELECTS);
        assert_eq!(pass_word(FORM_INT_RANGE, amd), amd | INT_RANGE);
        assert_eq!(
            pass_word(FORM_IF, amd),
            amd,
            "the if-regions are no pass bit"
        );
        for base in [0, amd, u32::MAX, 0x5fff_3cff] {
            assert_eq!(pass_word(FORM_GS, base) & base, base);
        }
    }

    /// Only the program the switch names is taken and keyed; another program, and no program
    /// entered, are not.
    #[test]
    fn only_a_program_named_is_taken() {
        assert!(takes(7).is_none());
        with_switch(Switch::Programs(vec![(7, FORM_IF)]), || {
            assert_eq!(takes(7), Some(FORM_IF));
            assert!(takes(8).is_none() && takes(0).is_none());
            assert!(passes_here().is_none(), "no program entered");
        });
    }

    // ---- a lane's interpreter for the tests ----

    /// A value in one lane: its bits (i1 as 0/1).
    type Bits = u64;

    /// Runs the module's `main` in one lane whose inputs are `inputs` (the `input` call's
    /// argument picks one) and gives what it stored, in order.
    fn run(m: &Module, inputs: &[u32]) -> Vec<u32> {
        let mut vals: HashMap<u32, Bits> = HashMap::new();
        let mut out = Vec::new();
        let get = |vals: &HashMap<u32, Bits>, v: V| -> Bits {
            match v {
                V::Inst(i) => vals[&i],
                V::Const(c) => match &m.consts[c as usize].1 {
                    super::super::super::Const::Int(x) => *x as u64 & 0xffff_ffff,
                    super::super::super::Const::Float(b) => u64::from(*b),
                    other => panic!("constant {other:?}"),
                },
                other => panic!("value {other:?}"),
            }
        };
        let (mut b, mut from) = (0usize, usize::MAX);
        for _ in 0..10_000 {
            let blk = &m.blocks[b];
            let phi_vals: Vec<(u32, Bits)> = blk
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(inc) = &m.insts[p as usize].op else {
                        unreachable!()
                    };
                    let v = inc
                        .iter()
                        .find(|e| e.1 == from)
                        .expect("an edge for the block came from")
                        .0;
                    (p, get(&vals, v))
                })
                .collect();
            vals.extend(phi_vals);
            for &i in &blk.body {
                let inst = &m.insts[i as usize];
                let float = matches!(m.types[inst.ty.0 as usize], TypeDef::Float);
                let r = match &inst.op {
                    Op::Bin(op, a, c) => {
                        let (x, y) = (get(&vals, *a) as u32, get(&vals, *c) as u32);
                        if float {
                            let (x, y) = (f32::from_bits(x), f32::from_bits(y));
                            u64::from(
                                match op {
                                    Bin::Add => x + y,
                                    Bin::Sub => x - y,
                                    Bin::Mul => x * y,
                                    _ => panic!("float {op:?}"),
                                }
                                .to_bits(),
                            )
                        } else {
                            u64::from(match op {
                                Bin::Add => x.wrapping_add(y),
                                Bin::Sub => x.wrapping_sub(y),
                                Bin::Mul => x.wrapping_mul(y),
                                Bin::And => x & y,
                                Bin::Or => x | y,
                                Bin::Xor => x ^ y,
                                Bin::Shl => x.wrapping_shl(y),
                                Bin::LShr => x.wrapping_shr(y),
                                _ => panic!("int {op:?}"),
                            })
                        }
                    }
                    Op::Cmp(pr, a, c) => {
                        let (x, y) = (get(&vals, *a) as u32, get(&vals, *c) as u32);
                        u64::from(match *pr {
                            pred::EQ => x == y,
                            pred::NE => x != y,
                            pred::IULT => x < y,
                            pred::OLT => f32::from_bits(x) < f32::from_bits(y),
                            _ => panic!("compare {pr}"),
                        })
                    }
                    Op::Select(c, t, f) => {
                        if get(&vals, *c) & 1 != 0 {
                            get(&vals, *t)
                        } else {
                            get(&vals, *f)
                        }
                    }
                    Op::Cast(Cast::Bitcast, a) => get(&vals, *a),
                    Op::Call(f, args) => {
                        let k = get(&vals, args[1]) as usize;
                        if m.funcs[*f as usize].name.contains("Store") {
                            out.push(get(&vals, args[2]) as u32);
                            0
                        } else {
                            u64::from(inputs[k % inputs.len()])
                        }
                    }
                    other => panic!("op {other:?}"),
                };
                vals.insert(i, r);
            }
            match blk.term {
                Some(Term::Ret) | None => return out,
                Some(Term::Br(t)) => (from, b) = (b, t),
                Some(Term::CondBr(c, t, f)) => {
                    (from, b) = (b, if get(&vals, c) & 1 != 0 { t } else { f })
                }
            }
        }
        panic!("no end")
    }

    /// The tool kit: `main`, one block, an input read and a store.
    struct Kit {
        m: Module,
        b: usize,
        f32t: Ty,
        i32t: Ty,
        load: V,
        store: V,
        wave: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let (f32t, i32t, void) = (m.float(), m.int(32), m.void());
        let tl = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(tl);
        let load = m.function("dx.op.bufferLoad.i32", tl, Some(Attr::ReadOnly), false);
        let ts = m.func_ty(void, vec![i32t, i32t, i32t]);
        m.ptr(ts);
        let store = m.function("dx.op.bufferStore.i32", ts, Some(Attr::NoUnwind), false);
        let wave = m.function(
            "dx.op.waveReadLaneFirst.i32",
            tl,
            Some(Attr::NoUnwind),
            false,
        );
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            f32t,
            i32t,
            load,
            store,
            wave,
        }
    }

    impl Kit {
        fn input(&mut self, n: u32) -> V {
            let (k, at) = (self.m.i32(68), self.m.i32(n));
            let (b, load) = (self.b, self.load);
            self.m.call(b, load, vec![k, at])
        }
        fn put(&mut self, v: V) {
            let (k, at) = (self.m.i32(69), self.m.i32(0));
            let (b, store) = (self.b, self.store);
            self.m.call(b, store, vec![k, at, v]);
        }
        fn k(&mut self, v: u32) -> V {
            self.m.i32(v)
        }
        /// A guarded write as the lowering makes it: `new` from `x` by a short chain, then the
        /// select over `old`.
        fn guarded(&mut self, g: V, x: V, old: V, salt: u32) -> V {
            let (b, c1, c2) = (
                self.b,
                self.m.i32(salt),
                self.m.i32(salt.wrapping_mul(7) | 1),
            );
            let a = self.m.bin(b, Bin::Add, x, c1);
            let n = self.m.bin(b, Bin::Mul, a, c2);
            self.m.select(b, g, n, old)
        }
    }

    /// Every lane's stores the same before and after, over inputs that take the guard both ways.
    fn same_everywhere(before: &Module, after: &Module) {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..200 {
            let inputs: Vec<u32> = (0..8)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    if seed.is_multiple_of(5) {
                        0
                    } else {
                        seed as u32
                    }
                })
                .collect();
            assert_eq!(
                run(before, &inputs),
                run(after, &inputs),
                "inputs {inputs:?}"
            );
        }
    }

    /// Five writes under one guard, each over an old value the program read: one if-region, the
    /// five selects phis, their arithmetic moved, and every store the same in every lane.
    #[test]
    fn five_writes_under_one_guard_become_one_region_and_store_the_same() {
        let make = || {
            let mut k = kit();
            let (x, gate) = (k.input(0), k.input(1));
            let zero = k.k(0);
            let b = k.b;
            let g = k.m.cmp(b, pred::NE, gate, zero);
            let mut vals = Vec::new();
            for n in 0..5 {
                let old = k.input(2 + n);
                vals.push(k.guarded(g, x, old, 3 + n));
            }
            for v in vals {
                k.put(v);
            }
            k.m.terminate(b, Term::Ret);
            (k, g)
        };
        let before = make().0.m;
        let (mut k, g) = make();
        let b = k.b;
        let c = if_regions(&mut k.m);
        assert_eq!(
            c,
            IfCounts {
                regions: 1,
                selects: 5,
                sunk: 10
            }
        );
        assert!(matches!(k.m.blocks[b].term, Some(Term::CondBr(cg, ..)) if cg == g));
        same_everywhere(&before, &k.m);
    }

    /// Fewer than [`MIN_SELECTS`] selects of a guard stay selects.
    #[test]
    fn four_writes_stay_selects() {
        let mut k = kit();
        let (x, gate) = (k.input(0), k.input(1));
        let zero = k.k(0);
        let b = k.b;
        let g = k.m.cmp(b, pred::NE, gate, zero);
        for n in 0..4 {
            let old = k.input(2 + n);
            let v = k.guarded(g, x, old, 3 + n);
            k.put(v);
        }
        k.m.terminate(b, Term::Ret);
        assert_eq!(if_regions(&mut k.m), IfCounts::default());
        assert_eq!(k.m.blocks.len(), 1);
    }

    /// A chain of writes to one register under the guard (each `new` reads the last write), an
    /// arm operand also read after the region, a wave operation and stores between the writes,
    /// and a float write: the chain is read as its `new` arms inside, what is read outside stays
    /// outside, the ordered instructions keep their order, and every store is the same.
    #[test]
    fn a_chain_of_writes_and_readers_outside_keep_every_store() {
        let make = || {
            let mut k = kit();
            let (x, gate) = (k.input(0), k.input(1));
            let (f32t, i32t) = (k.f32t, k.i32t);
            let fold = k.input(4);
            let zero = k.k(0);
            let b = k.b;
            let fo = k.m.cast(b, Cast::Bitcast, fold, f32t);
            let g = k.m.cmp(b, pred::NE, gate, zero);
            let mut reg = k.input(2);
            let mut shared = None;
            for n in 0..6 {
                let c = k.k(n + 1);
                let t = k.m.bin(b, Bin::Xor, x, c);
                if n == 2 {
                    // read after the region too: it may not move
                    shared = Some(t);
                }
                let a = k.m.bin(b, Bin::Add, reg, t);
                reg = k.m.select(b, g, a, reg);
                if n == 3 {
                    // a store and a wave operation between the writes, reading nothing of the group
                    let early = k.input(3);
                    k.put(early);
                    let (kk, wave) = (k.k(118), k.wave);
                    let w = k.m.call(b, wave, vec![kk, x]);
                    k.put(w);
                }
            }
            // a float write under the guard too, kept exact
            let fx = k.m.cast(b, Cast::Bitcast, x, f32t);
            let half = k.m.f32(0x3f00_0000);
            let fy = k.m.bin(b, Bin::Mul, fx, half);
            let fz = k.m.select(b, g, fy, fo);
            k.put(reg);
            let s = shared.expect("made");
            k.put(s);
            let back = k.m.cast(b, Cast::Bitcast, fz, i32t);
            k.put(back);
            k.m.terminate(b, Term::Ret);
            k
        };
        let before = make().m;
        let mut k = make();
        let c = if_regions(&mut k.m);
        assert_eq!(
            c,
            IfCounts {
                regions: 1,
                selects: 7,
                sunk: 13
            },
            "five xors, six adds, the float's two"
        );
        same_everywhere(&before, &k.m);
        // The calls keep their order: the store and the wave read between the writes go before
        // the branch (they read nothing of the group), the rest after the join.
        let order = |m: &Module| -> Vec<u32> {
            let mut calls = Vec::new();
            let mut blk = 0;
            loop {
                calls.extend(
                    m.blocks[blk]
                        .body
                        .iter()
                        .copied()
                        .filter(|&i| matches!(m.insts[i as usize].op, Op::Call(..))),
                );
                match m.blocks[blk].term {
                    Some(Term::Br(t)) => blk = t,
                    Some(Term::CondBr(_, _, f)) => blk = f,
                    _ => break,
                }
            }
            calls
        };
        assert_eq!(order(&before), order(&k.m));
    }

    /// Where the block writes memory, its reads stay where they are; the arithmetic on them
    /// still moves.
    #[test]
    fn reads_stay_put_where_the_block_writes() {
        let make = || {
            let mut k = kit();
            let (x, gate) = (k.input(0), k.input(1));
            let zero = k.k(0);
            let b = k.b;
            let g = k.m.cmp(b, pred::NE, gate, zero);
            let mut vals = Vec::new();
            for n in 0..5 {
                let r = k.input(5 + n);
                let a = k.m.bin(b, Bin::Add, r, x);
                let old = k.input(2);
                vals.push(k.m.select(b, g, a, old));
            }
            for v in vals {
                k.put(v);
            }
            k.m.terminate(b, Term::Ret);
            k
        };
        let before = make().m;
        let mut k = make();
        let b = k.b;
        let c = if_regions(&mut k.m);
        assert_eq!(
            c,
            IfCounts {
                regions: 1,
                selects: 5,
                sunk: 5
            },
            "the adds move, the reads do not"
        );
        let then = match k.m.blocks[b].term {
            Some(Term::CondBr(_, t, _)) => t,
            other => panic!("{other:?}"),
        };
        assert!(
            k.m.blocks[then]
                .body
                .iter()
                .all(|&i| !matches!(k.m.insts[i as usize].op, Op::Call(..)))
        );
        same_everywhere(&before, &k.m);
    }

    /// The block is a loop's body whose back edge and last write feed the header's phis: they are
    /// told they come from the join, and every store is the same.
    #[test]
    fn a_loop_through_the_block_keeps_its_edges() {
        let make = || {
            let mut k = kit();
            let head = k.b;
            let body = k.m.new_block();
            let exit = k.m.new_block();
            let x = k.input(0);
            k.m.terminate(head, Term::Br(body));
            k.b = body;
            let i32t = k.i32t;
            let i = k.m.phi(body, i32t);
            let acc = k.m.phi(body, i32t);
            let one = k.k(1);
            let three = k.k(3);
            let bit = k.m.bin(body, Bin::And, i, one);
            let zero = k.k(0);
            let g = k.m.cmp(body, pred::NE, bit, zero);
            let mut reg = acc;
            for n in 0..5 {
                let c = k.k(n + 2);
                let a = k.m.bin(body, Bin::Mul, reg, c);
                let a = k.m.bin(body, Bin::Add, a, x);
                reg = k.m.select(body, g, a, reg);
            }
            let next = k.m.bin(body, Bin::Add, i, one);
            let more = k.m.cmp(body, pred::IULT, next, three);
            k.m.terminate(body, Term::CondBr(more, body, exit));
            let z = k.k(0);
            k.m.set_phi(i, vec![(z, head), (next, body)]);
            k.m.set_phi(acc, vec![(x, head), (reg, body)]);
            k.b = exit;
            k.put(reg);
            k.m.terminate(exit, Term::Ret);
            k
        };
        let before = make().m;
        let mut k = make();
        let c = if_regions(&mut k.m);
        assert_eq!(
            c,
            IfCounts {
                regions: 1,
                selects: 5,
                sunk: 10
            }
        );
        same_everywhere(&before, &k.m);
    }
    // ---- round 2, item 3 (2026-12-29) ----

    /// `CMAC_AMD_XR2_GUARD`: `all`, an on word (the gated list), a list with forms; off words and
    /// a word it cannot read: off. Its list joins the default (and the widening) only while
    /// `CMAC_AMD_GUARD_SELECTS` is unset; a program already listed keeps its form; a value set wins.
    #[test]
    fn xr2_guard_adds_its_programs_to_the_default_only() {
        const C1CD9: u64 = 0x1cd9_bc63_4417_a981;
        const A53A: u64 = 0xa53a_7977_fe76_2268;
        for off in [None, Some(""), Some("0"), Some("off"), Some("39f0"), Some("1cd9bc634417a981=zz")] {
            assert_eq!(parse_xr2_guard(off), Xr2Guard::Off, "{off:?}");
        }
        assert_eq!(parse_xr2_guard(Some(" All ")), Xr2Guard::All);
        assert_eq!(parse_xr2_guard(Some("1")), parse_xr2_guard(Some(XR2_GUARD_LIST)), "an on word: the gated list");
        let x = parse_xr2_guard(Some("1cd9bc634417a981,a53a7977fe762268=if"));
        assert_eq!(x, Xr2Guard::Programs(vec![(C1CD9, FORM_GS), (A53A, FORM_IF)]));
        for wide in [false, true] {
            let base = parse_with_wide(None, wide);
            let with = parse_with_extra(None, wide, &x);
            let (Switch::Programs(b), Switch::Programs(w)) = (&base, &with) else { panic!("lists") };
            assert_eq!(w.len(), b.len() + 1, "1cd9 joins, a53a is there already");
            assert_eq!(with.form(C1CD9), Some(FORM_GS));
            assert_eq!(with.form(A53A), base.form(A53A), "a53a keeps its default form");
            assert!(w.is_sorted_by_key(|p| p.0));
            for (h, f) in b {
                assert_eq!(with.form(*h), Some(*f), "{h:016x}");
            }
            assert_eq!(xr2_added(&base, &x), vec![(C1CD9, FORM_GS)]);
            // Off and `all`: the default as before (`all` acts in `takes`).
            assert_eq!(parse_with_extra(None, wide, &Xr2Guard::Off), base);
            assert_eq!(parse_with_extra(None, wide, &Xr2Guard::All), base);
            assert!(xr2_added(&base, &Xr2Guard::All).is_empty());
            // A value set wins whole.
            for v in ["0", "a53a7977fe762268=g"] {
                assert_eq!(parse_with_extra(Some(v), wide, &x), parse_with_wide(Some(v), wide), "{v}");
            }
        }
        // The gated list: none of it in the default or the widening.
        if let Xr2Guard::Programs(list) = parse_xr2_guard(Some(XR2_GUARD_LIST)) {
            let both = parse_with_wide(None, true);
            assert!(list.iter().all(|p| both.form(p.0).is_none()), "{list:x?}");
            // G5 (2026-12-29): 17af (VGPRs up) and 48e7 (SGPRs up) are the user's exceptions to
            // grant, never the on word's.
            for h in [0x17af_15c4_015c_b4b6_u64, 0x48e7_4d16_cbfa_45e3] {
                assert!(list.iter().all(|p| p.0 != h), "{h:016x}");
            }
        } else {
            panic!("the gated list parses");
        }
        // Tests' processes: never armed by hand (their switch is `with_switch`'s).
        assert!(!xr2_all_armed());
    }

    // ---- round 1, lane guard (2026-12-28) ----

    /// The widening adds [`WIDE`] to the default only while `CMAC_AMD_GUARD_SELECTS` is unset;
    /// off, the default is what it was; a value set wins whole either way.
    #[test]
    fn the_widening_adds_its_programs_to_the_default_only() {
        assert_eq!(parse_with_wide(None, false), parse_with_default(None), "off: the default as before");
        let wide = parse_with_wide(None, true);
        let Switch::Programs(list) = &wide else { panic!("the widened default names programs") };
        let Switch::Programs(base) = parse_with_default(None) else { panic!() };
        let Switch::Programs(added) = parse(Some(WIDE)) else { panic!("WIDE parses") };
        assert_eq!(list.len(), base.len() + added.len(), "no WIDE program is in the default already");
        for &(h, f) in &base {
            assert_eq!(wide.form(h), Some(f), "{h:016x} keeps its default form");
        }
        for &(h, f) in &added {
            assert_eq!(wide.form(h), Some(f), "{h:016x}");
        }
        assert_eq!(wide.form(0x940c_2635_dc13_12f4), Some(FORM_GS | FORM_IF));
        assert_eq!(wide.form(0xfd46_5200_3220_8bed), None, "fd46 runs its forced word's guard set already");
        for v in ["0", "off", "a53a7977fe762268=g"] {
            assert_eq!(parse_with_wide(Some(v), true), parse(Some(v)), "{v}");
        }
        assert!(!wide_asked() && !wide_armed(), "off unless set");
        with_xr1(true, false, || assert!(wide_asked()));
    }

    #[test]
    fn the_round_one_switches_take_on_words_only() {
        for on in ["1", "on", "ON", " true ", "yes"] {
            assert!(on_word(Some(on)), "{on:?}");
        }
        for off in [None, Some(""), Some("0"), Some("off"), Some("2"), Some("all")] {
            assert!(!on_word(off), "{off:?}");
        }
        assert!(!med3_trim_armed_for(false, true), "never on another maker's card");
        assert!(med3_trim_armed_for(true, true) && !med3_trim_armed_for(true, false));
        assert!(!med3_trim_armed() && med3_counts().is_none(), "off unless set");
        with_xr1(false, true, || assert_eq!(med3_counts(), Some(Med3Counts::default())));
    }

    /// The trim keys every program while armed and none while off (the digest as it was).
    #[test]
    fn the_med3_trim_keys_only_while_armed() {
        let digest = |h: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed(h, &mut f);
            (fed, f.finish_for_tests())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        assert_eq!(digest(7), (false, empty), "off: nothing fed");
        with_xr1(true, false, || assert_eq!(digest(7), (false, empty), "the widening alone keys through takes()"));
        with_xr1(false, true, || {
            let (fed, d) = digest(7);
            assert!(fed && d != empty);
            assert_eq!(digest(7), (true, d), "the same twice");
            assert_eq!(digest(0), (false, empty), "no program entered");
        });
    }

    #[test]
    fn the_med3_trim_takes_the_clamp_layouts_only() {
        let (x, k) = (None, Some);
        assert!(med3_nan_select_identity([x, k(0.0), k(1.0)]));
        assert!(med3_nan_select_identity([k(0.0), x, k(1.0)]));
        assert!(med3_nan_select_identity([x, k(-0.0), k(1.0)]));
        assert!(med3_nan_select_identity([x, k(f32::MIN), k(f32::MAX)]));
        assert!(med3_nan_select_identity([x, k(f32::MIN_POSITIVE), k(2.0)]));
        for no in [
            [x, k(1.0), k(0.0)],                     // the smaller constant third
            [k(0.0), k(1.0), x],                     // the variable third
            [x, k(1.0), k(1.0)],                     // no strict order
            [x, k(-0.0), k(0.0)],                    // the +-0 tie
            [x, k(1e-40), k(1.0)],                   // a subnormal bound
            [x, k(0.0), k(1e-40)],                   // a subnormal bound
            [x, k(f32::NEG_INFINITY), k(1.0)],       // not finite
            [x, k(0.0), k(f32::INFINITY)],           // not finite
            [x, k(f32::NAN), k(1.0)],                // NaN
            [x, x, k(1.0)],                          // two variables
            [k(0.0), k(0.5), k(1.0)],                // no variable
            [x, k(0.0), x],                          // no third constant
        ] {
            assert!(!med3_nan_select_identity(no), "{no:?}");
        }
    }

    /// A host's FMin / FMax with a NaN operand (the models the proof covers): `Other` gives the
    /// other operand (D3D, AMD's non-IEEE mode); `Quiet` quiets a signalling NaN and gives it,
    /// and a quiet one gives the other operand (IEEE mode); `First` gives the first NaN operand,
    /// quieted (a propagating host; not D3D's, covered for good measure).
    #[derive(Clone, Copy, Debug)]
    enum Model {
        Other,
        Quiet,
        First,
    }

    fn is_nan(x: u32) -> bool {
        x & 0x7fff_ffff > 0x7f80_0000
    }

    fn min_max(model: Model, max: bool, x: u32, y: u32) -> u32 {
        let quiet = |v: u32| v | 0x0040_0000;
        let snan = |v: u32| is_nan(v) && v & 0x0040_0000 == 0;
        match model {
            Model::Other => {}
            Model::Quiet => {
                if snan(x) {
                    return quiet(x);
                }
                if snan(y) {
                    return quiet(y);
                }
            }
            Model::First => {
                if is_nan(x) {
                    return quiet(x);
                }
                if is_nan(y) {
                    return quiet(y);
                }
            }
        }
        if is_nan(x) {
            return y;
        }
        if is_nan(y) {
            return x;
        }
        let (a, b) = (f32::from_bits(x), f32::from_bits(y));
        if (a > b) == max { x } else { y }
    }

    /// Today's non-IEEE med3 (`Lower::med3`) and the trimmed one, on a model host.
    fn med3_both(model: Model, a: u32, b: u32, c: u32) -> (u32, u32) {
        let min = |x, y| min_max(model, false, x, y);
        let max = |x, y| min_max(model, true, x, y);
        let lo = min(a, b);
        let median = max(lo, min(max(a, b), c));
        let least = min(lo, c);
        let today = if is_nan(a) || is_nan(b) || is_nan(c) { least } else { median };
        (today, median)
    }

    const PAIRS: [(f32, f32); 9] = [
        (0.0, 1.0),
        (-1.0, 1.0),
        (-0.0, 1.0),
        (-2.0, -1.0),
        (0.5, 0.500_000_06),
        (f32::MIN, f32::MAX),
        (f32::MIN_POSITIVE, 1.0),
        (-65504.0, 65504.0),
        (0.0, f32::MIN_POSITIVE),
    ];

    /// Every NaN `x` (both signs, every payload), each pair of [`PAIRS`] in both layouts the
    /// trim takes and each host model: the trimmed med3 gives today's bits. The layout the trim
    /// refuses (the smaller constant third) differs, so the test can tell.
    #[test]
    fn med3_trim_is_exact_on_every_nan() {
        for (k1, k2) in PAIRS {
            assert!(med3_nan_select_identity([None, Some(k1), Some(k2)]), "{k1} {k2}");
            let (k1, k2) = (k1.to_bits(), k2.to_bits());
            for model in [Model::Other, Model::Quiet, Model::First] {
                for sign in [0, 0x8000_0000u32] {
                    for payload in 1..=0x007f_ffffu32 {
                        let x = sign | 0x7f80_0000 | payload;
                        let (t, n) = med3_both(model, x, k1, k2);
                        assert_eq!(t, n, "{model:?} x {x:08x} slot a, k {k1:08x} {k2:08x}");
                        let (t, n) = med3_both(model, k1, x, k2);
                        assert_eq!(t, n, "{model:?} x {x:08x} slot b, k {k1:08x} {k2:08x}");
                    }
                }
            }
        }
        let (t, n) = med3_both(Model::Other, 0x7fc0_0000, 2.0f32.to_bits(), 1.0f32.to_bits());
        assert_ne!(t, n, "the refused layout is not the identity");
    }

    /// All 2^32 `x` in both layouts, every model, three pairs (about a minute on 16 threads:
    /// `cargo test --release -p cmac-shader med3_trim_is_exact_on_every_input -- --ignored`).
    #[test]
    #[ignore]
    fn med3_trim_is_exact_on_every_input() {
        let threads = 16u64;
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    let (from, to) = ((1u64 << 32) * t / threads, (1u64 << 32) * (t + 1) / threads);
                    for (k1, k2) in [(0.0f32, 1.0f32), (-1.0, 1.0), (f32::MIN, f32::MAX)] {
                        let (k1, k2) = (k1.to_bits(), k2.to_bits());
                        for model in [Model::Other, Model::Quiet, Model::First] {
                            for x in from..to {
                                let x = x as u32;
                                let (t, n) = med3_both(model, x, k1, k2);
                                assert_eq!(t, n, "{model:?} x {x:08x} slot a");
                                let (t, n) = med3_both(model, k1, x, k2);
                                assert_eq!(t, n, "{model:?} x {x:08x} slot b");
                            }
                        }
                    }
                });
            }
        });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
