//! 2026-12-16. Local RTX trial after the 45.1 FPS run. Normal launches
//! retain their existing policy and an invalid request enables nothing.
use std::sync::OnceLock;

const DEMAND: u8 = 1;
const SHADOWS: u8 = 2;
const LEAD: u8 = 4;

/// 2026-12-16. Independent controls allow one changed feature per comparison.
fn parse(text: &str) -> u8 {
    let mut mask = 0;
    for name in text.split(',').map(str::trim) {
        let bit = match name {
            "demand" => DEMAND,
            "shadows" => SHADOWS,
            "lead" => LEAD,
            _ => return 0,
        };
        if mask & bit != 0 { return 0; }
        mask |= bit;
    }
    mask
}

/// The process owns the choice for the entire life of its device.
fn active() -> u8 {
    static RUN: OnceLock<u8> = OnceLock::new();
    *RUN.get_or_init(|| parse(&std::env::var("CMAC_REV9").unwrap_or_default()))
}

/// Use the oldest submitted work first, with bounded handoff.
pub(crate) fn demand() -> bool { active() & DEMAND != 0 }
/// Permit the paired packed-atlas variants after validating their ABI.
pub(crate) fn shadows() -> bool { active() & SHADOWS != 0 }
/// Prefer the middle admission threshold on larger processors.
pub(crate) fn lead() -> bool { active() & LEAD != 0 }

/// 2026-12-16. Confirm the selected shader mask after the first real frame.
pub(crate) fn started() {
    if active() != 0 {
        tracing::info!(
            options = %std::env::var("CMAC_REV9").unwrap_or_default(),
            shader_mask = cmac_shader::emit::shader_opt(),
            "rev9 first present"
        );
    }
}

#[test]
fn profiles_are_separate_and_reject_mistakes() {
    for s in ["", "off", "shadows,shadows", "lead,fast", ",demand", "0", "lead,"] {
        assert_eq!(parse(s), 0);
    }
    assert_eq!(parse("demand,shadows,lead"), 7);
    assert_eq!(parse("lead, demand"), LEAD | DEMAND);
    assert_eq!(parse("shadows"), SHADOWS);
}
