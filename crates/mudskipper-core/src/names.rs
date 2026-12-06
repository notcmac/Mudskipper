//! The project's earlier name. Until 2026-12-03 Mudskipper was ReVIctory
//! and its settings were named `VICTORY_*`; they are `MUD_*` now, and the
//! old names are still taken.

/// What every setting's name begins with.
pub const PREFIX: &str = "MUD_";
/// What it began with until 2026-12-03.
pub const OLD_PREFIX: &str = "VICTORY_";

/// `MUD_X` for a setting named `MUD_X` or `VICTORY_X`, in any case (as
/// Windows takes them), in capitals; `None` for any other name.
pub fn setting(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    let rest = upper
        .strip_prefix(PREFIX)
        .or_else(|| upper.strip_prefix(OLD_PREFIX))?;
    (!rest.is_empty()).then(|| format!("{PREFIX}{rest}"))
}

/// Whether `name` is a setting's old name (`VICTORY_X`, any case).
pub fn is_old(name: &str) -> bool {
    name.len() > OLD_PREFIX.len()
        && name
            .get(..OLD_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(OLD_PREFIX))
}

/// Copies every `VICTORY_X` of the environment to `MUD_X` where that is not
/// set, so that settings given under their old names keep working (a
/// `MUD_X` given as well wins). Child processes inherit both.
///
/// Call it first thing in `main`, before any thread is started.
pub fn adopt_old_settings() {
    let old: Vec<_> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.to_str()?;
            is_old(k)
                .then(|| setting(k))
                .flatten()
                .map(|name| (name, v))
        })
        .collect();
    for (name, value) in old {
        if std::env::var_os(&name).is_none() {
            // SAFETY: called at the start of `main`, before the program has
            // started any thread, so nothing reads the environment meanwhile.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_new_names_give_the_new_one() {
        assert_eq!(setting("MUD_RELAY").as_deref(), Some("MUD_RELAY"));
        assert_eq!(setting("VICTORY_RELAY").as_deref(), Some("MUD_RELAY"));
        assert_eq!(setting("victory_relay").as_deref(), Some("MUD_RELAY"));
        assert_eq!(setting("Mud_Kbm_game").as_deref(), Some("MUD_KBM_GAME"));
        assert_eq!(setting("MUD_"), None);
        assert_eq!(setting("VICTORY_"), None);
        assert_eq!(setting("PATH"), None);
        assert_eq!(setting("MUDDY"), None);
    }

    #[test]
    fn old_names_are_told_apart() {
        assert!(is_old("VICTORY_RELAY"));
        assert!(is_old("victory_relay"));
        assert!(!is_old("VICTORY_"));
        assert!(!is_old("MUD_RELAY"));
        assert!(!is_old("VICTORYRELAY"));
        assert!(!is_old("VICTOR\u{e9}_X"));
    }
}
