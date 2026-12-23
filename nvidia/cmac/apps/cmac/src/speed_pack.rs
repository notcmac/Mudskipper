//! The CMAC speed pack (2026-12-12, the user's CMAC Engine plan: "looking for
//! big performance upgrades" with "best stability"): one word turns on, for an
//! A/B, the speed switches that change no picture and are off by default here
//! ([`SPEED_PACK`]; since 2026-12-12 late evening also the faster shader math
//! the AMD engine has run since 2026-12-07, whose rare change is told there).
//! Off by default at first, as every new switch starts (the
//! parity rule); on unless `CMAC_SPEED_PACK=0` since 2026-12-12 evening, the
//! user: "with these swtiches i cba to trial them one at a time, if they will
//! increase fps turn them on".
//!
//! (Until the engine's full rename the same day this file also handed each
//! `CMAC_` name on under the engine's old switch prefix. Every switch is a
//! `CMAC_` name of its own now, and the launcher turns the old names a player
//! saved into these once, `apps/mudskipper/src/launcher/legacy.rs`: the user
//! asked for the engine's old name to be gone from every file.)

/// The speed pack's switch (on unless an off word: `0`, `off`, `false` or `no`;
/// since 2026-12-12 evening).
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
    // (Both below since 2026-12-12 late evening, the user, after a run at
    // 33-40 fps with the card at 98-100 %: "fps is low, lows are really low
    // ... review swtiches and anymore we need to turn on".)
    // Faster shader math, less of the card's time a frame: the twin of the
    // AMD engine's `MUD_LEGACY_MUL=data`, which Mudskipper's launcher has
    // passed on every PC since 2026-12-07 by the user's word (GPU busy 29.66
    // to 28.20 ms on an RX 7900 XTX; -1.46 ms in the CMAC port's own notes),
    // so the two engines no longer differ (the parity rule). A legacy
    // product's zero test is dropped where a factor is computed from what
    // the shader reads; the AMD engine has drawn that way since. Part of the
    // shader cache's key: the first start after it prepares the pipelines
    // again.
    ("CMAC_LEGACY_MUL", "data"),
    // Upstream LarpCity's per-list memo of buffer-copy lookups: the command
    // lists are translated with fewer lookups, the work behind the run's
    // 60-150 ms waits for translated lists ("thin_wait" in its hitch lines).
    // It forgets everything at each new list, stage and frame.
    ("CMAC_COPY_MEMO", "1"),
    // Out again since 2026-12-13 (the user, after a friend's RTX 5080
    // benchmarks: "check there that was the best version of mudskipper from a
    // benchmark persepctive for fps ... port over all new chanegs we did,
    // without effecting graphical fidelity or fps at all"): the second
    // review's two (2026-12-12 late evening, `CMAC_SKIP_GAME_TAA`, the title's
    // own TAA left out under DLSS or FSR, and `CMAC_TEXTURE_AT_CACHE`, a
    // per-thread cache of texture lookups) were the only runtime change
    // between that night's 22:38 build, the friend's best, and v1.4.2. On the
    // same route, settings and page file: 49.9 fps average, 1% low 29.1, 0.1%
    // low 24.2 without them; 47.0 to 48.5, 25.8 to 27.1 and 17.2 to 17.9 with
    // them (three runs). The card was 91-94 % busy either way, where upstream
    // saw no gain from the cache, and the TAA pass's absence changed the
    // picture. Each stays a switch of its own (`=1` turns it on).
];

/// Whether `value` is an on word (`1`, `on`, `true`, `yes`, in any case), as
/// `cmac_core::switch` reads them; read here before the log exists.
// (Only the tests ask it since 2026-12-12 evening: the pack is on unless an off word.)
#[cfg(test)]
fn on_word(value: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// The switches the speed pack sets, given what the environment holds
/// (`given`): none when [`SPEED_PACK_SWITCH`] is turned off (on when unset since
/// 2026-12-12 evening), and none that is given already.
fn pack(given: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
    if given(SPEED_PACK_SWITCH).is_some_and(|v| off_word(&v)) {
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

/// Whether `value` is an off word (`0`, `off`, `false`, `no`, in any case, or
/// nothing), as `cmac_core::switch` reads them (2026-12-12 evening).
fn off_word(value: &str) -> bool {
    ["", "0", "off", "false", "no"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// What the speed pack set, as `NAME=value, …`; `off` where `CMAC_SPEED_PACK` turned it off, `none`
/// where each of its switches was given on its own (2026-12-22, for the black box's memory paths).
pub(crate) fn summary() -> String {
    match PACKED.get() {
        Some(packed) if !packed.is_empty() => packed.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(", "),
        _ if std::env::var(SPEED_PACK_SWITCH).is_ok_and(|v| off_word(&v)) => "off".to_owned(),
        _ => "none".to_owned(),
    }
}

/// Says in the log what the speed pack set (once the log exists).
pub(crate) fn report() {
    match PACKED.get() {
        Some(packed) if !packed.is_empty() => {
            let names = packed.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(", ");
            tracing::info!("CMAC speed pack (on unless {SPEED_PACK_SWITCH}=0): set {names}");
        }
        _ if std::env::var(SPEED_PACK_SWITCH).is_ok_and(|v| off_word(&v)) => {
            tracing::info!("CMAC speed pack off ({SPEED_PACK_SWITCH}=0)");
        }
        _ => tracing::info!("CMAC speed pack: each of its switches was given on its own"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The speed pack (2026-12-12): on unless turned off (since that evening,
    /// the user's word); then each of its switches that is not given on its own.
    #[test]
    fn the_speed_pack_sets_only_what_is_not_given() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
        };
        assert_eq!(pack(env(&[])), SPEED_PACK.to_vec(), "on unless turned off");
        assert!(pack(env(&[("CMAC_SPEED_PACK", " Off ")])).is_empty(), "off words in any case");
        assert!(pack(env(&[("CMAC_SPEED_PACK", "0")])).is_empty(), "an off word is off");
        assert_eq!(pack(env(&[("CMAC_SPEED_PACK", "1")])), SPEED_PACK.to_vec(), "on: the whole pack");
        assert_eq!(pack(env(&[("CMAC_SPEED_PACK", " On ")])).len(), SPEED_PACK.len(), "on words in any case");
        let kept = pack(env(&[("CMAC_SPEED_PACK", "yes"), ("CMAC_PLACE_MOVE", "0")]));
        assert!(!kept.iter().any(|(n, _)| *n == "CMAC_PLACE_MOVE"), "a switch given on its own keeps its value");
        assert_eq!(kept.len(), SPEED_PACK.len() - 1);
    }

    /// Every switch of the pack is a whole switch name, set to an on word
    /// (or, for the faster shader math, its one faster form, `data`; since
    /// 2026-12-12 late evening).
    #[test]
    fn the_speed_pack_names_only_engine_switches() {
        for (name, value) in SPEED_PACK {
            let rest = name.strip_prefix("CMAC_").unwrap_or_default();
            assert!(!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'), "{name}");
            assert!(on_word(value) || (*name, *value) == ("CMAC_LEGACY_MUL", "data"), "{name}={value}");
        }
        // The two the user's late-evening review added (2026-12-12).
        assert!(SPEED_PACK.contains(&("CMAC_LEGACY_MUL", "data")) && SPEED_PACK.contains(&("CMAC_COPY_MEMO", "1")));
        // The second review's two (the same night) are out again since
        // 2026-12-13: the 22:38 build without them benchmarked best.
        assert!(!SPEED_PACK.iter().any(|(n, _)| matches!(*n, "CMAC_SKIP_GAME_TAA" | "CMAC_TEXTURE_AT_CACHE")));
    }
}
