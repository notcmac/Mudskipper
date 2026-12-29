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

pub mod lower_diag;
pub mod overhaul;
pub mod overhaul_caps;
pub mod overhaul_pin;
// (2026-12-27, the next plan's dk-2: views in the root signature.)
pub mod root_views;
pub mod translator_pipeline;
pub mod translator_tune;
// (2026-12-29, translator round 2 items 5 and 6: two default lists extended by switch.)
pub mod xr2_more;

/// The prefix every switch of the plan takes.
pub const PREFIX: &str = "CMAC_AMD_";

#[cfg(test)]
thread_local! {
    /// A test's host maker (else [`super::set_host_amd`]'s).
    static TEST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// A test's host generation, RDNA 3 or not (else [`set_host_rdna3`]'s).
    static TEST_RDNA3: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// A test's RDNA 3 defaults table (else [`AMD_DEFAULT_ON_RDNA3`]).
    static TEST_RDNA3_TABLE: std::cell::Cell<Option<&'static [&'static str]>> = const { std::cell::Cell::new(None) };
}

/// For tests: runs `f` with `table` as the RDNA 3 defaults table, on this thread, so the real
/// switch path ([`Switch`], [`switch`]) is tested with an area-2 default while the real table is
/// empty.
#[cfg(test)]
pub(crate) fn test_rdna3_table<R>(table: &'static [&'static str], f: impl FnOnce() -> R) -> R {
    let was = TEST_RDNA3_TABLE.replace(Some(table));
    let r = f();
    TEST_RDNA3_TABLE.set(was);
    r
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
/// clean there. Set by hand to an on word, such a switch is on on any AMD card.
pub const AMD_DEFAULT_ON_RDNA3: &[&str] = &[
    // (2026-12-29, waste hunt defaults on for amd: round 2 items 6 and 6b, exact by construction,
    // measured -0.011 and -0.008 ms a frame; RGA gfx1100's gate, so RDNA 3 alone.)
    "CMAC_AMD_XR2_FWD_MORE",
    "CMAC_AMD_XR2_LIST_FOLD",
];

/// The translator plan's phase 3 bundle (2026-12-28, made the AMD default after the user's picture
/// look of its flights): the translator switches read with a value of their own (a program list,
/// `all`, or an on word their own reader parses), each with the value it takes when unset on an
/// AMD RDNA 3 card ([`default_value`]); every other generation and every other maker keeps stock.
/// Any value set wins whole: an off word turns the switch off, a list replaces the default. Each
/// switch's own reader asks [`default_value`] per call (the generation is said with the vendor,
/// after a switch may first be read) and caches one parse per answer. The bundle's
/// `CMAC_AMD_OVERHAUL`, `CMAC_AMD_SHARED_BOUNDS` and `CMAC_AMD_XR1_LIST_FOLD` are the overhaul's
/// default list and rows instead (`overhaul::DEFAULT_ARMED`, `overhaul::TRANSFORMS`).
pub const AMD_DEFAULT_VALUES_RDNA3: &[(&str, &str)] = &[
    ("CMAC_AMD_HELPER_OWN", "60aa3af524b8e3d4,4cde906781d9b043,1cd9bc634417a981,48e74d16cbfa45e3,a9a0b814cd938ec0"),
    ("CMAC_AMD_XR1_F16_VALUE", "all"),
    ("CMAC_AMD_XR1_ZERO_SIGN", "1"),
    ("CMAC_AMD_XR1_ZERO_FORM", "all"),
    ("CMAC_AMD_XR1_GUARD_WIDE", "1"),
    ("CMAC_AMD_XR1_MED3_TRIM", "1"),
    ("CMAC_AMD_XR3_FORWARDERS", "982f3cccd5c04294,8cb27ccf2d50c606,a9a0b814cd938ec0,b58eb3ca6ee46427"),
    ("CMAC_AMD_XR3_COMBINE", "982f3cccd5c04294,8bbcbda6008eaa37,915ed81ea580a276"),
    // (2026-12-29, waste hunt defaults on for amd: #11's flight value, 60aa 242/252 -> 192 VGPRs on
    // RGA gfx1100, CFG only, exact; and round 2 item 2's on word, its gated list of clean G5
    // passes, exact, measured -0.011 ms a frame.)
    ("CMAC_AMD_XR3_60AA", "60aa3af524b8e3d4"),
    ("CMAC_AMD_XR2_SCALAR", "1"),
];

/// The value `name` takes when unset on a host that is AMD's (`amd`) and RDNA 3 (`rdna3`) or not
/// (pure): its [`AMD_DEFAULT_VALUES_RDNA3`] value on an AMD RDNA 3 card, else none.
pub fn default_value_for(name: &str, amd: bool, rdna3: bool) -> Option<&'static str> {
    if !(amd && rdna3) {
        return None;
    }
    AMD_DEFAULT_VALUES_RDNA3.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// [`default_value_for`] on this host ([`host_amd`], [`host_rdna3`]: two atomic loads), with the
/// round-2 extensions ([`xr2_more`], 2026-12-29: off unless their switch is set; on, an AMD host's
/// helper-own or forwarders list takes the round-2 programs too).
pub fn default_value(name: &str) -> Option<&'static str> {
    let amd = host_amd();
    xr2_more::default_for(name, amd, default_value_for(name, amd, host_rdna3()), xr2_more::asked)
}

/// `name`'s value in this process: the environment's where set, else `default` (a reader passes
/// [`default_value`]'s answer, which also picks its cached parse).
pub fn value_or(name: &str, default: Option<&'static str>) -> Option<String> {
    std::env::var(name).ok().or_else(|| default.map(str::to_owned))
}

/// Whether `name` is asked for when unset, on a card that is RDNA 3 (`rdna3`) or not (pure):
/// [`AMD_DEFAULT_ON`] on every AMD card, [`AMD_DEFAULT_ON_RDNA3`] on RDNA 3 alone.
pub fn default_asked(name: &str, rdna3: bool) -> bool {
    default_in(name, rdna3, AMD_DEFAULT_ON, rdna3_table())
}

/// [`AMD_DEFAULT_ON_RDNA3`] (a test's own table on its thread).
fn rdna3_table() -> &'static [&'static str] {
    #[cfg(test)]
    if let Some(table) = TEST_RDNA3_TABLE.get() {
        return table;
    }
    AMD_DEFAULT_ON_RDNA3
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

    /// Set to an off word (`0`, `off`, ...), whatever the host (the environment read once): a
    /// default the switch stands for is turned off (the overhaul's per-program rows, 2026-12-27).
    pub fn set_off(&self) -> bool {
        *self.set.get_or_init(|| read_set(self.name)) == Some(false)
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
/// of the shared key test ([`key_test`], listed in `KEY_CASES`) that the registry's test runs.
pub const KEYED_SWITCHES: &[&str] = &[
    translator_tune::HOIST_BOUND,
    translator_tune::half_fma::SWITCH,
    translator_tune::fma_fuse::SWITCH,
    translator_tune::forwarders::SWITCH,
    translator_tune::xr3_combine::SWITCH,
    translator_tune::xr3_60aa::SWITCH,
    translator_tune::wave_count::WAVE_COUNT,
    overhaul::SWITCH,
    root_views::SWITCH,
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
    fma_fuse_key_case,
    forwarders_key_case,
    xr3_combine_key_case,
    xr3_60aa_key_case,
    super::bitcode::opt::tt_wave_count::key_case,
    overhaul::key_case,
    root_views::key_case,
];

/// The translator's other `CMAC_AMD_*` switches (2026-12-27, review of risk-5): they change a
/// translation but are keyed by another rule than a per-program feed of this registry, so they have
/// no case of the shared key test; each with the rule that keys it [read in code]. Names, not the
/// constants: their modules are private to keyed files whose lines this registry must not move.
pub const KEYED_ELSEWHERE: &[(&str, &str)] = &[
    ("CMAC_AMD_HALF_ALU", "new-work part HalfAlu (`new_work_code`, emit/new_work/half_alu.rs)"),
    ("CMAC_AMD_HALF_VALUE", "new-work part HalfAlu (`new_work_code`, emit/new_work/half_value.rs)"),
    ("CMAC_AMD_XR1_F16_VALUE", "new-work part HalfAlu (`new_work_code`, emit/new_work/f16_xr1.rs)"),
    ("CMAC_AMD_XR1_F16_RTZ", "new-work part HalfAlu (`new_work_code`, emit/new_work/f16_xr1.rs)"),
    ("CMAC_AMD_GUARD_SELECTS", "new-work part Tune (`new_work_code`, emit/new_work/guard_sel.rs)"),
    ("CMAC_AMD_GATHER_HOIST", "new-work part Tune (`new_work_code`, emit/new_work/gather_hoist.rs)"),
    ("CMAC_AMD_ONE_EXIT", "new-work part Tune (`new_work_code`, emit/new_work/one_exit.rs)"),
    ("CMAC_AMD_XR3B_WAVE", "new-work part Tune (`new_work_code`, emit/new_work/console_wave.rs)"),
    ("CMAC_AMD_SCALAR_READS", "new-work part Tune (`new_work_code`, emit/new_work/scalar_reads.rs)"),
    ("CMAC_AMD_DEAD_LDS", "new-work part Tune (`new_work_code`, emit/new_work/dead_lds.rs)"),
    ("CMAC_AMD_HELPER_OWN", "new-work part Tune (`new_work_code`, emit/new_work/helper_own.rs)"),
    ("CMAC_AMD_XR1_GUARD_WIDE", "new-work part Tune (`new_work_code`, emit/new_work/guard_sel.rs, the programs it adds)"),
    ("CMAC_AMD_XR1_MED3_TRIM", "new-work part Tune (`new_work_code`, emit/new_work/guard_sel.rs, every program while armed)"),
    ("CMAC_AMD_XR2_GUARD", "new-work part Tune (`new_work_code`, emit/new_work/guard_sel.rs, the programs it adds)"),
    (
        "CMAC_AMD_XR2_HELPER_MORE",
        "the programs it adds to `CMAC_AMD_HELPER_OWN`'s default list key through that pass's feed: new-work part Tune (`new_work_code`, emit/new_work/helper_own.rs); emit/amd_speed/xr2_more.rs",
    ),
    (
        "CMAC_AMD_XR2_FWD_MORE",
        "the programs it adds to `CMAC_AMD_XR3_FORWARDERS`'s default list key through that pass's own per-program feed (its tag, emit/amd_speed/tt_forwarders.rs); emit/amd_speed/xr2_more.rs",
    ),
    ("CMAC_AMD_MESH_ONE_SITE", "new-work part MeshOneSite (`new_work_code`, emit/new_work/mesh_one_site.rs)"),
    ("CMAC_AMD_MESH_ONE_SITE_VGPRS", "new-work part MeshOneSite (`new_work_code`, emit/new_work/mesh_one_site.rs)"),
    ("CMAC_AMD_ZERO_SIGN", "new-work part ZeroSign (`new_work_code`, emit/bitcode/opt/zero_sign.rs)"),
    ("CMAC_AMD_XR1_ZERO_SIGN", "new-work part ZeroSign (`new_work_code`; widens `CMAC_AMD_ZERO_SIGN`'s list), emit/bitcode/opt/zero_sign.rs"),
    ("CMAC_AMD_XR1_ZERO_FORM", "new-work part ZeroSign (`new_work_code`, its own tag in `feed`), emit/bitcode/opt/zero_sign.rs"),
    ("CMAC_AMD_PROMOTE_CBVS", "per program in its rules digest (`emit::lower::promote::amd_feed`, emit/lower/promote.rs)"),
    ("CMAC_AMD_SPLIT_JOINS", "in `SWITCHES` (every key takes its value), emit/lower.rs"),
    (
        "CMAC_AMD_SCALAR_WRAP",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`), emit/amd_speed/overhaul.rs",
    ),
    (
        "CMAC_AMD_SHARED_BOUNDS",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`; the default rows `overhaul::TRANSFORMS`), emit/amd_speed/overhaul.rs",
    ),
    (
        "CMAC_AMD_XR1_LIST_FOLD",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`; the default rows `overhaul::TRANSFORMS`), emit/amd_speed/overhaul.rs",
    ),
    (
        "CMAC_AMD_XR2_SCALAR",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`; the programs it arms past the default list, `overhaul::xr2_scalar`), emit/amd_speed/overhaul.rs",
    ),
    (
        "CMAC_AMD_XR2_LIST_FOLD",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`; only beside the list fold, `overhaul::runnable`), emit/amd_speed/overhaul.rs",
    ),
    ("CMAC_AMD_XR2_ZERO_SIGN", "new-work part ZeroSign (`new_work_code`; widens `CMAC_AMD_ZERO_SIGN`'s list past the top 40), emit/bitcode/opt/zero_sign.rs"),
    (
        "CMAC_AMD_LOOP_CAPS",
        "per armed program in the overhaul's key, its transforms named (`overhaul::key_of`; the default rows `overhaul::TRANSFORMS`), emit/amd_speed/overhaul.rs",
    ),
];

/// 59b1's case (held here, not in `tt_half_fma.rs`: 59b1's native half fma is on by default on
/// AMD and its key takes that file's code, so an edit there would move 59b1's key on every AMD
/// card): the switch asked with the native half form taking 59b1.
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

/// Translator round 1's lane "fma" case (`CMAC_AMD_XR1_FMA_FUSE`): the switch takes any program;
/// the test names two.
#[cfg(test)]
fn fma_fuse_key_case() -> key_test::Case {
    use super::bitcode::opt::tt_fma_fuse as ff;
    key_test::Case {
        switch: ff::SWITCH,
        programs: &ff::KEY_TEST_PROGRAMS,
        feed: ff::feed,
        with: |amd, asked, f| test_host(amd, || ff::test_asked(asked, || f())),
        source: include_str!("tt_fma_fuse.rs"),
    }
}

/// Translator phase 3 follow-up case (`CMAC_AMD_XR3_FORWARDERS`): the switch takes any program; the
/// test names two.
#[cfg(test)]
fn forwarders_key_case() -> key_test::Case {
    use super::bitcode::opt::tt_forwarders as fw;
    key_test::Case {
        switch: fw::SWITCH,
        programs: &fw::KEY_TEST_PROGRAMS,
        feed: fw::feed,
        with: |amd, asked, f| test_host(amd, || fw::test_asked(asked, || f())),
        source: include_str!("tt_forwarders.rs"),
    }
}
/// Translator phase 3's reopt case (`CMAC_AMD_XR3_COMBINE`): the switch takes any program; the
/// test names two.
#[cfg(test)]
fn xr3_combine_key_case() -> key_test::Case {
    use super::bitcode::opt::tt_xr3_combine as xc;
    key_test::Case {
        switch: xc::SWITCH,
        programs: &xc::KEY_TEST_PROGRAMS,
        feed: xc::feed,
        with: |amd, asked, f| test_host(amd, || xc::test_asked(asked, || f())),
        source: include_str!("tt_xr3_combine.rs"),
    }
}

/// Waste hunt #11's case (`CMAC_AMD_XR3_60AA`, 2026-12-29): the switch takes any program; the
/// test names two.
#[cfg(test)]
fn xr3_60aa_key_case() -> key_test::Case {
    use super::bitcode::opt::tt_xr3_60aa as x6;
    key_test::Case {
        switch: x6::SWITCH,
        programs: &x6::KEY_TEST_PROGRAMS,
        feed: x6::feed,
        with: |amd, asked, f| test_host(amd, || x6::test_asked(asked, || f())),
        source: include_str!("tt_xr3_60aa.rs"),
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
        // The real tables: the every-card one the same on both. (2026-12-29, waste hunt defaults on
        // for amd: the round 2 items' two RDNA 3 defaults; the rest of round 2 stays off.)
        assert_eq!(AMD_DEFAULT_ON_RDNA3, ["CMAC_AMD_XR2_FWD_MORE", "CMAC_AMD_XR2_LIST_FOLD"]);
        for name in AMD_DEFAULT_ON_RDNA3 {
            assert!(default_asked(name, true) && !default_asked(name, false), "{name}: RDNA 3 alone");
            assert!(!asked_value_for(name, Some("0"), true), "{name}: an off word wins");
        }
        for name in ["CMAC_AMD_XR2_HELPER_MORE", "CMAC_AMD_XR2_ZERO_SIGN", "CMAC_AMD_XR2_GUARD", "CMAC_AMD_XR2_WORDS"] {
            assert!(!default_asked(name, true), "{name}: left off");
        }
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

    /// 2026-12-28 (phase 3 bundle): the valued defaults are an AMD RDNA 3 card's alone, each name
    /// once, every one registered with the rule that keys it, and the values the bundle flew with.
    #[test]
    fn the_phase3_values_are_an_amd_rdna3_cards_alone() {
        let names: Vec<&str> = AMD_DEFAULT_VALUES_RDNA3.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "CMAC_AMD_HELPER_OWN",
                "CMAC_AMD_XR1_F16_VALUE",
                "CMAC_AMD_XR1_ZERO_SIGN",
                "CMAC_AMD_XR1_ZERO_FORM",
                "CMAC_AMD_XR1_GUARD_WIDE",
                "CMAC_AMD_XR1_MED3_TRIM",
                "CMAC_AMD_XR3_FORWARDERS",
                "CMAC_AMD_XR3_COMBINE",
                "CMAC_AMD_XR3_60AA",
                "CMAC_AMD_XR2_SCALAR",
            ]
        );
        for &(name, value) in AMD_DEFAULT_VALUES_RDNA3 {
            assert!(
                KEYED_SWITCHES.contains(&name) || KEYED_ELSEWHERE.iter().any(|e| e.0 == name),
                "{name}: a keyed translator switch"
            );
            assert!(value_on(Some(value)), "{name}: an on value");
            assert_eq!(default_value_for(name, true, true), Some(value));
            for (amd, rdna3) in [(false, false), (false, true), (true, false)] {
                assert_eq!(default_value_for(name, amd, rdna3), None, "{name}: amd {amd}, rdna3 {rdna3}");
            }
            assert!(!AMD_DEFAULT_ON.contains(&name) && !AMD_DEFAULT_ON_RDNA3.contains(&name), "{name}: one table");
        }
        // (2026-12-29, waste hunt defaults on for amd: XR2_SCALAR's default is its on word's gated list.)
        let xr2 = overhaul::parse_xr2_scalar(default_value_for(overhaul::XR2_SCALAR, true, true));
        assert_eq!(xr2, overhaul::parse_xr2_scalar(Some("1")));
        assert!(matches!(xr2, overhaul::Xr2Scalar::Programs(_)));
        assert_eq!(default_value_for("CMAC_AMD_XR3B_WAVE", true, true), None, "left out of the bundle");
        assert_eq!(default_value_for("CMAC_AMD_XR1_F16_RTZ", true, true), None, "left out of the bundle");
        for rdna3 in [false, true] {
            test_rdna3(rdna3, || {
                for amd in [false, true] {
                    test_host(amd, || assert_eq!(default_value("CMAC_AMD_XR1_F16_VALUE").is_some(), amd && rdna3));
                }
            });
        }
    }

    /// risk-1 through the real switch path (review finding 3): an area-2 default in the RDNA 3
    /// table is on, unset, through [`Switch`] and [`switch`] on an AMD RDNA 3 host alone; never on
    /// another generation or another maker.
    #[test]
    fn an_area2_default_goes_on_through_the_switch_on_rdna3_alone() {
        const X: &str = "CMAC_AMD_AREA2_SWITCH_PATH_TEST_NEVER_SET";
        static S: Switch = Switch::new(X);
        assert!(std::env::var_os(X).is_none());
        for amd in [false, true] {
            for rdna3 in [false, true] {
                let at = format!("amd {amd}, rdna3 {rdna3}");
                test_host(amd, || {
                    test_rdna3(rdna3, || {
                        test_rdna3_table(&[X], || {
                            assert_eq!(S.asked(), rdna3, "{at}: asked");
                            assert_eq!(S.on(), amd && rdna3, "{at}: Switch");
                            assert_eq!(Switch::new(X).on(), amd && rdna3, "{at}: a new Switch");
                            assert_eq!(switch(X), amd && rdna3, "{at}: switch");
                        });
                        // The real table (X not in it): off everywhere.
                        assert!(!S.on() && !switch(X), "{at}: not in the real table");
                    })
                });
            }
        }
    }

    /// 59b1's case of the shared key test (held here, not in `tt_half_fma.rs`).
    #[test]
    fn the_key_moves_only_for_59b1_with_the_switch_on_an_amd_host() {
        key_test::check(&half_fma_key_case());
    }

    /// The `"CMAC_AMD_*"` string literals of `source`'s code, any visibility, outside its test
    /// modules (a `#[cfg(test)]` `mod` up to its closing brace) and whole-line comments.
    fn amd_literals(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut cfg_test = false;
        let mut skip_to: Option<String> = None;
        for line in source.lines() {
            if let Some(end) = &skip_to {
                if line.trim_end() == end {
                    skip_to = None;
                }
                continue;
            }
            let t = line.trim();
            if cfg_test && t.starts_with("mod ") && t.ends_with('{') {
                let indent = &line[..line.len() - line.trim_start().len()];
                skip_to = Some(format!("{indent}}}"));
                cfg_test = false;
                continue;
            }
            cfg_test = t == "#[cfg(test)]";
            if t.starts_with("//") {
                continue;
            }
            let mut rest = line;
            while let Some(at) = rest.find("\"CMAC_AMD_") {
                let tail = &rest[at + 1..];
                let len = tail.find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).unwrap_or(tail.len());
                if tail[len..].starts_with('"') && len > PREFIX.len() {
                    found.push(tail[..len].to_owned());
                }
                rest = &tail[len..];
            }
        }
        found
    }

    #[test]
    fn the_literal_scan_finds_any_visibility_and_skips_tests_and_comments() {
        let src = "pub const A: &str = \"CMAC_AMD_A\";\nconst B: &str = \"CMAC_AMD_B\";\nfn f() { Switch::new(\"CMAC_AMD_C\"); }\n\
                   // \"CMAC_AMD_COMMENT\"\nconst P: &str = \"CMAC_AMD_\";\n#[cfg(test)]\nmod tests {\n    const T: &str = \"CMAC_AMD_T\";\n}\n\
                   const D: &str = \"CMAC_AMD_D\";\n";
        assert_eq!(amd_literals(src), ["CMAC_AMD_A", "CMAC_AMD_B", "CMAC_AMD_C", "CMAC_AMD_D"]);
    }

    /// risk-5 (widened by review finding 4): every `CMAC_AMD_*` switch of the translator (every
    /// source list, any visibility, a literal passed straight to a reader too) is in the registry:
    /// keyed by a per-program feed (with a case of the shared key test, run here), changing no
    /// translation, or keyed by another rule ([`KEYED_ELSEWHERE`], named outside this file).
    #[test]
    fn every_translator_switch_is_registered_and_each_keyed_one_has_a_key_case() {
        let lists = [
            crate::sources(),
            crate::scoped_sources(),
            crate::later_sources(),
            crate::sibling_sources(),
            crate::amd_sources(),
            crate::amd_speed_sources(),
            crate::new_work_sources(),
        ];
        let this = include_str!("mod.rs").replace("\r\n", "\n");
        let mut found: Vec<String> = Vec::new();
        let mut outside_this: Vec<String> = Vec::new();
        for source in lists.iter().flat_map(|l| l.iter()) {
            let names = amd_literals(source);
            if source.replace("\r\n", "\n") != this {
                outside_this.extend(names.iter().cloned());
            }
            found.extend(names);
        }
        found.sort();
        found.dedup();
        let elsewhere: Vec<&str> = KEYED_ELSEWHERE.iter().map(|e| e.0).collect();
        let mut registered: Vec<String> =
            KEYED_SWITCHES.iter().chain(UNKEYED_SWITCHES).chain(&elsewhere).map(|s| (*s).to_owned()).collect();
        registered.sort();
        registered.dedup();
        assert_eq!(registered.len(), KEYED_SWITCHES.len() + UNKEYED_SWITCHES.len() + elsewhere.len(), "the three lists share none");
        assert_eq!(found, registered, "each translator switch in KEYED_SWITCHES, UNKEYED_SWITCHES or KEYED_ELSEWHERE");
        for (name, rule) in KEYED_ELSEWHERE {
            assert!(outside_this.iter().any(|n| n == name), "{name}: read outside the registry");
            assert!(!rule.is_empty(), "{name}: the rule that keys it");
        }
        let cases: Vec<key_test::Case> = KEY_CASES.iter().map(|c| c()).collect();
        let mut named: Vec<&str> = cases.iter().map(|c| c.switch).collect();
        named.sort();
        let mut keyed = KEYED_SWITCHES.to_vec();
        keyed.sort();
        assert_eq!(named, keyed, "one key case per keyed switch");
        let lf = |s: &str| s.replace("\r\n", "\n");
        for c in &cases {
            assert!(!c.programs.is_empty(), "{}", c.switch);
            assert!(crate::amd_speed_sources().iter().any(|s| lf(s) == lf(c.source)), "{}: a lane file", c.switch);
            assert!(lf(c.source).contains(&format!("= \"{}\";", c.switch)), "{}: the file that holds it", c.switch);
            // Every case runs here, whatever its own file's tests do.
            key_test::check(c);
        }
    }
}
