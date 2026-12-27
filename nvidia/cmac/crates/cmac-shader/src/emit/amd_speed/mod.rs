//! The AMD speed plan's translator seams (registry step 0, 2026-12-26; `research/speed-plan/exec/
//! lanes.md` section 2): the translator lanes' modules and their switch, the same rule as
//! `cmac-gpu`'s `amd_speed::switch`: a `CMAC_AMD_*` switch is on only where it is set to an on word
//! AND the host is AMD's. The translator knows its host from [`super::set_host_amd`]: the host
//! device says so when it is made (adapter vendor 0x1002, `cmac-gpu` `host.rs`), and
//! `cmac translate --host amd-*` says so offline (`cmac-gpu` `offline.rs`). Before either, and on
//! any other card, every switch here is off.
//!
//! This file and the lanes' are in no translation's key ([`crate::amd_speed_sources`]); the line
//! that declares the module lies in a region no key takes (`emit/mod.rs`).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

pub mod overhaul;
pub mod translator_pipeline;
pub mod translator_tune;

/// The prefix every switch of the plan takes.
pub const PREFIX: &str = "CMAC_AMD_";

#[cfg(test)]
thread_local! {
    /// A test's host maker (else [`super::set_host_amd`]'s).
    static TEST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// A test's host generation, RDNA 3 or not (else [`set_host_rdna3`]'s).
    static TEST_RDNA3: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// For tests: runs `f` as on an RDNA 3 card (`rdna3`) or not, on this thread.
#[cfg(test)]
pub(crate) fn test_rdna3<R>(rdna3: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_RDNA3.replace(Some(rdna3));
    let r = f();
    TEST_RDNA3.set(was);
    r
}

/// Whether the host is an AMD RDNA 3 card (RX 7000: Navi 31, 32, 33), as `cmac-gpu`'s
/// `amdgen::host_rdna3` decides it by the device id; said by [`set_host_rdna3`].
static HOST_RDNA3: AtomicBool = AtomicBool::new(false);

/// The next plan's risk-1 (2026-12-27): tells the translator whether the host is an AMD RDNA 3
/// card (`cmac-gpu` `host.rs` beside `set_host_amd`, from the adapter's ids through
/// `amdgen::host_rdna3`, false on every card not AMD's; `cmac translate --host amd-rdna3` says
/// yes). Only [`AMD_DEFAULT_ON_RDNA3`] and the overhaul's default list read it: an area-2
/// default is on only there.
pub fn set_host_rdna3(rdna3: bool) {
    HOST_RDNA3.store(rdna3, Relaxed);
}

/// Whether [`set_host_rdna3`] said the host is an RDNA 3 card (one atomic load).
pub fn host_rdna3() -> bool {
    #[cfg(test)]
    if let Some(rdna3) = TEST_RDNA3.get() {
        return rdna3;
    }
    HOST_RDNA3.load(Relaxed)
}

/// For tests: runs `f` as on an AMD host (`amd`) or another, on this thread.
#[cfg(test)]
pub(crate) fn test_host<R>(amd: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_AMD.replace(Some(amd));
    let r = f();
    TEST_AMD.set(was);
    r
}

/// Whether the host is AMD's, as [`super::set_host_amd`] last said (one atomic load).
pub fn host_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return amd;
    }
    super::lower::host_is_amd()
}

/// Whether a switch is on: asked for and an AMD host. Pure.
pub const fn on_for(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// Whether `value` turns a switch on: set and not empty, `0`, `off`, `false` or `no`.
pub fn value_on(value: Option<&str>) -> bool {
    crate::later_value_on(value)
}

/// The plan's switches that are on when unset (still only on an AMD host, and any value set, an off
/// word too, wins): `CMAC_AMD_HALF_ALU_FMA`, 59b1's native 16-bit fma, since 2026-12-27 (59b1
/// 0.229 -> 0.174 ms, the pictures the same as two bases and passed by the user, the next plan's C6).
pub const AMD_DEFAULT_ON: &[&str] = &["CMAC_AMD_HALF_ALU_FMA"];

/// The next plan's risk-1 (2026-12-27, `research/next-plan/PLAN.md` 4a and 4c rung 4): the area-2
/// translator defaults (the overhaul's and the register-pressure rows'), on when unset only on an
/// AMD RDNA 3 card ([`host_rdna3`]); every other generation keeps stock until it is compiled
/// clean there. Set by hand to an on word, such a switch is on on any AMD card. Empty: no area-2
/// default yet.
pub const AMD_DEFAULT_ON_RDNA3: &[&str] = &[];

/// Whether `name` is asked for when unset, on a card that is RDNA 3 (`rdna3`) or not (pure):
/// [`AMD_DEFAULT_ON`] on every AMD card, [`AMD_DEFAULT_ON_RDNA3`] on RDNA 3 alone.
pub fn default_asked(name: &str, rdna3: bool) -> bool {
    default_in(name, rdna3, AMD_DEFAULT_ON, AMD_DEFAULT_ON_RDNA3)
}

/// [`default_asked`] over the tables `every` (every AMD card) and `rdna3_only` (pure).
pub fn default_in(name: &str, rdna3: bool, every: &[&str], rdna3_only: &[&str]) -> bool {
    every.contains(&name) || (rdna3 && rdna3_only.contains(&name))
}

/// Whether `name`, set to `value` (`None`: unset), is asked for on a card that is RDNA 3 (`rdna3`)
/// or not (pure). Any value set, an off word too, wins over the defaults.
pub fn asked_value_for(name: &str, value: Option<&str>, rdna3: bool) -> bool {
    match value {
        None => default_asked(name, rdna3),
        set => value_on(set),
    }
}

/// [`asked_value_for`] on this host's generation ([`host_rdna3`]).
pub fn asked_value(name: &str, value: Option<&str>) -> bool {
    asked_value_for(name, value, host_rdna3())
}

/// What the environment says of `name`: `Some(on)` set, `None` unset (the callers read it once).
fn read_set(name: &str) -> Option<bool> {
    debug_assert!(name.starts_with(PREFIX), "{name}: the speed plan's switches are CMAC_AMD_*");
    std::env::var(name).ok().map(|v| value_on(Some(&v)))
}

/// Asked: the value set, else the default for this host's generation (asked each call, an atomic
/// load, as the generation is said with the vendor, after a switch may first be read).
fn asked_of(name: &str, set: Option<bool>) -> bool {
    set.unwrap_or_else(|| default_asked(name, host_rdna3()))
}

/// A switch of the plan as a `static`: the environment read once, the host asked each call (an
/// atomic load, as the host is said after the first translations may be keyed).
pub struct Switch {
    name: &'static str,
    /// The environment's word: `Some(on)` set, `None` unset (read once).
    set: OnceLock<Option<bool>>,
}

impl Switch {
    pub const fn new(name: &'static str) -> Self {
        Self { name, set: OnceLock::new() }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Set to an on word, or unset and a default on this host's generation, whatever the maker
    /// (the environment read once).
    pub fn asked(&self) -> bool {
        asked_of(self.name, *self.set.get_or_init(|| read_set(self.name)))
    }

    /// [`Self::asked`] and an AMD host.
    pub fn on(&self) -> bool {
        self.asked() && host_amd()
    }
}

static READ: Mutex<Vec<(&'static str, Option<bool>)>> = Mutex::new(Vec::new());

/// Whether the plan's switch `name` (`CMAC_AMD_...`) is on: set to an on word (or a default for
/// this host's generation) AND an AMD host. The environment is read once per name; a short lock
/// each call, so a per-instruction path keeps a [`Switch`] `static`.
pub fn switch(name: &'static str) -> bool {
    let set = {
        let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
        match read.iter().find(|(n, _)| *n == name) {
            Some(&(_, set)) => set,
            None => {
                let set = read_set(name);
                read.push((name, set));
                set
            }
        }
    };
    asked_of(name, set) && host_amd()
}

/// The next plan's risk-5 (2026-12-27): the translator switches of these lanes that change a
/// translation. Each keys the programs it takes in their own rules digest alone, and has a case
/// of the shared key test ([`key_test`], listed in `KEY_CASES`) that its own key test runs.
pub const KEYED_SWITCHES: &[&str] = &[
    translator_tune::HOIST_BOUND,
    translator_tune::half_fma::SWITCH,
    translator_tune::wave_count::WAVE_COUNT,
    overhaul::SWITCH,
];

/// The translator switches of these lanes that change no translation (the same output, in no key):
/// the second try's filter, the plan's counters and the decode memo.
pub const UNKEYED_SWITCHES: &[&str] =
    &[translator_pipeline::FILTER_SWITCH, translator_pipeline::COUNTERS_SWITCH, translator_pipeline::MEMO_SWITCH];

/// Each keyed switch's case, one per [`KEYED_SWITCHES`] entry.
#[cfg(test)]
const KEY_CASES: &[fn() -> key_test::Case] = &[
    translator_tune::key_case,
    half_fma_key_case,
    super::bitcode::opt::tt_wave_count::key_case,
    overhaul::key_case,
];

/// The keyed switches whose case is held and run here, not in their own file: 59b1's native half
/// fma (`CMAC_AMD_HALF_ALU_FMA`) is on by default on AMD and its key takes the code of
/// `tt_half_fma.rs`, so an edit there would move 59b1's key on every AMD card.
#[cfg(test)]
const CASES_HELD_HERE: &[&str] = &[translator_tune::half_fma::SWITCH];

/// 59b1's case (held here, [`CASES_HELD_HERE`]): the switch asked with the native half form
/// taking 59b1.
#[cfg(test)]
fn half_fma_key_case() -> key_test::Case {
    use translator_tune::half_fma as hf;
    key_test::Case {
        switch: hf::SWITCH,
        programs: &hf::PROGRAMS,
        feed: hf::feed,
        with: |amd, asked, f| {
            let half = super::half_alu::Switch::Programs(hf::PROGRAMS.to_vec());
            test_host(amd, || hf::test_asked(asked, || super::half_alu::with_switch(half, || f())))
        },
        source: include_str!("tt_half_fma.rs"),
    }
}

/// The next plan's risk-5 (2026-12-27): one key test for every translator switch, over the feed's
/// digest x the host's maker x the switch asked x the program.
#[cfg(test)]
pub(in crate::emit) mod key_test {
    use crate::emit::by_hash::Feed;

    /// A keyed switch: its programs, its feed and how a test turns it on.
    pub(in crate::emit) struct Case {
        /// The switch (`CMAC_AMD_*`).
        pub switch: &'static str,
        /// The programs it takes when on.
        pub programs: &'static [u64],
        /// Its part of a program's rules digest (`by_hash::rules_digest_with_scoped`).
        pub feed: fn(u64, &mut Feed) -> bool,
        /// Runs the closure on this thread with the host AMD's or not and the switch asked or not,
        /// every other condition of the switch on.
        pub with: fn(bool, bool, &mut dyn FnMut()),
        /// The source of the file that holds the switch (for the registry's check).
        pub source: &'static str,
    }

    /// The feed's digest of `hash`: whether it fed, and the digest.
    fn digest(feed: fn(u64, &mut Feed) -> bool, hash: u64) -> (bool, [u8; 32]) {
        let mut f = Feed::for_tests();
        let fed = feed(hash, &mut f);
        (fed, f.finish_for_tests())
    }

    /// The key moves only for the case's programs with the switch asked on an AMD host: every
    /// other program, every other host and the switch unset leave the digest empty; an on digest
    /// is the same twice and each program's own.
    pub(in crate::emit) fn check(case: &Case) {
        let empty = Feed::for_tests().finish_for_tests();
        let others: Vec<u64> =
            case.programs.iter().map(|p| p ^ 1).chain([0, 0xdead_beef_0000_0001]).filter(|p| !case.programs.contains(p)).collect();
        for amd in [false, true] {
            for asked in [false, true] {
                let mut seen: Vec<(u64, bool, (bool, [u8; 32]), (bool, [u8; 32]))> = Vec::new();
                (case.with)(amd, asked, &mut || {
                    for &p in case.programs {
                        seen.push((p, true, digest(case.feed, p), digest(case.feed, p)));
                    }
                    for &p in &others {
                        seen.push((p, false, digest(case.feed, p), digest(case.feed, p)));
                    }
                });
                assert_eq!(seen.len(), case.programs.len() + others.len(), "{}: the closure ran", case.switch);
                let mut on_digests = Vec::new();
                for (p, listed, first, again) in seen {
                    let at = format!("{} {p:016x}: amd {amd}, asked {asked}", case.switch);
                    assert_eq!(first, again, "{at}: the same twice");
                    if amd && asked && listed {
                        assert!(first.0 && first.1 != empty, "{at}: on, keyed");
                        assert!(!on_digests.contains(&first.1), "{at}: its own digest");
                        on_digests.push(first.1);
                    } else {
                        assert_eq!(first, (false, empty), "{at}: off, the digest as it was");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_on_only_asked_and_on_an_amd_host() {
        assert!(on_for(true, true));
        assert!(!on_for(true, false));
        assert!(!on_for(false, true));
        assert!(!value_on(None));
        for off in ["", " ", "0", "off", "FALSE", "no"] {
            assert!(!value_on(Some(off)), "{off:?}");
        }
        assert!(value_on(Some("1")));
    }

    #[test]
    fn the_amd_defaults_are_asked_when_unset_and_an_off_word_wins() {
        assert!(asked_value("CMAC_AMD_HALF_ALU_FMA", None));
        assert!(!asked_value("CMAC_AMD_HALF_ALU_FMA", Some("0")));
        assert!(asked_value("CMAC_AMD_HALF_ALU_FMA", Some("1")));
        assert!(!asked_value("CMAC_AMD_SOMETHING_ELSE", None));
        // Still an AMD host only.
        assert!(!on_for(asked_value("CMAC_AMD_HALF_ALU_FMA", None), false));
    }

    #[test]
    fn unset_or_another_host_is_off() {
        const UNSET: &str = "CMAC_AMD_REGISTRY_SHADER_TEST_NEVER_SET";
        const SET: &str = "CMAC_AMD_REGISTRY_SHADER_TEST_SET";
        // SAFETY: this test's own variable, read by nothing else.
        unsafe { std::env::set_var(SET, "1") };
        for amd in [false, true] {
            test_host(amd, || {
                assert!(!switch(UNSET));
                assert!(!Switch::new(UNSET).on());
                assert_eq!(switch(SET), amd, "set: on an AMD host only");
                assert_eq!(Switch::new(SET).on(), amd);
            });
        }
    }

    /// risk-1: an area-2 default is asked when unset on RDNA 3 alone; an off word wins there, an
    /// on word asks it on any generation, and the maker still decides (an AMD host only).
    #[test]
    fn an_area2_default_is_rdna3s_alone_and_by_hand_on_any_amd_card() {
        const X: &str = "CMAC_AMD_AREA2_TEST";
        let (every, rdna3_only): (&[&str], &[&str]) = (&["CMAC_AMD_HALF_ALU_FMA"], &[X]);
        assert!(default_in(X, true, every, rdna3_only));
        assert!(!default_in(X, false, every, rdna3_only), "RDNA 1, 2, 4 and unknown ids keep stock");
        assert!(default_in("CMAC_AMD_HALF_ALU_FMA", false, every, rdna3_only), "an every-card default stays");
        assert!(!default_in("CMAC_AMD_OTHER", true, every, rdna3_only));
        assert!(!on_for(default_in(X, true, every, rdna3_only), false), "never on another maker");
        // The real tables: no area-2 default yet; the every-card one the same on both.
        assert!(AMD_DEFAULT_ON_RDNA3.is_empty());
        for rdna3 in [false, true] {
            assert!(default_asked("CMAC_AMD_HALF_ALU_FMA", rdna3));
            assert!(asked_value_for("CMAC_AMD_SOMETHING_ELSE", Some("1"), rdna3), "by hand on any generation");
            assert!(!asked_value_for("CMAC_AMD_HALF_ALU_FMA", Some("0"), rdna3), "an off word wins");
            assert!(!asked_value_for("CMAC_AMD_SOMETHING_ELSE", None, rdna3));
            test_rdna3(rdna3, || {
                assert_eq!(host_rdna3(), rdna3);
                assert_eq!(asked_value("CMAC_AMD_HALF_ALU_FMA", None), asked_value_for("CMAC_AMD_HALF_ALU_FMA", None, rdna3));
            });
        }
    }

    /// 59b1's case of the shared key test (its own file's key test stays as it was, see
    /// [`CASES_HELD_HERE`]).
    #[test]
    fn the_key_moves_only_for_59b1_with_the_switch_on_an_amd_host() {
        key_test::check(&half_fma_key_case());
    }

    /// risk-5: every translator switch of these lanes is in the registry, keyed or not, and every
    /// keyed one has a case of the shared key test that its own key test runs.
    #[test]
    fn every_translator_switch_is_registered_and_each_keyed_one_has_a_key_case() {
        let mut found: Vec<String> = Vec::new();
        for source in crate::amd_speed_sources() {
            for line in source.lines() {
                let t = line.trim();
                if t.starts_with("pub const ") && t.contains(": &str = \"CMAC_AMD_") {
                    let name = t.split('"').nth(1).unwrap();
                    if name != PREFIX {
                        found.push(name.to_owned());
                    }
                }
            }
        }
        found.sort();
        found.dedup();
        let mut registered: Vec<String> = KEYED_SWITCHES.iter().chain(UNKEYED_SWITCHES).map(|s| (*s).to_owned()).collect();
        registered.sort();
        registered.dedup();
        assert_eq!(registered.len(), KEYED_SWITCHES.len() + UNKEYED_SWITCHES.len(), "keyed and unkeyed share none");
        assert_eq!(found, registered, "each lane's switch in KEYED_SWITCHES or UNKEYED_SWITCHES");
        let cases: Vec<key_test::Case> = KEY_CASES.iter().map(|c| c()).collect();
        let mut named: Vec<&str> = cases.iter().map(|c| c.switch).collect();
        named.sort();
        let mut keyed = KEYED_SWITCHES.to_vec();
        keyed.sort();
        assert_eq!(named, keyed, "one key case per keyed switch");
        let lf = |s: &str| s.replace("\r\n", "\n");
        for c in &cases {
            assert!(!c.programs.is_empty(), "{}", c.switch);
            let runs = c.source.contains("key_test::check(&key_case())") || CASES_HELD_HERE.contains(&c.switch);
            assert!(runs, "{}: its key test runs the shared check", c.switch);
            assert!(crate::amd_speed_sources().iter().any(|s| lf(s) == lf(c.source)), "{}: a lane file", c.switch);
            assert!(lf(c.source).contains(&format!("= \"{}\";", c.switch)), "{}: the file that holds it", c.switch);
        }
    }
}
