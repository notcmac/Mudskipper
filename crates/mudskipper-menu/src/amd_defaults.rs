//! 2026-12-28 (to-do item 10). AMD-only defaults the engine and the launcher must agree on, in one
//! place both link (the engine decides, the launcher and the F1 menu show what it decides).
//!
//! **Saved "Tune my PC" winners in play.** On an AMD card with nothing typed for `CMAC_TUNE`
//! (its group's row not off, "Adaptive Engine" not off, `CMAC_AMD_NEW_WORK` not on), play runs
//! the tuning as `CMAC_TUNE=saved`: the winners "Tune my PC" proved are used, nothing is tuned
//! in play. NVIDIA and every other card: unchanged (held off). [`TUNE_SAVED_SWITCH`] `0` turns
//! it off, `1` on, whatever [`TUNE_SAVED_IN_PLAY`] says; flip the default by its one line.

/// The default: off until its flight (off vs on) is judged; then this one line goes to `true`.
pub const TUNE_SAVED_IN_PLAY: bool = false;

/// Its own switch, AMD only: `1`/`on`/`true`/`yes` on, `0`/`off`/`false`/`no` off; any other
/// word, or none, is the default.
pub const TUNE_SAVED_SWITCH: &str = "CMAC_AMD_TUNE_SAVED";

/// Whether saved winners are used in play by default, given [`TUNE_SAVED_SWITCH`]'s value.
pub fn tune_saved_in_play(value: Option<&str>) -> bool {
    let v = value.map(str::trim).unwrap_or_default();
    let is = |words: &[&str]| words.iter().any(|w| v.eq_ignore_ascii_case(w));
    if is(&["1", "on", "true", "yes"]) {
        true
    } else if is(&["0", "off", "false", "no"]) {
        false
    } else {
        TUNE_SAVED_IN_PLAY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_wins_and_else_the_default() {
        assert!(tune_saved_in_play(Some("1")) && tune_saved_in_play(Some(" On ")));
        assert!(!tune_saved_in_play(Some("0")) && !tune_saved_in_play(Some("off")));
        for unset in [None, Some(""), Some("maybe")] {
            assert_eq!(tune_saved_in_play(unset), TUNE_SAVED_IN_PLAY, "{unset:?}");
        }
    }
}
