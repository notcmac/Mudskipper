//! What a copied log or report must not say of its sender: Windows user and
//! computer names, folders, mail and network addresses, passwords and keys
//! (2026-12-22).
//!
//! The behaviour is another port's; written anew here without the regular expressions
//! another port's needs, which would be a new dependency. Kept otherwise:
//!
//! * A path's rest ends where Windows allows no further letter of a name
//!   (`: error 5` stays readable after it).
//! * `1920x1080@60` is no mail address, a file's version no network address.
//! * A web address stays, without what follows its `?`.
//!
//! Since 2026-12-30 every text file of a problem report's zip goes through this
//! too (`crate::ziplogs`), so a path keeps what helps to find a fault: its
//! drive, whether its folders have spaces or unusual letters, and the name of
//! the file at its end ([`FILES`]). A folder's own name is never kept, but in
//! the few folders whose content no player names ([`Redactor::of_this_pc`]).

use std::borrow::Cow;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

/// The words before a `:` or `=` whose value is nobody's business.
const PRIVATE: [&str; 20] = [
    "authorization",
    "cookie",
    "password",
    "passwd",
    "token",
    "access_token",
    "access-token",
    "accesstoken",
    "refresh_token",
    "secret",
    "client_secret",
    "api_key",
    "api-key",
    "apikey",
    "username",
    "hostname",
    "computername",
    "userprofile",
    "user",
    "host",
];

/// Of [`PRIVATE`], the words the engine's logs have for numbers of its own
/// (`user=0x10000001`, `token=512`): a number after them stays.
const NUMBERED: [&str; 3] = ["user", "host", "token"];

/// What a file's name ends in, for it to be told from a folder's or from the
/// words after a path.
const FILES: [&str; 72] = [
    "7z", "appx", "asi", "awc", "bak", "bat", "bin", "blob", "bmp", "cache", "cat", "cfg", "cmd", "cso", "csv", "dat", "db", "dds", "dll", "dmp", "dxbc",
    "dxil", "etl", "exe", "flac", "gfx", "gfxr", "hlsl", "htm", "html", "ico", "ini", "jpeg", "jpg", "js", "json", "jsonl", "lnk", "log", "lua", "m4a",
    "manifest", "md", "meta", "mp3", "mp4", "msi", "msix", "msixvc", "nvph", "ogg", "onnx", "pak", "pdb", "png", "ps1", "rar", "rpf", "sav", "spv", "sys",
    "tga", "tmp", "toml", "txt", "vdf", "wav", "xml", "xvc", "ytd", "ytyp", "zip",
];

/// Windows' own folders in a profile: their names say nothing of anybody.
const OF_WINDOWS: [&str; 9] = ["AppData", "Desktop", "Documents", "Downloads", "OneDrive", "Pictures", "Music", "Videos", "Saved Games"];

/// What is to be taken out on this PC, with the game chosen in the launcher.
pub(crate) fn this_pc() -> Redactor {
    let game = super::choices::lines(&super::read("launcher.txt")).remove("exe").unwrap_or_default();
    Redactor::of_this_pc(Path::new(&game), super::home().ok().as_deref(), &super::here())
}

/// A known folder.
struct Root {
    path: String,
    /// What stands for it.
    token: &'static str,
    /// Whether what is in it was named by the player: hidden as in a folder
    /// nobody knows.
    theirs: bool,
}

/// What to take out of a text on this PC.
pub(crate) struct Redactor {
    /// The longest first.
    roots: Vec<Root>,
    /// Names in every spelling, and what stands for each.
    names: Vec<(String, &'static str)>,
}

impl Redactor {
    /// For this PC: the folders of the game `game` (its executable), of the
    /// launcher's own files `home` and of the launcher itself, `here`.
    pub(super) fn of_this_pc(game: &Path, home: Option<&Path>, here: &Path) -> Self {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        let of = |path: Option<&Path>| path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let profile = var("USERPROFILE");
        let user_folder = Path::new(&profile).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // (`COMPUTERNAME` ends after 15 letters, this one does not.)
        const NETWORK: &str = "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters";
        let host = super::pcchecks::reg_text(windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE, NETWORK, "Hostname").unwrap_or_default();
        Self::new(
            vec![
                (of(game.parent()), "<game>"),
                (of(home), "<mudskipper>"),
                (of(Some(here)), LAUNCHER),
                (profile, HOME),
                (var("TEMP"), "<temp>"),
                (var("LOCALAPPDATA"), "<local>"),
                (var("APPDATA"), "<roaming>"),
                (var("SystemRoot"), "<windows>"),
                (var("ProgramFiles"), "<programs>"),
                (var("ProgramFiles(x86)"), "<programs x86>"),
            ],
            vec![
                (var("USERNAME"), "<user>"),
                (user_folder, "<user>"),
                (host, "<computer>"),
                (var("COMPUTERNAME"), "<computer>"),
                (var("USERDOMAIN"), "<computer>"),
            ],
        )
    }

    pub(crate) fn new(roots: Vec<(String, &'static str)>, names: Vec<(String, &'static str)>) -> Self {
        let mut roots: Vec<_> = roots
            .into_iter()
            .map(|(path, token)| Root { path: path.trim_start_matches(r"\\?\").trim_end_matches(separator).to_owned(), token, theirs: [HOME, LAUNCHER].contains(&token) })
            // (A drive's root or nothing at all names no folder.)
            .filter(|root| root.path.len() > 3)
            .collect();
        roots.sort_by_key(|root| std::cmp::Reverse(root.path.len()));
        let mut spelled: Vec<(String, &'static str)> = Vec::new();
        for (name, token) in names.into_iter().filter(|(name, _)| name.chars().count() >= 2) {
            for name in spellings(&name) {
                if !spelled.iter().any(|(known, _)| known.to_lowercase() == name.to_lowercase()) {
                    spelled.push((name, token));
                }
            }
        }
        Self { roots, names: spelled }
    }

    /// What the short names of the known folders stand for: the drive of
    /// each, and whether its path has spaces or unusual letters.
    pub(crate) fn folders_told(&self) -> String {
        let mut out = String::from("The folders in these files, each by a short name:\n");
        for Root { path, token, .. } in &self.roots {
            let drive = path.get(..2).filter(|d| d.ends_with(':')).unwrap_or("the network");
            out.push_str(&format!("{token}: on {drive}, a {}\n", kind(path)));
        }
        out
    }

    /// `text`, line by line, without what must not be told.
    pub(crate) fn text(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let end = line.trim_end_matches(['\r', '\n']).len();
            out.push_str(&self.line(&line[..end]));
            out.push_str(&line[end..]);
        }
        out
    }

    /// One line without what must not be told.
    pub(crate) fn line(&self, line: &str) -> String {
        let mut line = Cow::Borrowed(line);
        // (The engine colours its lines, and a colour's code ends in a letter:
        // `ESC[0mD:\...` was no path. Nothing else may hide in one either.)
        if line.contains('\u{1b}') {
            line = Cow::Owned(crate::support::plain(&line));
        }
        if line.contains('\0') {
            line = Cow::Owned(line.replace('\0', ""));
        }
        if ["%3a", "%3A", "%5c", "%5C"].iter().any(|sign| line.contains(sign)) {
            line = Cow::Owned(line.replace("%3a", ":").replace("%3A", ":").replace("%5c", "\\").replace("%5C", "\\").replace("%2f", "/").replace("%2F", "/"));
        }
        if line.contains("\\u") {
            line = Cow::Owned(from_json(&line));
        }
        let (line, private) = match private_from(&line) {
            Some(at) => (&line[..at], true),
            None => (&*line, false),
        };
        let mut out = if line.contains(separator) { self.folders(line) } else { line.to_owned() };
        if out.contains('@') {
            out = mails(&out);
        }
        out = tokens(addresses(out));
        for (name, token) in &self.names {
            if let Cow::Owned(without) = crate::ziplogs::replace_word(&out, name, token) {
                out = without;
            }
        }
        if private {
            out.push_str("<private>");
        }
        out
    }

    /// `line` with the known folders named by what they are and every other
    /// path without its folders' names.
    fn folders(&self, line: &str) -> String {
        let bytes = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        // (`kept`: copied up to here; `at`: looked at up to here.)
        let (mut kept, mut at) = (0, 0);
        while at < line.len() {
            let c = bytes[at];
            let begins = match c {
                b'\\' | b'/' => true,
                _ => c.is_ascii_alphabetic() && !line[..at].ends_with(word),
            };
            if !begins {
                at += 1;
                while !line.is_char_boundary(at) {
                    at += 1;
                }
                continue;
            }
            let rest = &line[at..];
            // (The colon of a `file:` address ends no path: its server and folders begin here.)
            let before = line[..at].chars().next_back().filter(|_| !after_file(&line[..at], rest));
            if let Some(len) = web_address(before, rest) {
                let end = rest[..len].find('?').unwrap_or(len);
                // (`https://name:password@host`: who signs in there, 2026-12-31.)
                let host = rest.find("://").map_or(0, |colon| colon + 3).min(end);
                let own = rest[host..end].split(['/', '#']).next().and_then(|server| server.rfind('@')).unwrap_or(0);
                out.push_str(&line[kept..at + host]);
                if own > 0 {
                    out.push_str("<private>");
                }
                out.push_str(&rest[host + own..end]);
                if end < len {
                    out.push_str("?<private>");
                }
                at += len;
                kept = at;
            } else if let Some(path) = path_at(before, rest) {
                out.push_str(&line[kept..at]);
                at += path.prefix;
                if let Some((len, root)) = self.roots.iter().find_map(|root| Some((begins_with(path.rest, &root.path)?, root))) {
                    out.push_str(root.token);
                    at += len;
                    if root.theirs && line[at..].starts_with(separator) {
                        at += of_windows(&line[at..], &mut out);
                        if line[at..].starts_with(separator) {
                            at += hidden(&line[at..], false, &mut out);
                        }
                    }
                } else {
                    // The drive, or the network's two strokes.
                    let lead = if path.network { r"\\" } else { &path.rest[..2] };
                    out.push_str(lead);
                    let lead = if path.network { 0 } else { 2 };
                    at += lead + hidden(&path.rest[lead..], path.network, &mut out);
                }
                kept = at;
            } else if let Some((folder, len)) = profile_at(before, rest) {
                // (A folder of profiles anywhere: below a known folder, or
                // with nothing before it.)
                out.push_str(&line[kept..at + folder]);
                out.push_str("<user>");
                at += len;
                kept = at;
            } else {
                at += 1;
            }
        }
        out.push_str(&line[kept..]);
        out
    }
}

/// The player's own folder and the launcher's: what is in them has names the
/// player gave.
const HOME: &str = "<home>";
const LAUNCHER: &str = "<launcher>";

/// `line` with the unusual letters as they are that JSON may write as
/// `\u00eb` (a folder's name would seem to end there).
fn from_json(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut kept = 0;
    for (at, _) in line.match_indices("\\u") {
        // (A folder's name after its stroke, 2026-12-31: `D:\uface` was no path any more. In JSON
        // the stroke is doubled, and nothing but one follows a drive.)
        let before = line[..at].trim_end_matches('\\');
        let folder = if before.len() == at { ends_in_drive(before) } else { (at - before.len()) % 2 == 1 };
        let hex = line.get(at + 2..at + 6).filter(|_| !folder);
        let letter = hex.and_then(|hex| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32).filter(|c| !c.is_ascii() && c.is_alphabetic());
        if let Some(c) = letter {
            out.push_str(&line[kept..at]);
            out.push(c);
            kept = at + 6;
        }
    }
    out + &line[kept..]
}

/// Whether `text` ends in a drive (`D:`).
fn ends_in_drive(text: &str) -> bool {
    let mut back = text.chars().rev();
    back.next() == Some(':') && back.next().is_some_and(|c| c.is_ascii_alphabetic()) && !back.next().is_some_and(word)
}

/// `name` as it may stand in a text: as it is, and with its spaces or its
/// unusual letters written as a web address writes them.
fn spellings(name: &str) -> Vec<String> {
    let of = |plain: fn(char) -> bool, other: fn(char) -> String| name.chars().map(|c| if plain(c) { c.to_string() } else { other(c) }).collect::<String>();
    let percent = |c: char| c.to_string().bytes().map(|b| format!("%{b:02X}")).collect::<String>();
    vec![
        name.to_owned(),
        of(|c| c != ' ', percent),
        of(|c| c != ' ', |_| "+".to_owned()),
        of(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~'), percent),
    ]
}

/// Windows' own folders `rest` (from its separator on) begins with, copied to
/// `out`: how long they are.
fn of_windows(rest: &str, out: &mut String) -> usize {
    let mut len = 0;
    loop {
        let gap = rest[len..].len() - rest[len..].trim_start_matches(separator).len();
        let name = &rest[len + gap..];
        let over = |c: char| separator(c) || matches!(c, '"' | '<' | '>' | '|' | '?' | '*' | '\t' | ':' | ',' | ';');
        let known = OF_WINDOWS.iter().find(|known| {
            gap > 0 && name.get(..known.len()).is_some_and(|n| n.eq_ignore_ascii_case(known)) && name[known.len()..].chars().next().is_none_or(over)
        });
        let Some(known) = known else { break };
        len += gap + known.len();
    }
    out.push_str(&rest[..len]);
    len
}

/// What `folders` is, for whoever looks for the fault: a path, with what in
/// it a program may stumble over.
fn kind(folders: &str) -> &'static str {
    let bytes = folders.as_bytes();
    let unusual = !folders.is_ascii() || bytes.windows(2).any(|w| w[0] == b'%' && matches!(w[1], b'8'..=b'9' | b'a'..=b'f' | b'A'..=b'F'));
    match (folders.contains(' ') || folders.contains("%20"), unusual) {
        (false, false) => "path",
        (true, false) => "path with spaces",
        (false, true) => "path with unusual letters",
        (true, true) => "path with spaces and unusual letters",
    }
}

/// Writes the path `rest` (what follows its drive) to `out` without its
/// folders' names, with the name of the file at its end: how long it is.
fn hidden(rest: &str, network: bool, out: &mut String) -> usize {
    let path = &rest[..path_end(rest, network)];
    let gap = path.len() - path.trim_start_matches(separator).len();
    // Its last separator. (A `/` is one only where the path has no other:
    // `D:\a\b.dll, 3/4 done`.)
    let own = if path[..gap].contains('/') || !path.contains('\\') { separator } else { |c: char| c == '\\' };
    let last = path.rfind(own).map_or(gap, |at| at + 1);
    let tail = &path[last..];
    if let Some(end) = file_end(tail) {
        let name = tail[..end].rfind(separator).map_or(0, |at| at + 1);
        let folders = &path[gap.min(last)..last + name];
        out.push_str(&path[..gap]);
        if !folders.is_empty() {
            let bare = folders.trim_end_matches(separator);
            out.push_str(&format!("<{}>{}", kind(bare), &folders[bare.len()..]));
        }
        out.push_str(&tail[name..end]);
        return last + end;
    }
    // A folder, and maybe words after it: which is which nobody can tell.
    let bare = path.trim_end_matches([' ', ',', ';', '-', '=', '(', '[', ')', ']', '\'']);
    let folders = bare.get(gap..).unwrap_or("");
    out.push_str(&path[..gap.min(bare.len())]);
    if !folders.is_empty() {
        out.push_str(&format!("<{}>", kind(folders)));
    }
    bare.len()
}

/// Where in `tail` a file's name ends, by what it ends in.
fn file_end(tail: &str) -> Option<usize> {
    tail.match_indices('.').find_map(|(dot, _)| {
        let after = &tail[dot + 1..];
        let len = after.bytes().take_while(u8::is_ascii_alphanumeric).count();
        let mut next = after[len..].chars();
        let ends = match next.next() {
            None => true,
            Some('.') => next.next().is_none_or(char::is_whitespace),
            Some(c) => !word(c) && !separator(c) && !matches!(c, '-' | '~' | '$' | '%'),
        };
        (ends && dot > 0 && FILES.iter().any(|kind| kind.eq_ignore_ascii_case(&after[..len]))).then_some(dot + 1 + len)
    })
}

/// Where the path at `text` is over at the latest: at a letter no path has, at
/// the next path's drive, or at a log's next `name=value`.
fn path_end(text: &str, network: bool) -> usize {
    let mut end = path_len(text, network);
    // (`C:\a, D:\b`)
    let drives = text[..end].match_indices(':').find(|&(at, _)| {
        let letter = &text[..at];
        !network && text[at + 1..].starts_with(separator) && letter.ends_with(|c: char| c.is_ascii_alphabetic()) && !letter[..at - 1].ends_with(word)
    });
    if let Some((at, _)) = drives {
        end = at - 1;
    }
    // (Only what Windows says of an error, and what the engine says of a
    // switch: a folder may have brackets in its name.)
    for words in [" (os error ", " (CMAC_", " (MUD_"] {
        end = text[..end].find(words).unwrap_or(end);
    }
    // ` name=`, unless a folder follows that belongs to this path still.
    let fields: Vec<usize> = text[..end].match_indices('=').filter_map(|(at, _)| field_at(&text[..at])).collect();
    let mut cut = end;
    for &at in fields.iter().rev() {
        let value = &text[at..cut];
        if value.contains('\\') || (!text.contains('\\') && value.contains('/')) {
            break;
        }
        cut = at;
    }
    cut
}

/// Where the ` name` begins that ends `text`.
fn field_at(text: &str) -> Option<usize> {
    let name = text.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'));
    (name.len() < text.len() && name.ends_with(' ')).then(|| name.trim_end_matches([' ', ',', ';']).len())
}

fn separator(c: char) -> bool {
    matches!(c, '\\' | '/')
}

/// A letter that belongs to a word or a file's name.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where a secret's value begins in `line`: after the name's `:` or `=`.
fn private_from(line: &str) -> Option<usize> {
    let bearer = ["bearer ", "Bearer ", "BEARER "].iter().flat_map(|name| line.match_indices(name)).filter(|(at, _)| !line[..*at].ends_with(word)).map(|(at, name)| at + name.len()).min();
    let named = line.bytes().enumerate().filter(|(_, b)| matches!(b, b':' | b'=')).find_map(|(at, _)| {
        let name = line[..at].trim_end_matches([' ', '"', '\'']);
        let value = line[at + 1..].trim_start();
        let found = PRIVATE.iter().filter(|private| {
            let from = name.len().checked_sub(private.len());
            // (`cmac_hle::modules::user: ...` is a log's own name for a file.)
            from.is_some_and(|from| {
                name.as_bytes()[from..].eq_ignore_ascii_case(private.as_bytes()) && !name[..from].ends_with(|c| word(c) || c == ':')
            })
        });
        let number = || {
            let first = value.split([' ', ',', ';', ')', '}']).next().unwrap_or("");
            first.len() <= 18 && first.starts_with(|c: char| c.is_ascii_digit()) && first.strip_prefix("0x").unwrap_or(first).bytes().all(|b| b.is_ascii_hexdigit())
        };
        let private = !value.is_empty() && !line[at + 1..].starts_with(':') && found.into_iter().any(|private| !NUMBERED.contains(private) || !number());
        private.then_some(at + 1)
    });
    [bearer, named].into_iter().flatten().min()
}

/// How long the web address is that begins at `rest`, `before` being the
/// letter before it. (A `file:` address is a path.)
fn web_address(before: Option<char>, rest: &str) -> Option<usize> {
    if before.is_some_and(word) {
        return None;
    }
    let scheme = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    if scheme < 2 || !rest[scheme..].starts_with("://") || rest[..scheme].eq_ignore_ascii_case("file") {
        return None;
    }
    Some(rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | '\'')).unwrap_or(rest.len()))
}

/// Whether `before` ends in the `file:` of an address and `rest` begins with its server or its first
/// folder, not with a drive (whose path is found by itself).
fn after_file(before: &str, rest: &str) -> bool {
    let scheme = before.len().checked_sub("file:".len()).and_then(|at| before.split_at_checked(at));
    let drive = rest.trim_start_matches(separator).get(1..).and_then(|r| r.strip_prefix(':')).is_some_and(|r| r.starts_with(separator));
    !drive && scheme.is_some_and(|(before, scheme)| scheme.eq_ignore_ascii_case("file:") && !before.ends_with(word))
}

/// A whole path's beginning.
struct PathAt<'a> {
    /// The bytes before the path itself (`\\?\`).
    prefix: usize,
    /// From the path's first letter on.
    rest: &'a str,
    /// `\\computer\folder`, not a drive's.
    network: bool,
}

/// The whole path that begins at `rest`, `before` being the letter before it.
fn path_at(before: Option<char>, rest: &str) -> Option<PathAt<'_>> {
    let extended = |text: &str| {
        // `\\?\`, or `\\\\?\\` as a debug text doubles it.
        let a = text.chars().take_while(|&c| separator(c)).count();
        let after = text[a..].strip_prefix('?')?;
        let b = after.chars().take_while(|&c| separator(c)).count();
        (a >= 2 && b >= 1).then_some(a + 1 + b)
    };
    let drive = |text: &str| {
        let mut chars = text.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':') && chars.next().is_some_and(separator)
    };
    if let Some(prefix) = extended(rest) {
        let inner = &rest[prefix..];
        if drive(inner) {
            return Some(PathAt { prefix, rest: inner, network: false });
        }
        let unc = inner.get(..3).is_some_and(|u| u.eq_ignore_ascii_case("unc")) && inner[3..].starts_with(separator);
        return unc.then(|| {
            let gap = inner[3..].chars().take_while(|&c| separator(c)).count();
            PathAt { prefix: prefix + 3 + gap, rest: &inner[3 + gap..], network: true }
        });
    }
    if drive(rest) && !before.is_some_and(word) {
        return Some(PathAt { prefix: 0, rest, network: false });
    }
    // `\\computer\folder`; not a doubled separator within a path, not a web
    // address's, and not a device's own name (`\\.\DISPLAY1`).
    let slashes = rest.chars().take_while(|&c| separator(c)).count();
    let begins = !before.is_some_and(|c| word(c) || separator(c) || matches!(c, '.' | '-' | ':' | '>' | ')'));
    (slashes >= 2 && begins && rest[slashes..].starts_with(word)).then(|| PathAt { prefix: slashes, rest: &rest[slashes..], network: true })
}

/// How long the path is at whose first letter `text` begins: to the first
/// letter no Windows name can have. (Spaces and commas are letters of names.)
fn path_len(text: &str, network: bool) -> usize {
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let over = match c {
            '"' | '<' | '>' | '|' | '?' | '*' | '\t' => true,
            // A colon ends it, unless another path begins with it: this one
            // is hidden with it. (A network path may name an address.)
            ':' => !network && !chars.peek().is_some_and(|&(_, next)| separator(next)),
            _ => false,
        };
        if over {
            return at;
        }
    }
    text.len()
}

/// How many bytes of `text` the folder `root` is, whatever the case and the
/// kind and number of its separators; `None` where it is another folder.
fn begins_with(text: &str, root: &str) -> Option<usize> {
    let mut left = text;
    let mut root = root.trim_start_matches(separator).chars().peekable();
    while let Some(wanted) = root.next() {
        if separator(wanted) {
            while root.peek().is_some_and(|&c| separator(c)) {
                root.next();
            }
            let after = left.trim_start_matches(separator);
            if after.len() == left.len() {
                return None;
            }
            left = after;
        } else {
            let c = left.chars().next()?;
            if c != wanted && !c.to_lowercase().eq(wanted.to_lowercase()) {
                return None;
            }
            left = &left[c.len_utf8()..];
        }
    }
    // The name ends here: `C:\Users\Pat` is not `C:\Users\Patrick`'s, nor
    // `C:\Users\Pat.old`'s, nor `C:\Users\Pat Smith\Desktop`'s.
    let mut next = left.chars();
    let ends = match next.next() {
        None => true,
        Some('.') => next.next().is_none_or(char::is_whitespace),
        Some(' ') => {
            // Another word of the same name where a separator follows it that
            // begins no other path (`C:\Users\Pat and C:\Users\Pat\x`).
            let same = &left[..path_len(left, false)];
            same.find(separator).is_none_or(|at| same[..at].ends_with(':'))
        }
        Some(c) => !word(c) && !matches!(c, '-' | '~' | '$'),
    };
    ends.then_some(text.len() - left.len())
}

/// A profile's folder at `rest` (`Users\<name>`, Steam's `userdata\<number>`): how long the part before
/// the name is, and how long all of it.
fn profile_at(before: Option<char>, rest: &str) -> Option<(usize, usize)> {
    if before.is_some_and(word) {
        return None;
    }
    ["users", "documents and settings", "userdata"].iter().find_map(|folder| {
        let named = rest.get(..folder.len()).is_some_and(|start| start.eq_ignore_ascii_case(folder));
        let after = named.then(|| &rest[folder.len()..])?;
        let gap = after.chars().take_while(|&c| separator(c)).count();
        let name = &after[gap..];
        let len = name.find(|c: char| separator(c) || matches!(c, '"' | '<' | '>' | '|' | '?' | '*' | ':' | '\t')).unwrap_or(name.len());
        (gap > 0 && len > 0).then_some((folder.len() + gap, folder.len() + gap + len))
    })
}

/// `line` without mail addresses: `<name>@<place>.<letters>`.
fn mails(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut kept = 0;
    for (at, _) in line.match_indices('@') {
        if at < kept {
            continue;
        }
        let of_name = |c: char| word(c) || matches!(c, '.' | '+' | '%' | '-');
        let start = line[..at].char_indices().rev().take_while(|&(_, c)| of_name(c)).last().map_or(at, |(i, _)| i);
        let place = &line[at + 1..];
        let len = place.find(|c: char| !(word(c) || matches!(c, '.' | '-'))).unwrap_or(place.len());
        let place = place[..len].trim_end_matches(['.', '-']);
        let ending = place.rsplit_once('.').map_or("", |(_, ending)| ending);
        if start >= kept && start < at && ending.chars().count() >= 2 && ending.chars().all(char::is_alphabetic) {
            out.push_str(&line[kept..start]);
            out.push_str("<mail>");
            kept = at + 1 + place.len();
        }
    }
    out.push_str(&line[kept..]);
    out
}

/// `line` without network addresses, IPv4 and IPv6.
fn addresses(line: String) -> String {
    let bytes = line.as_bytes();
    if bytes.iter().filter(|b| **b == b':').count() < 2 && bytes.iter().filter(|b| **b == b'.').count() < 3 {
        return line;
    }
    let mut out = String::with_capacity(line.len());
    let (mut kept, mut at) = (0, 0);
    while at < bytes.len() {
        let c = bytes[at];
        // (An address begins with one of these, after no other letter of a word.)
        let begins = c == b':' || (c.is_ascii_hexdigit() && !(at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_')));
        let len = if begins { v6_at(line[..at].chars().next_back(), &line[at..]).or_else(|| v4_at(&line[..at], &line[at..])) } else { None };
        if let Some(len) = len {
            out.push_str(&line[kept..at]);
            out.push_str("<address>");
            at += len;
            kept = at;
        } else {
            at += 1;
        }
    }
    if kept == 0 {
        return line;
    }
    out.push_str(&line[kept..]);
    out
}

/// How long the IPv4 address at `rest` is. (Four numbers of a file's version
/// are none: they follow `v`, `version` or `driver`, or look like one,
/// [`a_version`].)
fn v4_at(before: &str, rest: &str) -> Option<usize> {
    if !rest.starts_with(|c: char| c.is_ascii_digit()) || before.ends_with(|c: char| word(c) || c == '.') {
        return None;
    }
    let len = rest.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
    let number = rest[..len].trim_end_matches('.');
    let address = number.parse::<Ipv4Addr>().ok().filter(|_| !rest[number.len()..].starts_with(word))?;
    let lead = before.trim_end_matches([' ', '=', ':', '(', '"']);
    let last = lead.rsplit(|c: char| !(word(c) || c == '.')).next().unwrap_or("").to_ascii_lowercase();
    let version = ["version", "driver", "ver", "build", "release", "sdk"].iter().any(|w| last.ends_with(w));
    (!version && !a_version(address, &last, &rest[number.len()..])).then_some(number.len())
}

/// Whether the four numbers `address` look like a file's version (`1.0.2.1`,
/// `2.7.30.0`): small ones in front, no port behind (`after`), and no word
/// before them that a connection has.
fn a_version(address: Ipv4Addr, last: &str, after: &str) -> bool {
    let [a, b, ..] = address.octets();
    let port = after.strip_prefix(':').is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()));
    let connection = ["ip", "ipv4", "addr", "address", "peer", "server", "client", "remote", "local", "from", "to", "at", "via", "dns", "gateway", "src", "dst", "endpoint", "host", "connect", "connected", "socket", "bind"];
    a < 10 && b < 10 && !port && !connection.contains(&last)
}

/// `line` without long keys: what a site gives to know somebody by. (Hashes
/// and addresses of the memory are of hex digits alone, and names of programs
/// change their kind of letter seldom: both stay.)
fn tokens(line: String) -> String {
    const LONG: usize = 32;
    let of_key = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let bytes = line.as_bytes();
    let mut out = String::new();
    let (mut kept, mut at) = (0, 0);
    while at < bytes.len() {
        let len = bytes[at..].iter().take_while(|b| of_key(**b)).count();
        let run = &bytes[at..at + len];
        if len >= LONG && !run.starts_with(b"_ZN") && !run.starts_with(b"_R") && run.split(|b| matches!(b, b'_' | b'-' | b'.')).any(random) {
            out.push_str(&line[kept..at]);
            out.push_str("<key>");
            kept = at + len;
        }
        at += len + 1;
    }
    if kept == 0 {
        return line;
    }
    out.push_str(&line[kept.min(line.len())..]);
    out
}

/// Whether nobody gave `bytes` as a name: long, and small letters, large ones
/// and digits take turns in it.
fn random(bytes: &[u8]) -> bool {
    if bytes.len() < 20 {
        return false;
    }
    let hex = |b: &[u8]| b.iter().all(u8::is_ascii_hexdigit);
    if hex(bytes) || hex(&bytes[1..]) || hex(&bytes[2..]) {
        return false;
    }
    let sort = |b: u8| if b.is_ascii_digit() { 0 } else { 1 + u8::from(b.is_ascii_uppercase()) };
    // (A large letter before small ones is how a word begins.)
    let turns = bytes.windows(2).filter(|w| sort(w[0]) != sort(w[1]) && !(sort(w[0]) == 2 && sort(w[1]) == 1)).count();
    turns * 4 >= bytes.len()
}

/// How long the IPv6 address at `rest` is, `before` being the letter before
/// it. (The standard library tells an address from a time or a module's name;
/// one without any digit is taken for a module's, `cafe::add`.)
fn v6_at(before: Option<char>, rest: &str) -> Option<usize> {
    let after_label = rest.starts_with("::") && before == Some(':');
    if before.is_some_and(|c| word(c) || c == ':') && !after_label {
        return None;
    }
    let mut len = rest.bytes().take_while(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.')).count();
    if rest[..len].bytes().filter(|&b| b == b':').count() < 2 {
        return None;
    }
    if rest[len..].starts_with(word) {
        // The next word's first letters: back to the colon before them.
        len = rest[..len].rfind(':')?;
    }
    let is = |text: &str| text.bytes().any(|b| b.is_ascii_digit()) && text.parse::<Ipv6Addr>().is_ok();
    let mut number = &rest[..len];
    while !is(number) {
        number = number.strip_suffix([':', '.'])?;
    }
    let mut len = number.len();
    if let Some(zone) = rest[len..].strip_prefix('%') {
        len += 1 + zone.find(|c: char| !(word(c) || matches!(c, '.' | '-'))).unwrap_or(zone.len());
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::new(
            vec![
                (r"C:\Users\Zoë Li".into(), "<home>"),
                (r"C:\Users\Zoë Li\My Game\".into(), "<game>"),
                (r"\\Office Server\shared files\data".into(), "<data>"),
                (r"C:\Users\Zoë Li\My Game\cache".into(), "<cache>"),
                (r"C:\".into(), "<drive>"),
                (String::new(), "<nothing>"),
            ],
            vec![("Zoë Li".into(), "<user>"), ("DEV-PC".into(), "<computer>")],
        )
    }

    /// `longest_match_mixed_case_verbatim_unc_and_unicode`.
    #[test]
    fn a_known_folder_is_named_by_what_it_is() {
        let r = redactor();
        for (input, expected) in [
            (r"C:\Users\Zoë Li\My Game\foo.bin", r"<game>\foo.bin"),
            (r"\\?\C:\Users\Zoë Li\My Game\cache\test", r"<cache>\test"),
            ("c:/users/ZOË Li/my game/cache/test", "<cache>/test"),
            (r"C:\\Users\\Zoë Li\\My Game\\cache\\file", r"<cache>\\file"),
            (r"\\?\UNC\Office Server\shared files\data\log", r"<data>\log"),
            (r"\\Office Server\shared files\data\save", r"<data>\save"),
            (r"C:\Users\Zoë Li\Documents", r"<home>\Documents"),
            (r"C:\Users\Zoë Li\Desktop\Anna & me\a.txt", r"<home>\Desktop\<path with spaces>\a.txt"),
            (r"C:\Users\Zoë Li: not found", "<home>: not found"),
            (r"C:\Users\Zoë Li and C:\Users\Zoë Li\x", r"<home> and <home>\<path>"),
            (r#"game="C:\Users\Zoë Li\My Game" ok"#, r#"game="<game>" ok"#),
        ] {
            assert_eq!(r.line(input), expected, "{input}");
        }
    }

    /// `remove_unknown_roots_names_network_addresses_and_secrets`.
    #[test]
    fn nothing_private_is_left() {
        let r = redactor();
        for input in [
            r"reading \\other-pc\secret\A Private Name\save",
            r"dir=\\?\UNC\other-pc\secret\A Private Name\save",
            r"file=C:\Users\A Private Name\file",
            r"file=C:\Users\Zoë Li.old\A Private Name",
            r"file=C:\Users\Zoë Lisbon\A Private Name",
            r"file=C:\Users\Zoë Li A Private Name\x",
            r"relative=Users\A Private Name\AppData\Local",
            r"dir=C:\Users\Zoë Li\My Game\Users\A Private Name\Documents",
            r"file:///C:/Users/A%20Private%20Name/settings.ini",
            "file://other-pc/secret/A Private Name/x.ini",
            "open FILE://other-pc/secret/A%20Private%20Name/x.ini: gone",
            "(file:////other-pc/secret/x.ini)",
            "file:///secret/A Private Name/x.ini",
            "file://localhost/C:/Users/A Private Name/x.ini",
            r"file:\\other-pc\secret\x.ini",
            "file%3A%2F%2Fother-pc%2Fsecret%2Fx.ini",
            r"copied D:\A Private Name\a, E:\A Private Name\b: done",
            r"from C:\A Private Name -> D:\A Private Name\b",
            "user=secret",
            "User: A Private Name",
            "Authorization: Bearer secret",
            "sent bearer secret",
            r#"{"access_token": "secret"}"#,
            "USERPROFILE=secret",
            "GET https://example.com/a?key=secret&b=secret",
            "secret@example.com 192.168.0.1",
            "dev-pc\\Zoë Li",
            "Zoë Li@dev-pc",
            "[2001:db8::1]:443 at //2001:db8::1/A Private Name/log",
        ] {
            let output = r.line(input).to_lowercase();
            for needle in ["secret", "192.168", "dev-pc", "private name", "private%20name", "other-pc", "zoë", "2001:"] {
                assert!(!output.contains(needle), "{input} => {output}");
            }
        }
        assert_eq!(r.line(r"copied D:\Old Games\a: error 5"), r"copied D:\<path with spaces>: error 5");
        assert_eq!(r.line("token = abc"), "token =<private>");
    }

    /// 2026-12-31: a folder that begins with `u` and four hex digits is no letter of JSON's, and
    /// the letters JSON writes so are still read.
    #[test]
    fn a_folder_is_no_letter_of_json() {
        let r = redactor();
        for (input, expected) in [
            (r"open D:\uface\Private\x.ini: error 5", r"open D:\<path>\x.ini: error 5"),
            (r#"{"file":"D:\\uface\\Private\\x.ini"}"#, r#"{"file":"D:\\<path>\\x.ini"}"#),
            (r#"{"file":"D:\\\u00eblan Private\\x.ini"}"#, r#"{"file":"D:\\<path with spaces and unusual letters>\\x.ini"}"#),
            (r#"{"by":"Zo\u00eb Li"}"#, r#"{"by":"<user>"}"#),
            (r"Zo\u00eb Li was here", "<user> was here"),
        ] {
            assert_eq!(r.line(input), expected);
        }
    }

    /// 2026-12-31: who signs in at an address goes with the password; the address stays.
    #[test]
    fn an_address_says_nobodys_name() {
        let r = redactor();
        for (input, expected) in [
            ("GET https://bob:hunter2@files.example.com/a/b.zip?key=1", "GET https://<private>@files.example.com/a/b.zip?<private>"),
            ("GET https://bob@localhost:80, failed", "GET https://<private>@localhost:80, failed"),
            ("https://example.com/@someone/page", "https://example.com/@someone/page"),
        ] {
            assert_eq!(r.line(input), expected);
        }
    }

    /// `redact_ipv6_addresses_without_hiding_diagnostic_context`.
    #[test]
    fn addresses_are_hidden_and_what_is_around_them_stays() {
        let r = redactor();
        for (input, expected) in [
            ("peer=2001:db8::42", "peer=<address>"),
            ("peer=2001:db8::42: timeout", "peer=<address>: timeout"),
            ("peer=2001:db8::1:timeout", "peer=<address>:timeout"),
            ("peer=2001:db8::1:failed", "peer=<address>:failed"),
            ("src->2001:db8::1->::1", "src-><address>-><address>"),
            ("peer:::1", "peer:<address>"),
            ("route=2001:db8::/64", "route=<address>/64"),
            ("src=[::1]:4040 dst=[fe80::a%25en0]:8080", "src=[<address>]:4040 dst=[<address>]:8080"),
            ("[2001:0DB8:0000:0001:0002:0003:0004:0005]:443", "[<address>]:443"),
            ("mapped ::ffff:192.0.2.16", "mapped <address>"),
            ("peer 2001:db8::, next ::1.", "peer <address>, next <address>."),
            ("from 192.168.0.12:3074 to 10.0.0.1.", "from <address>:3074 to <address>."),
            ("mail to someone@example.com.", "mail to <mail>."),
        ] {
            assert_eq!(r.line(input), expected, "{input}");
        }
    }

    /// `preserve_module_paths_timestamps_and_other_colon_separated_values`, and what this
    /// launcher's logs have.
    #[test]
    fn what_a_log_is_for_stays_as_it_is() {
        let r = redactor();
        for line in [
            "12:34:56.789 ERROR cmac_gpu::host: device lost 0x887A0005",
            "2026-12-22T10:00:00.123456Z  INFO cmac_hle::modules::user: signed in",
            "cmac_gpu::cache::add failed in foo::dead_code",
            "frame <T as core::ops::Add>::add in Foo<T>::{closure#0}",
            "WARN adapter 10:20:30:40:50:60",
            "info std::thread::Builder video::decoder::ffmpeg",
            "cmac: unhandled exception 0xc0000005 at amdxc64.dll+0x1234 (read 0x0: nothing mapped there)",
            "cmac: host GPU failure: the card stopped",
            "driver 32.0.15.200, version 1.2.3.4, NVIDIA 610.47",
            "swap chain 1920x1080@60, 59.94 Hz",
            "release: https://github.com/notcmac/mudskipper/releases",
            r"monitor \\.\DISPLAY1 is the first",
            "streamline 2.7.30.0, game 1.0.2.1, driver 32.0.15.6636, nvngx_dlss.dll 3.1.4.5",
            "pipeline 0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef.dxil at 0x7ff6a1b2c3d4 key=d41d8cd98f00b204e9800998ecf8427e",
            "ps_9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 {6B29FC40-CA47-1067-B31D-00DD010662DA}",
            "at _ZN4core9panicking5panic17h0123456789abcdefE cmac_gpu::host::present::h89abcdef01234567+0x5c",
            "D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE R11G11B10_FLOAT-R16G16B16A16_UNORM-D32_S8X24_UINT",
            "profile user=0x10000001 token=512 host: 3",
            "logs/run-2026-12-22_01-14-32-play.txt amdvlk64.dll+0x1a2b3c",
            "reading 12/48 files, 3/4 done",
        ] {
            assert_eq!(r.line(line), line);
        }
        let two = "cmac: one\r\n[10:00:00] two\n";
        assert_eq!(r.text(two), two, "the line ends stay");
    }

    /// 2026-12-30. What a path keeps, in lines as the engine and the launcher
    /// write them: the drive, what its folders are like, the file.
    #[test]
    fn a_path_keeps_what_helps_to_find_the_fault() {
        let r = redactor();
        for (input, expected) in [
            (r"mod loaded mod_name=A path=D:\Anna\My Mods\menu.asi size=12 kept=3/4", r"mod loaded mod_name=A path=D:\<path with spaces>\menu.asi size=12 kept=3/4"),
            (r"file=D:\Anna\пак\x64\a.rpf could not be opened (os error 5)", r"file=D:\<path with unusual letters>\a.rpf could not be opened (os error 5)"),
            (r"D:\Anna\Mods could not be opened (os error 5)", r"D:\<path with spaces> (os error 5)"),
            (r"D:\cmac.exe (shaders: D:\Anna\shader-replace)", r"D:\cmac.exe (shaders: D:\<path>)"),
            (r"C:\Anna\a, E:\Anna\b.dll", r"C:\<path>, E:\<path>\b.dll"),
            (r#""D:\\Anna\\b.json": 5"#, r#""D:\\<path>\\b.json": 5"#),
            (r"D:\Anna\a.dll.unknown, D:\Anna\J.Smith", r"D:\<path>, D:\<path>"),
            (r"\\annas-pc\games\x.pak: gone", r"\\<path>\x.pak: gone"),
            ("file:///D:/Anna%20B/x.ini", "file:///D:/<path with spaces>/x.ini"),
            ("open file%3A%2F%2F%2FD%3A%5CAnna%5Cx.ini", r"open file:///D:\<path>\x.ini"),
            ("file://annas-pc/games/x.ini: gone", r"file:\\<path>/x.ini: gone"),
            ("file:///D:/x.ini", "file:///D:/x.ini"),
            ("profile://a/b", "profile://a/b"),
            (r"D:\Anna x=y\secret\a.dll", r"D:\<path with spaces>\a.dll"),
            (r"C:\Users\Zoë Li\AppData\Local\Anna\a.dll", r"<home>\AppData\<path>\a.dll"),
        ] {
            assert_eq!(r.line(input), expected, "{input}");
        }
        assert!(r.folders_told().contains("<game>: on C:, a path with spaces and unusual letters\n"), "{}", r.folders_told());
    }

    /// 2026-12-30. An address of the network stays one where it could be a
    /// version too, and a site's key goes.
    #[test]
    fn addresses_like_versions_and_long_keys_go() {
        let r = redactor();
        assert_eq!(r.line("peer 5.9.1.120, 2.2.2.2:3074"), "peer <address>, <address>:3074");
        assert_eq!(
            r.line("sent to https://a.example/hooks/1/mT9xQ2vLr8KpZ4nWc7Yb1HsD6fGj3RtE5uVa0XoB_iN-qCkMwPzS2hU8y"),
            "sent to https://a.example/hooks/1/<key>"
        );
        assert_eq!(r.line("ghp_a8Kd02mXq7Rt5LvB3nYc9Zw1HsJf6GpE4uTo"), "<key>");
        assert_eq!(r.line("token=d41d8cd98f00b204e9800998ecf8427e"), "token=<private>");
        assert_eq!(r.line(r"D:\Anna\a.dll was read by zoë li@example.com"), r"D:\<path>\a.dll was read by zoë <mail>");
    }

    /// 2026-12-30. No line stops a report, whatever stands beside what in it.
    #[test]
    fn any_line_is_read_to_its_end() {
        let pieces = [
            r"C:\", "D:/", r"\\", "/", ":", "::", "=", " ", " x=", "ë", "İ", "日本", "Zoë Li", "DEV-PC", "@", ".", "%", "%5C", "%3A", "a.dll", "x.İ", "Users", "\u{1b}[0m", "\0", "https://", "?", "\"",
            "<", "1.2.3.4", "2001:db8::1", "bearer ", "token=", "0x12", " (os error ", "'", ",", "Desktop", r"C:\Users\Zoë Li", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5", "userdata", "UNC", "+", "file:",
        ];
        let r = redactor();
        let mut seed = 7u64;
        for _ in 0..40_000 {
            let line: String = (0..9)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    pieces[(seed >> 33) as usize % pieces.len()]
                })
                .collect();
            r.line(&line);
        }
    }

    /// This PC's own names and folders, whatever they are.

    #[test]
    fn this_pcs_own_folders_are_known() {
        let profile = std::env::var("USERPROFILE").unwrap_or_default();
        let home = Path::new(&profile).join("AppData").join("Local").join("mudskipper");
        let r = Redactor::of_this_pc(Path::new(r"D:\Games\Some Game\game.exe"), Some(&home), Path::new(r"D:\Tools"));
        assert_eq!(r.line(r"D:\Games\Some Game\a.dll"), r"<game>\a.dll");
        assert_eq!(r.line(&format!(r"{}\logs", home.display())), r"<mudskipper>\logs");
        assert_eq!(r.line(&format!(r"{profile}\Desktop")), r"<home>\Desktop");
        // No game chosen: no folder, and nothing goes wrong.
        let r = Redactor::of_this_pc(Path::new(""), None, Path::new(""));
        assert_eq!(r.line("all well"), "all well");
    }
}
