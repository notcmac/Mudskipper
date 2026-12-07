//! One settings file for the launcher and both engines (plan UI-2, made
//! 2026-12-07): `%LOCALAPPDATA%\mudskipper\settings.ini`, in larp's INI form
//! (`key = value` lines under `[section]` headers, `;` or `#` comments), kept
//! line by line, so a change replaces its own lines and every comment stays.
//!
//! Each old file lives in it as a namespace, and an engine reads and writes
//! its namespace as the text of its old file, so its own parser and writer
//! stay as they are:
//!
//! | Namespace | Old file | Whose |
//! |---|---|---|
//! | `[shared]` | `launcher.txt` | the launcher's choices, which both engines run with |
//! | `[mudskipper]` | `overlay.txt` | Mudskipper's F1 menu |
//! | `[larp]`, `[larp.picture]`, `[larp.untested]` | `settings.ini` | larp's settings, its own sections under `larp.` |
//! | `[larp-menu]` | `menu_style.ini` | larp's menu choices |
//!
//! An old file is taken in once, the newest where there are several, and
//! then renamed `<name>.old`. Key bindings stay in `controls.ini`. The rows
//! that both engines share (UI-3, UI-6) move to `[shared]` with the row
//! table, and the vehicle camera's key is then kept the positive way.
//!
//! Used only with `MUD_SETTINGS_STORE=1` (the launcher and Mudskipper) or
//! `LARP_SETTINGS_STORE=1` (larp, which the launcher passes on): off by
//! default until both engines have run with it (the plan's rule 1).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The store's file name, in the user's Mudskipper folder.
pub const FILE: &str = "settings.ini";
/// The launcher's choices (`launcher.txt`).
pub const SHARED: &str = "shared";
/// Mudskipper's menu (`overlay.txt`).
pub const MUDSKIPPER: &str = "mudskipper";
/// Larp's settings (`settings.ini`).
pub const LARP: &str = "larp";
/// Larp's menu choices (`menu_style.ini`).
pub const LARP_MENU: &str = "larp-menu";

/// Whether the switch `name` is `1` (`MUD_SETTINGS_STORE`,
/// `LARP_SETTINGS_STORE`).
pub fn asked(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// `%LOCALAPPDATA%\mudskipper`, the store's folder for a program that has no
/// other way to find it (larp; Mudskipper uses its own `user_dir`).
pub fn user_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("mudskipper"))
}

/// A line's section name, if it is a `[section]` header.
fn header(line: &str) -> Option<&str> {
    let t = line.trim();
    t.strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

/// Whether the section `name` belongs to the namespace `ns`: `Some(None)`
/// for `[ns]` itself, `Some(Some(sub))` for `[ns.sub]`.
fn in_ns<'a>(name: &'a str, ns: &str) -> Option<Option<&'a str>> {
    if name == ns {
        return Some(None);
    }
    name.strip_prefix(ns)?.strip_prefix('.').map(Some)
}

/// The text of the old file kept as `ns` in the store's text `store`, or
/// `None` if the store has no such namespace.
pub fn ns_text(store: &str, ns: &str) -> Option<String> {
    let mut found = false;
    let mut inside = false;
    let mut lines: Vec<String> = Vec::new();
    for line in store.lines() {
        if let Some(name) = header(line) {
            inside = match in_ns(name, ns) {
                Some(sub) => {
                    found = true;
                    if let Some(sub) = sub {
                        lines.push(format!("[{sub}]"));
                    }
                    true
                }
                None => false,
            };
        } else if inside {
            lines.push(line.to_owned());
        }
    }
    found.then(|| finish(&lines))
}

/// Lines as a file's text: no blank lines at the end, one line end after
/// the last.
fn finish(lines: &[String]) -> String {
    let end = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
    let mut text = lines[..end].join("\n");
    if end > 0 {
        text.push('\n');
    }
    text
}

/// The store's text `store` with the namespace `ns` holding `file`, an old
/// file's text: in the place of the namespace's first section, or at the end
/// if the store has none; every other line as it was.
pub fn with_ns_text(store: &str, ns: &str, file: &str) -> String {
    let mut block = vec![format!("[{ns}]")];
    for line in file.lines() {
        match header(line) {
            Some(sub) => block.push(format!("[{ns}.{sub}]")),
            None => block.push(line.to_owned()),
        }
    }
    while block.last().is_some_and(|l| l.trim().is_empty()) && block.len() > 1 {
        block.pop();
    }
    block.push(String::new());
    let mut out: Vec<String> = Vec::new();
    let mut placed = false;
    let mut inside = false;
    for line in store.lines() {
        if let Some(name) = header(line) {
            inside = in_ns(name, ns).is_some();
            if inside && !placed {
                out.append(&mut block);
                placed = true;
            }
        }
        if !inside {
            out.push(line.to_owned());
        }
    }
    if !placed {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.append(&mut block);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// One writer at a time in this process: each write reads the whole file
/// and puts a new one in its place.
static WRITING: Mutex<()> = Mutex::new(());

/// The settings file in a folder.
#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    /// The store in `dir` (`dir\settings.ini`).
    pub fn at(dir: &Path) -> Store {
        Store { path: dir.join(FILE) }
    }

    /// The store in `%LOCALAPPDATA%\mudskipper` ([`user_dir`]).
    pub fn in_user_dir() -> Option<Store> {
        user_dir().map(|dir| Store::at(&dir))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap_or_default()
    }

    /// The old file's text kept as `ns`, if the store has it.
    pub fn read(&self, ns: &str) -> Option<String> {
        ns_text(&self.text(), ns)
    }

    /// Keeps `file`, an old file's text, as `ns`: through a new file put in
    /// the old one's place, as larp writes its settings.
    pub fn write(&self, ns: &str, file: &str) -> std::io::Result<()> {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let old = self.text();
        let new = with_ns_text(&old, ns, file);
        if new == old && self.path.is_file() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let fresh = self.path.with_extension("ini.new");
        std::fs::write(&fresh, new)?;
        // Another program reading it at that moment can refuse the swap
        // once; a second try after a moment is enough.
        std::fs::rename(&fresh, &self.path).or_else(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::rename(&fresh, &self.path)
        })
    }

    /// The text of `ns`. If the store has none yet, the newest of the old
    /// files `old` that exist is taken in, and each of them is renamed
    /// `<name>.old`; with none, empty.
    pub fn read_or_take(&self, ns: &str, old: &[PathBuf]) -> String {
        if let Some(text) = self.read(ns) {
            return text;
        }
        let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let Some(newest) = old.iter().filter(|p| p.is_file()).max_by_key(|p| modified(p)) else {
            return String::new();
        };
        let Ok(text) = std::fs::read_to_string(newest) else {
            return String::new();
        };
        if self.write(ns, &text).is_ok() {
            for p in old.iter().filter(|p| p.is_file()) {
                let _ = std::fs::rename(p, old_name(p));
            }
        }
        text
    }
}

/// `<name>.old` beside `path`.
pub fn old_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

/// Where a row's value came from, in the plan's order of precedence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A command-line flag.
    Flag,
    /// An environment variable, by name: the menu dims the row ("Fixed by").
    Env(String),
    /// The launcher's Extra box.
    Extra,
    /// The settings store.
    Store,
    /// The code's default.
    Default,
}

impl Source {
    /// The variable that fixes the row, which the menu names on it.
    pub fn fixed_by(&self) -> Option<&str> {
        match self {
            Source::Env(name) => Some(name),
            _ => None,
        }
    }
}

/// A row's value by the plan's precedence: a command-line flag, an
/// environment variable (`(name, value)`), the launcher's Extra box, the
/// store, the code's default.
pub fn resolve(
    flag: Option<String>,
    env: Option<(&str, String)>,
    extra: Option<String>,
    stored: Option<String>,
    default: &str,
) -> (String, Source) {
    if let Some(v) = flag {
        return (v, Source::Flag);
    }
    if let Some((name, v)) = env {
        return (v, Source::Env(name.to_owned()));
    }
    if let Some(v) = extra {
        return (v, Source::Extra);
    }
    if let Some(v) = stored {
        return (v, Source::Store);
    }
    (default.to_owned(), Source::Default)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARP_FILE: &str = "; larp's own comment\n\n[picture]\n; a row\nupscaler_mode = quality\n\n[untested]\nwater_quality = default\n";

    #[test]
    fn an_old_file_comes_back_as_it_went_in() {
        let store = with_ns_text("", LARP, LARP_FILE);
        assert!(store.contains("[larp.picture]\n; a row\nupscaler_mode = quality"));
        assert_eq!(ns_text(&store, LARP).as_deref(), Some(LARP_FILE));
        assert_eq!(ns_text(&store, MUDSKIPPER), None);
    }

    #[test]
    fn a_write_keeps_the_other_namespaces_and_their_comments() {
        let mut store = String::from("; the store's own comment\n\n[shared]\nengine = auto\n\n[mudskipper]\nlanguage=de\n");
        store = with_ns_text(&store, LARP, LARP_FILE);
        store = with_ns_text(&store, LARP_MENU, "console = series-s\n");
        let changed = LARP_FILE.replace("quality", "balanced");
        let after = with_ns_text(&store, LARP, &changed);
        assert!(after.starts_with("; the store's own comment\n\n[shared]\nengine = auto\n\n[mudskipper]\nlanguage=de\n"));
        assert_eq!(ns_text(&after, LARP).as_deref(), Some(changed.as_str()));
        assert_eq!(ns_text(&after, LARP_MENU).as_deref(), Some("console = series-s\n"));
        assert_eq!(ns_text(&after, MUDSKIPPER).as_deref(), Some("language=de\n"));
        // In place: larp's namespace stays before larp's menu.
        assert!(after.find("[larp]").unwrap() < after.find("[larp-menu]").unwrap());
        // The same text again changes nothing.
        assert_eq!(with_ns_text(&after, LARP, &changed), after);
    }

    #[test]
    fn an_empty_old_file_is_still_a_namespace() {
        let store = with_ns_text("", SHARED, "");
        assert_eq!(ns_text(&store, SHARED).as_deref(), Some(""));
    }

    #[test]
    fn the_newest_old_file_is_taken_in_and_all_renamed() {
        let dir = std::env::temp_dir().join(format!("mudskipper-store-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let older = dir.join("a.ini");
        let newer = dir.join("b.ini");
        std::fs::write(&older, "x = old\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&newer, "x = new\n").unwrap();
        let store = Store::at(&dir);
        assert_eq!(store.read_or_take(LARP, &[older.clone(), newer.clone()]), "x = new\n");
        assert!(!older.exists() && !newer.exists());
        assert!(old_name(&older).is_file() && old_name(&newer).is_file());
        // Taken in once: the store answers from now on.
        assert_eq!(store.read_or_take(LARP, std::slice::from_ref(&older)), "x = new\n");
        store.write(LARP, "x = changed\n").unwrap();
        assert_eq!(store.read(LARP).as_deref(), Some("x = changed\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn precedence_is_flag_env_extra_store_default() {
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(resolve(s("f"), Some(("SOME_SWITCH", "e".into())), s("x"), s("s"), "d"), ("f".into(), Source::Flag));
        let (v, from) = resolve(None, Some(("SOME_SWITCH", "e".into())), s("x"), s("s"), "d");
        assert_eq!((v.as_str(), from.fixed_by()), ("e", Some("SOME_SWITCH")));
        assert_eq!(resolve(None, None, s("x"), s("s"), "d"), ("x".into(), Source::Extra));
        assert_eq!(resolve(None, None, None, s("s"), "d"), ("s".into(), Source::Store));
        assert_eq!(resolve(None, None, None, None, "d"), ("d".into(), Source::Default));
    }
}
