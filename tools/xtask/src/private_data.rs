//! What a public repository must not hold: private data and local working
//! files. The second half of `cargo xtask policy` (docs/asset-policy.md).
//!
//! Four things are looked for by their shape: mail addresses, Windows user
//! folders, a developer's local working files, and links that accept reports.
//! Single words (a name, a title) can not be written here without publishing
//! them, so they come from a file outside the repository ([`WORDS_VAR`]).
//!
//! A finding names the file, the line and the kind, never the text itself:
//! the check's output may be public too.

use std::path::Path;

use anyhow::{Context, Result, ensure};

/// Names a text file outside the repository with one word or phrase a line;
/// empty lines and lines that start with `#` are skipped.
pub const WORDS_VAR: &str = "MUD_POLICY_WORDS";

/// Local working files of a developer's tools, by name, in any folder.
const LOCAL_FILES: &[&str] = &["claude.md", "agents.md"];
const LOCAL_FOLDERS: &[&str] = &[".claude"];

/// Files that name people on purpose: a licence or credit text keeps the
/// addresses its authors put in it.
const CREDIT_NAMES: &[&str] = &["license", "copying", "authors", "credits", "notices"];
/// Other projects' sources, kept as they were published, credit lines included.
const CREDIT_FOLDERS: &[&str] = &["nvidia/cmac/third-party/"];

/// Domains that belong to nobody (RFC 2606 and 6761), and the last one:
/// `target@source.word` is how the engine's capture notation is explained.
const NOBODYS_DOMAINS: &[&str] = &[
    "example", "invalid", "test", "example.com", "example.net", "example.org", "source.word",
];

/// Windows' own folders under `Users`, and the made-up people of our tests.
/// A real person who shares one of these names is not found this way; the
/// extra list is for that.
const EXAMPLE_USERS: &[&str] = &[
    "public", "default", "all", "user", "username", "name", "you", "player", "someone",
    "someone-else", "somebody", "example", "private", "builder", "mudskipper", "a", "j", "u", "x",
    "alice", "anna", "anna.smith", "bob", "jane", "other.person", "pat", "pat.old", "patrick",
    "smith", "tést-user", "zoe", "zoë", "张伟",
];

/// The one file that holds the link of the team's channel on purpose: the launcher sends problem
/// reports there in builds without a report server.
const REPORT_LINK_FILE: &str = "apps/mudskipper/assets/report-link.txt";

/// A real report link's number is far longer; the tests use `1`.
const LINK_NUMBER_DIGITS: usize = 6;

/// One word of the extra list with the line it stands on there.
pub type Word = (usize, String);

/// The extra list, or `None` when [`WORDS_VAR`] is not set. A list that is
/// named but can not be used is an error: the check would miss its words.
pub fn extra_words(root: &Path) -> Result<Option<Vec<Word>>> {
    let Some(file) = std::env::var_os(WORDS_VAR).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let file = std::fs::canonicalize(&file)
        .with_context(|| format!("{WORDS_VAR} names a file that can not be opened"))?;
    ensure!(
        !file.starts_with(std::fs::canonicalize(root)?),
        "{WORDS_VAR} names a file inside the repository; keep the list outside it"
    );
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("reading the list {WORDS_VAR} names"))?;
    Ok(Some(parse_words(&text)))
}

fn parse_words(text: &str) -> Vec<Word> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim().to_lowercase()))
        .filter(|(_, word)| !word.is_empty() && !word.starts_with('#'))
        .collect()
}

/// All findings in one file, each starting with the line it is on. Pure, for
/// testing. Binary files are judged by their path alone.
pub fn check(path: &str, content: &[u8], words: &[Word]) -> Vec<String> {
    let mut found = Vec::new();
    let lower_path = path.to_lowercase();
    if is_local_file(&lower_path) {
        found.push(" a developer's local working file".to_owned());
    }
    for (number, _) in words.iter().filter(|(_, word)| lower_path.contains(word)) {
        found.push(format!(" the path holds the word on line {number} of the extra list"));
    }
    if content.contains(&0) {
        return found;
    }
    let credits = is_credit_text(&lower_path);
    for (i, line) in String::from_utf8_lossy(content).lines().enumerate() {
        let line_number = i + 1;
        // Keeps every byte's place, which `to_lowercase` does not.
        let ascii_lower = line.to_ascii_lowercase();
        if !credits && has_mail_address(&ascii_lower) {
            found.push(format!("{line_number}: a mail address"));
        }
        if has_user_folder(&ascii_lower) {
            found.push(format!("{line_number}: a Windows user folder with a name"));
        }
        if path != REPORT_LINK_FILE && has_report_link(&ascii_lower) {
            found.push(format!("{line_number}: a link that accepts reports"));
        }
        if !words.is_empty() {
            let lower = line.to_lowercase();
            for (number, _) in words.iter().filter(|(_, word)| lower.contains(word)) {
                found.push(format!(
                    "{line_number}: the word on line {number} of the extra list"
                ));
            }
        }
    }
    found
}

fn is_local_file(lower_path: &str) -> bool {
    let (folders, name) = lower_path.rsplit_once('/').unwrap_or(("", lower_path));
    LOCAL_FILES.contains(&name) || folders.split('/').any(|f| LOCAL_FOLDERS.contains(&f))
}

fn is_credit_text(lower_path: &str) -> bool {
    let name = lower_path.rsplit('/').next().unwrap_or(lower_path);
    let stem = name.split(['.', '-']).next().unwrap_or(name);
    CREDIT_NAMES.contains(&stem) || CREDIT_FOLDERS.iter().any(|f| lower_path.starts_with(f))
}

fn has_mail_address(line: &str) -> bool {
    line.match_indices('@').any(|(at, _)| {
        let before = &line[..at];
        let start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "._%+-".contains(c)))
            .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        let local = before[start..].trim_start_matches('.');
        let after = &line[at + 1..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || ".-".contains(c)))
            .unwrap_or(after.len());
        let domain = after[..end].trim_end_matches(['.', '-']);
        let Some((rest, top)) = domain.rsplit_once('.') else {
            return false;
        };
        !local.is_empty()
            && rest.split('.').all(|label| !label.is_empty())
            && top.len() >= 2
            && top.bytes().all(|b| b.is_ascii_alphabetic())
            && !is_public_address(local, domain)
    })
}

/// An address that reaches nobody: a noreply one, or an example's.
fn is_public_address(local: &str, domain: &str) -> bool {
    matches!(local, "noreply" | "no-reply")
        || domain == "users.noreply.github.com"
        || NOBODYS_DOMAINS.iter().any(|d| {
            domain
                .strip_suffix(d)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

/// Whether `before` ends in a drive as Git Bash or WSL writes one, `/c` or
/// `/mnt/c`, where a path begins (not a web address's folder).
fn ends_in_a_mounted_drive(before: &str) -> bool {
    let root = before
        .strip_suffix(|c: char| c.is_ascii_alphabetic())
        .and_then(|b| b.strip_suffix('/'));
    root.is_some_and(|root| {
        let root = root.strip_suffix("/mnt").unwrap_or(root);
        !root.ends_with(|c: char| c.is_alphanumeric() || "._-/\\>}%".contains(c))
    })
}

/// `C:\Users\<name>` with any drive, slash and number of slashes (a path in
/// a string literal has two), and the same folder below `/c` or `/mnt/c`.
fn has_user_folder(line: &str) -> bool {
    line.match_indices("users").any(|(at, word)| {
        let drive = line[..at].trim_end_matches(['\\', '/']);
        let after = &line[at + word.len()..];
        let name = after.trim_start_matches(['\\', '/']);
        let on_a_drive = drive.len() < at
            && (ends_in_a_mounted_drive(drive)
                || drive
                    .strip_suffix(':')
                    .is_some_and(|d| d.ends_with(|c: char| c.is_ascii_alphabetic())));
        if !on_a_drive || name.len() == after.len() {
            return false;
        }
        let end = name
            .find(|c: char| !(c.is_alphanumeric() || "._-".contains(c)))
            .unwrap_or(name.len());
        // Nothing left is a placeholder: `<name>`, `%USERNAME%`, `{user}`.
        let name = name[..end].trim_end_matches('.').to_lowercase();
        !name.is_empty() && !EXAMPLE_USERS.contains(&name.as_str())
    })
}

/// `discord.com/api/webhooks/<number>/...`: whoever has it can post there.
fn has_report_link(line: &str) -> bool {
    line.match_indices("webhooks").any(|(at, word)| {
        let before = line[..at].trim_end_matches(['\\', '/']);
        let after = line[at + word.len()..].trim_start_matches(['\\', '/']);
        before.ends_with("api")
            && after.bytes().take_while(u8::is_ascii_digit).count() >= LINK_NUMBER_DIGITS
    })
}

#[cfg(test)]
mod tests {
    use super::{check, parse_words};

    // Every forbidden text here is put together at run time: this file is
    // checked like any other.

    fn findings(text: &str) -> Vec<String> {
        check("docs/x.md", text.as_bytes(), &[])
    }

    #[test]
    fn a_private_mail_address_is_found() {
        let mail = |local: &str, domain: &str| format!("one\nwrite to <{local}@{domain}>.\n");
        assert_eq!(findings(&mail("jo.doe", "mail.net")), ["2: a mail address"]);
        assert_eq!(findings(&mail("JO+x", "Mail.Co.UK")).len(), 1);
        assert_eq!(findings(&mail("jo", "notexample.com")).len(), 1);
        for (local, domain) in [
            ("noreply", "github.com"),
            ("1234+jo", "users.noreply.github.com"),
            ("jo", "example.com"),
            ("jo", "a.example"),
        ] {
            assert_eq!(findings(&mail(local, domain)), [""; 0], "{local} {domain}");
        }
        for text in ["@notcmac", "Zoë@", "uses: actions/checkout@v4", "a@b", "x@1.2.3", "a @media.b"] {
            assert_eq!(findings(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn licence_and_credit_texts_keep_their_addresses() {
        let text = format!("Jo Doe <jo@{}>\n", "mail.net");
        for path in [
            "LICENSE",
            "LICENSE-MIT",
            "CREDITS.md",
            "nvidia/cmac/crates/x/NOTICES.txt",
            "nvidia/cmac/third-party/x/a.h",
        ] {
            assert!(check(path, text.as_bytes(), &[]).is_empty(), "{path}");
        }
        assert_eq!(check("src/licenses.rs", text.as_bytes(), &[]).len(), 1);
    }

    #[test]
    fn a_named_user_folder_is_found() {
        for path in [r"C:\Users\", r"d:\\users\\", "C:/Users/", r"\nC:\Users\", "/c/Users/", "\"/d/users/", "/mnt/c/Users/", "HOME=/c/Users/"] {
            assert_eq!(
                findings(&format!("see {path}jdoe7/file")),
                ["1: a Windows user folder with a name"],
                "{path}"
            );
            for name in ["Public", "<name>", "%USERNAME%", "{user}", "Player", "", "ZOË", "Pat."] {
                assert_eq!(findings(&format!("see {path}{name}")), [""; 0], "{path}{name}");
            }
        }
        assert_eq!(findings("/users/jdoe7, C:\\Users, C:\\Userspace\\jdoe7"), [""; 0]);
        let web = "example.com/c/users/jdoe7, /api/c/users/jdoe7, /c/users, /c/userspace/jdoe7, /mnt/users/jdoe7";
        assert_eq!(findings(web), [""; 0]);
    }

    #[test]
    fn a_link_that_accepts_reports_is_found() {
        let link = |rest: &str| format!("https://discord.com/api/{}/{rest}", "webhooks");
        assert_eq!(
            findings(&link("123456789012345678/abc")),
            ["1: a link that accepts reports"]
        );
        assert_eq!(check(super::REPORT_LINK_FILE, link("123456789012345678/abc").as_bytes(), &[]), [""; 0]);
        assert_eq!(findings(&link("1/x")), [""; 0]);
        assert_eq!(findings(&link("<id>/<token>")), [""; 0]);
    }

    #[test]
    fn local_working_files_are_found_in_any_folder() {
        for path in ["CLAUDE.md", "docs/agents.md", ".claude/settings.json", "a/.claude/b/c.md"] {
            assert_eq!(check(path, b"x", &[]).len(), 1, "{path}");
        }
        for path in ["docs/user-agents.md", "src/agents.rs"] {
            assert!(check(path, b"x", &[]).is_empty(), "{path}");
        }
    }

    #[test]
    fn words_of_the_extra_list_are_found_and_not_repeated() {
        let words = parse_words("\u{feff}# names\n\n  Blue Heron \nÉtoile\n");
        assert_eq!(words, [(3, "blue heron".to_owned()), (4, "étoile".to_owned())]);
        let found = check("img/ÉTOILE.md", b"first\nthe BLUE HERON7\n", &words);
        assert_eq!(
            found,
            [
                " the path holds the word on line 4 of the extra list",
                "2: the word on line 3 of the extra list"
            ]
        );
        assert!(check("a.md", b"blue\nheron", &words).is_empty());
    }

    #[test]
    fn a_binary_file_is_judged_by_its_path() {
        let blob = format!("\0jo@{}", "mail.net");
        assert!(check("bin/a.dll", blob.as_bytes(), &[]).is_empty());
        assert_eq!(check(".claude/a.dll", blob.as_bytes(), &[]).len(), 1);
    }
}
