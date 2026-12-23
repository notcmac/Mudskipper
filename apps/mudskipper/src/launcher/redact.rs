//! What a copied log or report must not say of its sender: Windows user and
//! computer names, folders, mail and network addresses, passwords and keys
//! (2026-12-22).
//!
//! The behaviour is vodka's (skuza-oss/vodka, v0.9.0, commit de18274,
//! GPL-3.0-or-later, `launcher/src-tauri/src/diagnostics/redact.rs`); written
//! anew here without the regular expressions vodka's needs, which would be a
//! new dependency. Kept otherwise than vodka's:
//!
//! * A secret's name stays and what follows it goes (`token=<private>`),
//!   where vodka hides the whole line.
//! * A path's rest ends where Windows allows no further letter of a name
//!   (`: error 5` stays readable after it).
//! * `1920x1080@60` is no mail address, a file's version no network address.
//! * A web address stays, without what follows its `?`.
//!
//! Hidden rather too much than too little: a folder that is none of the known
//! ones goes to the end of its name whole, file name and all.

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

/// What is to be taken out on this PC, with the game chosen in the launcher.
pub(super) fn this_pc() -> Redactor {
    let game = super::choices::lines(&super::read("launcher.txt")).remove("exe").unwrap_or_default();
    Redactor::of_this_pc(Path::new(&game), super::home().ok().as_deref(), &super::here())
}

/// What to take out of a text on this PC.
pub(super) struct Redactor {
    /// Known folders and what stands for each, the longest first.
    roots: Vec<(String, &'static str)>,
    /// Names and what stands for each.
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
        Self::new(
            vec![
                (of(game.parent()), "<game>"),
                (of(home), "<mudskipper>"),
                (of(Some(here)), "<launcher>"),
                (profile, "<home>"),
                (var("SystemRoot"), "<windows>"),
                (var("ProgramFiles"), "<programs>"),
                (var("ProgramFiles(x86)"), "<programs x86>"),
            ],
            vec![
                (var("USERNAME"), "<user>"),
                (user_folder, "<user>"),
                (var("COMPUTERNAME"), "<computer>"),
                (var("USERDOMAIN"), "<computer>"),
            ],
        )
    }

    fn new(roots: Vec<(String, &'static str)>, names: Vec<(String, &'static str)>) -> Self {
        let mut roots: Vec<_> = roots
            .into_iter()
            .map(|(path, token)| (path.trim_start_matches(r"\\?\").trim_end_matches(['\\', '/']).to_owned(), token))
            // (A drive's root or nothing at all names no folder.)
            .filter(|(path, _)| path.len() > 3)
            .collect();
        roots.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        let names = names.into_iter().filter(|(name, _)| name.chars().count() >= 2).collect();
        Self { roots, names }
    }

    /// `text`, line by line, without what must not be told.
    pub(super) fn text(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let end = line.trim_end_matches(['\r', '\n']).len();
            out.push_str(&self.line(&line[..end]));
            out.push_str(&line[end..]);
        }
        out
    }

    /// One line without what must not be told.
    pub(super) fn line(&self, line: &str) -> String {
        let (line, private) = match private_from(line) {
            Some(at) => (&line[..at], true),
            None => (line, false),
        };
        let mut out = self.folders(line);
        out = mails(&out);
        out = addresses(&out);
        for (name, token) in &self.names {
            out = crate::ziplogs::replace_word(&out, name, token);
        }
        if private {
            out.push_str("<private>");
        }
        out
    }

    /// `line` with the known folders named by what they are and every other
    /// path hidden.
    fn folders(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut at = 0;
        while let Some(c) = line[at..].chars().next() {
            let before = line[..at].chars().next_back();
            let rest = &line[at..];
            if let Some(len) = web_address(before, rest) {
                let url = &rest[..len];
                match url.split_once('?') {
                    Some((page, _)) => {
                        out.push_str(page);
                        out.push_str("?<private>");
                    }
                    None => out.push_str(url),
                }
                at += len;
            } else if let Some(path) = path_at(before, rest) {
                if let Some((len, token)) = self.roots.iter().find_map(|(root, token)| Some((begins_with(path.rest, root)?, *token))) {
                    out.push_str(token);
                    at += path.prefix + len;
                } else {
                    out.push_str("<path>");
                    at += path.prefix + path_len(path.rest, path.network);
                }
            } else if let Some((folder, len)) = profile_at(before, rest) {
                // (A folder of profiles anywhere: below a known folder, or
                // with nothing before it.)
                out.push_str(&rest[..folder]);
                out.push_str("<user>");
                at += len;
            } else {
                out.push(c);
                at += c.len_utf8();
            }
        }
        out
    }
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
    let lower = line.to_ascii_lowercase();
    let named = |word_at: usize, name: &str| {
        let before = lower[..word_at].chars().next_back();
        // (`cmac_hle::modules::user: ...` is a log's own name for a file.)
        let begins = before.is_none_or(|c| !word(c) && c != ':');
        // (`host` alone, as vodka: "the host: ..." is a word of the logs too,
        // but nothing after it is worth a computer's name.)
        let rest = &lower[word_at + name.len()..];
        let gap = rest.len() - rest.trim_start_matches([' ', '"', '\'']).len();
        let value = rest[gap..].strip_prefix([':', '='])?;
        (begins && !value.starts_with(':') && !value.trim_start().is_empty()).then_some(word_at + name.len() + gap + 1)
    };
    let mut first: Option<usize> = None;
    let mut found = |at: usize| first = Some(first.map_or(at, |f| f.min(at)));
    for name in PRIVATE {
        for (word_at, _) in lower.match_indices(name) {
            if let Some(at) = named(word_at, name) {
                found(at);
                break;
            }
        }
    }
    for (word_at, name) in lower.match_indices("bearer ") {
        if !lower[..word_at].ends_with(word) {
            found(word_at + name.len());
            break;
        }
    }
    first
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
            ':' => !network && at > 1 && !chars.peek().is_some_and(|&(_, next)| separator(next)),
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

/// A profile's folder at `rest` (`Users\<name>`): how long the part before
/// the name is, and how long all of it.
fn profile_at(before: Option<char>, rest: &str) -> Option<(usize, usize)> {
    if before.is_some_and(word) {
        return None;
    }
    ["users", "documents and settings"].iter().find_map(|folder| {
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
fn addresses(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        let before = line[..at].chars().next_back();
        let len = v6_at(before, &line[at..]).or_else(|| v4_at(&line[..at], &line[at..]));
        if let Some(len) = len {
            out.push_str("<address>");
            at += len;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

/// How long the IPv4 address at `rest` is. (Four numbers of a file's version
/// are none: they follow `v`, `version` or `driver`.)
fn v4_at(before: &str, rest: &str) -> Option<usize> {
    if !rest.starts_with(|c: char| c.is_ascii_digit()) || before.ends_with(|c: char| word(c) || c == '.') {
        return None;
    }
    let len = rest.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
    let number = rest[..len].trim_end_matches('.');
    if rest[number.len()..].starts_with(word) || number.parse::<Ipv4Addr>().is_err() {
        return None;
    }
    let lead = before.trim_end_matches([' ', '=', ':', '(', '"']).to_ascii_lowercase();
    let version = ["version", "driver", "ver", "build", "release", "sdk"].iter().any(|w| lead.ends_with(w));
    (!version).then_some(number.len())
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

    /// vodka's `longest_match_mixed_case_verbatim_unc_and_unicode`.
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
            (r"C:\Users\Zoë Li: not found", "<home>: not found"),
            (r"C:\Users\Zoë Li and C:\Users\Zoë Li\x", r"<home> and <home>\x"),
            (r#"game="C:\Users\Zoë Li\My Game" ok"#, r#"game="<game>" ok"#),
        ] {
            assert_eq!(r.line(input), expected, "{input}");
        }
    }

    /// vodka's `remove_unknown_roots_names_network_addresses_and_secrets`.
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
        assert_eq!(r.line(r"copied D:\Old Games\a: error 5"), "copied <path>: error 5");
        assert_eq!(r.line("token = abc"), "token =<private>");
    }

    /// vodka's `redact_ipv6_addresses_without_hiding_diagnostic_context`.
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

    /// vodka's `preserve_module_paths_timestamps_and_other_colon_separated_values`,
    /// and what this launcher's logs have.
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
            "reading 12/48 files, 3/4 done",
        ] {
            assert_eq!(r.line(line), line);
        }
        let two = "cmac: one\r\n[10:00:00] two\n";
        assert_eq!(r.text(two), two, "the line ends stay");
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
