//! The preset of a Super Resolution feature by its mode and the card
//! (`CMAC_DLSS_PRESET` unset or `auto`): NVIDIA's own choice, K up to Balanced, M for
//! Performance and L for Ultra Performance; and K in every mode on a card that
//! computes M and L without FP8 (RTX 20 and 30), where they cost more than the
//! lower render size gains.
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0, commit e71f45a,
//! `crates/larp-gpu/src/dlss.rs` (`sr_preset`) and
//! `crates/larp-gpu/src/overlay/advisor.rs` (`architecture`, `without_fp8`),
//! GPL-3.0-or-later; 2026-12-22.
//!
//! As in vodka this is what a run gets that asks for no preset, or for `auto`.
//! `CMAC_DLSS_PRESET_AUTO=0`: such a run asks M in every mode, as it did from
//! 2026-12-11 to 2026-12-22 (`nvidia/cmac-port-notes.md`, "DLSS preset"). A
//! preset asked by its letter or number holds in every mode and on every card,
//! as before (the launcher's CMAC profile types K).

use std::sync::OnceLock;

use super::PRESET_M;

/// `NVSDK_NGX_DLSS_Hint_Render_Preset_K` and `_L`.
const PRESET_K: u32 = 11;
const PRESET_L: u32 = 12;

/// Whether `CMAC_DLSS_PRESET`'s value leaves the choice to the mode and the
/// card: `auto`, or unset or blank unless `CMAC_DLSS_PRESET_AUTO=0`.
pub(super) fn asks(value: Option<&str>) -> bool {
    static BY_ITSELF: OnceLock<bool> = OnceLock::new();
    asks_of(value, || crate::perf_flags::env_bool(&BY_ITSELF, "CMAC_DLSS_PRESET_AUTO", "DLSS preset by mode and card"))
}

fn asks_of(value: Option<&str>, by_itself: impl FnOnce() -> bool) -> bool {
    let value = value.unwrap_or("").trim();
    value.eq_ignore_ascii_case("auto") || value.is_empty() && by_itself()
}

/// [`asks`] of the variable, read once.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asks(std::env::var("CMAC_DLSS_PRESET").ok().as_deref()))
}

/// The preset for a perf-quality value: the one asked, else NVIDIA's own choice, K up to Balanced,
/// M for Performance and L for Ultra Performance. RTX 20 and 30 cards keep K: they compute M and L
/// without FP8, which costs more than the lower render size gains.
fn sr_preset(asked: Option<u32>, without_fp8: bool, quality: i32) -> u32 {
    asked.unwrap_or(match quality {
        0 if !without_fp8 => PRESET_M,
        3 if !without_fp8 => PRESET_L,
        _ => PRESET_K,
    })
}

/// The preset a Super Resolution feature of perf-quality `quality` is made
/// with: `at_start`, what NGX's start read (the one asked, or M), unless the
/// choice by mode and card was asked for.
pub(super) fn for_feature(at_start: u32, quality: i32) -> u32 {
    if !on() {
        return at_start;
    }
    let without_fp8 = without_fp8();
    let preset = sr_preset(None, without_fp8, quality);
    static SAID: OnceLock<()> = OnceLock::new();
    SAID.get_or_init(|| {
        tracing::info!(
            perf_quality = quality,
            preset = super::preset_name(preset),
            card_has_fp8 = !without_fp8,
            "DLSS: no preset asked for (CMAC_DLSS_PRESET), the Super Resolution preset goes by the mode and the card: K up to Balanced, \
             M for Performance, L for Ultra Performance; K in every mode on a card without FP8 (said once, at the \
             first feature)"
        );
    });
    preset
}

/// The preset's name for the line NGX's start prints.
pub(super) fn start_name(at_start: u32) -> String {
    if on() { "auto (by mode and card)".to_owned() } else { super::preset_name(at_start) }
}

/// The card's generation by the name its adapter gives.
fn architecture(adapter: &str) -> &'static str {
    let lower = adapter.trim_end_matches('\0').to_ascii_lowercase();
    // Workstation model numbers overlap multiple GeForce generations.
    if lower.contains("rtx") {
        for word in lower.split_ascii_whitespace() {
            match word {
                "blackwell" => return "blackwell",
                "ada" => return "ada",
                "quadro" => return "turing",
                _ => {}
            }
        }
    }
    if let Some((_, suffix)) = lower.split_once("rx") {
        let model = suffix.trim_start().as_bytes();
        if model.iter().take_while(|b| b.is_ascii_digit()).count() == 4 {
            return match model[0] {
                b'6' => "rdna2",
                b'7' => "rdna3",
                b'9' => "rdna4",
                _ => "unknown",
            };
        }
    }
    let name = lower.replace(' ', "");
    for (model, arch) in [
        ("titanrtx", "turing"),
        ("rtxa", "ampere"),
        ("rtx2050", "ampere"),
        ("rtx20", "turing"),
        ("gtx16", "turing"),
        ("rtx30", "ampere"),
        ("rtx40", "ada"),
        ("rtx50", "blackwell"),
        ("intel(r)arc", "arc"),
        ("intelarc", "arc"),
    ] {
        if name.contains(model) {
            return arch;
        }
    }
    "unknown"
}

/// Whether the card is not one known to have FP8, which DLSS presets L and M are made for: an RTX
/// 20 or 30 has none. Asked once, when the first feature is made: the host device is there then.
fn without_fp8() -> bool {
    static WITHOUT: OnceLock<bool> = OnceLock::new();
    *WITHOUT.get_or_init(|| {
        let arch = crate::host::host()
            .and_then(|h| h.nr_adapter())
            .map_or("unknown", |desc| architecture(&String::from_utf16_lossy(&desc.Description)));
        !matches!(arch, "ada" | "blackwell")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dlss::{perf_quality, preset_name};

    /// vodka's `the_default_preset_follows_the_mode_and_the_card`, with this
    /// engine's reading of the variable in front of it.
    #[test]
    fn the_auto_preset_follows_the_mode_and_the_card() {
        let name = |asked: Option<u32>, without_fp8, scale| preset_name(sr_preset(asked, without_fp8, perf_quality(scale)));
        for (scale, newer) in [(1.0, "K"), (2.0 / 3.0, "K"), (0.58, "K"), (0.5, "M"), (1.0 / 3.0, "L")] {
            assert_eq!(name(None, false, scale), newer, "{scale}");
            assert_eq!(name(None, true, scale), "K", "{scale} without FP8");
            // One asked for holds in every mode and on every card.
            for (asked, preset) in [(PRESET_M, "M"), (PRESET_L, "L"), (5, "E")] {
                assert_eq!((name(Some(asked), false, scale), name(Some(asked), true, scale)), (preset.into(), preset.into()));
            }
        }
        // The owner's mode, 1712x960 of 2560x1440, on his card: K.
        assert_eq!(preset_name(sr_preset(None, false, perf_quality(1712.0 / 2560.0))), "K");
    }

    #[test]
    fn no_preset_asked_leaves_the_choice_to_the_mode_and_a_letter_holds() {
        for by_itself in [false, true] {
            for value in ["auto", " AUTO ", "Auto"] {
                assert!(asks_of(Some(value), || by_itself), "{value:?}");
            }
            for value in ["K", "M", "0", "13", "automatic", "default"] {
                assert!(!asks_of(Some(value), || by_itself), "{value:?}");
            }
            // Unset: by the mode and the card, or with the switch at 0 M in every mode.
            for value in [None, Some(""), Some("  ")] {
                assert_eq!(asks_of(value, || by_itself), by_itself, "{value:?}");
            }
        }
    }

    #[test]
    fn adapter_families_by_name() {
        for (name, arch) in [
            ("NVIDIA GeForce RTX 2080 Ti", "turing"),
            ("NVIDIA TITAN RTX", "turing"),
            ("GeForce GTX 1660 SUPER", "turing"),
            ("NVIDIA GeForce RTX 3070 Laptop GPU", "ampere"),
            ("GeForce RTX 4070", "ada"),
            ("geforce rtx5090", "blackwell"),
            ("NVIDIA GeForce RTX 5070 Ti\0\0", "blackwell"),
            ("NVIDIA RTX A4000", "ampere"),
            ("NVIDIA RTX 5000 Ada Generation", "ada"),
            ("NVIDIA RTX PRO 6000 Blackwell Workstation Edition", "blackwell"),
            ("AMD Radeon RX 6800 XT", "rdna2"),
            ("AMD Radeon RX 640", "unknown"),
            ("Radeon RX 640 4GB", "unknown"),
            ("Radeon RX 790", "unknown"),
            ("Radeon RX 90700", "unknown"),
            ("Radeon RX7900XTX", "rdna3"),
            ("AMD Radeon RX 7900 XTX", "rdna3"),
            ("AMD Radeon RX 9070 XT", "rdna4"),
            ("Intel(R) Arc(TM) A770 Graphics", "arc"),
            ("Intel Arc B580", "arc"),
            ("Microsoft Basic Display Adapter", "unknown"),
        ] {
            assert_eq!(architecture(name), arch, "{name}");
        }
    }
}
