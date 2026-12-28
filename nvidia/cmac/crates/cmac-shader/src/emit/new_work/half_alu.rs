// cmac-key:sibling-begin
// cmac-key:new-work-begin half-alu
//! Native 16-bit float add, subtract and multiply on an AMD card (`CMAC_AMD_HALF_ALU`;
//! 2026-12-25, the cut plan's X2 step 2, `research/cut-plan/sections/00-cross-cutting.md`).
//!
//! Today every console `v_add_f16`, `v_sub_f16`, `v_subrev_f16`, `v_mul_f16` and their packed
//! forms (`v_pk_add_f16`, `v_pk_mul_f16`) is lowered as: widen both halves to f32, the f32 op,
//! then the exact integer narrowing back to 16 bits (`Lower::f16_short`, about 17 VALU a site on
//! the card). Where this takes a program, a site whose console rounding is to nearest even
//! (MODE's 16-bit field known to be 0 there), with no output modifier (`omod == 0`) and no clamp,
//! is lowered as one flag-less DXIL `half` `fadd` / `fsub` / `fmul` between `i16` bitcasts
//! instead: the card's own `v_add_f16` / `v_mul_f16`. Ported from larp-more-better v0.8.1
//! (GPL-3.0): `lmb-shader` `emit/lower.rs` `valu16_op` / `half_hsrc` / `finish_half`, with
//! `TypeDef::Half` and the `NATIVE_16BIT` shader flags (`emit/bitcode.rs`, `emit/shader.rs`).
//!
//! Everything else keeps today's lowering: fma / mad / mac, rcp, rsq, sqrt, cvt, the mix ops,
//! med3, max / min, interpolants, round toward zero, a mode not known at the site, `omod` and
//! clamp.
//!
//! Exact, the same bits as today for every pair of non-NaN halves (`tests` below):
//! - today's f32 sum, difference or product of two halves rounds once to f32 and once more to
//!   f16; f32's 24 bits are at least 2 x 11 + 2, so the double rounding gives the correctly
//!   rounded half (Figueroa 1995), which is what the card's native op gives under the host's
//!   float mode (0xC0: round to nearest even, 16-bit denormals kept, measured in RGA ELFs);
//! - `tests::every_half_pair` checks it for all 2^32 ordered pairs of every op (ignored: run it
//!   with `--release -- --ignored`), `tests::every_half_against_a_dense_sample` on every run;
//! - source modifiers are applied to the bits (`abs`: clear bit 15, `neg`: flip it), as the
//!   card does; today's f32 `fabs` / `-0 - x` give the same value for every non-NaN half.
//!
//! NaNs (a documented difference, not proven): with a NaN in, or a NaN out (inf - inf, 0 * inf),
//! both forms give a NaN half, but its sign and payload are the card's choice in both: today
//! the f32 op's NaN, narrowed as `f16_short` does (top 10 payload bits, quieted, sign kept);
//! natively the 16-bit op's NaN. On the CPU model the two agree in NaN-ness only. The card
//! self-test below settles the payloads.
//!
//! AMD only, refused unless the host is AMD's ([`set_host_native_16bit`] after
//! `lower::set_host_amd`), its device reports native 16-bit shader operations
//! (`D3D12_OPTIONS4.Native16BitShaderOpsSupported`), and the switch names the program:
//! `CMAC_AMD_HALF_ALU=59b1ba494f18c894,659fe9cae59dbd88` (program hashes, as `by_hash` and the
//! logs name them; `,`, `;` or spaces between), or `all` (also `1`, `on`, `true`, `yes`);
//! empty, `0`, `off`, `false`, `no` or a value it cannot read: off. Unset: the AMD default
//! ([`AMD_DEFAULT`], [`parse_with_default`]), on by default on an AMD card since 2026-12-25 (the
//! cut plan); any value set, an off word too, wins over it.
//!
//! Startup probe: the refusal on a device without native 16-bit operations, or one whose
//! answer is unknown (the query failed, or no device was made), is the probe this lane builds.
//! The card self-test the plan asks for is a compute pass of every pair of halves through
//! today's lowering and through this one, compared bit for bit, NaN payloads included, run
//! once at the host's start before any translation is keyed; on a mismatch this is refused for
//! the run ([`Refusal`] would get a reason of its own). It is not built yet: until it is, the
//! default stays a by-hash list, and the RGA gate (no `s_round_mode` write before the native ops,
//! no `v_fma_f16` / `v_fmac_f16` / `v_pk_fma_f16` past the console's count, VGPRs and waves no
//! worse) and one off/on picture check are what stand behind a program in it. The six programs of
//! [`AMD_DEFAULT`] passed both (the four tree programs first, then 71883e and 5964b7 on chain 9's
//! fixed-exposure Benchmark pictures) (2026-12-25: RGA gfx1100 on the run's own saves, the
//! plain and the quad form), and the Benchmark flights measured their card time a frame at
//! 0.306 ms before and 0.200 ms with them (31-37% less each).
//!
//! Keys: this file is a new-work source of its own part (`NewWorkPart::HalfAlu`); every line it
//! adds to a keyed source (`lower.rs`, `bitcode.rs`, `shader.rs`, `by_hash.rs`, `emit/mod.rs`)
//! lies in a new-work region tagged `half-alu` inside a sibling region, so no stock, sibling,
//! feature or other part's digest moves. A program this takes has its part's code in its own
//! rules digest ([`feed`], from `by_hash::rules_for`); no other program's key, and no NVIDIA
//! card's, takes anything.
//!
//! Black box: each program it lowers is told to the host's note ([`set_note`]) with its native
//! sites by kind and the sites it kept on today's lowering, again whenever a later lowering of it
//! (a retry) changes those; `cmac-gpu` logs it, records a `log_event` and keeps the meta
//! `shader.half_alu` / `shader.half_alu.counts`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_HALF_ALU";

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Not taken anywhere (unset, an off word, or a value it cannot read).
    Off,
    /// Every program.
    All,
    /// Only these programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the switch names the program `hash`.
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
    if ["all", "1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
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

/// 2026-12-25 (the cut plan). The programs the native half form takes on an AMD card with the
/// switch unset (sorted): the four tree programs the RGA gate and a noon picture pair passed, and
/// since the cut plan's chain 9 two lighting programs (71883e, 5964b7) that passed the RGA gate and
/// a fixed-exposure picture trio (Benchmark: 71883e 0.138 -> 0.085 ms a frame).
pub const AMD_DEFAULT: [u64; 6] = [
    0x5964_b734_c70b_91eb,
    0x59b1_ba49_4f18_c894,
    0x659f_e9ca_e59d_bd88,
    0x7115_e46a_79c7_8f98,
    0x7188_3e40_620a_567a,
    0xb8ca_32a6_899b_87fb,
];

/// [`parse`], with the switch unset (`None`) the AMD default list ([`AMD_DEFAULT`]) in place of
/// off: any value set, an off word too, is [`parse`]'s.
pub fn parse_with_default(value: Option<&str>) -> Switch {
    match value {
        None => Switch::Programs(AMD_DEFAULT.to_vec()),
        Some(_) => parse(value),
    }
}

/// Whether this process's switch is the AMD default (the switch unset; false in tests, whose
/// switch is [`with_switch`]'s).
pub fn from_default() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        static UNSET: OnceLock<bool> = OnceLock::new();
        *UNSET.get_or_init(|| std::env::var_os(SWITCH).is_none())
    }
}

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation changes).
    static TEST_SWITCH: std::cell::RefCell<Switch> = const { std::cell::RefCell::new(Switch::Off) };
}

/// Runs `f` with the switch as `switch` on this thread, on an AMD host with native 16-bit
/// operations (tests).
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
        SWITCH_READ.get_or_init(|| parse_with_default(std::env::var(SWITCH).ok().as_deref())).clone()
    }
}

/// The host device's native 16-bit shader operations, as the host said them
/// ([`set_host_native_16bit`]): 0 not said, 1 yes, 2 no, 3 the query failed.
static NATIVE_16BIT: AtomicU8 = AtomicU8::new(0);

/// Tells the translator whether the host device runs native 16-bit shader operations
/// (`D3D12_OPTIONS4.Native16BitShaderOpsSupported`; `None`: the query failed). Said once, with
/// the vendor (`set_host_amd`), before any translation is keyed.
pub fn set_host_native_16bit(ops: Option<bool>) {
    let v = match ops {
        Some(true) => 1,
        Some(false) => 2,
        None => 3,
    };
    NATIVE_16BIT.store(v, Ordering::Relaxed);
}

/// What [`set_host_native_16bit`] said: `None` before it was said or when the query failed.
pub fn host_native_16bit() -> Option<bool> {
    match NATIVE_16BIT.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Why the switch is on but nothing is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The host is not AMD's.
    NotAmd,
    /// The device has no native 16-bit shader operations.
    No16BitOps,
    /// The device's native 16-bit shader operations are not known (no device made, or the
    /// query failed): taken as none.
    Unknown16BitOps,
}

impl Refusal {
    /// The words the logs give it.
    pub fn text(self) -> &'static str {
        match self {
            Refusal::NotAmd => "not an AMD card",
            Refusal::No16BitOps => "the device has no native 16-bit shader operations",
            Refusal::Unknown16BitOps => "the device's native 16-bit shader operations are not known",
        }
    }
}

/// What the switch comes to on a host that is AMD's or not (`amd`), with native 16-bit
/// operations as `ops`: `Ok(true)` armed, `Ok(false)` off, `Err` on but refused.
pub fn state_for(amd: bool, ops: Option<bool>, switch: &Switch) -> Result<bool, Refusal> {
    if *switch == Switch::Off {
        return Ok(false);
    }
    if !amd {
        return Err(Refusal::NotAmd);
    }
    match ops {
        Some(true) => Ok(true),
        Some(false) => Err(Refusal::No16BitOps),
        None => Err(Refusal::Unknown16BitOps),
    }
}

/// [`state_for`] in this process. (In tests the switch alone: [`with_switch`] stands for an AMD
/// host with native 16-bit operations.)
pub fn state() -> Result<bool, Refusal> {
    if cfg!(test) {
        return state_for(true, Some(true), &switch());
    }
    state_for(super::lower::host_is_amd(), host_native_16bit(), &switch())
}

/// Whether this is armed in this process ([`state`] `Ok(true)`).
pub fn armed() -> bool {
    state() == Ok(true)
}

/// Whether the program `hash` is taken ([`armed`], and the switch names it).
pub(crate) fn takes(hash: u64) -> bool {
    // (2026-12-28, to-do 11: a tuned scope's half-forms knob for this program, AMD only)
    if let Some(on) = super::tune::half_alu_here(hash) {
        return on;
    }
    armed() && switch().takes(hash)
}

/// The rules digest's tag of a program this takes (`HALF16`, version 1).
const HALF_ALU_TAG: u64 = 0x4841_4c46_3136_0001;

/// `program`'s part of its rules digest (`by_hash::rules_for`'s sibling feeds): the tag and
/// this part's code where [`takes`] says so; nothing for any other program, so every other key,
/// on every host, is the one it was. The part's value form (`CMAC_AMD_HALF_VALUE`,
/// `bitcode::opt::half_value`) is fed the same way, with its own tag, where it takes the
/// program; a program the half-alu switch alone takes is fed as before.
pub(in crate::emit) fn feed(hash: u64, f: &mut super::by_hash::Feed) -> bool {
    let alu = takes(hash);
    let value = super::bitcode::opt::half_value::takes(hash);
    // (2026-12-28, the translator plan's round 1, lane f16: P2 and P3, each with its own tag)
    use super::f16_xr1::{Form, RTZ_TAG, VALUE_TAG};
    let xr1_value = super::f16_xr1::takes(Form::Value, hash);
    let xr1_rtz = super::f16_xr1::takes(Form::Rtz, hash);
    if !alu && !value && !xr1_value && !xr1_rtz {
        return false;
    }
    if alu {
        f.u64(HALF_ALU_TAG);
    }
    if value {
        f.u64(HALF_VALUE_TAG);
    }
    if xr1_value {
        f.u64(VALUE_TAG);
    }
    if xr1_rtz {
        f.u64(RTZ_TAG);
    }
    f.bytes(crate::new_work_code(crate::NewWorkPart::HalfAlu));
    true
}

/// The value form's tag in a rules digest (`feed`): "HALFVAL" and 1.
const HALF_VALUE_TAG: u64 = 0x4841_4c46_5641_0001;

/// The site kinds, in [`HalfAluSites::native`]'s order.
pub const KINDS: [&str; 6] = ["v_add_f16", "v_sub_f16", "v_subrev_f16", "v_mul_f16", "v_pk_add_f16", "v_pk_mul_f16"];

/// The reasons a site of one of [`KINDS`] keeps today's lowering, in [`HalfAluSites::kept`]'s
/// order: rounding toward zero, a rounding mode not known (or toward an infinity), an output
/// modifier, clamp.
pub const KEPT: [&str; 4] = ["rtz", "mode unknown", "omod", "clamp"];

/// The kind index of a console instruction of [`KINDS`] (VOP1/2/3 names, or the packed op's name
/// after `v_pk_`).
pub(crate) fn kind_of(name: &str) -> Option<usize> {
    let name = name.strip_prefix("v_pk_").map_or(name, |op| match op {
        "add_f16" => "v_pk_add_f16",
        "mul_f16" => "v_pk_mul_f16",
        _ => "",
    });
    KINDS.iter().position(|k| *k == name)
}

/// Whether a site with output modifier `omod`, clamp `clamp` and MODE's 16-bit rounding `round16`
/// (`Some(0)` to nearest even, `Some(3)` toward zero, `None` not known) keeps today's lowering,
/// and why ([`KEPT`]'s index); `None`: it is taken natively.
pub(crate) fn kept_reason(omod: u8, clamp: bool, round16: Option<u8>) -> Option<usize> {
    match round16 {
        Some(0) if omod == 0 && !clamp => None,
        Some(0) if omod != 0 => Some(2),
        Some(0) => Some(3),
        Some(3) => Some(0),
        _ => Some(1),
    }
}

/// One lowering's sites.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HalfAluSites {
    /// Taken natively, by [`KINDS`] (a packed instruction counts once for its two halves).
    pub native: [u32; 6],
    /// Kept on today's lowering, by [`KEPT`].
    pub kept: [u32; 4],
}

impl HalfAluSites {
    /// Counts a site of kind `kind` kept for `kept` (`None`: taken); whether it is taken.
    pub(crate) fn count(&mut self, kind: usize, kept: Option<usize>) -> bool {
        match kept {
            None => {
                self.native[kind] += 1;
                true
            }
            Some(why) => {
                self.kept[why] += 1;
                false
            }
        }
    }

    pub fn native_total(&self) -> u32 {
        self.native.iter().sum()
    }

    pub fn kept_total(&self) -> u32 {
        self.kept.iter().sum()
    }

    /// `v_add_f16 3, v_mul_f16 2` (the kinds with sites), or `none`.
    pub fn native_text(&self) -> String {
        list_text(&KINDS, &self.native)
    }

    /// `rtz 4, omod 1` (the reasons with sites), or `none`.
    pub fn kept_text(&self) -> String {
        list_text(&KEPT, &self.kept)
    }
}

fn list_text(names: &[&str], counts: &[u32]) -> String {
    let parts: Vec<String> = names.iter().zip(counts).filter(|(_, n)| **n > 0).map(|(k, n)| format!("{k} {n}")).collect();
    if parts.is_empty() { "none".to_owned() } else { parts.join(", ") }
}

/// The programs lowered since the start, and their sites.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HalfAluCounts {
    /// Programs lowered with this taking them.
    pub programs: u64,
    /// Their sites taken natively.
    pub native: u64,
    /// Their sites kept on today's lowering.
    pub kept: u64,
}

/// One program lowered, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HalfAluNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    /// Its sites, as its latest lowering made them.
    pub sites: HalfAluSites,
    /// [`counts`] with this lowering counted (in place of the program's earlier one).
    pub counts: HalfAluCounts,
}

static NOTE: OnceLock<fn(&HalfAluNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&HalfAluNote)) {
    let _ = NOTE.set(note);
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The counts so far.
pub fn counts() -> HalfAluCounts {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.counts).unwrap_or_default()
}

/// The programs lowered: each program's latest lowering, and the totals of those.
#[derive(Default)]
struct Survey {
    seen: HashMap<u64, HalfAluSites>,
    counts: HalfAluCounts,
}

impl Survey {
    /// Takes in the program `program`'s lowering with `sites`: whether it is news to tell. A
    /// program lowered again replaces what its last lowering counted; the same again is no
    /// news. A hash of 0 (outside a translation) is counted each time.
    fn take(&mut self, program: u64, sites: HalfAluSites) -> bool {
        let before = if program == 0 { None } else { self.seen.insert(program, sites) };
        match before {
            Some(was) if was == sites => return false,
            Some(was) => {
                self.counts.native -= u64::from(was.native_total());
                self.counts.kept -= u64::from(was.kept_total());
            }
            None => self.counts.programs += 1,
        }
        self.counts.native += u64::from(sites.native_total());
        self.counts.kept += u64::from(sites.kept_total());
        true
    }
}

#[cfg(test)]
thread_local! {
    /// The last sites surveyed on this thread (tests).
    static LAST: std::cell::Cell<Option<HalfAluSites>> = const { std::cell::Cell::new(None) };
}

/// The last sites surveyed on this thread, taken (tests).
#[cfg(test)]
pub(crate) fn take_last() -> Option<HalfAluSites> {
    LAST.take()
}

/// The program `program` was lowered with `sites`: counted by its latest lowering and told
/// whenever that changes what was told.
pub(crate) fn survey(program: u64, sites: HalfAluSites) {
    #[cfg(test)]
    LAST.set(Some(sites));
    let counts = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, sites) {
            return;
        }
        s.counts
    };
    if let Some(note) = NOTE.get() {
        note(&HalfAluNote { program, sites, counts });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::f16native::model::short;

    #[test]
    fn the_switch_is_off_unless_it_says_all_or_programs() {
        for off in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("FALSE"), Some("no"), Some("maybe"), Some("59b1,zz")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        for all in ["all", "ALL", "1", "on", "true", "yes", " all "] {
            assert_eq!(parse(Some(all)), Switch::All, "{all}");
        }
        let list = parse(Some("59b1ba494f18c894, 0x659fe9cae59dbd88;7115e46a79c78f98 59b1ba494f18c894"));
        assert_eq!(list, Switch::Programs(vec![0x59b1_ba49_4f18_c894, 0x659f_e9ca_e59d_bd88, 0x7115_e46a_79c7_8f98]));
        assert!(list.takes(0x7115_e46a_79c7_8f98) && !list.takes(0xb8ca_32a6_899b_87fb));
        assert_eq!(parse(Some("159b1ba494f18c894")), Switch::Off, "more than 16 hex digits is no program hash");
    }

    #[test]
    fn refused_off_amd_and_without_native_16bit_operations() {
        let all = Switch::All;
        assert_eq!(state_for(true, Some(true), &Switch::Off), Ok(false));
        assert_eq!(state_for(false, Some(true), &Switch::Off), Ok(false), "off: nothing to refuse");
        assert_eq!(state_for(true, Some(true), &all), Ok(true));
        assert_eq!(state_for(false, Some(true), &all), Err(Refusal::NotAmd), "never on another maker's card");
        assert_eq!(state_for(true, Some(false), &all), Err(Refusal::No16BitOps));
        assert_eq!(state_for(true, None, &all), Err(Refusal::Unknown16BitOps));
        assert_eq!(state_for(false, None, &Switch::Programs(vec![1])), Err(Refusal::NotAmd));
        assert!(!armed() && !takes(0), "off by default");
        with_switch(Switch::Programs(vec![7]), || assert!(armed() && takes(7) && !takes(8)));
    }

    /// 2026-12-25. Unset, the AMD default list; any value set wins, an off word too; the default
    /// is refused off AMD and without native 16-bit operations like any list, so an NVIDIA card's
    /// translation and keys take nothing from it.
    #[test]
    fn unset_takes_the_amd_default_and_a_value_set_wins() {
        let default = parse_with_default(None);
        assert_eq!(default, Switch::Programs(AMD_DEFAULT.to_vec()));
        assert!(AMD_DEFAULT.is_sorted(), "takes binary-searches the list");
        assert!(AMD_DEFAULT.iter().all(|&h| default.takes(h)) && !default.takes(0x45f0_8139_6c2c_59ba));
        for off in ["", "0", "off", "no", "maybe"] {
            assert_eq!(parse_with_default(Some(off)), Switch::Off, "{off:?}");
        }
        assert_eq!(parse_with_default(Some("all")), Switch::All);
        assert_eq!(parse_with_default(Some("59b1ba494f18c894")), Switch::Programs(vec![0x59b1_ba49_4f18_c894]));
        assert_eq!(state_for(true, Some(true), &default), Ok(true));
        assert_eq!(state_for(false, Some(true), &default), Err(Refusal::NotAmd), "never on an NVIDIA card");
        assert_eq!(state_for(true, Some(false), &default), Err(Refusal::No16BitOps));
        assert_eq!(state_for(true, None, &default), Err(Refusal::Unknown16BitOps));
        assert!(!from_default(), "a test's switch is with_switch's");
    }

    #[test]
    fn a_site_is_taken_only_to_nearest_even_without_modifiers() {
        assert_eq!(kept_reason(0, false, Some(0)), None);
        assert_eq!(kept_reason(0, false, Some(3)), Some(0));
        assert_eq!(kept_reason(0, false, None), Some(1));
        assert_eq!(kept_reason(0, false, Some(1)), Some(1), "toward +infinity");
        assert_eq!(kept_reason(1, false, Some(0)), Some(2));
        assert_eq!(kept_reason(0, true, Some(0)), Some(3));
        assert_eq!(kind_of("v_add_f16"), Some(0));
        assert_eq!(kind_of("v_subrev_f16"), Some(2));
        assert_eq!(kind_of("v_pk_mul_f16"), Some(5));
        for other in ["v_fma_f16", "v_mac_f16", "v_max_f16", "v_cvt_f16_f32", "v_pk_fma_f16", "v_rcp_f16", "v_add_f32"] {
            assert_eq!(kind_of(other), None, "{other}");
        }
    }

    #[test]
    fn a_program_lowered_again_counts_by_its_latest_lowering() {
        let sites = |n: u32, k: u32| HalfAluSites { native: [n, 0, 0, 0, 0, 0], kept: [k, 0, 0, 0] };
        let mut s = Survey::default();
        assert!(s.take(7, sites(3, 1)));
        assert!(s.take(7, sites(5, 1)));
        assert!(!s.take(7, sites(5, 1)));
        assert!(s.take(8, sites(1, 0)));
        assert_eq!(s.counts, HalfAluCounts { programs: 2, native: 6, kept: 1 });
        assert_eq!(sites(3, 1).native_text(), "v_add_f16 3");
        assert_eq!(sites(0, 0).kept_text(), "none");
    }

    /// The feed keys only the programs the switch takes, and nothing with the switch off.
    #[test]
    fn the_feed_keys_only_the_programs_taken() {
        let fed = |h: u64| {
            let mut f = super::super::by_hash::Feed::for_tests();
            let any = feed(h, &mut f);
            (any, f.finish_for_tests())
        };
        let (off, off_digest) = fed(7);
        assert!(!off);
        with_switch(Switch::Programs(vec![7]), || {
            let (on, on_digest) = fed(7);
            assert!(on && on_digest != off_digest);
            assert_eq!(fed(8), (false, off_digest), "another program: nothing fed");
        });
    }

    /// The half `h` as an f32, exactly (NaN: its payload in the top bits, quieted, as the
    /// card's `legacyF16ToF32` gives it).
    fn widen(h: u32) -> f32 {
        let sign = (h & 0x8000) << 16;
        let e = (h >> 10) & 0x1F;
        let m = h & 0x3FF;
        if e == 0x1F {
            let quiet = if m != 0 { 0x40_0000 } else { 0 };
            return f32::from_bits(sign | 0x7F80_0000 | m << 13 | quiet);
        }
        let v = if e == 0 { f64::from(m) * 2f64.powi(-24) } else { f64::from(m + 1024) * 2f64.powi(e as i32 - 25) };
        f32::from_bits((v as f32).to_bits() | sign)
    }

    /// The binary16 of the exact (finite or infinite) `v`, rounded once to nearest even:
    /// what an IEEE half operation gives on exact operands (independent of both lowerings).
    fn half_of(v: f64) -> u32 {
        let sign = if v.is_sign_negative() { 0x8000 } else { 0 };
        let a = v.abs();
        if a.is_infinite() || a >= 65520.0 {
            return sign | 0x7C00;
        }
        if a < 2f64.powi(-14) {
            // in units of the smallest denormal: exact scaling, then one rounding
            return sign | (a * 2f64.powi(24)).round_ties_even() as u32;
        }
        let e = ((a.to_bits() >> 52) & 0x7FF) as i32 - 1023;
        let mut m = (a * 2f64.powi(10 - e)).round_ties_even() as u32;
        let mut e = e;
        if m == 2048 {
            m = 1024;
            e += 1;
        }
        debug_assert!(e <= 15, "past 65520 handled above");
        sign | ((e + 15) as u32) << 10 | (m - 1024)
    }

    fn is_nan16(h: u32) -> bool {
        (h & 0x7FFF) > 0x7C00
    }

    /// Ops: 0 add, 1 sub, 2 subrev, 3 mul. Today's lowering: the f32 op of the widened halves,
    /// narrowed by `f16_short`'s model (RNE, not exact).
    fn today(op: u8, a: u32, b: u32) -> u32 {
        let (x, y) = (widen(a), widen(b));
        let r = match op {
            0 => x + y,
            1 => x - y,
            2 => y - x,
            _ => x * y,
        };
        short(r.to_bits(), false, false)
    }

    /// The native half op: the exact result (f64 holds every sum, difference and product of two
    /// halves exactly) rounded once to a half; `None` where it is a NaN.
    fn native(op: u8, a: u32, b: u32) -> Option<u32> {
        if is_nan16(a) || is_nan16(b) {
            return None;
        }
        let (x, y) = (f64::from(widen(a)), f64::from(widen(b)));
        let r = match op {
            0 => x + y,
            1 => x - y,
            2 => y - x,
            _ => x * y,
        };
        (!r.is_nan()).then(|| half_of(r))
    }

    /// Compares one pair for every op: today's bits equal the native ones for every non-NaN
    /// result; where the native result is a NaN, today's is a NaN too. Returns the NaN results.
    fn check(a: u32, b: u32) -> u32 {
        let mut nans = 0;
        for op in 0..4u8 {
            let t = today(op, a, b);
            match native(op, a, b) {
                Some(n) => assert_eq!(t, n, "op {op} a={a:#06x} b={b:#06x}: today {t:#06x}, native {n:#06x}"),
                None => {
                    assert!(is_nan16(t), "op {op} a={a:#06x} b={b:#06x}: a NaN result, today {t:#06x}");
                    nans += 1;
                }
            }
        }
        nans
    }

    #[test]
    fn the_reference_rounds_as_ieee_on_known_values() {
        assert_eq!(half_of(1.0), 0x3C00);
        assert_eq!(half_of(-2.0), 0xC000);
        assert_eq!(half_of(65504.0), 0x7BFF);
        assert_eq!(half_of(65519.99), 0x7BFF);
        assert_eq!(half_of(65520.0), 0x7C00, "the tie at the top rounds to infinity");
        assert_eq!(half_of(2f64.powi(-24)), 0x0001);
        assert_eq!(half_of(2f64.powi(-25)), 0x0000, "a tie to even: zero");
        assert_eq!(half_of(3.0 * 2f64.powi(-25)), 0x0002, "a tie to even: two");
        assert_eq!(half_of(-0.0), 0x8000);
        assert_eq!(half_of(1.0 + 2f64.powi(-11)), 0x3C00, "a tie to even at one");
        assert_eq!(half_of(1.0 + 3.0 * 2f64.powi(-11)), 0x3C02);
        assert_eq!(half_of(2f64.powi(-14) - 2f64.powi(-25)), 0x0400, "a denormal rounding up to the smallest normal");
        for h in 0..=0xFFFFu32 {
            if !is_nan16(h) {
                assert_eq!(half_of(f64::from(widen(h))), h, "every half round-trips: {h:#06x}");
            }
        }
    }

    /// Every half against a dense sample of the other operand (both orders): every half with
    /// low 10 bits 0, 1, 0x1FF, 0x200, 0x201, 0x3FE, 0x3FF and every exponent and sign, plus
    /// 1,024 pseudo-random halves. On every run.
    #[test]
    fn every_half_against_a_dense_sample() {
        let mut sample: Vec<u32> = Vec::new();
        for hi in 0..64u32 {
            for lo in [0, 1, 0x1FF, 0x200, 0x201, 0x3FE, 0x3FF] {
                sample.push(hi << 10 | lo);
            }
        }
        let mut seed = 0x2545_F491u32;
        for _ in 0..1024 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            sample.push(seed >> 16);
        }
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16) as u32;
        std::thread::scope(|s| {
            for t in 0..threads {
                let sample = &sample;
                s.spawn(move || {
                    for a in (t..=0xFFFF).step_by(threads as usize) {
                        for &b in sample {
                            check(a, b);
                            check(b, a);
                        }
                    }
                });
            }
        });
    }

    /// Every ordered pair of halves, all four ops (2^32 pairs): `cargo test --release -p
    /// cmac-shader -- --ignored every_half_pair`.
    #[test]
    #[ignore = "2^32 pairs; run with --release"]
    fn every_half_pair() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()) as u32;
        let nans = std::sync::atomic::AtomicU64::new(0);
        std::thread::scope(|s| {
            for t in 0..threads {
                let nans = &nans;
                s.spawn(move || {
                    let mut n = 0u64;
                    for a in (t..=0xFFFF).step_by(threads as usize) {
                        for b in 0..=0xFFFF {
                            n += u64::from(check(a, b));
                        }
                    }
                    nans.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                });
            }
        });
        eprintln!("every_half_pair: 4 x 2^32 results checked, {} of them NaN (NaN-ness only)", nans.into_inner());
    }

    /// The pin: the hooks are `half-alu` regions inside sibling regions of the keyed sources,
    /// and taking them out leaves every stock code (`code_of`) as it is; the AMD code key and an
    /// NVIDIA card's new-work key do not take this part.
    #[test]
    fn the_hooks_move_no_stock_or_nvidia_key() {
        const BEGIN: &str = "// cmac-key:new-work-begin half-alu";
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
        let mut hooked = 0;
        for source in crate::sources() {
            let regions = source.lines().filter(|l| l.trim() == BEGIN).count();
            hooked += usize::from(regions > 0);
            let mut sibling = false;
            let mut inside = false;
            for line in source.lines().map(str::trim) {
                sibling |= line == crate::SIBLING[0];
                inside |= line == BEGIN;
                assert!(!inside || sibling, "a half-alu line outside a sibling region: {line}");
                inside &= line != crate::NEW_WORK[1];
                sibling &= line != crate::SIBLING[1];
            }
            assert_eq!(crate::code_of(source), crate::code_of(&strip(source)));
        }
        assert_eq!(hooked, 6, "emit/mod.rs, bitcode.rs, bitcode/opt.rs, shader.rs, by_hash.rs and lower.rs");
        let bit = crate::NewWorkPart::HalfAlu.bit();
        let all = super::super::NEW_WORK_TRANSLATOR | super::super::NEW_WORK_LIBRARY;
        for bits in [0, super::super::NEW_WORK_LDS_TRIM, all] {
            assert_eq!(super::super::nv_new_work_key_for(false, bits | bit), super::super::nv_new_work_key_for(false, bits));
            assert_eq!(super::super::amd_code_key_for(bits | bit), super::super::amd_code_key_for(bits));
        }
    }

    /// This file keys its part alone: a new-work source, in no stock or sibling list, and its
    /// digest is no other part's.
    #[test]
    fn this_file_keys_the_half_alu_alone() {
        let me = include_str!("half_alu.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let mine = crate::new_work_code(crate::NewWorkPart::HalfAlu);
        for part in crate::NewWorkPart::ALL.into_iter().filter(|&p| p != crate::NewWorkPart::HalfAlu) {
            assert_ne!(mine, crate::new_work_code(part), "{part:?}");
        }
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
