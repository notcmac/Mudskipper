//! The CMAC speed pack (2026-12-12, the user's CMAC Engine plan: "looking for
//! big performance upgrades" with "best stability"): one word turns on, for an
//! A/B, the speed switches that change no picture and are off by default here
//! ([`SPEED_PACK`]). Off by default, as every new switch starts (the parity
//! rule).
//!
//! (Until the engine's full rename the same day this file also handed each
//! `CMAC_` name on under the engine's old switch prefix. Every switch is a
//! `CMAC_` name of its own now, and the launcher turns the old names a player
//! saved into these once, `apps/mudskipper/src/launcher/legacy.rs`: the user
//! asked for the engine's old name to be gone from every file.)

/// The speed pack's switch (off unless set).
const SPEED_PACK_SWITCH: &str = "CMAC_SPEED_PACK";

/// What the speed pack turns on, each with why it is in it. A switch of the
/// pack given on its own keeps its own value.
const SPEED_PACK: &[(&str, &str)] = &[
    // The title's render-context clear done natively where the processor has
    // no `clzero` (Intel's): five traps a call less, about 2,100 a frame
    // (`hooks::clear_state`, from the 2026-12-11 decompile study's P4).
    ("CMAC_CLEAR_NATIVE", "1"),
    // Placed textures that are no targets take D3D12's tight alignment where
    // the driver has it: less of the card's memory in padding (on in MiniXS).
    ("CMAC_TIGHT_ALIGNMENT", "1"),
    // A title buffer that fell back to the PC's memory when the card was full
    // is moved back to the card once there is room (on in vodka).
    ("CMAC_PLACE_MOVE", "1"),
    // The title's cache write-backs over what it wrote for the card, which a
    // PC does not need, not run (`heap_events::skips_write_backs`, the
    // decompile study's CPU P5; 2026-12-12).
    ("CMAC_CLWB_SKIP", "1"),
];

/// Whether `value` is an on word (`1`, `on`, `true`, `yes`, in any case), as
/// `cmac_core::switch` reads them; read here before the log exists.
fn on_word(value: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// The switches the speed pack sets, given what the environment holds
/// (`given`): none unless [`SPEED_PACK_SWITCH`] is on, and none that is given
/// already.
fn pack(given: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
    if !given(SPEED_PACK_SWITCH).is_some_and(|v| on_word(&v)) {
        return Vec::new();
    }
    SPEED_PACK.iter().copied().filter(|(name, _)| given(name).is_none()).collect()
}

/// What the speed pack set at the start, for [`report`].
static PACKED: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();

/// Sets the speed pack's switches. Called first thing in `main`, before any
/// thread of ours exists and before any switch is read.
pub(crate) fn apply() {
    let packed = pack(|name| std::env::var(name).ok());
    for (name, value) in &packed {
        // SAFETY: main's first call, with no other thread of ours running yet,
        // which is the standard library's rule for changing the environment.
        unsafe { std::env::set_var(name, value) };
    }
    let _ = PACKED.set(packed);
}

/// Says in the log what the speed pack set (once the log exists).
pub(crate) fn report() {
    match PACKED.get() {
        Some(packed) if !packed.is_empty() => {
            let names = packed.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(", ");
            tracing::info!("CMAC speed pack ({SPEED_PACK_SWITCH}=1): set {names}");
        }
        _ if std::env::var(SPEED_PACK_SWITCH).is_ok_and(|v| on_word(&v)) => {
            tracing::info!("CMAC speed pack ({SPEED_PACK_SWITCH}=1): each of its switches was given on its own");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The speed pack (2026-12-12): nothing unless asked; when asked, each of
    /// its switches that is not given on its own.
    #[test]
    fn the_speed_pack_sets_only_what_is_not_given() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
        };
        assert!(pack(env(&[])).is_empty(), "off unless set");
        assert!(pack(env(&[("CMAC_SPEED_PACK", "0")])).is_empty(), "an off word is off");
        assert_eq!(pack(env(&[("CMAC_SPEED_PACK", "1")])), SPEED_PACK.to_vec(), "on: the whole pack");
        assert_eq!(pack(env(&[("CMAC_SPEED_PACK", " On ")])).len(), SPEED_PACK.len(), "on words in any case");
        let kept = pack(env(&[("CMAC_SPEED_PACK", "yes"), ("CMAC_PLACE_MOVE", "0")]));
        assert!(!kept.iter().any(|(n, _)| *n == "CMAC_PLACE_MOVE"), "a switch given on its own keeps its value");
        assert_eq!(kept.len(), SPEED_PACK.len() - 1);
    }

    /// Every switch of the pack is a whole switch name, set to an on word.
    #[test]
    fn the_speed_pack_names_only_engine_switches() {
        for (name, value) in SPEED_PACK {
            let rest = name.strip_prefix("CMAC_").unwrap_or_default();
            assert!(!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'), "{name}");
            assert!(on_word(value), "{name}={value}");
        }
    }
}
