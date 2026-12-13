//! The `MUD_*` on/off switches (`MUD_D3D12_DEBUG=1` and its siblings).

use std::ffi::OsStr;

/// Whether a switch's value turns it on: it is set, and is not `0`.
///
/// A switch used to be on whenever its variable existed, so `MUD_D3D12_WARP=0` (typed to switch it off, or left
/// over from comparing two runs) still selected the software adapter. Any other value keeps the old meaning.
fn value_is_on(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| v != "0")
}

/// Whether the environment variable `name` switches something on.
pub(crate) fn on(name: &str) -> bool {
    value_is_on(std::env::var_os(name).as_deref())
}

/// Whether a switch that is on by default is on, for its variable's text:
/// unset (or empty) on; `0` or `off` (spaces around them ignored) off; any
/// other value on. Pure. The memory set made default on 2026-12-13 reads
/// its on/off switches through this.
pub(crate) fn on_unless_off(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim(), "0" | "off"))
}

/// A switch that is on unless its variable is `0`, read once; with
/// `MUD_AB` naming it (`crate::ab`; in release builds too since
/// 2026-12-10), on and off while the title runs.
/// A switch that is off unless its variable is `1` (or on), read once; with
/// `MUD_AB` naming it, on and off while the title runs.
#[cfg(windows)]
#[macro_export]
#[doc(hidden)]
macro_rules! chosen {
    ($name:literal) => {{
        static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
        match BIT.get_or_init(|| match $crate::ab::bit($name) {
            Some(bit) => Err(bit),
            None => Ok($crate::switch::on($name)),
        }) {
            Ok(on) => *on,
            Err(bit) => $crate::ab::on(*bit),
        }
    }};
}

#[cfg(windows)]
#[macro_export]
#[doc(hidden)]
macro_rules! toggled {
    ($name:literal) => {{
        static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
        match BIT.get_or_init(|| match $crate::ab::bit($name) {
            Some(bit) => Err(bit),
            None => Ok(std::env::var_os($name).is_none_or(|v| v != "0")),
        }) {
            Ok(on) => *on,
            Err(bit) => $crate::ab::on(*bit),
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::{on_unless_off, value_is_on};
    use std::ffi::OsStr;

    #[test]
    fn on_by_default_unless_zero_or_off() {
        assert!(on_unless_off(None), "unset: on");
        assert!(on_unless_off(Some("")) && on_unless_off(Some("1")) && on_unless_off(Some(" 2 ")));
        assert!(!on_unless_off(Some("0")) && !on_unless_off(Some(" 0 ")) && !on_unless_off(Some("off")) && !on_unless_off(Some(" off ")));
    }

    #[test]
    fn unset_is_off() {
        assert!(!value_is_on(None));
    }

    #[test]
    fn zero_is_off() {
        assert!(!value_is_on(Some(OsStr::new("0"))));
    }

    #[test]
    fn one_is_on() {
        assert!(value_is_on(Some(OsStr::new("1"))));
    }

    #[test]
    fn other_values_keep_their_old_meaning() {
        // Documented as `=1`; anything else that was on before stays on: only `0` is new.
        for value in ["", "true", "yes", "2", "00", " 0", "0 "] {
            assert!(value_is_on(Some(OsStr::new(value))), "{value:?}");
        }
    }
}
