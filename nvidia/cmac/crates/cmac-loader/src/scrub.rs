//! What a crash report may say of the player's folders (2026-12-22).
//!
//! `crashes.log` and the crash lines of the play log are what a player posts
//! when something goes wrong, so no line of them may carry the player's name
//! or a folder that has nothing to do with the game. A Windows path is where
//! both come from (`C:\Users\<name>\...`: a panic in a crate built from the
//! user's own `.cargo`, the folder of a memory dump, a path the title said).
//! Every line a crash report writes goes through [`line`]:
//!
//! - the game's folder and the launcher's own ([`folders`]) are told apart,
//!   and what lies in them is said: below `%LOCALAPPDATA%` (the launcher's
//!   own tree, where the player looks for a dump) as `%LOCALAPPDATA%\...`,
//!   anywhere else by the folder's label alone (`<game>\bin\x.dll`). Review,
//!   2026-12-22: such a folder was written as it is, and a game installed in
//!   `D:\Anna Smith\Games` named the player in every report;
//! - a source file of a crate or of Rust's library keeps the part below the
//!   crates' folder (`<crates>\name-1.2.3\src\lib.rs`), which is evidence;
//! - of any other path only the file's name is left (`<folder>\x.dll`), and a
//!   folder's name goes too. An account's folder is no file whatever its name
//!   looks like (`C:\Users\anna.smith`).
//!
//! The Windows account's name on its own is not looked for: no line of a
//! report writes it outside a path, and a name can be any word (`cmac` is
//! one, which starts every line). (The title is given the gamer name
//! `Player`, never the account's.)
//!
//! Nothing here allocates or takes a lock once [`folders`] was called: the
//! exception path runs it with the heap's lock possibly held.

use std::path::Path;
use std::sync::OnceLock;

/// A folder that may be named, and how it is written.
struct Known {
    path: String,
    shown: String,
}

#[derive(Default)]
struct Folders {
    /// The longest first.
    known: Vec<Known>,
    profile: Option<String>,
    /// The account's names (its folder's and `USERNAME`): never a file's.
    names: Vec<String>,
}

static FOLDERS: OnceLock<Folders> = OnceLock::new();

/// The folders a crash report may tell apart, each with the label it is
/// written by where it lies outside `%LOCALAPPDATA%` (`<game>`): the game's,
/// and those the launcher gives the engine. Called once, before title code
/// runs; without it every folder is left out.
pub fn folders(own: &[(&str, &Path)]) {
    let _ = FOLDERS.set(known_folders(
        own,
        std::env::var("LOCALAPPDATA").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
        std::env::var("USERNAME").ok().as_deref(),
    ));
}

fn known_folders(own: &[(&str, &Path)], local: Option<&str>, profile: Option<&str>, user: Option<&str>) -> Folders {
    let usable = |v: Option<&str>| v.map(|v| v.trim().trim_end_matches(SEPARATORS).to_owned()).filter(|v| v.len() > 3);
    let (local, profile) = (usable(local), usable(profile));
    let mut known: Vec<Known> = own
        .iter()
        .filter_map(|(label, p)| Some((*label, std::path::absolute(p).ok()?)))
        .filter_map(|(label, p)| p.to_str().map(|p| (label, p.trim_end_matches(SEPARATORS).to_owned())))
        // (A drive's root is no folder of ours: it would let every path of
        // the drive through.)
        .filter(|(_, p)| p.len() > 3)
        .map(|(label, path)| {
            // Below `%LOCALAPPDATA%` the folders' names are the launcher's.
            // Anywhere else they are the player's choice (`D:\Anna Smith\Games`,
            // `%USERPROFILE%\Desktop\Anna's`): the label alone (review, 2026-12-22;
            // such a folder was written as it is).
            let shown = local
                .as_deref()
                .and_then(|root| root_end(&path, root))
                .map_or_else(|| label.to_owned(), |end| format!("%LOCALAPPDATA%{}", &path[end..]));
            Known { path, shown }
        })
        .collect();
    known.sort_by_key(|k| std::cmp::Reverse(k.path.len()));
    let mut names: Vec<String> = Vec::new();
    let folder = profile.as_deref().and_then(|p| p.rsplit(SEPARATORS).next());
    for name in [folder, user].into_iter().flatten().map(str::trim) {
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    Folders { known, profile, names }
}

/// Whether the component `last` is the name `name`, alone or with words of
/// the sentence after it ([`path_end`] does not end a path at a space). The
/// case of letters does not count.
fn named(last: &str, name: &str) -> bool {
    let mut have = last.chars();
    for w in name.chars() {
        match have.next() {
            Some(h) if h == w || h.to_lowercase().eq(w.to_lowercase()) => {}
            _ => return false,
        }
    }
    have.next().is_none_or(char::is_whitespace)
}

const SEPARATORS: [char; 2] = ['\\', '/'];

fn separator(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// `text` with what it may not say left out, in pieces to `out`.
pub(crate) fn line(text: &str, out: &mut dyn FnMut(&str)) {
    static NONE: Folders = Folders { known: Vec::new(), profile: None, names: Vec::new() };
    scrub(text, FOLDERS.get().unwrap_or(&NONE), out);
}

/// [`line`] over every line of `text`, as one string (allocates: for the
/// reports that are not made inside an exception).
pub(crate) fn text(text: &str) -> String {
    let mut done = String::with_capacity(text.len());
    for part in text.split_inclusive('\n') {
        line(part, &mut |s| done.push_str(s));
    }
    done
}

fn scrub(text: &str, folders: &Folders, out: &mut dyn FnMut(&str)) {
    // The title's own drives: its package `G:` and temporary files `T:` are
    // the engine's names for the game's folder and one of ours, not the PC's.
    let title = text.starts_with("  title said: ");
    let bytes = text.as_bytes();
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        let Some(root) = path_at(bytes, at) else {
            at += 1;
            continue;
        };
        let end = path_end(bytes, root);
        if !(title && matches!(bytes[at], b'G' | b'g' | b'T' | b't') && bytes[at + 1] == b':') {
            out(&text[copied..at]);
            say(&text[at..end], folders, out);
            copied = end;
        }
        at = end;
    }
    out(&text[copied..]);
}

/// Whether a full Windows path begins at `at` (`X:\`, `\\server\`, `\\?\`):
/// where the part after its root begins. All of it is ASCII, so `at` and the
/// answer are ends of characters.
fn path_at(bytes: &[u8], at: usize) -> Option<usize> {
    let before = at.checked_sub(1).map(|i| bytes[i]);
    let inside_word = before.is_some_and(|b| b.is_ascii_alphanumeric() || b >= 0x80 || b == b'_');
    let first = bytes[at];
    if first.is_ascii_alphabetic() {
        return (!inside_word && bytes.get(at + 1) == Some(&b':') && bytes.get(at + 2).copied().is_some_and(separator))
            .then_some(at + 3);
    }
    if first != b'\\' || inside_word || before.is_some_and(|b| separator(b) || b == b':') {
        return None;
    }
    // The system's own name of a file (`\Device\HarddiskVolume3\Users\...`),
    // which some of its calls answer with (review, 2026-12-22).
    const DEVICE: &[u8] = b"\\Device\\";
    if bytes.len() - at > DEVICE.len() && bytes[at..at + DEVICE.len()].eq_ignore_ascii_case(DEVICE) {
        return Some(at + DEVICE.len());
    }
    let start = at + bytes[at..].iter().take_while(|&&b| b == b'\\').count();
    let next = bytes.get(start).copied()?;
    if start - at < 2 || !(next.is_ascii_alphanumeric() || next >= 0x80 || matches!(next, b'?' | b'.')) {
        return None;
    }
    // `\\?\C:\...`: past the prefix and the drive, whose colon ends no path.
    if matches!(next, b'?' | b'.') {
        let inner = start + 1 + bytes[start + 1..].iter().take_while(|&&b| b == b'\\').count();
        let drive = bytes.get(inner).is_some_and(u8::is_ascii_alphabetic) && bytes.get(inner + 1) == Some(&b':');
        return Some(if drive { inner + 2 } else { inner });
    }
    Some(start)
}

/// Where the path whose root ends at `from` ends: at a character no file's
/// name has, or ahead of a second path's drive. A space does not end it
/// (folders have them); what follows the path in the sentence is kept by
/// [`say`] where it can be told apart.
fn path_end(bytes: &[u8], from: usize) -> usize {
    let end = bytes[from..]
        .iter()
        .position(|b| matches!(b, b'"' | b'<' | b'>' | b'|' | b'*' | b'?' | b':' | b'\r' | b'\n' | b'\t'))
        .map_or(bytes.len(), |n| from + n);
    if end > from + 1 && bytes.get(end) == Some(&b':') && path_at(bytes, end - 1).is_some() { end - 1 } else { end }
}

/// Where `root` ends in `path` if `path` is that folder or lies in it: the
/// case of letters does not count, nor which separator is used or how many
/// (a path quoted by `{:?}` has each twice).
fn root_end(path: &str, root: &str) -> Option<usize> {
    let mut have = path.char_indices().peekable();
    let mut want = root.chars().peekable();
    while let Some(w) = want.next() {
        let (_, h) = have.next()?;
        if SEPARATORS.contains(&w) {
            if !SEPARATORS.contains(&h) {
                return None;
            }
            while want.next_if(|c| SEPARATORS.contains(c)).is_some() {}
            while have.next_if(|(_, c)| SEPARATORS.contains(c)).is_some() {}
        } else if h != w && !h.to_lowercase().eq(w.to_lowercase()) {
            return None;
        }
    }
    match have.peek() {
        None => Some(path.len()),
        Some(&(at, c)) => SEPARATORS.contains(&c).then_some(at),
    }
}

/// Where the path after the folders `below` (each a component, one after the
/// other, anywhere in `path`) begins.
fn after_folders(path: &str, below: &[&str]) -> Option<usize> {
    let mut parts = components(path);
    while let Some((_, first)) = parts.next() {
        if !first.eq_ignore_ascii_case(below[0]) {
            continue;
        }
        let mut rest = parts.clone();
        if below[1..].iter().all(|b| rest.next().is_some_and(|(_, p)| p.eq_ignore_ascii_case(b))) {
            return rest.next().map(|(at, _)| at);
        }
    }
    None
}

/// The components of `path` with where each begins.
fn components(path: &str) -> impl Iterator<Item = (usize, &str)> + Clone {
    path.split(SEPARATORS)
        .map(move |part| (part.as_ptr() as usize - path.as_ptr() as usize, part))
        .filter(|(_, part)| !part.is_empty())
}

/// Writes the full path `path` (and what of the sentence [`path_end`] could
/// not tell from it) as a report may say it.
fn say(path: &str, folders: &Folders, out: &mut dyn FnMut(&str)) {
    let path = path.trim_start_matches(['\\', '?', '.']);
    for known in &folders.known {
        if let Some(end) = root_end(path, &known.path) {
            out(&known.shown);
            out(&path[end..]);
            return;
        }
    }
    // Source files: a registry's crates lie below the registry's own name.
    let registry = after_folders(path, &["registry", "src"])
        .and_then(|at| components(&path[at..]).nth(1).map(|(below, _)| at + below));
    let source = registry
        .or_else(|| after_folders(path, &["git", "checkouts"]))
        .map(|at| ("<crates>\\", at))
        .or_else(|| after_folders(path, &["rustlib", "src", "rust"]).map(|at| ("<rust>\\", at)));
    if let Some((name, at)) = source {
        out(name);
        out(&path[at..]);
        return;
    }
    let own = folders.profile.as_deref().is_some_and(|p| root_end(path, p).is_some());
    let users = components(path).nth(1).is_some_and(|(_, p)| p.eq_ignore_ascii_case("users"));
    out(if own || users { "%USERPROFILE%" } else { "<folder>" });
    // The last component, if it is a file's name; one with a space in it may
    // be a folder's or the sentence's: from its dot on.
    let last = path.rsplit(SEPARATORS).next().unwrap_or_default();
    // An account's folder can look like a file's name (`C:\Users\anna.smith`,
    // which was written as `%USERPROFILE%\anna.smith`; review, 2026-12-22):
    // what stands right below a `Users` folder is never said, nor the
    // account's own name wherever it stands.
    let (mut above, mut this) = ("", "");
    for (_, part) in components(path) {
        (above, this) = (this, part);
    }
    if (this == last && above.eq_ignore_ascii_case("users")) || folders.names.iter().any(|name| named(last, name)) {
        return;
    }
    let Some(dot) = last.find('.') else { return };
    let kind = last[dot + 1..].bytes().take_while(u8::is_ascii_alphanumeric).count();
    if dot == 0 || !(1..=8).contains(&kind) {
        return;
    }
    out("\\");
    if last[..dot].contains(char::is_whitespace) {
        out("*");
        out(&last[dot..]);
    } else {
        out(last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = r"C:\Users\Jane Doe";

    fn done(text: &str) -> String {
        let folders = known_folders(
            &[
                ("<data>", Path::new(r"C:\Users\Jane Doe\AppData\Local\mudskipper\cmac\data")),
                ("<game>", Path::new(r"D:\Games\The Game\")),
                ("<drive>", Path::new(r"E:\")),
            ],
            Some(r"C:\Users\Jane Doe\AppData\Local\"),
            Some(PROFILE),
            Some("Jane Doe"),
        );
        let mut done = String::new();
        scrub(text, &folders, &mut |s| done.push_str(s));
        done
    }

    /// As a player whose account and folders are named `account`, with the
    /// game in `game` and the launcher's data in `data`.
    fn done_as(text: &str, account: &str, game: &str, data: &str) -> String {
        let profile = format!(r"C:\Users\{account}");
        let local = format!(r"{profile}\AppData\Local");
        let folders = known_folders(
            &[("<game>", Path::new(game)), ("<data>", Path::new(data))],
            Some(&local),
            Some(&profile),
            Some(account),
        );
        let mut done = String::new();
        scrub(text, &folders, &mut |s| done.push_str(s));
        done
    }

    /// Review, 2026-12-22. A folder of ours that is not in `%LOCALAPPDATA%`
    /// was written as it is: a game on another drive, or on the Desktop,
    /// named the player (or whatever the player called the folders) in every
    /// crash report.
    #[test]
    fn a_folder_of_ours_outside_local_app_data_is_never_written() {
        let game = r"D:\Anna Smith\Games\The Game";
        let data = r"C:\Users\anna\Desktop\Annas things\data";
        for (text, want) in [
            (r"D:\Anna Smith\Games\The Game\bin\x.dll: missing", r"<game>\bin\x.dll: missing"),
            (r"d:/anna smith/games/the game", "<game>"),
            (r"\\?\D:\Anna Smith\Games\The Game\update.rpf", r"<game>\update.rpf"),
            (r"dump in C:\Users\anna\Desktop\Annas things\data\7952987A\dumps\crash-1-2.dmp (3 MB)", r"dump in <data>\7952987A\dumps\crash-1-2.dmp (3 MB)"),
            // The folder above the game's is somebody's, and no folder of ours.
            (r"D:\Anna Smith\Games\other.dll", r"<folder>\other.dll"),
            (r"D:\Anna Smith", "<folder>"),
        ] {
            let said = done_as(text, "anna", game, data);
            assert_eq!(said, want, "{text}");
            assert_eq!(done_as(&said, "anna", game, data), want, "{want}");
            assert!(!said.to_lowercase().contains("anna"), "{said}");
        }
        // In `%LOCALAPPDATA%` the launcher's own folders are said, so that the
        // player finds the dump.
        assert_eq!(
            done_as(r"C:\Users\anna\AppData\Local\mudskipper\cmac\data\7952987A\dumps\x.dmp", "anna", game, r"C:\Users\anna\AppData\Local\mudskipper\cmac\data"),
            r"%LOCALAPPDATA%\mudskipper\cmac\data\7952987A\dumps\x.dmp"
        );
    }

    /// Review, 2026-12-22. `C:\Users\anna.smith` was written as
    /// `%USERPROFILE%\anna.smith`: a name with a dot in it looked like a file's.
    #[test]
    fn an_accounts_folder_with_a_dot_in_its_name_is_no_file() {
        let (game, data) = (r"D:\Games\The Game", r"C:\Users\anna.smith\AppData\Local\mudskipper\cmac\data");
        for (text, want) in [
            (r"C:\Users\anna.smith", "%USERPROFILE%"),
            (r"C:\Users\anna.smith: access denied", "%USERPROFILE%: access denied"),
            (r"C:\Users\anna.smith is missing", "%USERPROFILE%"),
            (r"c:/users/ANNA.SMITH/", "%USERPROFILE%"),
            (r"C:\Users\anna.smith\mod.dll", r"%USERPROFILE%\mod.dll"),
            (r"C:\Users\anna.smith\Documents\anna.smith", "%USERPROFILE%"),
            // Another account's folder, and this account's name on another drive.
            (r"C:\Users\other.person", "%USERPROFILE%"),
            (r"E:\Backups\Anna.Smith", "<folder>"),
            (r"E:\Backups\anna.smith was not found", "<folder>"),
            (r"\Device\HarddiskVolume3\Users\anna.smith", "<folder>"),
            (r"\Device\HarddiskVolume3\Users\anna.smith\AppData\x.bin: gone", r"<folder>\x.bin: gone"),
            (r"read \device\harddiskvolume12\Private\Diary", "read <folder>"),
        ] {
            let said = done_as(text, "anna.smith", game, data);
            assert_eq!(said, want, "{text}");
            assert_eq!(done_as(&said, "anna.smith", game, data), want, "{want}");
        }
        // A file that only begins with the account's name is a file (the
        // owner's account is `Cmac`, and so is the engine's name).
        assert_eq!(done_as(r"E:\Tools\cmac.exe+0x10", "Cmac", game, data), r"<folder>\cmac.exe+0x10");
        assert_eq!(done_as(r"E:\Tools\cmac", "Cmac", game, data), "<folder>");
        assert!(named("Anna.Smith", "anna.smith") && named("anna.smith is here", "anna.smith"));
        assert!(!named("anna.smith.dll", "anna.smith") && !named("anna", "anna.smith") && !named("", "a"));
    }

    /// The two lines that named the player in the owner's own crash log.
    #[test]
    fn the_lines_that_named_the_player_do_not_any_more() {
        assert_eq!(
            done(r#"cmac: no frame begun for 20 s: every thread's stack in C:\Users\Jane Doe\AppData\Local\mudskipper\cmac\data\7952987A\dumps\cmac-1-2-hang.dmp"#),
            r"cmac: no frame begun for 20 s: every thread's stack in %LOCALAPPDATA%\mudskipper\cmac\data\7952987A\dumps\cmac-1-2-hang.dmp"
        );
        assert_eq!(
            done(r"panicked at C:\Users\Jane Doe\.rustup\toolchains\1.98.1-x86_64-pc-windows-msvc\lib/rustlib/src/rust\library\core\src\num\f32.rs:1566:9:"),
            r"panicked at <rust>\library\core\src\num\f32.rs:1566:9:"
        );
    }

    #[test]
    fn the_games_folder_is_told_apart_and_a_crates_file_is_kept() {
        assert_eq!(done(r"d:/games\the game\bin\x.dll: missing"), r"<game>\bin\x.dll: missing");
        // A drive's root is no folder of ours, whatever it was given as.
        assert_eq!(done(r"E:\x.dll"), r"<folder>\x.dll");
        assert_eq!(
            done(r"at C:\Users\builder\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\foo-1.2.3\src\lib.rs:10:5"),
            r"at <crates>\foo-1.2.3\src\lib.rs:10:5"
        );
        // A folder whose name only begins like the game's is another one.
        assert_eq!(done(r"D:\Games\The Game 2\x.dll"), r"<folder>\x.dll");
    }

    #[test]
    fn other_folders_and_the_players_name_go_and_the_files_name_stays() {
        for (text, want) in [
            (r"C:\Users\Jane Doe", "%USERPROFILE%"),
            (r"C:\Users\Jane Doe: access denied", "%USERPROFILE%: access denied"),
            (r"C:\Users\Someone Else\Documents\taxes", "%USERPROFILE%"),
            (r"open (c:/users/jane doe/desktop/mod.dll) failed", r"open (%USERPROFILE%\mod.dll) failed"),
            (r"E:\Private\Diary\mod.asi+0x10", r"<folder>\mod.asi+0x10"),
            (r"E:\Private\Diary", "<folder>"),
            (r"E:\My Mods\A Private Name.dll and more", r"<folder>\*.dll and more"),
            (r"\\other-pc\secret\share\save.dat", r"<folder>\save.dat"),
            (r"\\?\C:\Users\Jane Doe\a.txt", r"%USERPROFILE%\a.txt"),
            (r"\\?\UNC\other-pc\secret\a.txt", r"<folder>\a.txt"),
            (r"C:\Users\Jane Doe\a.txt to D:\Private\b.txt", r"%USERPROFILE%\a.txt to <folder>\b.txt"),
            ("C:\\\\Users\\\\Jane Doe\\\\x.bin\"", "%USERPROFILE%\\x.bin\""),
            ("C:\\Users\\J\u{e9}r\u{f4}me\\x.bin", r"%USERPROFILE%\x.bin"),
        ] {
            assert_eq!(done(text), want, "{text}");
            assert_eq!(done(want), want, "{want}");
        }
    }

    #[test]
    fn evidence_that_is_no_path_is_left_alone() {
        for text in [
            "cmac: unhandled exception 0xc0000005 at cmac-image-b99f876b74d4a77f.dll+0x29e0880 (write 0x0: nothing mapped there)",
            "  #3  cmac.exe+0xa0f810",
            "unix time 1797624458, process 2948",
            "cmac: panic on thread \"?\": panicked at crates\\cmac-gpu\\src\\host.rs:10:5:",
            "https://example.com/users/x C: D:x a:b \\ \\\\ x\\\\y",
            "12:34:56.789 \u{e9}C:\\x",
            "",
        ] {
            assert_eq!(done(text), text);
        }
        // The title's own drives, only where the title speaks.
        assert_eq!(done(r"  title said: t:\game-1.crash.log G:\data\a b"), r"  title said: t:\game-1.crash.log G:\data\a b");
        assert_eq!(done(r"  title said: c:\code\engine\x.cc:488: y"), r"  title said: <folder>\x.cc:488: y");
        assert_eq!(done(r"read t:\private\a.log"), r"read <folder>\a.log");
    }

    /// Whole reports, line by line, before and after [`folders`].
    #[test]
    fn a_text_keeps_its_lines() {
        assert_eq!(text("a\nC:\\Private\\x.dll\n\nb"), "a\n<folder>\\x.dll\n\nb");
        assert_eq!(text(""), "");
    }
}
