//! CMAC Native (2026-12-28): the second of the two engines Settings offers on an NVIDIA RTX card.
//!
//! It is CMAC itself, the same program with the same saves, settings, menus and prepared shaders, started with [`SWITCH`] on: the parts of the game's
//! drawing CMAC has a native way for are then done by that way, and everything else as ever (`nvidia/cmac/docs/native-path.md`).
//!
//! (On 2026-12-26 and 27 this was another program with files, saves and settings of its own. None of that was ever released.)

use crate::launcher::choices::{Choices, Maker};

/// The engine's name, the same everywhere and in every language.
pub(in crate::launcher) const NAME: &str = "CMAC Native";

/// The standard engine's.
pub(in crate::launcher) const STANDARD: &str = "CMAC";

/// CMAC's switch for it: every native part that has not been switched by itself.
pub(super) const SWITCH: &str = "CMAC_NATIVE";

/// Whether the setting is there: on an NVIDIA RTX card.
pub(in crate::launcher) fn offered(c: &Choices) -> bool {
    c.maker == Maker::NvidiaRtx
}

/// Whether this engine is to play.
pub(in crate::launcher) fn chosen(c: &Choices) -> bool {
    c.native_engine && offered(c)
}

/// The name of the engine that is to play.
pub(in crate::launcher) fn in_use(c: &Choices) -> &'static str {
    if chosen(c) { NAME } else { STANDARD }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::{Cmac, cmac_env};
    use super::*;

    /// One program for both choices: they differ by the switch alone, which no other card gets and which a switch typed in Extra still wins over.
    #[test]
    fn the_native_engine_is_cmac_with_its_switch_on() {
        let home = tempfile::tempdir().unwrap();
        let cmac = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let env = |c: &Choices| cmac_env(c, &cmac, home.path(), Path::new("")).0;
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let standard = Choices { maker, ..Choices::default() };
            let native = Choices { native_engine: true, ..standard.clone() };
            let (without, mut with) = (env(&standard), env(&native));
            assert!(!without.contains_key(SWITCH), "{maker:?}");
            assert_eq!(with.remove(SWITCH).as_deref(), (maker == Maker::NvidiaRtx).then_some("1"), "{maker:?}");
            assert_eq!(with, without, "{maker:?}");
            assert_eq!((in_use(&standard), in_use(&native)), ("CMAC", if maker == Maker::NvidiaRtx { "CMAC Native" } else { "CMAC" }), "{maker:?}");
        }
        let typed = Choices { maker: Maker::NvidiaRtx, native_engine: true, extra: format!("{SWITCH}=0"), ..Choices::default() };
        assert_eq!(env(&typed).get(SWITCH).map(String::as_str), Some("0"));
    }
}
