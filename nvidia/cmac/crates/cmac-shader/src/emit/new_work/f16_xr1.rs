// cmac-key:sibling-begin
// cmac-key:new-work-begin half-alu
//! Two shorter f16 narrowings on an AMD card (2026-12-28, the translator plan's round 1, lane
//! "f16", items P2 and P3): a part of the half-alu work (`emit::half_alu`), keyed with it.
//!
//! Today each console 16-bit float result is narrowed from its f32 by the exact integer sequence
//! `Lower::f16_short` (19 to 24 IR operations, about 17 VALU on gfx1100), because every plain DXIL
//! f32 -> f16 conversion (`legacyF32ToF16`, `fptrunc`) becomes `v_cvt_pk_rtz_f16_f32` on the card,
//! which rounds toward zero, while most sites must round to nearest even.
//!
//! - `CMAC_AMD_XR1_F16_VALUE` (P2), the sites that round to nearest even (not `exact` ones): the
//!   magnitude rounded onto the f16 grid in f32 by the value form of `half_value` (`(|x| + c) - c`,
//!   `c = 2^(e + 13)`, `e` the exponent held to -14..15; past the largest half an infinity), then
//!   one `legacyF32ToF16` that only re-encodes a value that is already a half; a NaN takes
//!   today's bits by an integer select (the top 10 payload bits, quieted); the sign is put back
//!   by an integer `or`, as `f16_short` does.
//! - `CMAC_AMD_XR1_F16_RTZ` (P3), the sites that round toward zero (MODE's 16-bit round field
//!   toward zero, the title's 16-bit interpolation; the console's own `v_cvt_pkrtz_f16_f32`), not
//!   `exact` ones: one `legacyF32ToF16`, the card's own conversion toward zero.
//!
//! Exactness ([`tests`]; `every_f32_*` all 2^32 f32, ignored: run with `--release -- --ignored`):
//! - P2: for every f32, NaNs included, the model (the value form on the CPU, then an IEEE
//!   toward-zero conversion for the `legacyF32ToF16`, with a NaN in it giving a junk value) is
//!   `f16native::model::short` to nearest even, bit for bit; and every f32 the conversion is
//!   given (every non-NaN input) is exactly a half or an infinity, so its rounding does not
//!   matter. What a test cannot prove, the card's facts: `v_cvt_pk_rtz_f16_f32` gives an exact
//!   half's bits for a value that is one (f16 denormals kept by the host's float mode 0xC0
//!   [measured in RGA ELFs]), and the driver keeps `(a + c) - c` unfolded (no fast-math flags are
//!   written). Needs the twin (the 2^32 card sweep).
//! - P3: for every non-NaN f32, the IEEE toward-zero conversion is `short` toward zero (an
//!   overflow the largest half, an infinity kept, an f32 denormal a signed zero). What a test
//!   cannot prove: the card's overflow, infinity and NaN payload from `v_cvt_pk_rtz_f16_f32`
//!   (today a NaN keeps its top 10 payload bits, quieted), and that the driver does not fold the
//!   conversion with the f32 operation before it into one 16-bit operation (one rounding where
//!   today rounds twice). Needs the twin; not bit-exact until it passes.
//!
//! AMD only (`lower::host_is_amd`; never on another maker's card), by program, off by default:
//! `CMAC_AMD_XR1_F16_VALUE=59b1ba494f18c894,659fe9cae59dbd88` (program hashes, as `by_hash` and
//! the logs name them) or `all`; unset, an off word or a value it cannot read: off (the half-alu
//! switch's words, `half_alu::parse`). The same for `CMAC_AMD_XR1_F16_RTZ`.
//!
//! Keys: this file is a source of the half-alu part (`NewWorkPart::HalfAlu`); its hooks in
//! `lower.rs` and `emit/mod.rs` lie in `half-alu` new-work regions inside sibling regions. A
//! program either switch takes has the part's code and the switch's tag in its own rules digest
//! (`half_alu::feed`); no other program's key, and no NVIDIA card's, takes anything.
//!
//! Black box: each program taken is told to the host's note ([`set_note`]) with its sites;
//! `cmac-gpu` logs it and keeps the meta `shader.amd_xr1_f16` / `shader.amd_xr1_f16.counts`.

use crate::emit::half_alu::{Switch, parse};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// P2's switch: the sites to nearest even.
pub const VALUE_SWITCH: &str = "CMAC_AMD_XR1_F16_VALUE";
/// P3's switch: the sites toward zero.
pub const RTZ_SWITCH: &str = "CMAC_AMD_XR1_F16_RTZ";

/// The two forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// P2, [`VALUE_SWITCH`].
    Value,
    /// P3, [`RTZ_SWITCH`].
    Rtz,
}

impl Form {
    pub const ALL: [Form; 2] = [Form::Value, Form::Rtz];

    /// Its switch's name.
    pub const fn switch_name(self) -> &'static str {
        match self {
            Form::Value => VALUE_SWITCH,
            Form::Rtz => RTZ_SWITCH,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A test's switches on its thread (else off: no other test's translation changes).
    static TEST_SWITCH: std::cell::RefCell<[Switch; 2]> = const { std::cell::RefCell::new([Switch::Off, Switch::Off]) };
}

/// Runs `f` with `form`'s switch as `switch` on this thread, on an AMD host (tests).
#[cfg(test)]
pub(crate) fn with_switch<R>(form: Form, switch: Switch, f: impl FnOnce() -> R) -> R {
    let before = TEST_SWITCH.with_borrow_mut(|s| std::mem::replace(&mut s[form as usize], switch));
    let r = f();
    TEST_SWITCH.with_borrow_mut(|s| s[form as usize] = before);
    r
}

/// `form`'s switch as this process has it (read once; unset is off).
pub fn switch(form: Form) -> Switch {
    #[cfg(test)]
    {
        TEST_SWITCH.with_borrow(|s| s[form as usize].clone())
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: unset, the AMD RDNA 3 default, `amd_speed::default_value`;
        // one parse per form and answer)
        use crate::emit::amd_speed as sp;
        static READ: [[OnceLock<Switch>; 2]; 2] = [const { [const { OnceLock::new() }; 2] }; 2];
        let name = form.switch_name();
        let default = sp::default_value(name);
        READ[form as usize][usize::from(default.is_some())].get_or_init(|| parse(sp::value_or(name, default).as_deref())).clone()
    }
}

/// Whether `form` is armed in this process: an AMD host and its switch not off. (In tests the
/// switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed(form: Form) -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &switch(form))
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether `form` runs in the program `hash`.
pub fn takes(form: Form, hash: u64) -> bool {
    armed(form) && switch(form).takes(hash)
}

/// The rules digest's tag of a program P2 takes: "XR1F16V" and 1.
pub(crate) const VALUE_TAG: u64 = 0x5852_3146_3156_0001;
/// The rules digest's tag of a program P3 takes: "XR1F16Z" and 1.
pub(crate) const RTZ_TAG: u64 = 0x5852_3146_315a_0001;

/// What the lowering takes in one program, and its sites so far ([`Sites::for_program`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sites {
    pub value: bool,
    pub rtz: bool,
    pub counts: F16Xr1Counts,
}

impl Sites {
    /// The forms taking the program `hash`; `None` if neither does.
    pub fn for_program(hash: u64) -> Option<Sites> {
        let (value, rtz) = (takes(Form::Value, hash), takes(Form::Rtz, hash));
        (value || rtz).then_some(Sites { value, rtz, counts: F16Xr1Counts::default() })
    }

    /// Whether a narrowing toward zero (`rtz`) or to nearest even, `exact` or not, is taken.
    pub fn takes_site(&self, rtz: bool, exact: bool) -> bool {
        !exact && if rtz { self.rtz } else { self.value }
    }
}

// ---- the forms' models (the lowering's operations, on the CPU) ----

/// The f16 bits of the f32 `x` converted toward zero as IEEE says (the model of the card's
/// `v_cvt_pk_rtz_f16_f32` for a non-NaN f32; a NaN gives a junk value no form may keep).
#[cfg(test)]
pub(crate) fn rtz_model(x: u32) -> u32 {
    let sign = (x >> 16) & 0x8000;
    let a = x & 0x7FFF_FFFF;
    if a > 0x7F80_0000 {
        return 0xDEAD_BEEF;
    }
    let mag = if a == 0x7F80_0000 {
        0x7C00
    } else {
        let f = f64::from(f32::from_bits(a));
        if f >= 65536.0 {
            0x7BFF
        } else if f >= f64::powi(2.0, -14) {
            // (normal: the exponent rebased, the mantissa cut to 10 bits)
            (a - (112 << 23)) >> 13
        } else {
            // (below the smallest normal half: whole steps of 2^-24, cut toward zero; exact in f64)
            (f * f64::powi(2.0, 24)).floor() as u32
        }
    };
    mag | sign
}

/// The value form's magnitude (P2's f32 before the conversion): `|x|` to nearest even on the
/// f16 grid, past the largest half an infinity (`half_value::value_bits` without the sign).
#[cfg(test)]
pub(crate) fn magnitude_model(x: u32) -> u32 {
    use crate::emit::bitcode::opt::half_value::{HIGH_EXP, LOW_EXP, MAX_HALF, SHIFT_EXP};
    let a = x & 0x7FFF_FFFF;
    let e = (x & 0x7F80_0000).clamp(LOW_EXP, HIGH_EXP);
    let c = f32::from_bits(e + SHIFT_EXP);
    let r = (f32::from_bits(a) + c) - c;
    let r = if r > MAX_HALF { f32::INFINITY } else { r };
    r.to_bits()
}

/// P2 on the bits of an f32, as `Lower::xr1_value_form` emits it, with `pkrtz` the card's
/// conversion.
#[cfg(test)]
pub(crate) fn value_model(x: u32, pkrtz: impl Fn(u32) -> u32) -> u32 {
    let a = x & 0x7FFF_FFFF;
    let h = pkrtz(magnitude_model(x));
    let nan = ((a >> 13) & 0x3FF) | 0x7E00;
    let h = if a > 0x7F80_0000 { nan } else { h };
    h | ((x >> 16) & 0x8000)
}

// ---- the black box ----

/// What the forms did in one program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct F16Xr1Counts {
    /// Narrowings to nearest even made by P2.
    pub value: u32,
    /// Narrowings toward zero made by P3.
    pub rtz: u32,
}

/// The programs taken since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct F16Xr1Totals {
    pub programs: u64,
    pub value: u64,
    pub rtz: u64,
}

/// One program the forms took, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct F16Xr1Note {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub counts: F16Xr1Counts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: F16Xr1Totals,
}

static NOTE: OnceLock<fn(&F16Xr1Note)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once.
pub fn set_note(note: fn(&F16Xr1Note)) {
    let _ = NOTE.set(note);
}

static SURVEY: Mutex<Option<HashMap<u64, F16Xr1Counts>>> = Mutex::new(None);

/// The totals over every program's latest lowering.
pub fn totals() -> F16Xr1Totals {
    let s = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    total_of(s.as_ref())
}

fn total_of(s: Option<&HashMap<u64, F16Xr1Counts>>) -> F16Xr1Totals {
    let mut t = F16Xr1Totals::default();
    for c in s.into_iter().flat_map(|s| s.values()) {
        t.programs += 1;
        t.value += u64::from(c.value);
        t.rtz += u64::from(c.rtz);
    }
    t
}

/// Each program taken and its counts, by hash.
pub fn programs() -> Vec<(u64, F16Xr1Counts)> {
    let s = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<_> = s.iter().flat_map(|s| s.iter().map(|(&h, &c)| (h, c))).collect();
    v.sort_unstable_by_key(|p| p.0);
    v
}

/// The lowering of `program` is done: its sites are told (again only when they changed).
pub(crate) fn survey(program: u64, counts: F16Xr1Counts) {
    #[cfg(test)]
    {
        LAST.set(Some(counts));
    }
    let totals = {
        let mut s = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let map = s.get_or_insert_with(HashMap::new);
        if map.get(&program) == Some(&counts) {
            return;
        }
        map.insert(program, counts);
        total_of(Some(map))
    };
    if let Some(note) = NOTE.get() {
        note(&F16Xr1Note { program, counts, totals });
    }
}

#[cfg(test)]
thread_local! {
    static LAST: std::cell::Cell<Option<F16Xr1Counts>> = const { std::cell::Cell::new(None) };
}

/// The counts of this thread's latest program the forms took (tests).
#[cfg(test)]
pub(crate) fn take_last() -> Option<F16Xr1Counts> {
    LAST.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::f16native::model::short;

    /// The f32 of f16 bits, exactly.
    fn widen(h: u32) -> u32 {
        let sign = (h & 0x8000) << 16;
        let e = h >> 10 & 0x1F;
        let m = h & 0x3FF;
        let mag = match e {
            0 => (m as f32 * f32::from_bits(0x3380_0000)).to_bits(),
            31 => 0x7F80_0000 | m << 13,
            _ => (e + 112) << 23 | m << 13,
        };
        mag | sign
    }

    /// P2 at `x`: today's bits to nearest even, NaNs included; and the conversion is given an
    /// exact half (or an infinity), so how it rounds does not matter.
    fn check_value(x: u32) {
        let (now, before) = (value_model(x, rtz_model), short(x, false, false));
        assert_eq!(now, before, "{x:#010x}: P2 {now:#06x}, today {before:#06x}");
        if !f32::from_bits(x).is_nan() {
            let m = magnitude_model(x);
            assert_eq!(widen(rtz_model(m)), m, "{x:#010x}: the conversion's input {m:#010x} is not a half");
            assert_eq!(short(m, true, false), short(m, false, false), "{x:#010x}: both roundings agree on {m:#010x}");
        }
    }

    /// P3 at `x`: today's bits toward zero, but for a NaN (the card's own, needs the twin).
    fn check_rtz(x: u32) {
        if !f32::from_bits(x).is_nan() {
            let (now, before) = (rtz_model(x), short(x, true, false));
            assert_eq!(now, before, "{x:#010x}: P3 {now:#06x}, today {before:#06x}");
        }
    }

    #[test]
    fn known_values() {
        for (x, want) in [
            (1.0f32, 0x3C00),
            (1.0 + f32::EPSILON, 0x3C00),
            (65504.0, 0x7BFF),
            (65519.0, 0x7BFF),
            (65520.0, 0x7C00),
            (1e30, 0x7C00),
            (f32::INFINITY, 0x7C00),
            (f32::NEG_INFINITY, 0xFC00),
            (-0.0, 0x8000),
            (0.0, 0),
            (2049.0, 0x6800),
            (2051.0, 0x6802),
            (-3.0e-8, 0x8001),
            (1.0e-9, 0),
        ] {
            assert_eq!(value_model(x.to_bits(), rtz_model), want, "{x}");
            check_value(x.to_bits());
            check_rtz(x.to_bits());
        }
        assert_eq!(rtz_model(65535.0f32.to_bits()), 0x7BFF);
        assert_eq!(rtz_model(1e30f32.to_bits()), 0x7BFF, "toward zero an overflow is the largest half");
        assert_eq!(rtz_model(2051.0f32.to_bits()), 0x6801);
        // NaNs: today's bits whatever the conversion gives
        for x in [0x7FC0_0000u32, 0xFF80_0001, 0x7F80_2000, 0x7FFF_FFFF, 0xFFC1_2345] {
            assert_eq!(value_model(x, |_| 0x1234), short(x, false, false), "{x:#010x}");
        }
    }

    /// Every exponent with a dense set of mantissas (both signs), on every run.
    #[test]
    fn every_f32_dense_sample() {
        let mantissas: Vec<u32> = (0..23)
            .flat_map(|b| [1u32 << b, (1 << b) - 1, (1 << b) + 1])
            .chain((0..2048).map(|k| k * 4093 & 0x7F_FFFF))
            .chain([0, 0x7F_FFFF, 0x40_0000, 0x1FFF, 0x2000, 0x1000, 0xFFF, 0x3FFF])
            .collect();
        for e in 0..=255u32 {
            for &m in &mantissas {
                for s in [0, 0x8000_0000] {
                    let x = s | e << 23 | (m & 0x7F_FFFF);
                    check_value(x);
                    check_rtz(x);
                }
            }
        }
    }

    fn every_f32(check: fn(u32)) {
        let threads = std::thread::available_parallelism().map_or(8, |n| n.get()) as u64;
        let chunk = (1u64 << 32).div_ceil(threads);
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    let (lo, hi) = (t * chunk, ((t + 1) * chunk).min(1 << 32));
                    for x in lo..hi {
                        check(x as u32);
                    }
                });
            }
        });
    }

    /// Every f32 (2^32): P2 is today's narrowing to nearest even, bit for bit, NaNs included,
    /// and its conversion is only ever given an exact half or an infinity.
    #[test]
    #[ignore = "2^32 f32s; run with --release"]
    fn every_f32_value() {
        every_f32(check_value);
    }

    /// Every f32 (2^32): P3's IEEE conversion toward zero is today's narrowing toward zero, bit
    /// for bit, for every non-NaN f32.
    #[test]
    #[ignore = "2^32 f32s; run with --release"]
    fn every_f32_rtz() {
        every_f32(check_rtz);
    }

    /// This file is a source of the half-alu part alone: in no stock or sibling list.
    #[test]
    fn this_file_keys_with_the_half_alu() {
        let me = include_str!("f16_xr1.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
    }

    /// A program a form takes has its own tag in its rules digest; one it does not take has
    /// nothing of this part's.
    #[test]
    fn the_feed_moves_only_a_program_it_takes() {
        use crate::emit::half_alu;
        let fed = |h: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let any = half_alu::feed(h, &mut f);
            (any, f.finish_for_tests())
        };
        let (off, none) = fed(7);
        assert!(!off);
        let value = with_switch(Form::Value, Switch::Programs(vec![7]), || {
            assert_eq!(fed(8), (false, none), "another program: nothing fed");
            fed(7)
        });
        let rtz = with_switch(Form::Rtz, Switch::Programs(vec![7]), || fed(7));
        let both = with_switch(Form::Value, Switch::All, || with_switch(Form::Rtz, Switch::All, || fed(7)));
        assert!(value.0 && rtz.0 && both.0);
        assert!(value.1 != rtz.1 && both.1 != rtz.1 && both.1 != value.1 && value.1 != none);
    }

    #[test]
    fn the_switches_are_off_unless_set_and_never_off_amd() {
        for form in Form::ALL {
            assert_eq!(switch(form), Switch::Off, "no default");
            assert!(!armed(form) && !takes(form, 1));
            assert!(Sites::for_program(1).is_none());
            let list = parse(Some("59b1ba494f18c894"));
            assert!(armed_for(true, &list) && !armed_for(false, &list), "never on another maker's card");
            with_switch(form, list, || {
                assert!(takes(form, 0x59b1_ba49_4f18_c894) && !takes(form, 1));
                let s = Sites::for_program(0x59b1_ba49_4f18_c894).expect("taken");
                assert_eq!((s.value, s.rtz), (form == Form::Value, form == Form::Rtz));
                assert!(!s.takes_site(false, true) && !s.takes_site(true, true), "exact sites: never");
                assert_eq!(s.takes_site(false, false), form == Form::Value);
                assert_eq!(s.takes_site(true, false), form == Form::Rtz);
            });
        }
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
