//! p05-a5 (the AMD speed plan, narrowed by `research/speed-plan/exec/gate-a2-59b1-f16.md`): native
//! 16-bit fused multiply-add in 59b1 only (`CMAC_AMD_HALF_ALU_FMA`), a sub-switch of the native
//! half form (`CMAC_AMD_HALF_ALU`, `emit::half_alu`). Off by default; an AMD host only.
//!
//! Today every console `v_fma_f16`, `v_fmac_f16` and `v_pk_fma_f16` is lowered as: widen the
//! halves to f32, an f32 `FMad`, then the exact integer narrowing back to 16 bits (`f16_short`,
//! about 17 VALU a site on the card) [read in code, `lower.rs` `valu16_op` / `packed16`]. Where
//! this takes the program, a site whose console rounding is to nearest even (MODE's 16-bit field
//! known to be 0 there), with no output modifier and no clamp, is lowered as one DXIL
//! `dx.op.tertiary.f16` (`FMad`, opcode 46) between `i16` bitcasts instead. RGA gfx1100 compiles
//! a half `mad` to one `v_fma_f16`, `precise` or not, scalar and packed halves alike, with no
//! `s_round_mode` write [measured, gate-a2-59b1-f16 `cvt\t3.hlsl` and a plain/packed `t4.hlsl`,
//! 2026-12-26]: the op the console ran.
//!
//! NOT the same bits as today. The console's fma rounds once (the exact `a * b + c` to a half).
//! Today's form rounds twice: the product of two halves is exact in f32, but the sum rounds to
//! f32 and then to a half. Where the f32 sum lands on a half's halfway point the two differ by one
//! half ulp ([`tests::single_and_double_rounding_differ_by_at_most_one_ulp`]). So this is closer
//! to the console than today, and different from today: making it a default is the user's
//! picture call (the plan's rule), not an exact speed item. Built off.
//!
//! Not in it: `v_mad_f16` / `v_mac_f16` (not fused on the console), the 41 `image_d16` sample
//! sites, the 30 `v_cvt_f16_f32` sites (round toward zero only on AMD) and the 11 mix sites. Every
//! other site, every other program, every other card and the switch off: lowered as before.
//!
//! The lowering itself is the child of `lower.rs` in `tt_half_fma_lower.rs` (the registry's
//! hooks, `research/speed-plan/exec/hooks/translator-tune.md` p05-a5). Its sites are counted here
//! per lowering and told to `cmac-gpu` ([`set_note`]), which logs "half fma: ..." and records
//! event 724.
//!
//! Keys: a program this takes has the tag, this file's and the lowering file's code in its own
//! rules digest ([`feed`], from `by_hash::rules_digest_with_scoped`); no other program's key, and
//! no key on another card or with the switch off, moves.

use super::super::Switch;
use crate::emit::bitcode::{Attr, V};
use crate::emit::shader::Shader;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_HALF_ALU_FMA";

static FMA: Switch = Switch::new(SWITCH);

/// The programs it takes: 59b1 alone (the gate's program, `by_hash::hash`, the logs' name).
pub const PROGRAMS: [u64; 1] = [0x59b1_ba49_4f18_c894];

/// The site kinds, in [`FmaSites::native`]'s order.
pub const KINDS: [&str; 3] = ["v_fma_f16", "v_fmac_f16", "v_pk_fma_f16"];

/// The rules digest's tag of a program this takes ("HFMA" 1).
const TAG: u64 = 0x4846_4d41_0000_0001;

#[cfg(test)]
thread_local! {
    /// A test's answer for "set" on this thread (else the environment's).
    static TEST_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The last lowering's sites on this thread (tests).
    static LAST: std::cell::Cell<Option<FmaSites>> = const { std::cell::Cell::new(None) };
}

/// For tests: runs `f` with the switch set (`asked`) or not, on this thread.
#[cfg(test)]
pub(crate) fn test_asked<R>(asked: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_ASKED.replace(Some(asked));
    let r = f();
    TEST_ASKED.set(was);
    r
}

/// The last lowering's sites on this thread, taken (tests).
#[cfg(test)]
pub(crate) fn take_last() -> Option<FmaSites> {
    LAST.take()
}

fn asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = TEST_ASKED.get() {
        return asked;
    }
    FMA.asked()
}

/// Whether the switch, set (`asked`) or not on a host that is AMD's (`amd`) or not, takes the
/// program `hash` (the native half form must take it too, [`takes`]). Pure.
pub const fn takes_for(asked: bool, amd: bool, hash: u64) -> bool {
    super::super::on_for(asked, amd) && hash == PROGRAMS[0]
}

/// [`takes_for`] in this process, and the native half form takes the program (its 16-bit types
/// and flags; with `CMAC_AMD_HALF_ALU` off this does nothing).
pub fn takes(hash: u64) -> bool {
    hash == PROGRAMS[0] && takes_for(asked(), super::super::host_amd(), hash) && crate::emit::half_alu::takes(hash)
}

/// The kind index of a console instruction of [`KINDS`] (`v_pk_fma_f16` also as `fma_f16`, the
/// packed op's name after `v_pk_`).
pub fn kind_of(name: &str) -> Option<usize> {
    let name = if name == "fma_f16" { "v_pk_fma_f16" } else { name };
    KINDS.iter().position(|k| *k == name)
}

/// The packed kind.
pub const PK: usize = 2;

/// Whether a site with output modifier `omod`, clamp `clamp` and MODE's 16-bit rounding `round16`
/// keeps today's lowering, and why (`half_alu::KEPT`'s index); `None`: taken. The native half
/// form's rule.
pub fn kept_reason(omod: u8, clamp: bool, round16: Option<u8>) -> Option<usize> {
    crate::emit::half_alu::kept_reason(omod, clamp, round16)
}

/// One lowering's sites.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FmaSites {
    /// Taken natively, by [`KINDS`] (a packed instruction counts once).
    pub native: [u32; 3],
    /// Kept on today's lowering, by `half_alu::KEPT` (rtz, mode unknown, omod, clamp).
    pub kept: [u32; 4],
}

impl FmaSites {
    /// Counts a site of kind `kind` kept for `kept` (`None`: taken); whether it is taken.
    pub fn count(&mut self, kind: usize, kept: Option<usize>) -> bool {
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

    /// `v_fma_f16 3, v_pk_fma_f16 2` (the kinds with sites), or `none`.
    pub fn native_text(&self) -> String {
        list_text(&KINDS, &self.native)
    }

    /// `rtz 4, omod 1` (the reasons with sites), or `none`.
    pub fn kept_text(&self) -> String {
        list_text(&crate::emit::half_alu::KEPT, &self.kept)
    }
}

fn list_text(names: &[&str], counts: &[u32]) -> String {
    let parts: Vec<String> = names.iter().zip(counts).filter(|(_, n)| **n > 0).map(|(k, n)| format!("{k} {n}")).collect();
    if parts.is_empty() { "none".to_owned() } else { parts.join(", ") }
}

thread_local! {
    /// The lowering on this thread: its program and its sites so far.
    static CURRENT: std::cell::Cell<Option<(u64, FmaSites)>> = const { std::cell::Cell::new(None) };
}

/// A site of `program` of kind `kind`, kept for `kept` or taken (`None`), counted in this
/// thread's lowering; whether it is taken. (A lowering of another program left over from a
/// failed one starts again.)
// (Called only through the registry's lower.rs hooks, hooks/translator-tune.md p05-a5; the hook
// pass removes this allow, and the two below, with them.)
#[allow(dead_code)]
pub(crate) fn count(program: u64, kind: usize, kept: Option<usize>) -> bool {
    let mut sites = match CURRENT.take() {
        Some((p, s)) if p == program => s,
        _ => FmaSites::default(),
    };
    let taken = sites.count(kind, kept);
    CURRENT.set(Some((program, sites)));
    taken
}

/// The lowering of `program` on this thread is done (the hook beside the native half form's
/// survey in `lower.rs`): its sites, if any were counted, are surveyed and told. Nothing for a
/// program this does not take.
#[allow(dead_code)]
pub(crate) fn lowered(program: u64) {
    let Some((p, sites)) = CURRENT.take() else { return };
    if p != program {
        return;
    }
    #[cfg(test)]
    LAST.set(Some(sites));
    survey(program, sites);
}

/// `a * b + c` of three native halves, one `dx.op.tertiary.f16` (FMad): one `v_fma_f16` on the
/// card, rounded once.
#[allow(dead_code)]
pub(crate) fn fma(s: &mut Shader, block: usize, a: V, b: V, c: V) -> V {
    let half = s.m.half();
    s.op(block, "tertiary.f16", Attr::ReadNone, half, 46, &[a, b, c])
}

/// The rules digest of `hash` (`by_hash::rules_for`): the tag and this form's code where
/// [`takes`] says so; nothing for every other program, and for 59b1 with the switch off, on
/// another card, or with the native half form off.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !takes(hash) {
        return false;
    }
    f.u64(TAG);
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_half_fma.rs")).as_bytes()).as_bytes());
    f.bytes(blake3::hash(crate::baseline_code_of(include_str!("tt_half_fma_lower.rs")).as_bytes()).as_bytes());
    if !ARMED.swap(true, Relaxed) {
        tell(&FmaNote { program: hash, kind: FmaKind::Armed, sites: FmaSites::default(), counts: counts() });
    }
    true
}

// ---- the black box (told to `cmac-gpu`) ----

/// What an [`FmaNote`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FmaKind {
    /// The program was keyed with the switch on (once a process).
    Armed,
    /// A lowering of it was surveyed (again whenever a later one changes its sites).
    Lowered,
}

impl FmaKind {
    /// Its number in event 724's `aux`.
    pub const fn code(self) -> u16 {
        match self {
            FmaKind::Armed => 0,
            FmaKind::Lowered => 1,
        }
    }
}

/// The programs lowered since the start, and their sites (each program by its latest lowering).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FmaCounts {
    pub armed: bool,
    pub programs: u64,
    pub native: u64,
    pub kept: u64,
    /// Lowerings surveyed (retries included).
    pub lowerings: u64,
}

/// One thing the form did, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FmaNote {
    pub program: u64,
    pub kind: FmaKind,
    /// The lowering's sites (none for [`FmaKind::Armed`]).
    pub sites: FmaSites,
    pub counts: FmaCounts,
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, FmaSites>,
    lowerings: u64,
}

impl Survey {
    fn counts(&self) -> FmaCounts {
        let mut c = FmaCounts { armed: ARMED.load(Relaxed), programs: self.seen.len() as u64, lowerings: self.lowerings, ..FmaCounts::default() };
        for s in self.seen.values() {
            c.native += u64::from(s.native_total());
            c.kept += u64::from(s.kept_total());
        }
        c
    }
}

static ARMED: AtomicBool = AtomicBool::new(false);
static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);
static NOTE: OnceLock<fn(&FmaNote)> = OnceLock::new();

/// Who is told (`cmac-gpu`: the log and the black box). Once; later calls are ignored.
pub fn set_note(note: fn(&FmaNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> FmaCounts {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(s) => s.counts(),
        None => FmaCounts { armed: ARMED.load(Relaxed), ..FmaCounts::default() },
    }
}

fn survey(program: u64, sites: FmaSites) {
    let (changed, counts) = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        s.lowerings += 1;
        let changed = s.seen.insert(program, sites) != Some(sites);
        (changed, s.counts())
    };
    if changed {
        tell(&FmaNote { program, kind: FmaKind::Lowered, sites, counts });
    }
}

fn tell(n: &FmaNote) {
    if let Some(note) = NOTE.get() {
        note(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::half_alu;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    const P59B1: u64 = PROGRAMS[0];

    #[test]
    fn it_takes_59b1_only_asked_on_an_amd_host_with_the_half_form() {
        assert!(takes_for(true, true, P59B1));
        assert!(!takes_for(false, true, P59B1), "unset");
        assert!(!takes_for(true, false, P59B1), "another card (NVIDIA)");
        assert!(!takes_for(false, false, P59B1));
        assert!(!takes_for(true, true, P59B1 ^ 1), "another program");
        assert!(!takes_for(true, true, 0), "outside a translation");
        let half = half_alu::Switch::Programs(vec![P59B1]);
        for (amd, asked, on) in [(false, false, false), (false, true, false), (true, false, false), (true, true, true)] {
            super::super::super::test_host(amd, || {
                test_asked(asked, || {
                    half_alu::with_switch(half.clone(), || {
                        assert_eq!(takes(P59B1), on, "amd {amd}, asked {asked}");
                        assert!(!takes(P59B1 ^ 1));
                    });
                    // the native half form off: nothing
                    half_alu::with_switch(half_alu::Switch::Off, || assert!(!takes(P59B1)));
                })
            });
        }
    }

    #[test]
    fn the_sites_are_fma_fmac_and_pk_fma_to_nearest_even_without_modifiers() {
        assert_eq!(kind_of("v_fma_f16"), Some(0));
        assert_eq!(kind_of("v_fmac_f16"), Some(1));
        assert_eq!(kind_of("v_pk_fma_f16"), Some(PK));
        assert_eq!(kind_of("fma_f16"), Some(PK));
        for other in ["v_mad_f16", "v_mac_f16", "v_fma_f32", "v_mul_f16", "v_fma_mix_f32", "v_fma_mixlo_f16"] {
            assert_eq!(kind_of(other), None, "{other}");
        }
        assert_eq!(kept_reason(0, false, Some(0)), None);
        assert_eq!(kept_reason(0, false, Some(3)), Some(0), "rtz");
        assert_eq!(kept_reason(0, false, None), Some(1), "mode unknown");
        assert_eq!(kept_reason(1, false, Some(0)), Some(2), "omod");
        assert_eq!(kept_reason(0, true, Some(0)), Some(3), "clamp");
        let mut s = FmaSites::default();
        assert!(s.count(0, None));
        assert!(!s.count(PK, Some(0)));
        assert_eq!((s.native_text(), s.kept_text()), ("v_fma_f16 1".to_owned(), "rtz 1".to_owned()));
    }

    #[test]
    fn the_key_moves_only_for_59b1_with_the_switch_on_an_amd_host() {
        let digest = |hash: u64| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed(hash, &mut f);
            (fed, f.finish_for_tests())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        let half = half_alu::Switch::Programs(vec![P59B1]);
        for (amd, asked) in [(false, false), (false, true), (true, false)] {
            super::super::super::test_host(amd, || {
                test_asked(asked, || {
                    half_alu::with_switch(half.clone(), || {
                        assert_eq!(digest(P59B1), (false, empty), "off: amd {amd}, asked {asked}");
                    })
                })
            });
        }
        super::super::super::test_host(true, || {
            test_asked(true, || {
                half_alu::with_switch(half.clone(), || {
                    let (fed, d) = digest(P59B1);
                    assert!(fed && d != empty, "on: keyed");
                    assert_eq!(digest(P59B1 ^ 1), (false, empty), "another program");
                });
                half_alu::with_switch(half_alu::Switch::Off, || assert_eq!(digest(P59B1), (false, empty), "half form off"));
            })
        });
    }

    // ---- the rounding: one (the console, this form) against two (today) ----

    /// The scale of [`exact`]: values as integers times 2^-80 (a half's product down to 2^-48 and
    /// an f32 sum's last bit down to 2^-71 are whole numbers there; 65504^2 * 2^80 < 2^113).
    const SCALE: i32 = 80;

    /// A finite half's value times 2^40 (so a product of two is times 2^80), or `None`.
    fn half_value(h: u16) -> Option<i128> {
        let (sign, e, m) = (h >> 15, (h >> 10 & 0x1F) as i32, i128::from(h & 0x3FF));
        if e == 31 {
            return None;
        }
        // value = m * 2^-24 (denormal) or (1024 + m) * 2^(e - 25)
        let (m, e) = if e == 0 { (m, -24) } else { (1024 + m, e - 25) };
        let v = m << (e + 40);
        Some(if sign == 1 { -v } else { v })
    }

    /// The magnitude `mag` (times 2^-80) rounded to nearest even with `p` significant bits and the
    /// lowest normal exponent `emin`.
    fn round(mag: u128, p: i32, emin: i32) -> u128 {
        if mag == 0 {
            return 0;
        }
        let e = 127 - mag.leading_zeros() as i32 - SCALE;
        let k = (e.max(emin) - (p - 1) + SCALE) as u32;
        let (q, r) = (mag >> k, mag & ((1u128 << k) - 1));
        let half = 1u128 << (k - 1);
        let q = if r > half || r == half && q & 1 == 1 { q + 1 } else { q };
        q << k
    }

    /// A rounded half magnitude (times 2^-80) and its sign as the half's bits.
    fn half_bits(mag: u128, negative: bool) -> u16 {
        let sign = if negative { 0x8000 } else { 0 };
        if mag >= 65520u128 << SCALE {
            return sign | 0x7C00;
        }
        if mag < 1u128 << (SCALE - 14) {
            return sign | (mag >> (SCALE - 24)) as u16;
        }
        let e = 127 - mag.leading_zeros() as i32 - SCALE;
        let m = (mag >> (e + SCALE - 10) as u32) as u16 - 1024;
        sign | ((e + 15) as u16) << 10 | m
    }

    /// `a * b + c` of three finite halves exactly (times 2^-80), or `None` (a non-finite input or an
    /// exact zero, whose sign both forms give alike).
    fn exact(a: u16, b: u16, c: u16) -> Option<i128> {
        let (a, b, c) = (half_value(a)?, half_value(b)?, half_value(c)?);
        let s = a * b + (c << 40);
        (s != 0).then_some(s)
    }

    /// The console's `v_fma_f16` (and this form's): the exact sum rounded once to a half.
    fn single(s: i128) -> u16 {
        half_bits(round(s.unsigned_abs(), 11, -14), s < 0)
    }

    /// Today's: the exact sum (the product of two halves is exact in f32) rounded to f32, then to
    /// a half (`f16_short` is the exact nearest-even narrowing).
    fn double(s: i128) -> u16 {
        let f32_mag = round(s.unsigned_abs(), 24, -126);
        half_bits(round(f32_mag, 11, -14), s < 0)
    }

    /// The model against known cases: 1 * 1 + 1 = 2, 65504 + 65504 overflows, the smallest
    /// denormal kept, and an exact sum just above a halfway point that the f32 sum lands on
    /// (once and twice round differently).
    #[test]
    fn the_rounding_model_gives_the_known_cases() {
        let one = 0x3C00;
        assert_eq!(single(exact(one, one, one).unwrap()), 0x4000);
        assert_eq!(single(exact(one, 0x7BFF, 0x7BFF).unwrap()), 0x7C00);
        assert_eq!(single(exact(0x0001, one, 0).unwrap()), 0x0001);
        assert_eq!(single(exact(0x8001, one, 0).unwrap()), 0x8001);
        assert_eq!(exact(one, one, 0xBC00), None, "an exact zero: none");
        // 1 + 2^-11 + 2^-24: just above 1's halfway point (1 + 2^-11), so once: 1 + 2^-10. In f32
        // the 2^-24 is half of the last bit at 1 (2^-23), a tie to even: 1 + 2^-11, the halfway
        // point itself, so twice: 1.
        let s = (1i128 << 80) + (1i128 << 69) + (1i128 << 56);
        assert_eq!(single(s), 0x3C01);
        assert_eq!(double(s), 0x3C00);
    }

    /// Half bits in total order (negative values below positive ones).
    fn ordered(h: u16) -> i32 {
        if h & 0x8000 != 0 { -i32::from(h & 0x7FFF) } else { i32::from(h) }
    }

    /// Sampled half triples (every bit pattern equally likely, then a second set with the product
    /// near `c`'s size, where the sums need more than f32's bits): one rounding and two agree but
    /// for at most one half ulp, and they do differ somewhere (the form is not today's bits).
    #[test]
    fn single_and_double_rounding_differ_by_at_most_one_ulp() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let (mut n, mut differ) = (0u64, 0u64);
        for i in 0..2_000_000u32 {
            let r = next();
            let (a, b, mut c) = (r as u16, (r >> 16) as u16, (r >> 32) as u16);
            if i % 2 == 1 {
                // c's exponent near the product's: the sums that round in f32
                let e = (((a >> 10 & 0x1F) + (b >> 10 & 0x1F)).saturating_sub(15)).clamp(1, 30);
                c = c & 0x83FF | e << 10;
            }
            let Some(s) = exact(a, b, c) else { continue };
            let (one, two) = (single(s), double(s));
            n += 1;
            if one != two {
                differ += 1;
                assert_eq!((ordered(one) - ordered(two)).abs(), 1, "{a:#06x} * {b:#06x} + {c:#06x}: once {one:#06x}, twice {two:#06x}");
            }
        }
        assert!(n > 1_500_000, "{n}");
        assert!(differ > 0, "the two roundings never differed: the form would be today's bits");
        assert!(differ * 100 < n, "differ {differ} of {n}");
    }

    // ---- the lowering (needs the registry's lower.rs hooks) ----

    const S_ENDPGM: u32 = 0xBF81_0000;

    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    /// A wave32 compute program of one wave that runs, on v0 (the thread's index, read as halves):
    /// `v_fma_f16 v1, v0, v0, v0`, `v_mov_b32 v3, v0` + `v_fmac_f16 v3, v0, v0`,
    /// `v_pk_fma_f16 v2, v0, v0, v0`, after `prelude`, and stores v1..v3; lowered as the program
    /// `hash` with the native half form taking every program. Its DXIL and the sites counted.
    fn fma_cs(hash: u64, prelude: &[u32]) -> (Vec<u8>, Option<FmaSites>) {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(prelude);
        // v_fma_f16 v1, v0, v0, v0 (VOP3 0x34b)
        words.extend_from_slice(&[0x35 << 26 | 0x34b << 16 | 1, 256 << 18 | 256 << 9 | 256]);
        // v_mov_b32 v3, v0; v_fmac_f16 v3, v0, v0 (VOP2 0x36)
        words.push(0x7E00_0000 | 3 << 17 | 0x001 << 9 | 256);
        words.push(0x36 << 25 | 3 << 17 | 0 << 9 | 256);
        // v_pk_fma_f16 v2, v0, v0, v0 (VOP3P 0x0e, op_sel_hi on every source)
        words.extend_from_slice(&[0xCC00_0000 | 0x0E << 16 | 1 << 14 | 2, 3 << 27 | 256 << 18 | 256 << 9 | 256]);
        for (k, v) in [(0u16, 1u8), (4, 2), (8, 3)] {
            words.extend_from_slice(&buffer_store_dword(v, 8, k));
        }
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let was = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(true));
        let _ = take_last();
        let lowered = half_alu::with_switch(half_alu::Switch::All, || {
            let _hash = crate::emit::by_hash::enter_hash(hash);
            crate::emit::with_shader_opt(0, || {
                crate::emit::lower::lower(&crate::emit::lower::Parts {
                    native: &native,
                    p: &p,
                    st: &st,
                    io: &stage_io,
                    res: &res,
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    prims: Vec::new(),
                    mesh_stride: 0,
                })
            })
        });
        crate::emit::lower::TEST_HOST_WAVE32.set(was);
        (lowered.expect("lower").dxil, take_last())
    }

    /// The NVIDIA / off path: with the switch unset, or set on another card, or for another
    /// program, or where the mode rounds toward zero, the DXIL is byte for byte the native half
    /// form's as it is today and no site is counted. On an AMD host with the switch set, 59b1's
    /// three sites are native and the DXIL differs.
    ///
    /// Needs the registry's `lower.rs` hooks (`research/speed-plan/exec/hooks/translator-tune.md`,
    /// p05-a5); until they are in, nothing calls the lowering.
    #[test]
    #[ignore = "needs the lower.rs hooks of hooks/translator-tune.md (p05-a5); the registry's hook pass un-ignores it"]
    fn the_off_path_lowers_byte_for_byte_as_before() {
        fn host<R>(amd: bool, f: impl FnOnce() -> R) -> R {
            super::super::super::test_host(amd, f)
        }
        let stock = host(false, || test_asked(false, || fma_cs(P59B1, &[])));
        assert_eq!(stock.1, None, "off: nothing counted");
        for (amd, asked) in [(false, true), (true, false)] {
            let off = host(amd, || test_asked(asked, || fma_cs(P59B1, &[])));
            assert_eq!(off, stock, "off: amd {amd}, asked {asked}");
        }
        let on = |hash, prelude: &[u32]| host(true, || test_asked(true, || fma_cs(hash, prelude)));
        assert_eq!(on(P59B1 ^ 1, &[]), host(false, || fma_cs(P59B1 ^ 1, &[])), "another program: as before");
        // s_round_mode 0xC (16-bit toward zero): every site kept, today's DXIL
        let rtz = [0xBFA4_000C, 0xBF80_0007];
        let stock_rtz = host(false, || test_asked(false, || fma_cs(P59B1, &rtz)));
        let (kept, sites) = on(P59B1, &rtz);
        assert_eq!(kept, stock_rtz.0, "nothing taken: today's DXIL");
        assert_eq!(sites.map(|s| (s.native_total(), s.kept[0])), Some((0, 3)));
        let (dxil, sites) = on(P59B1, &[]);
        let sites = sites.expect("counted");
        assert_eq!((sites.native, sites.kept_total()), ([1, 1, 1], 0), "{sites:?}");
        assert_ne!(dxil, stock.0);
        if let Ok(mut v) = crate::emit::validator::Validator::load(crate::emit::validator::Validator::default_path().as_deref()) {
            let mut copy = dxil.clone();
            v.validate(&mut copy).expect("the native fma form validates");
        }
    }
}
