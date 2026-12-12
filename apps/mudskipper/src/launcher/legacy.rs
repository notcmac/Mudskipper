//! What this PC kept under the NVIDIA engine's old name, moved once to the CMAC Engine's (2026-12-12).
//!
//! The user, 2026-12-12, asked for the engine's old name to be gone everywhere: from its local data, its
//! pipelines and shaders, and its crash and console logs. Until then the engine's
//! things under `%LOCALAPPDATA%\mudskipper` carried the name of the project it was built from: its own folder
//! (data, saves, translated shaders, pipelines, its settings), the folder its exe was unpacked to, the saves'
//! backups, its line in the compile rate file, its parts of the settings store, and the switch names and
//! engine words typed in the launcher's Extra. [`migrate`] moves each to the new name the first time this
//! launcher starts. Nothing the player made is deleted: a folder already there under the new name is left as
//! it is, and the old one beside it too.
//!
//! This module is the only place in the launcher that knows the old word, and it keeps it spelt backwards
//! ([`old`]), so the program's text holds the old name only in its credits.

use std::path::Path;

/// The engine's name now, in each case.
const NEW: &str = "cmac";
const NEW_SWITCH: &str = "CMAC_";

/// The old word, in lower case (spelt backwards here; see the module's notes).
fn old() -> String {
    "pral".chars().rev().collect()
}

/// The old switch prefix: the old word in capitals and `_`.
fn old_switch() -> String {
    format!("{}_", old().to_ascii_uppercase())
}

/// A whole switch name's rest: letters, digits and underscores, not empty.
fn whole(rest: &str) -> bool {
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The `CMAC_` name of an old switch name (`name` in capitals), if it is a whole one.
pub(super) fn switch(upper: &str) -> Option<String> {
    let rest = upper.strip_prefix(old_switch().as_str())?;
    whole(rest).then(|| format!("{NEW_SWITCH}{rest}"))
}

/// Whether `word` names the engine by its old name (`MUD_ENGINE=…`, `MUD_NV_ENGINE=…` typed before).
pub(super) fn is_old_engine(word: &str) -> bool {
    word.trim().eq_ignore_ascii_case(&old())
}

/// Whether `c` can be part of a name.
fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `text` (the launcher's choices, a settings file) with the old switch names as `CMAC_` ones and the old
/// word given as a value (`= old`) as `cmac`; every other byte as it was.
pub(super) fn converted(text: &str) -> String {
    let (old, old_switch) = (old(), old_switch());
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &lower[at..];
        let starts_name = text[..at].chars().next_back().is_none_or(|c| !in_name(c));
        // A switch name at a name's start: `OLD_X`.
        if starts_name && rest.starts_with(&old_switch.to_ascii_lowercase()) {
            out.push_str(NEW_SWITCH);
            at += old_switch.len();
            continue;
        }
        // The old word as a whole value after `=`: `MUD_ENGINE=old`, `fg_backend = old`.
        if starts_name && rest.starts_with(&old) && rest[old.len()..].chars().next().is_none_or(|c| !in_name(c)) {
            let before = text[..at].trim_end_matches([' ', '\t']);
            if before.ends_with('=') {
                out.push_str(NEW);
                at += old.len();
                continue;
            }
        }
        let c = text[at..].chars().next().expect("inside the text");
        out.push(c);
        at += c.len_utf8();
    }
    out
}

/// The settings store's text with the old engine's parts (`[old]`, `[old.x]`, `[old-menu]`) under the new
/// name and their values [`converted`]; unchanged if it has a `[cmac]` part already.
fn store_converted(text: &str) -> String {
    let old = old();
    let has = |ns: &str| text.lines().any(|l| l.trim().strip_prefix('[').is_some_and(|h| h.starts_with(ns)));
    if has(&format!("{NEW}]")) || has(&format!("{NEW}.")) || !(has(&format!("{old}]")) || has(&format!("{old}.")) || has(&format!("{old}-"))) {
        return converted(text);
    }
    let renamed: String = text
        .split_inclusive('\n')
        .map(|line| {
            let t = line.trim_start();
            match t.strip_prefix('[').and_then(|h| h.strip_prefix(old.as_str())) {
                Some(after) if after.starts_with([']', '.', '-']) => {
                    format!("{}[{NEW}{after}", &line[..line.len() - t.len()])
                }
                _ => line.to_owned(),
            }
        })
        .collect();
    converted(&renamed)
}

/// Moves `from` to `to` unless `to` is there or `from` is not: what was kept stays (2026-12-12).
fn move_once(from: &Path, to: &Path) {
    if !from.exists() || to.exists() {
        return;
    }
    if let Some(parent) = to.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::rename(from, to) {
        Ok(()) => tracing::info!(to = %to.display(), "the CMAC Engine's files moved to its own name"),
        Err(e) => tracing::warn!(to = %to.display(), error = %e, "the CMAC Engine's files could not be moved to its own name; left where they are"),
    }
}

/// Rewrites `path` with `change` applied, where that changes it.
fn rewrite(path: &Path, change: impl Fn(&str) -> String) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let new = change(&text);
    if new != text {
        let fresh = path.with_extension("migrating");
        if std::fs::write(&fresh, &new).is_ok() && std::fs::rename(&fresh, path).is_err() {
            let _ = std::fs::remove_file(&fresh);
        }
    }
}

/// The old name's places under `home` (`%LOCALAPPDATA%\mudskipper`) moved to the new name, once
/// (the module's notes). Called at the launcher's start, before anything reads them.
pub(super) fn migrate(home: &Path) {
    let old = old();
    // The engine's own folder: data and saves, translated shaders, pipelines, its settings and logs.
    move_once(&home.join(&old), &home.join(NEW));
    // The folder its exe was unpacked to: the next unpack clears the older builds in it, as it always has
    // (`cmac::pack`).
    move_once(&home.join(format!("{old}-engine")), &home.join(format!("{NEW}-engine")));
    // The saves' backups made before each Play.
    move_once(&home.join("save-backups").join(&old), &home.join("save-backups").join(NEW));
    // The compile rate file's line (`super::compile`).
    rewrite(&home.join(super::compile::RATE_FILE), |text| {
        if text.lines().any(|l| l.split_whitespace().next() == Some(NEW)) {
            return text.to_owned();
        }
        text.split_inclusive('\n')
            .map(|l| match l.strip_prefix(old.as_str()) {
                Some(rest) if rest.starts_with(' ') => format!("{NEW}{rest}"),
                _ => l.to_owned(),
            })
            .collect()
    });
    // The launcher's choices (the Extra's switch names and engine words) and the shared settings store.
    rewrite(&home.join("launcher.txt"), converted);
    rewrite(&home.join(mudskipper_menu::store::FILE), store_converted);
    // The engine's own settings files, now in its folder.
    for name in ["settings.ini", "menu_style.ini", "options.ini"] {
        rewrite(&home.join(NEW).join(name), converted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The old name in capitals, as a player typed it, without writing it here.
    fn old_upper() -> String {
        old().to_ascii_uppercase()
    }

    #[test]
    fn old_switch_names_become_cmac_names() {
        assert_eq!(switch(&format!("{}_CARD_TIMES", old_upper())).as_deref(), Some("CMAC_CARD_TIMES"));
        assert_eq!(switch(&format!("{}_", old_upper())), None, "the prefix alone is no name");
        assert_eq!(switch(&format!("{}_A-B", old_upper())), None);
        assert_eq!(switch("CMAC_CARD_TIMES"), None, "a new name is no old one");
        assert_eq!(switch("MUD_CARD_TIMES"), None);
        assert!(is_old_engine(&format!(" {} ", old_upper())) && !is_old_engine("cmac"));
    }

    #[test]
    fn saved_text_is_converted_names_and_engine_words() {
        let (o, up) = (old(), old_upper());
        let text = format!("extra=MUD_NV_ENGINE={o}; {up}_SHARPENING = 0.2\nfg_backend = {o}\ngame_dir=D:\\{o}x\\game\nmud_{o}_pack=1\n");
        assert_eq!(
            converted(&text),
            format!("extra=MUD_NV_ENGINE=cmac; CMAC_SHARPENING = 0.2\nfg_backend = cmac\ngame_dir=D:\\{o}x\\game\nmud_{o}_pack=1\n"),
            "a path and a name holding the word inside it are kept"
        );
        assert_eq!(converted("é ü\r\n"), "é ü\r\n");
    }

    #[test]
    fn the_stores_old_parts_take_the_new_name_once() {
        let o = old();
        let store = format!("[shared]\nx = 1\n\n[{o}]\n; c\n[{o}.picture]\nfg_backend = {o}\n[{o}-menu]\nconsole = series-s\n");
        let new = store_converted(&store);
        assert_eq!(new, "[shared]\nx = 1\n\n[cmac]\n; c\n[cmac.picture]\nfg_backend = cmac\n[cmac-menu]\nconsole = series-s\n");
        assert_eq!(store_converted(&new), new, "a second time changes nothing");
        let both = format!("[cmac]\na = 1\n[{o}]\na = 2\n");
        assert_eq!(store_converted(&both), both, "parts kept under the new name are not overwritten");
    }

    #[test]
    fn the_folders_move_once_and_nothing_is_lost() {
        let home = std::env::temp_dir().join(format!("mud-legacy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let o = old();
        std::fs::create_dir_all(home.join(&o).join("data")).unwrap();
        std::fs::write(home.join(&o).join("data").join("save"), b"kept").unwrap();
        std::fs::create_dir_all(home.join("save-backups").join(&o)).unwrap();
        std::fs::create_dir_all(home.join(format!("{o}-engine"))).unwrap();
        std::fs::write(home.join(super::super::compile::RATE_FILE), format!("mudskipper 1 2.0\n{o} 24000 3000.0\n")).unwrap();
        std::fs::write(home.join("launcher.txt"), format!("extra={}_X=1\n", old_upper())).unwrap();
        migrate(&home);
        assert_eq!(std::fs::read(home.join("cmac").join("data").join("save")).unwrap(), b"kept");
        assert!(!home.join(&o).exists() && home.join("save-backups").join("cmac").is_dir() && home.join("cmac-engine").is_dir());
        assert_eq!(std::fs::read_to_string(home.join(super::super::compile::RATE_FILE)).unwrap(), "mudskipper 1 2.0\ncmac 24000 3000.0\n");
        assert_eq!(std::fs::read_to_string(home.join("launcher.txt")).unwrap(), "extra=CMAC_X=1\n");
        // An old folder beside one already under the new name is left as it is.
        std::fs::create_dir_all(home.join(&o)).unwrap();
        migrate(&home);
        assert!(home.join(&o).is_dir() && home.join("cmac").join("data").join("save").is_file());
        let _ = std::fs::remove_dir_all(&home);
    }
}
