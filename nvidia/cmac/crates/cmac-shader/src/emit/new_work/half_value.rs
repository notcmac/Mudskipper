// cmac-key:sibling-begin
// cmac-key:new-work-begin half-alu
//! The value form of an f16 narrowing that is only widened again, on an AMD card
//! (`CMAC_AMD_HALF_VALUE`; 2026-12-25, the cut plan's X2 item 3, G-K2): a part of the half-alu
//! work (`emit::half_alu`), keyed with it.
//!
//! Today a console 16-bit float result is narrowed to its f16 bits (`Lower::f16_short`, about 17
//! VALU on the card) and every 16-bit read widens the bits back (`legacyF16ToF32`). Where this
//! takes a program, the lowering also makes, beside each narrowing that rounds to nearest even,
//! the f32 its widen gives, from the f32 itself ([`value_bits`], about 9 VALU): the magnitude
//! rounded onto the f16 grid by one f32 add and one subtract of `c = 2^(e + 13)` (`e` the
//! magnitude's exponent, held to the f16 range -14..15), an overflow past the largest half made
//! an infinity, and the sign put back. This pass then reads that f32 in place of each widen whose
//! bits it can follow back to the narrowing (through the register's packing: `and` with a mask,
//! shifts by a constant, `or` with a half that is zero there; not through joins or selects).
//! The clean-up, or the card's compiler, drops a narrowing whose bits nothing else reads.
//!
//! Exact: the f32 a widen reads is the one it read before, for every f32 but a NaN
//! (`tests::every_f32`, all 2^32, against `f16native::model::short` and the widen; ignored, run
//! with `--release -- --ignored`; `tests::every_f32_dense_sample` on every run). Why: the sum
//! `|x| + c` lies in `[c, 2c)`, where an f32's step is the f16's step at `|x|`'s exponent, so the
//! f32 add rounds it to nearest even on the f16 grid (the host's float mode rounds to nearest
//! even), and `- c` is exact (Sterbenz). Below the smallest normal half the step stays 2^-24, as
//! for denormal halves. An f32 denormal reads as a zero either way. A site the narrowing takes
//! as exact (its f32 always a half, `CMAC_F16_NATIVE`) gives the f32 itself. Toward-zero sites
//! keep today's form.
//!
//! NaNs (a documented difference): a NaN f32 stays that NaN, its payload whole; today's widen of
//! the narrowed bits gives a NaN with the payload's top 10 bits, quieted. Both are NaNs.
//!
//! AMD only ([`takes`] needs the host to be AMD's, `lower::host_is_amd`; no 16-bit types are
//! made, so no native 16-bit operations are needed), by program:
//! `CMAC_AMD_HALF_VALUE=17e736204a05a105,0a5d4f9047b3dce4` (program hashes, as `by_hash` and the
//! logs name them) or `all`; unset, an off word or a value it cannot read: off (the half-alu
//! switch's words, `half_alu::parse`). No default.
//!
//! Keys: this file is a source of the half-alu part (`NewWorkPart::HalfAlu`); its hooks in
//! `lower.rs`, `bitcode.rs`, `opt.rs`, `shader.rs` lie in `half-alu` new-work regions inside
//! sibling regions. A program this or the half-alu switch takes has the part's code, and which
//! of the two take it, in its own rules digest (`half_alu::feed`); no other program's key, and
//! no NVIDIA card's, takes anything.
//!
//! Black box: each program it takes is told to the host's note ([`set_note`]) with its value
//! forms made and the widens that read one; `cmac-gpu` logs it and keeps the meta
//! `shader.half_value` / `shader.half_value.counts`.

use super::super::{Module, Op, V};
use crate::emit::half_alu::{Switch, parse};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_HALF_VALUE";

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation changes).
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

/// The switch as this process has it (read once; unset is off).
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

/// Whether the value form is armed in this process: an AMD host and the switch not off. (In
/// tests the switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the value form runs in the program `hash`.
pub fn takes(hash: u64) -> bool {
    // (2026-12-28, to-do 11: a tuned scope's half-forms knob for this program, AMD only)
    if let Some(on) = crate::emit::tune::half_value_here(hash) {
        return on;
    }
    armed() && switch().takes(hash)
}

// ---- the value form ----

/// The value form on the bits of an f32 (the model of the lowering's operations, for the
/// tests): the f32 the widen of its f16 narrowing to nearest even gives, but for a NaN.
#[cfg(test)]
pub(crate) fn value_bits(x: u32) -> u32 {
    let sign = x & 0x8000_0000;
    let a = x & 0x7FFF_FFFF;
    let e = (x & 0x7F80_0000).clamp(LOW_EXP, HIGH_EXP);
    let c = f32::from_bits(e + SHIFT_EXP);
    let r = (f32::from_bits(a) + c) - c;
    let r = if r > MAX_HALF { f32::INFINITY } else { r };
    r.to_bits() | sign
}

/// The exponent field of 2^-14, the smallest normal half's: below it the f16 step stays 2^-24.
pub(crate) const LOW_EXP: u32 = 113 << 23;
/// The exponent field of 2^15, the largest half's.
pub(crate) const HIGH_EXP: u32 = 142 << 23;
/// 13 added to an exponent field: `c = 2^(e + 13)`.
pub(crate) const SHIFT_EXP: u32 = 13 << 23;
/// The largest half, 65504: a rounded magnitude above it is past the halves.
pub(crate) const MAX_HALF: f32 = 65504.0;

/// Which bits of `v`, from bit `shift` up 16, are a narrowing's: the narrowing's bits there, as
/// the register's packing leaves them (`depth` bounds the walk).
fn narrowing_at(m: &Module, v: V, shift: u32, made: &HashMap<V, V>, depth: u32) -> Option<V> {
    if shift == 0 && made.contains_key(&v) {
        return Some(v);
    }
    let V::Inst(i) = v else { return None };
    if depth == 0 {
        return None;
    }
    let k = |x: V| m.int_value(x).map(|k| k as u32);
    match m.insts[i as usize].op {
        Op::Bin(super::super::Bin::And, a, b) => {
            let (x, mask) = match (k(a), k(b)) {
                (_, Some(mask)) => (a, mask),
                (Some(mask), _) => (b, mask),
                _ => return None,
            };
            (mask >> shift & 0xFFFF == 0xFFFF).then_some(())?;
            narrowing_at(m, x, shift, made, depth - 1)
        }
        Op::Bin(super::super::Bin::LShr, a, s) => {
            let s = k(s)?;
            (shift + s <= 16).then_some(())?;
            narrowing_at(m, a, shift + s, made, depth - 1)
        }
        Op::Bin(super::super::Bin::Shl, a, s) => {
            let s = k(s)?;
            (shift >= s).then_some(())?;
            narrowing_at(m, a, shift - s, made, depth - 1)
        }
        Op::Bin(super::super::Bin::Or, a, b) => {
            if zero_at(m, b, shift, made, depth - 1) {
                narrowing_at(m, a, shift, made, depth - 1)
            } else if zero_at(m, a, shift, made, depth - 1) {
                narrowing_at(m, b, shift, made, depth - 1)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether the bits of `v` from bit `shift` up 16 are zero.
fn zero_at(m: &Module, v: V, shift: u32, made: &HashMap<V, V>, depth: u32) -> bool {
    if let Some(k) = m.int_value(v) {
        return (k as u32) >> shift & 0xFFFF == 0;
    }
    // (a narrowing's bits are the low 16 bits of its i32, the rest zero)
    if shift >= 16 && made.contains_key(&v) {
        return true;
    }
    let V::Inst(i) = v else { return false };
    if depth == 0 {
        return false;
    }
    let k = |x: V| m.int_value(x).map(|k| k as u32);
    match m.insts[i as usize].op {
        Op::Bin(super::super::Bin::And, a, b) => {
            let masked = |x: Option<u32>| x.is_some_and(|mask| mask >> shift & 0xFFFF == 0);
            masked(k(a)) || masked(k(b)) || zero_at(m, a, shift, made, depth - 1) || zero_at(m, b, shift, made, depth - 1)
        }
        Op::Bin(super::super::Bin::Shl, a, s) => match k(s) {
            Some(s) if s >= shift + 16 => true,
            Some(s) if shift >= s => zero_at(m, a, shift - s, made, depth - 1),
            _ => false,
        },
        Op::Bin(super::super::Bin::LShr, a, s) => match k(s) {
            Some(s) if shift + s >= 32 => true,
            Some(s) => zero_at(m, a, shift + s, made, depth - 1),
            None => false,
        },
        Op::Bin(super::super::Bin::Or, a, b) => zero_at(m, a, shift, made, depth - 1) && zero_at(m, b, shift, made, depth - 1),
        _ => false,
    }
}

/// What the pass did in one program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HalfValueCounts {
    /// Value forms the lowering made (narrowings to nearest even).
    pub made: u32,
    /// Widens that read one in place of the narrowed bits.
    pub widens: u32,
}

/// Every widen whose bits come from a narrowing with a value form reads that value form; the
/// module's table is emptied. Only an entry whose narrowing and value form are both still in
/// the same block, the value form after the narrowing, is used, and in that block only by a
/// widen after the value form (a narrowing's block holds every read of its bits, SSA).
pub(in crate::emit) fn read_values(m: &mut Module) -> HalfValueCounts {
    let table = std::mem::take(&mut m.half_values);
    let mut counts = HalfValueCounts { made: table.len() as u32, widens: 0 };
    if table.is_empty() {
        return counts;
    }
    let mut at: HashMap<u32, (usize, usize)> = HashMap::new();
    for (b, blk) in m.blocks.iter().enumerate() {
        for (k, &i) in blk.body.iter().enumerate() {
            at.insert(i, (b, k));
        }
    }
    let place = |v: V| if let V::Inst(i) = v { at.get(&i).copied() } else { None };
    let made: HashMap<V, V> = table
        .into_iter()
        .filter(|&(n, f, exact)| match (place(n), place(f)) {
            // (a value form made beside its narrowing: after it, in its block)
            (Some((bn, kn)), Some((bf, kf))) if !exact => bn == bf && kn < kf,
            // (an exact site's f32 itself: an operand of the narrowing, defined before it)
            (Some(_), Some(_)) => true,
            (Some(_), None) => exact && !matches!(f, V::Inst(_)),
            _ => false,
        })
        .map(|(n, f, _)| (n, f))
        .collect();
    let mut repl: Vec<Option<V>> = vec![None; m.insts.len()];
    for (b, blk) in m.blocks.iter().enumerate() {
        for (k, &i) in blk.body.iter().enumerate() {
            let Some(h) = m.unary_arg(V::Inst(i), "dx.op.legacyF16ToF32", 131) else { continue };
            let Some(n) = narrowing_at(m, h, 0, &made, 16) else { continue };
            let f = made[&n];
            let before = match place(f) {
                Some((bf, kf)) => bf != b || kf < k,
                None => true,
            };
            if before {
                repl[i as usize] = Some(f);
                counts.widens += 1;
            }
        }
    }
    if counts.widens > 0 {
        for blk in &mut m.blocks {
            blk.body.retain(|&i| repl[i as usize].is_none());
        }
        m.rewrite_values(&repl);
        for v in &mut m.class_inputs {
            *v = super::resolve(&repl, *v);
        }
    }
    counts
}

/// The pass in `Shader::finish`, first of all: only in a program the switch takes; told to the
/// survey by the program's hash. (Elsewhere the lowering makes no table.)
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    let hash = crate::emit::by_hash::current_hash();
    if !takes(hash) {
        m.half_values.clear();
        return;
    }
    let counts = read_values(m);
    survey(hash, counts);
}

// ---- the black box ----

/// The programs taken since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HalfValueTotals {
    pub programs: u64,
    pub made: u64,
    pub widens: u64,
}

/// One program the value form took, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HalfValueNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub counts: HalfValueCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: HalfValueTotals,
}

static NOTE: OnceLock<fn(&HalfValueNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once.
pub fn set_note(note: fn(&HalfValueNote)) {
    let _ = NOTE.set(note);
}

static SURVEY: Mutex<Option<HashMap<u64, HalfValueCounts>>> = Mutex::new(None);

/// The totals over every program's latest lowering.
pub fn totals() -> HalfValueTotals {
    let s = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    total_of(s.as_ref())
}

fn total_of(s: Option<&HashMap<u64, HalfValueCounts>>) -> HalfValueTotals {
    let mut t = HalfValueTotals::default();
    for c in s.into_iter().flat_map(|s| s.values()) {
        t.programs += 1;
        t.made += u64::from(c.made);
        t.widens += u64::from(c.widens);
    }
    t
}

/// Each program taken and its counts, by hash.
pub fn programs() -> Vec<(u64, HalfValueCounts)> {
    let s = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<_> = s.iter().flat_map(|s| s.iter().map(|(&h, &c)| (h, c))).collect();
    v.sort_unstable_by_key(|p| p.0);
    v
}

fn survey(program: u64, counts: HalfValueCounts) {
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
        note(&HalfValueNote { program, counts, totals });
    }
}

#[cfg(test)]
thread_local! {
    static LAST: std::cell::Cell<Option<HalfValueCounts>> = const { std::cell::Cell::new(None) };
}

/// The counts of this thread's latest program the pass took (tests).
#[cfg(test)]
pub(crate) fn take_last() -> Option<HalfValueCounts> {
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

    /// Today's widen of today's narrowing to nearest even.
    fn today(x: u32) -> u32 {
        widen(short(x, false, false))
    }

    fn check(x: u32) {
        let (now, before) = (value_bits(x), today(x));
        if f32::from_bits(x).is_nan() {
            assert!(f32::from_bits(now).is_nan() && f32::from_bits(before).is_nan(), "{x:#010x}");
        } else {
            assert_eq!(now, before, "{x:#010x}: the value form {now:#010x}, today {before:#010x}");
        }
    }

    #[test]
    fn the_widen_reads_every_half_as_its_value() {
        for h in 0..=0xFFFFu32 {
            let f = f32::from_bits(widen(h));
            assert!(f.is_nan() || short(widen(h), false, false) == h, "{h:#06x}");
        }
        assert_eq!(widen(0x3C00), 1.0f32.to_bits());
        assert_eq!(widen(0x0001), f32::from_bits(0x3380_0000).to_bits(), "2^-24");
        assert_eq!(widen(0xFC00), f32::NEG_INFINITY.to_bits());
    }

    #[test]
    fn known_values_round_as_halves() {
        for (x, want) in [
            (1.0f32, 1.0f32),
            (1.0 + f32::EPSILON, 1.0),
            (65504.0, 65504.0),
            (65519.0, 65504.0),
            (65520.0, f32::INFINITY),
            (1e30, f32::INFINITY),
            (-3.0e-8, -f32::from_bits(0x3380_0000)),
            (1.0e-9, 0.0),
            (-0.0, -0.0),
            (2049.0, 2048.0),
            (2051.0, 2052.0),
        ] {
            assert_eq!(value_bits(x.to_bits()), want.to_bits(), "{x}");
            check(x.to_bits());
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
                    check(s | e << 23 | (m & 0x7F_FFFF));
                }
            }
        }
    }

    /// Every f32 (2^32): the value form is today's widen of the narrowing, a NaN for a NaN.
    #[test]
    #[ignore = "2^32 f32s; run with --release"]
    fn every_f32() {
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

    /// This file is a source of the half-alu part alone: in no stock or sibling list.
    #[test]
    fn this_file_keys_with_the_half_alu() {
        let me = include_str!("half_value.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
    }

    /// A program the value form takes has its own tag in its rules digest, apart from and with
    /// the half-alu switch's; one it does not take has nothing of this part's.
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
        let value = with_switch(Switch::Programs(vec![7]), || {
            assert_eq!(fed(8), (false, none), "another program: nothing fed");
            fed(7)
        });
        let alu = half_alu::with_switch(Switch::Programs(vec![7]), || fed(7));
        let both = half_alu::with_switch(Switch::Programs(vec![7]), || with_switch(Switch::Programs(vec![7]), || fed(7)));
        assert!(value.0 && alu.0 && both.0);
        assert!(value.1 != alu.1 && both.1 != alu.1 && both.1 != value.1 && value.1 != none);
    }

    #[test]
    fn the_switch_is_off_unless_set_and_never_off_amd() {
        assert_eq!(switch(), Switch::Off, "no default");
        assert!(!armed() && !takes(1));
        let list = parse(Some("17e736204a05a105"));
        assert!(armed_for(true, &list) && !armed_for(false, &list), "never on another maker's card");
        with_switch(list, || assert!(takes(0x17e7_3620_4a05_a105) && !takes(1)));
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
