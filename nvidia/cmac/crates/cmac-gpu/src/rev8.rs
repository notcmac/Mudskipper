//! 2026-12-15. Gate the local NVIDIA trial at each independent fallback.
//! Unknown, duplicate or omitted choices never enable a new path.
use std::sync::OnceLock;

const TILES: u8 = 1;
const COMPUTE: u8 = 2;
const OVERLAP: u8 = 4;
const PHASES: u8 = 8;

fn parse(input: &str) -> u8 {
    let mut bits = 0;
    for name in input.split(',').map(str::trim) {
        let bit = match name {
            "tiles" => TILES,
            "compute" => COMPUTE,
            "overlap" => OVERLAP,
            "phases" => PHASES,
            _ => return 0,
        };
        if bits & bit != 0 {
            return 0;
        }
        bits |= bit;
    }
    bits
}

#[inline]
fn active() -> u8 {
    static RUN: OnceLock<u8> = OnceLock::new();
    *RUN.get_or_init(|| parse(&std::env::var("CMAC_REV8").unwrap_or_default()))
}

#[inline]
pub fn tiles() -> bool { active() & TILES != 0 }
#[inline]
pub fn compute() -> bool { active() & COMPUTE != 0 }
#[inline]
pub fn overlap() -> bool { active() & OVERLAP != 0 }
#[inline]
pub fn phases() -> bool { active() & PHASES != 0 }

pub(crate) fn started() {
    if active() != 0 {
        tracing::info!(options = %std::env::var("CMAC_REV8").unwrap_or_default(), "rev8 first present");
    }
}

#[test]
fn profiles_fail_closed_and_isolate_rendering_from_scheduling() {
    for s in ["", "off", "phases,", "phase", "compute,tiles,tiles", "1", "overlap,unknown"] {
        assert_eq!(parse(s), 0);
    }
    assert_eq!(parse("tiles,compute,overlap,phases"), TILES | COMPUTE | OVERLAP | PHASES);
    assert_eq!(parse("tiles, compute"), TILES | COMPUTE);
    assert_eq!(parse("overlap,phases"), OVERLAP | PHASES);
}
