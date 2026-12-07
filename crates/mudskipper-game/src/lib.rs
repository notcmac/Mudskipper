//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures). What may and may not be stored here
//! is defined in docs/asset-policy.md.

pub mod package;
/// The hooks larp places in the title's code, by build (where each
/// function is and its first bytes), for `mudskipper_loader`'s detours.
/// Brought in from Mudskipper(1) with `mips` and `subrender`
/// (2026-12-06, master plan I-A1/I-B).
pub mod hooks;
pub mod mips;
pub mod subrender;
pub mod sgd5;
// PlayStation button pictures, ported from larp (each file names its source).
pub mod gfx;
pub mod pad;
pub mod prompts;

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
}

/// Builds we support. Empty until the executable is available.
pub const KNOWN_BUILDS: &[KnownBuild] = &[];

/// The watchdog's heartbeat in the Series X 1.0.2.1 build (BLAKE3
/// `b99f876b74d4a77f…`), from larp (`larp-loader/src/hooks.rs`): an offset
/// in the image of a time three of the title's functions store as it
/// advances. The title's watchdog thread ends the process when it has not
/// changed for 30 seconds; only it reads the value. `None` for another build.
pub fn watchdog_heartbeat(blake3_hex: &str) -> Option<usize> {
    const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
    const HEARTBEAT: usize = 0x71b_6338;
    blake3_hex.get(..16).is_some_and(|start| start.eq_ignore_ascii_case(BUILD_1_0_2_1)).then_some(HEARTBEAT)
}

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_watchdog_heartbeat_is_known_for_one_build_only() {
        let known = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
        assert_eq!(super::watchdog_heartbeat(known), Some(0x71b_6338));
        assert_eq!(super::watchdog_heartbeat(&known.to_uppercase()), Some(0x71b_6338));
        assert_eq!(super::watchdog_heartbeat("0000000000000000aa"), None);
        assert_eq!(super::watchdog_heartbeat("b99f"), None);
    }
}
