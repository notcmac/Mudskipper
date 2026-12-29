//! Translator round 2, items 5 and 6 (2026-12-29, the waste hunt's round 2, lane "other"): two
//! switches that add programs to the default lists of two passes that are exact by construction,
//! AMD only. `CMAC_AMD_XR2_HELPER_MORE` is off by default; `CMAC_AMD_XR2_FWD_MORE` is on by default
//! on an AMD RDNA 3 card since 2026-12-29 (waste hunt defaults on for amd, measured -0.011 ms a
//! frame: `amd_speed::AMD_DEFAULT_ON_RDNA3`; an off word turns it off).
//!
//! - `CMAC_AMD_XR2_HELPER_MORE` adds [`HELPER_MORE_PROGRAMS`] to `CMAC_AMD_HELPER_OWN`'s list (the
//!   pixel helper-select fold, `emit/new_work/helper_own.rs`): a select `isHelperLane ? own :
//!   waveReadLaneFirst(own)` becomes `own` where `own` is proved alike in every lane. Exact for
//!   every program: a helper lane took `own` and takes it, a lane that is not a helper took the
//!   first lane's `own`, which is its own (the proof). The 29 programs are the ones of the
//!   2026-12-29 survey (8524 pixel programs, `cmac translate --host amd-rdna3`, the switch at
//!   `all`) with a fold, card time in the MRG3B flight, and an RGA gfx1100 form that is not worse
//!   on any of VGPR allocation, `v_readlane`, `v_writelane`, instructions and vector memory
//!   instructions (tuned forms too where a forced word makes one: 15c3 is left out for that).
//! - `CMAC_AMD_XR2_FWD_MORE` adds [`FWD_MORE_PROGRAMS`] to `CMAC_AMD_XR3_FORWARDERS`'s list (the
//!   empty forwarding blocks removed as LLVM's `simplifycfg` removes them,
//!   `emit/amd_speed/tt_forwarders.rs`): CFG only, no instruction made, moved or changed. The
//!   programs are those of the 2026-12-29 sweep (the hot compute programs of the MRG3B flight,
//!   tuned forms checked where a forced word makes one) whose RGA gfx1100 form gets fewer
//!   instructions with it and no column worse (VGPR allocation, `v_readlane`, `v_writelane`,
//!   vector memory, scratch): 4653 168 -> 144 VGPRs (a wave step at 32 lanes), 915e -129 and
//!   2fe0 -289 instructions; 5a51 (more lane spills), 5cf0 (tuned form +36) and 7188 (tuned form
//!   unchanged) left out.
//!
//! How: the passes' own readers ask [`super::default_value`] for their value when unset; with a
//! round-2 switch on, an AMD host gets the extended list (the RDNA 3 default list and the round-2
//! programs, or the round-2 programs alone on another AMD generation). A value set by hand for the
//! pass wins whole, as before, and the round-2 switch then changes nothing. Off (unset, an off
//! word or any other word): every answer as before, so no key and no translation moves. On another
//! maker's card nothing is read.
//!
//! Keys: this file is in no key (`crate::amd_speed_sources`); a program the extended list takes
//! keys through the pass's own per-program feed (helper own: the tuning part's tag and code;
//! forwarders: its tag), every other program's key as it was.
//!
//! Black box: `cmac-gpu` (`amd_speed::translator_tune::xr2_start`) logs each switch once when it
//! is on and sets the meta `speed.<name>` and `amd.xr2_more`; the passes' own notes (events 997
//! and 727) tell each program they take.

/// The helper-select fold's round-2 switch.
pub const HELPER_MORE: &str = "CMAC_AMD_XR2_HELPER_MORE";

/// The forwarders' round-2 switch.
pub const FWD_MORE: &str = "CMAC_AMD_XR2_FWD_MORE";

/// The pass `CMAC_AMD_XR2_HELPER_MORE` extends.
pub const HELPER_BASE: &str = "CMAC_AMD_HELPER_OWN";

/// The pass `CMAC_AMD_XR2_FWD_MORE` extends.
pub const FWD_BASE: &str = "CMAC_AMD_XR3_FORWARDERS";

/// The pixel programs `CMAC_AMD_XR2_HELPER_MORE` adds (sorted).
pub const HELPER_MORE_PROGRAMS: &str = "01444918b01f75f2,0ae87df57872cddb,0d95a0ceb34fc6f1,0e672d60a143115e,144249440a4b420e,\
2de553a08b3f5873,3711fdad456538a1,43fba4644854c38e,47ec43235084505f,49adec105943fef3,5fb876ab5bfcc6ee,64d9a8c65c927eaf,\
6578e6455aa7bedc,659fd97066bea4fc,68cf7088c42fc83f,68f05ab862676b0d,7bdefdfde461f6e3,983a4ff5b7f5e8b6,9e67b86ced357358,\
a223e485dd8247a3,a2a7199b20d1ae04,a36c8b6617d1f517,accdc6ffa5130fa5,b0e293b1b8fa5a77,d2e683031b764939,d4f7cbbbf181e452,\
edd1598d58e33e4f,ee41ebc3eb3fbbdc,fa28a0f2f9d20fde";

/// The RDNA 3 default list of `CMAC_AMD_HELPER_OWN` with [`HELPER_MORE_PROGRAMS`] (checked against
/// the table by the tests).
pub const HELPER_WITH_DEFAULT: &str = "60aa3af524b8e3d4,4cde906781d9b043,1cd9bc634417a981,48e74d16cbfa45e3,a9a0b814cd938ec0,\
01444918b01f75f2,0ae87df57872cddb,0d95a0ceb34fc6f1,0e672d60a143115e,144249440a4b420e,\
2de553a08b3f5873,3711fdad456538a1,43fba4644854c38e,47ec43235084505f,49adec105943fef3,5fb876ab5bfcc6ee,64d9a8c65c927eaf,\
6578e6455aa7bedc,659fd97066bea4fc,68cf7088c42fc83f,68f05ab862676b0d,7bdefdfde461f6e3,983a4ff5b7f5e8b6,9e67b86ced357358,\
a223e485dd8247a3,a2a7199b20d1ae04,a36c8b6617d1f517,accdc6ffa5130fa5,b0e293b1b8fa5a77,d2e683031b764939,d4f7cbbbf181e452,\
edd1598d58e33e4f,ee41ebc3eb3fbbdc,fa28a0f2f9d20fde";

/// The compute programs `CMAC_AMD_XR2_FWD_MORE` adds (sorted).
pub const FWD_MORE_PROGRAMS: &str =
    "2fe078146e7045ff,42683eebec081520,46539424133f9b74,6bb493a39685ddcc,8bbcbda6008eaa37,915ed81ea580a276,ccb2ef0f61223a15";

/// The RDNA 3 default list of `CMAC_AMD_XR3_FORWARDERS` with [`FWD_MORE_PROGRAMS`] (checked against
/// the table by the tests).
pub const FWD_WITH_DEFAULT: &str = "982f3cccd5c04294,8cb27ccf2d50c606,a9a0b814cd938ec0,b58eb3ca6ee46427,\
2fe078146e7045ff,42683eebec081520,46539424133f9b74,6bb493a39685ddcc,8bbcbda6008eaa37,915ed81ea580a276,ccb2ef0f61223a15";

/// One round-2 extension: the switch, the pass it extends, the pass's value with the RDNA 3
/// default list, and its value alone (another AMD generation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extension {
    pub switch: &'static str,
    pub base: &'static str,
    pub with_default: &'static str,
    pub alone: &'static str,
}

/// The round-2 extensions.
pub const EXTENSIONS: &[Extension] = &[
    Extension { switch: HELPER_MORE, base: HELPER_BASE, with_default: HELPER_WITH_DEFAULT, alone: HELPER_MORE_PROGRAMS },
    Extension { switch: FWD_MORE, base: FWD_BASE, with_default: FWD_WITH_DEFAULT, alone: FWD_MORE_PROGRAMS },
];

/// Whether a round-2 switch's value turns it on (pure): `1`, `on`, `true` or `yes`; anything else
/// (unset, an off word, a list) is off. Never a guess: the programs are this file's.
pub fn value_on(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)))
}

#[cfg(test)]
thread_local! {
    /// A test's round-2 switches on this thread (else none on).
    static TEST_ON: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// For tests: runs `f` with the round-2 switches `on` on, on this thread.
#[cfg(test)]
pub(crate) fn test_on<R>(on: &[&'static str], f: impl FnOnce() -> R) -> R {
    let was = TEST_ON.replace(on.to_vec());
    let r = f();
    TEST_ON.set(was);
    r
}

/// Whether the round-2 switch `switch`, set to `value` (`None`: unset), is asked for on a card that
/// is RDNA 3 (`rdna3`) or not (pure): set, an on word ([`value_on`]); unset, the translator's AMD
/// defaults (`super::default_asked`: `CMAC_AMD_XR2_FWD_MORE` on RDNA 3 since 2026-12-29).
pub fn asked_for(switch: &str, value: Option<&str>, rdna3: bool) -> bool {
    match value {
        Some(v) => value_on(Some(v)),
        None => super::default_asked(switch, rdna3),
    }
}

/// Whether the round-2 switch `switch` is asked for in this process ([`asked_for`]: the environment
/// read once per switch, the generation asked each call; the maker is the caller's to ask).
pub fn asked(switch: &str) -> bool {
    #[cfg(test)]
    {
        TEST_ON.with_borrow(|on| on.contains(&switch))
    }
    #[cfg(not(test))]
    {
        use std::sync::OnceLock;
        static READ: [OnceLock<Option<String>>; 2] = [const { OnceLock::new() }; 2];
        let Some(k) = EXTENSIONS.iter().position(|e| e.switch == switch) else {
            return false;
        };
        asked_for(switch, READ[k].get_or_init(|| std::env::var(switch).ok()).as_deref(), super::host_rdna3())
    }
}

/// The value the pass `name` takes when unset (pure): `base` (the RDNA 3 table's answer on this
/// host) unless a round-2 switch extends `name` and `on` says it is on, on an AMD host (`amd`);
/// then the extended list (with the default list where `base` is one, alone where it is none).
pub fn default_for(name: &str, amd: bool, base: Option<&'static str>, on: impl Fn(&'static str) -> bool) -> Option<&'static str> {
    if !amd {
        return base;
    }
    match EXTENSIONS.iter().find(|e| e.base == name) {
        Some(e) if on(e.switch) => Some(if base.is_some() { e.with_default } else { e.alone }),
        _ => base,
    }
}

/// Whether the round-2 switch `switch` is on in this process: asked, and an AMD host.
pub fn on(switch: &'static str) -> bool {
    super::host_amd() && asked(switch)
}

/// The extension of `switch`, if it is a round-2 switch.
pub fn extension(switch: &str) -> Option<&'static Extension> {
    EXTENSIONS.iter().find(|e| e.switch == switch)
}

/// The programs a list value names, in order (pure; the tests and the notes).
pub fn programs(list: &str) -> Vec<u64> {
    list.split(',').filter_map(|w| u64::from_str_radix(w.trim(), 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switches_are_off_unless_set_to_an_on_word() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("all"), Some("d4f7cbbbf181e452"), Some("2")] {
            assert!(!value_on(off), "{off:?}");
        }
        for on in ["1", "on", " ON ", "true", "yes"] {
            assert!(value_on(Some(on)), "{on}");
        }
        assert!(!asked(HELPER_MORE) && !asked(FWD_MORE), "off on a test thread unless a test turns it on");
        // (2026-12-29, waste hunt defaults on for amd: FWD_MORE unset is on on RDNA 3 alone,
        // HELPER_MORE stays off; a value set wins.)
        for rdna3 in [false, true] {
            assert_eq!(asked_for(FWD_MORE, None, rdna3), rdna3, "rdna3 {rdna3}");
            assert!(!asked_for(HELPER_MORE, None, rdna3), "rdna3 {rdna3}");
            assert!(!asked_for(FWD_MORE, Some("0"), rdna3) && asked_for(FWD_MORE, Some("1"), rdna3));
            assert!(asked_for(HELPER_MORE, Some("1"), rdna3));
        }
        test_on(&[HELPER_MORE], || assert!(asked(HELPER_MORE) && !asked(FWD_MORE)));
    }

    /// The joined lists are the RDNA 3 table's default list and the round-2 programs, every hash
    /// whole (16 digits), sorted in the round-2 part, none twice, and none already in the default.
    #[test]
    fn the_extended_lists_are_the_default_and_the_round2_programs() {
        for e in EXTENSIONS {
            let default = super::super::default_value_for(e.base, true, true).expect("an RDNA 3 default");
            assert_eq!(e.with_default, format!("{default},{}", e.alone), "{}", e.switch);
            let all: Vec<&str> = e.with_default.split(',').collect();
            assert!(all.iter().all(|w| w.len() == 16 && u64::from_str_radix(w, 16).is_ok()), "{}", e.switch);
            let mut sorted = all.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), all.len(), "{}: no hash twice", e.switch);
            let more = programs(e.alone);
            let mut s = more.clone();
            s.sort_unstable();
            assert_eq!(s, more, "{}: the round-2 programs sorted", e.switch);
            assert!(!more.is_empty());
            assert!(super::super::value_on(Some(e.with_default)) && super::super::value_on(Some(e.alone)));
        }
        assert_eq!(programs(HELPER_MORE_PROGRAMS).len(), 29);
        assert_eq!(programs(FWD_MORE_PROGRAMS).len(), 7);
    }

    /// Off: the table's answer, whatever the host. On: the extended list on an AMD host alone, with
    /// the default list on RDNA 3 and alone on another generation; another pass is never touched.
    #[test]
    fn the_default_moves_only_with_the_switch_on_an_amd_host() {
        let none = |_: &'static str| false;
        let all = |_: &'static str| true;
        for e in EXTENSIONS {
            for (amd, rdna3) in [(false, false), (false, true), (true, false), (true, true)] {
                let base = super::super::default_value_for(e.base, amd, rdna3);
                assert_eq!(default_for(e.base, amd, base, none), base, "{} off: amd {amd} rdna3 {rdna3}", e.switch);
                let want = match (amd, base.is_some()) {
                    (false, _) => base,
                    (true, true) => Some(e.with_default),
                    (true, false) => Some(e.alone),
                };
                assert_eq!(default_for(e.base, amd, base, all), want, "{} on: amd {amd} rdna3 {rdna3}", e.switch);
            }
            let other = Extension { switch: "x", ..*e };
            let only_other = |s: &'static str| s == other.switch;
            assert_eq!(default_for(e.base, true, None, only_other), None, "{}: another switch does not extend it", e.switch);
        }
        for name in ["CMAC_AMD_XR1_F16_VALUE", "CMAC_AMD_XR3_COMBINE", "CMAC_AMD_SOMETHING"] {
            let base = super::super::default_value_for(name, true, true);
            assert_eq!(default_for(name, true, base, all), base, "{name}: not extended");
        }
        assert_eq!(extension(HELPER_MORE).map(|e| e.base), Some(HELPER_BASE));
        assert_eq!(extension("CMAC_AMD_OTHER"), None);
    }

    /// Through the real readers: with a round-2 switch on, the helper fold takes a round-2 program
    /// on an AMD RDNA 3 host and keeps its default ones; off, or on another maker's card, not.
    #[test]
    fn the_helper_fold_takes_a_round2_program_only_with_the_switch() {
        use super::super::{default_value, test_host, test_rdna3};
        let d4f7 = "d4f7cbbbf181e452";
        for amd in [false, true] {
            test_host(amd, || {
                test_rdna3(true, || {
                    let off = default_value(HELPER_BASE);
                    assert_eq!(off.is_some_and(|v| v.contains(d4f7)), false, "off: amd {amd}");
                    test_on(&[HELPER_MORE], || {
                        let on = default_value(HELPER_BASE);
                        assert_eq!(on.is_some_and(|v| v.contains(d4f7) && v.contains("1cd9bc634417a981")), amd, "on: amd {amd}");
                        assert_eq!(default_value(FWD_BASE), super::super::default_value_for(FWD_BASE, amd, true), "fwd untouched");
                        let parsed = crate::emit::parse_helper_own(on);
                        assert_eq!(parsed.names(0xd4f7_cbbb_f181_e452), amd);
                    });
                })
            });
        }
    }
}
