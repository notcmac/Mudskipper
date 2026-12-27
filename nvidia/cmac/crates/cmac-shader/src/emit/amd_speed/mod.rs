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

use std::sync::{Mutex, OnceLock};

pub mod translator_pipeline;
pub mod translator_tune;

/// The prefix every switch of the plan takes.
pub const PREFIX: &str = "CMAC_AMD_";

#[cfg(test)]
thread_local! {
    /// A test's host maker (else [`super::set_host_amd`]'s).
    static TEST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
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

/// Whether `name`, set to `value` (`None`: unset), is asked for (pure).
pub fn asked_value(name: &str, value: Option<&str>) -> bool {
    match value {
        None => AMD_DEFAULT_ON.contains(&name),
        set => value_on(set),
    }
}

fn read_asked(name: &str) -> bool {
    debug_assert!(name.starts_with(PREFIX), "{name}: the speed plan's switches are CMAC_AMD_*");
    asked_value(name, std::env::var(name).ok().as_deref())
}

/// A switch of the plan as a `static`: the environment read once, the host asked each call (an
/// atomic load, as the host is said after the first translations may be keyed).
pub struct Switch {
    name: &'static str,
    asked: OnceLock<bool>,
}

impl Switch {
    pub const fn new(name: &'static str) -> Self {
        Self { name, asked: OnceLock::new() }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Set to an on word, whatever the host (read once).
    pub fn asked(&self) -> bool {
        *self.asked.get_or_init(|| read_asked(self.name))
    }

    /// [`Self::asked`] and an AMD host.
    pub fn on(&self) -> bool {
        self.asked() && host_amd()
    }
}

static READ: Mutex<Vec<(&'static str, bool)>> = Mutex::new(Vec::new());

/// Whether the plan's switch `name` (`CMAC_AMD_...`) is on: set to an on word AND an AMD host. The
/// environment is read once per name; a short lock each call, so a per-instruction path keeps a
/// [`Switch`] `static`.
pub fn switch(name: &'static str) -> bool {
    let asked = {
        let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
        match read.iter().find(|(n, _)| *n == name) {
            Some(&(_, asked)) => asked,
            None => {
                let asked = read_asked(name);
                read.push((name, asked));
                asked
            }
        }
    };
    asked && host_amd()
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
}
