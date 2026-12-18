//! 2026-12-15: explicit local trials for the gap on the two uncapped drives.
//! Read once, reject an invalid combination, and keep the normal renderer intact.
use std::sync::OnceLock;

const GI: u8 = 1;
const TILES: u8 = 2;
const STREAM: u8 = 4;
const CPU: u8 = 8;
const EARLY: u8 = 16;

fn parse(text: &str) -> u8 {
    let mut flags = 0;
    for word in text.split(',').map(str::trim) {
        let bit = match word {
            "gi" => GI,
            "tiles" => TILES,
            "stream" => STREAM,
            "cpu" => CPU,
            "early" => EARLY,
            _ => return 0,
        };
        if flags & bit != 0 {
            return 0;
        }
        flags |= bit;
    }
    flags
}

#[inline]
fn active() -> u8 {
    static RUN: OnceLock<u8> = OnceLock::new();
    *RUN.get_or_init(|| parse(&std::env::var("CMAC_REV7").unwrap_or_default()))
}

#[inline]
pub(crate) fn gi() -> bool {
    active() & GI != 0
}
#[inline]
pub(crate) fn tiles() -> bool {
    active() & TILES != 0
}
#[inline]
pub(crate) fn stream() -> bool {
    active() & STREAM != 0
}
#[inline]
pub(crate) fn cpu() -> bool {
    active() & CPU != 0
}
#[inline]
pub(crate) fn early() -> bool {
    active() & EARLY != 0
}

/// 2026-12-15: only emit new configuration evidence during a local trial.
pub(crate) fn selected() -> bool {
    active() != 0
}

/// 2026-12-15: separate the requested trial from actual shader and submission hits.
pub(crate) fn started() {
    if active() != 0 {
        tracing::info!(options = %std::env::var("CMAC_REV7").unwrap_or_default(), "rev7 first present");
    }
}

#[test]
fn unset_or_unknown_options_do_not_change_rendering() {
    for s in ["", "off", "stream,", "cpu,gi,earlyy", "tiles,tiles"] {
        assert_eq!(parse(s), 0);
    }
    assert_eq!(
        parse("gi,tiles,stream,cpu,early"),
        GI | TILES | STREAM | CPU | EARLY
    );
    assert_eq!(parse("cpu, stream"), CPU | STREAM);
}
