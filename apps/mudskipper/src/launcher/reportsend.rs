//! Sending a problem report by itself (2026-12-26): it goes straight in, guarded against spam, slurs and
//! illegal links.
//!
//! "Report a problem" makes one zip (`crate::ziplogs::bug_report`). Where this launcher knows an address to send it to, the box has "Send" and the zip
//! goes there; nothing goes anywhere without that press. Without an address, or where sending fails, the zip is copied for the player to paste.
//!
//! **The address**: the file `report-address.txt` in the launcher's folder, for the PC it lies on alone; else the team's report server, named at build
//! time (`MUD_REPORT_URL`); else the team's own channel (`assets/report-link.txt`), so that testers can send without anything set up. A build that names
//! the server does not hold the channel's link. Whoever has that link can post past every check here: make a new one in Discord when that happens.
//! No address goes into a zip or a log.
//!
//! **What is checked** before anything goes: links are taken out of the player's words ([`clean`]), slurs are refused ([`rude`]), one report in ten minutes
//! and three a day ([`due`]), the same words once ([`again`]). Nobody is called by it (`allowed_mentions`). The files are the launcher's own zip. The
//! server has to check all of it again: what runs on somebody's PC can be changed there.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use super::redact::{self, Redactor};

/// Between two reports, and how many go in a day.
const APART: u64 = 10 * 60;
const DAY: u64 = 24 * 60 * 60;
const A_DAY: usize = 3;
/// The player's words in the message (Discord's own limit is 2,000 signs for all of it).
const WORDS: usize = 1500;
/// Discord takes files of 10 MB; the zip is made for 8.
const MOST: usize = 10_000_000;
const ADDRESS_FILE: &str = "report-address.txt";
const SENT_FILE: &str = "reports-sent.txt";
const REMOVED: &str = "[link removed]";

/// The words nobody may send, as [`mark`]s of them: this file is public. In front of each how it counts: `w` the whole word, `s` a word that begins so,
/// `a` anywhere in one.
const BLOCKED: &str = include_str!("../../assets/blocked-words.txt");

fn home() -> Option<std::path::PathBuf> {
    mudskipper_core::config::user_dir()
}

/// An address as host and path: HTTPS alone, no name or password in it, nothing a header could be broken with.
fn parts(address: &str) -> Option<(&str, &str)> {
    let (host, path) = address.trim().strip_prefix("https://")?.split_once('/')?;
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_graphic());
    (host.contains('.') && plain(host) && !host.contains(['@', ':']) && plain(path)).then_some((host, path))
}

fn is_discord(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ["discord.com", "discordapp.com", "discord.gg"].iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|front| front.ends_with('.')))
}

/// The server this program was built with, if it may be used: a webhook of Discord's is none.
fn built_in(named: Option<&str>) -> Option<String> {
    let address = named?.trim();
    (!is_discord(parts(address)?.0)).then(|| address.to_owned())
}

fn address() -> Option<String> {
    let own = home().and_then(|h| std::fs::read_to_string(h.join(ADDRESS_FILE)).ok()).map(|t| t.trim().to_owned()).filter(|a| parts(a).is_some());
    own.or_else(|| built_in(option_env!("MUD_REPORT_URL"))).or_else(|| channel(CHANNEL))
}

/// The link of the team's channel, in builds without a report server.
const CHANNEL: Option<&str> = match option_env!("MUD_REPORT_URL") {
    Some(_) => None,
    None => Some(include_str!("../../assets/report-link.txt")),
};

fn channel(named: Option<&str>) -> Option<String> {
    named.map(str::trim).filter(|a| parts(a).is_some()).map(str::to_owned)
}

/// Whether a report can go by itself from here.
pub(super) fn available() -> bool {
    address().is_some()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// When reports went, and the [`mark`] of their words.
fn sent() -> Vec<(u64, u64)> {
    let text = home().and_then(|h| std::fs::read_to_string(h.join(SENT_FILE)).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(at, words)| Some((at.parse().ok()?, u64::from_str_radix(words, 16).ok()?))).collect()
}

fn due(sent: &[(u64, u64)], now: u64) -> bool {
    let within = |time: u64| sent.iter().filter(|(at, _)| *at <= now && now - at < time).count();
    within(APART) == 0 && within(DAY) < A_DAY
}

/// Whether another one may go now.
pub(super) fn may_send() -> bool {
    due(&sent(), now())
}

/// The same words went already (none at all are not the same as none).
pub(super) fn again(words: &str) -> bool {
    let words = clean(words);
    !words.is_empty() && sent().iter().any(|(_, w)| *w == mark(&words.to_lowercase()))
}

/// FNV-1a, 64 bits: names a word without saying it.
fn mark(word: &str) -> u64 {
    word.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The words with every link taken out, no signs that only steer, and not too long.
pub(super) fn clean(words: &str) -> String {
    short(&cleaned(words))
}

fn short(words: &str) -> String {
    words.chars().take(WORDS).collect()
}

/// [`clean`], as long as it is.
fn cleaned(words: &str) -> String {
    let mut out = String::new();
    for (n, line) in words.lines().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        for (k, word) in line.split([' ', '\t']).enumerate() {
            if k > 0 {
                out.push(' ');
            }
            if is_link(word) { out.push_str(REMOVED) } else { out.extend(word.chars().filter(|c| !c.is_control() && !is_unseen(*c))) }
        }
    }
    out.trim().to_owned()
}

/// The player's words as a report has them, sent and in its file: [`clean`], and without what the
/// diagnostics do not tell of this PC either (names, folders, addresses, passwords).
pub(super) fn told(words: &str) -> String {
    told_by(words, &redact::this_pc())
}

fn told_by(words: &str, redactor: &Redactor) -> String {
    // (Cleaned first: a sign that shows nothing hides a name from the look for it. Shortened last,
    // 2026-12-31: a name cut in two is not known any more.)
    short(&redactor.text(&cleaned(words)))
}

/// Signs that show nothing or turn the text around: with them a link or a word hides from a look at it.
fn is_unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// The ends of names on the web that are likely in a chat; `cmac.exe` or `settings.ini` is none.
const WEB: [&str; 44] = [
    "com", "net", "org", "io", "gg", "ru", "cn", "xyz", "co", "me", "tv", "info", "biz", "top", "site", "online", "shop", "app", "dev", "link", "club",
    "live", "pro", "uk", "de", "fr", "es", "pl", "br", "tr", "tw", "to", "ly", "cc", "su", "ws", "tk", "ml", "ga", "cf", "gift", "store", "vip", "onion",
];

fn is_link(word: &str) -> bool {
    let word: String = word.chars().filter(|c| !is_unseen(*c)).flat_map(char::to_lowercase).collect();
    if word.contains("://") || word.contains("www.") || word.contains("discord.gg") || word.contains("](") {
        return true;
    }
    word.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))).any(|name| {
        let mut ends = name.trim_matches('.').rsplit('.');
        let end = ends.next().unwrap_or_default();
        WEB.contains(&end) && ends.next().is_some_and(|before| before.len() > 1 && before.bytes().any(|b| b.is_ascii_alphabetic()))
    })
}

/// A sign as the plain letter it stands for: accents off, and the usual tricks (`4` for a, `$` for s, letters of another alphabet that look the same).
fn plain(c: char) -> char {
    match c {
        '4' | '@' | 'à'..='å' | 'ą' | 'а' => 'a',
        '8' => 'b',
        'ç' | 'ć' | 'č' | 'с' => 'c',
        '3' | '€' | 'è'..='ë' | 'ę' | 'ě' | 'е' | 'ё' => 'e',
        'ğ' | '9' => 'g',
        '1' | '!' | '|' | 'ì'..='ï' | 'ı' | 'і' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' => 'n',
        '0' | 'ò'..='ö' | 'ø' | 'ő' | 'о' => 'o',
        'р' => 'p',
        '5' | '$' | 'ś' | 'ş' | 'š' => 's',
        '7' => 't',
        'ù'..='ü' | 'ű' => 'u',
        'х' => 'x',
        'ý' | 'ÿ' | 'у' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// `word` with every sign that comes more than twice in a row there `keep` times.
fn shorter(word: &[char], keep: usize) -> Vec<char> {
    let mut out = Vec::with_capacity(word.len());
    for run in word.chunk_by(|a, b| a == b) {
        out.extend(run.iter().take(if run.len() > 2 { keep } else { 2 }));
    }
    out
}

/// Whether the player's words have a slur in them, in any of the launcher's languages and the usual disguises. No list has them all.
pub(super) fn rude(words: &str) -> bool {
    static LIST: std::sync::LazyLock<std::collections::HashMap<u64, u8>> = std::sync::LazyLock::new(|| {
        BLOCKED.lines().filter_map(|l| l.split_once(' ')).filter_map(|(how, word)| Some((u64::from_str_radix(word.trim(), 16).ok()?, how.bytes().next()?))).collect()
    });
    const LONGEST: usize = 16;
    let hit = |word: &[char]| {
        (0..word.len()).any(|from| {
            (from + 2..=word.len().min(from + LONGEST)).any(|to| {
                let part: String = word[from..to].iter().collect();
                match LIST.get(&mark(&part)) {
                    Some(b'a') => true,
                    Some(b's') => from == 0,
                    Some(_) => from == 0 && to == word.len(),
                    None => false,
                }
            })
        })
    };
    let lower: Vec<char> = words.chars().filter(|c| !is_unseen(*c)).flat_map(char::to_lowercase).collect();
    let sign = |c: &char| matches!(c, '@' | '$' | '!' | '|' | '€');
    let mut all: Vec<Vec<char>> = lower.split(|c| !(c.is_alphanumeric() || sign(c))).filter(|w| !w.is_empty()).map(<[char]>::to_vec).collect();
    // Letters one by one ("a b c"): as one word too.
    let single: Vec<Vec<char>> = all.chunk_by(|a, b| a.len() == 1 && b.len() == 1).filter(|run| run.len() > 2).map(|run| run.concat()).collect();
    all.extend(single);
    all.iter().any(|word| {
        let from = word.iter().position(|c| !sign(c)).unwrap_or(0);
        let to = word.iter().rposition(|c| !sign(c)).map_or(word.len(), |n| n + 1);
        [&word[..], &word[from..to]].into_iter().any(|word| {
            let as_plain: Vec<char> = word.iter().map(|c| plain(*c)).collect();
            [word, &as_plain].into_iter().any(|w| hit(&shorter(w, 2)) || hit(&shorter(w, 1)))
        })
    })
}

/// A text between quotes in JSON.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

/// The PC a report comes from: whether it is one of NVIDIA's or AMD's side has to be plain at a glance (2026-12-26), for the two are looked
/// after by different people. It goes by the card the game runs on and never by the processor.
pub(super) struct Origin {
    vendor: Option<u32>,
    card: String,
    memory: u64,
    cpu: String,
    ram: Option<u64>,
}

impl Origin {
    pub(super) fn this_pc() -> Origin {
        let pc = super::pc::pc();
        let (vendor, card, memory) = pc.card.clone().map_or((None, String::new(), 0), |(vendor, name, memory)| (Some(vendor), name, memory));
        Origin { vendor, card, memory, cpu: pc.cpu_name.clone(), ram: pc.ram }
    }

    /// The side's mark and name.
    fn side(&self) -> &'static str {
        match self.vendor.map(super::pc::card_maker) {
            Some("NVIDIA") => "\u{1f7e2} NVIDIA",
            Some("AMD") => "\u{1f534} AMD",
            Some("Intel") => "\u{1f535} Intel",
            _ => "\u{26aa} Unknown card",
        }
    }

    /// The card without its maker's name: `RTX 5070 Ti`.
    fn short(&self) -> String {
        let mut name = self.card.trim();
        for front in ["NVIDIA ", "AMD ", "GeForce ", "Radeon "] {
            name = name.strip_prefix(front).unwrap_or(name);
        }
        name.chars().take(26).collect()
    }
}

/// The message above the file.
fn message(words: &str, from: &Origin) -> String {
    let words = clean(words);
    let said = if words.is_empty() { "(nothing written)".to_owned() } else { words.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n") };
    let gb = |bytes: u64| (bytes as f64 / (1u64 << 30) as f64).round();
    let card = if from.card.trim().is_empty() { "not found".to_owned() } else { format!("{}, {} GB", from.card.trim(), gb(from.memory)) };
    // (Without the processor's maker: "AMD" stands in a report of a card of AMD's and nowhere else.)
    let cpu = from.cpu.trim();
    let cpu = cpu.strip_prefix("AMD ").unwrap_or(cpu).trim_end_matches(" Processor");
    let ram = from.ram.map_or_else(String::new, |ram| format!(", {} GB RAM", gb(ram)));
    format!("# {}\n**Card:** {card}\n**PC:** {cpu}{ram}\n**Mudskipper:** {}\n**What happened:**\n{said}", from.side(), env!("CARGO_PKG_VERSION")).chars().take(1990).collect()
}

/// What the report's post is called in a forum: the side, the card, and the first of the player's words. (Discord takes 100 signs.)
fn title(words: &str, from: &Origin) -> String {
    let words = clean(words).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut said: String = words.chars().take(48).collect();
    if said.len() < words.len() {
        said.push_str("...");
    }
    let said = if said.is_empty() { "nothing written".to_owned() } else { said };
    [from.side().to_owned(), from.short(), said].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" | ")
}
/// The form with the message and the zip, as Discord's webhooks and our server take it. `title`: of a new post in a forum (2026-12-26, the team's channel
/// is one, and Discord refuses a message without it there with code 220001; and one with it in any other channel, [`NO_FORUM`]).
fn form(message: &str, title: Option<&str>, name: &str, zip: &[u8], line: &str) -> Vec<u8> {
    let title = title.map_or_else(String::new, |t| format!("\"thread_name\":{},", quoted(t)));
    let json = format!("{{{title}\"content\":{},\"allowed_mentions\":{{\"parse\":[]}},\"flags\":4}}", quoted(message));
    let mut out = format!(
        "--{line}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{json}\r\n--{line}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"{name}\"\r\nContent-Type: application/zip\r\n\r\n"
    )
    .into_bytes();
    out.extend_from_slice(zip);
    out.extend_from_slice(format!("\r\n--{line}--\r\n").as_bytes());
    out
}

/// The message and the title of a report with the player's `words`.
fn post_of(words: &str, from: &Origin, redactor: &Redactor) -> (String, String) {
    let words = told_by(words, redactor);
    (message(&words, from), title(&words, from))
}

/// Sends the report and keeps that it went. `words`: as they were written ([`again`] knows them so); what goes out is [`told`]. Not on the window's thread. An error never says the address.
pub(super) fn send(zip: &Path, words: &str, from: &Origin) -> Result<()> {
    let address = address().context("there is no address to send it to")?;
    ensure!(may_send() && !again(words) && !rude(words), "it may not be sent now");
    let bytes = std::fs::read(zip).context("the report's file could not be read")?;
    ensure!(bytes.len() <= MOST, "the report is too large to send ({} MB)", bytes.len() / 1_000_000);
    let name: String = zip.file_name().unwrap_or_default().to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect();
    let (message, title) = post_of(words, from, &redact::this_pc());
    hand_over(&address, &message, &title, &name, &bytes)?;
    let mut all = sent();
    all.push((now(), mark(&clean(words).to_lowercase())));
    let first = all.len().saturating_sub(20);
    if let Some(home) = home() {
        let _ = std::fs::write(home.join(SENT_FILE), all[first..].iter().map(|(at, w)| format!("{at} {w:016x}\n")).collect::<String>());
    }
    Ok(())
}

/// Posts it at the address: in a forum under `title`, else as a plain message.
fn hand_over(address: &str, message: &str, title: &str, name: &str, bytes: &[u8]) -> Result<()> {
    let (host, path) = parts(address).context("the address to send it to cannot be used")?;
    let line = format!("mudskipper-report-{:x}-{:x}", now(), std::process::id());
    // (Discord then answers once the message stands in the channel, and not before.)
    let wait = if !is_discord(host) { "" } else if path.contains('?') { "&wait=true" } else { "?wait=true" };
    let to = format!("/{path}{wait}");
    let mut answer = post(host, &to, &line, &form(message, Some(title), name, bytes, &line))?;
    if answer.0 == 400 && answer.1.contains(NO_FORUM) {
        answer = post(host, &to, &line, &form(message, None, name, bytes, &line))?;
    }
    match answer {
        (200..=299, _) => Ok(()),
        (429, _) => bail!("too many reports are coming in just now (HTTP 429)"),
        (status, said) => bail!("{host} did not take it (HTTP {status}): {said}"),
    }
}

struct Handle(*mut std::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a handle of WinHTTP's, closed once.
            unsafe { windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
        }
    }
}

/// Discord's code for a post with a title in a channel that is no forum.
const NO_FORUM: &str = "220003";

/// POST of a form over HTTPS: the status that came back, and the beginning of what was said with it. Redirects are not followed: a report goes where it
/// was sent or nowhere.
fn post(host: &str, path: &str, line: &str, body: &[u8]) -> Result<(u32, String)> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::*;
    let error = || {
        // SAFETY: no arguments.
        unsafe { GetLastError() }
    };
    let wide = super::wide;
    let agent = wide(&format!("Mudskipper-Launcher/{}", env!("CARGO_PKG_VERSION")));
    // SAFETY: NUL-terminated texts; the system's proxy.
    let session = Handle(unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0) });
    ensure!(!session.0.is_null(), "WinHTTP could not start (Windows error {})", error());
    // SAFETY: our session; milliseconds.
    unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 60_000, 60_000) };
    let host_w = wide(host);
    // SAFETY: our session and a NUL-terminated host.
    let connect = Handle(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) });
    ensure!(!connect.0.is_null(), "{host} could not be reached (Windows error {})", error());
    let (verb, object) = (wide("POST"), wide(path));
    // SAFETY: our connection and NUL-terminated texts.
    let request = Handle(unsafe { WinHttpOpenRequest(connect.0, verb.as_ptr(), object.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE) });
    ensure!(!request.0.is_null(), "{host} could not be asked (Windows error {})", error());
    let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    // SAFETY: our request; the value and its size are ours.
    let kept = unsafe { WinHttpSetOption(request.0, WINHTTP_OPTION_REDIRECT_POLICY, (&raw const never).cast(), size_of::<u32>() as u32) };
    ensure!(kept != 0, "{host} could not be asked safely (Windows error {})", error());
    let headers = wide(&format!("Content-Type: multipart/form-data; boundary={line}"));
    let size = u32::try_from(body.len()).context("the report is too large")?;
    // SAFETY: our request; the headers NUL-terminated (length -1 says so); the body outlives the call.
    let sent = unsafe { WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, body.as_ptr().cast(), size, size, 0) != 0 && WinHttpReceiveResponse(request.0, null_mut()) != 0 };
    ensure!(sent, "{host} could not be reached (Windows error {})", error());
    let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: our request; the value and its size are ours.
    unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), (&raw mut status).cast(), &mut size, null_mut()) };
    let (mut said, mut read) = ([0u8; 300], 0u32);
    // SAFETY: our request; a buffer of that length.
    unsafe { WinHttpReadData(request.0, said.as_mut_ptr().cast(), said.len() as u32, &mut read) };
    let said = String::from_utf8_lossy(&said[..(read as usize).min(said.len())]).chars().filter(|c| !c.is_control()).collect();
    Ok((status, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhook_is_never_built_in() {
        assert_eq!(built_in(Some("https://discord.com/api/webhooks/1/x")), None);
        assert_eq!(built_in(Some("https://ptb.discord.com/api/webhooks/1/x")), None);
        assert_eq!(built_in(Some("http://reports.example.org/new")), None);
        assert_eq!(built_in(None), None);
        assert_eq!(built_in(Some(" https://reports.example.org/new ")).as_deref(), Some("https://reports.example.org/new"));
        assert!(!is_discord("notdiscord.com") && is_discord("Discord.com"));
        if let Some(named) = option_env!("MUD_REPORT_URL") {
            assert!(!named.contains("discord"), "this build names a Discord address");
        }
    }

    #[test]
    fn without_a_server_reports_go_to_the_teams_channel() {
        assert_eq!(channel(Some(" https://discord.com/api/webhooks/1/x\r\n")).as_deref(), Some("https://discord.com/api/webhooks/1/x"));
        assert_eq!(channel(Some("http://discord.com/api/webhooks/1/x")), None);
        assert_eq!((channel(Some("")), channel(None)), (None, None));
        // (Said without the link: a test's output may be public.)
        assert!(option_env!("MUD_REPORT_URL").is_none() || CHANNEL.is_none(), "a build with a server holds the channel's link");
    }

    #[test]
    fn an_address_is_https_and_plain() {
        assert_eq!(parts("https://a.example/b/c?d=1"), Some(("a.example", "b/c?d=1")));
        for bad in ["http://a.example/b", "https://a.example", "https://u:p@a.example/b", "https://a.example/b\r\nX: y", "https://a.example/b c", "a.example/b"] {
            assert_eq!(parts(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn links_are_taken_out() {
        for link in ["https://evil.example/x", "HTTP://EVIL.EXAMPLE", "hxxps://evil.example", "www.evil.example", "discord.gg/abc", "evil.com", "(evil.ru/x)", "[free](evil)", "e\u{200b}vil.com"] {
            assert_eq!(clean(&format!("look {link} here")), format!("look {REMOVED} here"), "{link}");
        }
        for fine in ["cmac.exe stopped", "settings.ini and play.log", "60.5 fps at 2.2.5", "It stopped.Then black", "3440x1440, 1.5x", "a road/bridge"] {
            assert_eq!(clean(fine), fine);
        }
        assert_eq!(clean("one\r\ntwo\u{7}\u{202e}"), "one\ntwo");
        assert_eq!(clean(&"x".repeat(9000)).len(), WORDS);
    }

    #[test]
    fn what_players_write_about_a_game_is_not_refused() {
        for fine in [
            "The brake pedal does nothing, the screen is black and the shadows flicker.",
            "Retard d'affichage de deux secondes, l'écran est noir.",
            "La pantalla se queda negra, el coche negro desaparece.",
            "Der Bildschirm bleibt schwarz, 5070 Ti, Ryzen 7 9800X3D, 1080p!",
            "Shit, it crashed again!!! Nigeria mod, Niger river, 4090, raccoon, spice, Pakistan",
            "",
        ] {
            assert!(!rude(fine), "{fine}");
        }
    }

    /// The list says no word here either: a made-up one stands for them.
    #[test]
    fn a_blocked_word_is_found_in_its_disguises() {
        assert!(BLOCKED.lines().count() > 60 && BLOCKED.lines().all(|l| l.len() == 18 && l.is_ascii() && "wsa".contains(&l[..1])));
        assert!(BLOCKED.contains(&format!("w {:016x}", mark("zorbleek"))));
        for bad in ["zorbleek", "you ZORBLEEK!", "z0rbl33k", "zorbleeeeek", "z o r b l e e k", "z.o.r.b.l.e.e.k", "zörbléék", "zor\u{200b}bleek", "$zorbleek$"] {
            assert!(rude(bad), "{bad:?}");
        }
        assert!(!rude("zorbleeks") && !rude("azorbleek"));
    }

    /// The report server refuses the same words (`tools/server/reports/worker.js`), and takes as much from one sender.
    #[test]
    fn the_server_has_the_same_rules() {
        let server = include_str!("../../../../tools/server/reports/worker.js");
        let list = server.split("// blocked-words-begin").nth(1).and_then(|s| s.split("// blocked-words-end").next()).unwrap();
        let list: Vec<&str> = list.split('`').nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        assert_eq!(list, BLOCKED.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>());
        assert!(server.contains("const APART = 10 * 60;") && server.contains(&format!("const A_DAY = {A_DAY};")) && APART == 600);
        assert!(!server.contains("api/webhooks"), "the link stands in the server's file");
    }

    #[test]
    fn reports_wait_for_each_other() {
        let t = 2_000_000;
        assert!(due(&[], t));
        assert!(!due(&[(t - 60, 1)], t) && due(&[(t - APART, 1)], t));
        assert!(!due(&[(t - 9000, 1), (t - 6000, 2), (t - 3000, 3)], t) && due(&[(t - DAY, 1), (t - 6000, 2), (t - 3000, 3)], t));
        // (A clock that was set back holds nobody up.)
        assert!(due(&[(t + 500, 1)], t));
    }

    fn nvidias() -> Origin {
        Origin { vendor: Some(0x10de), card: "NVIDIA GeForce RTX 5070 Ti".into(), memory: 17_094_934_528, cpu: "AMD Ryzen 7 9800X3D 8-Core Processor".into(), ram: Some(33_400_000_000) }
    }

    fn amds() -> Origin {
        Origin { vendor: Some(0x1002), card: "AMD Radeon RX 9070 XT".into(), memory: 17_094_934_528, cpu: "Intel(R) Core(TM) i7-14700K".into(), ram: None }
    }

    /// Posts two real ones, marked TEST, at this PC's address: this PC's, and one as a card of AMD's sends it. By hand only:
    /// `cargo test -p mudskipper a_real_report -- --ignored`.
    #[test]
    #[ignore = "posts into the team's channel"]
    fn a_real_report_is_taken() {
        let address = address().expect("report-address.txt names no address");
        let empty_zip = [&b"PK\x05\x06"[..], &[0; 18]].concat();
        for (from, words) in [(Origin::this_pc(), "TEST of the Send button"), (amds(), "TEST, how one from an AMD card looks")] {
            hand_over(&address, &message(words, &from), &title(words, &from), "test.zip", &empty_zip).unwrap();
        }
    }

    #[test]
    fn a_report_says_whose_side_it_is() {
        assert_eq!(title(" black\nwindows ", &nvidias()), "\u{1f7e2} NVIDIA | RTX 5070 Ti | black windows");
        assert_eq!(title("", &amds()), "\u{1f534} AMD | RX 9070 XT | nothing written");
        let said = message("black", &nvidias());
        assert!(said.starts_with("# \u{1f7e2} NVIDIA\n**Card:** NVIDIA GeForce RTX 5070 Ti, 16 GB\n**PC:** Ryzen 7 9800X3D 8-Core, 31 GB RAM\n"), "{said}");
        assert!(!said.contains("AMD") && !message("", &amds()).contains("NVIDIA"));
        let none = Origin { vendor: None, card: String::new(), memory: 0, cpu: String::new(), ram: None };
        assert!(title("x", &none) == "\u{26aa} Unknown card | x" && message("", &none).contains("(nothing written)"));
        let long = title(&"word ".repeat(300), &Origin { card: "card".repeat(40), ..nvidias() });
        assert!(long.chars().count() <= 100 && long.ends_with("..."), "{long}");
    }

    /// The names are made up.
    #[test]
    fn what_the_player_writes_is_told_without_names_and_folders() {
        let redactor = Redactor::new(vec![(r"C:\Users\Zoe Liddell".into(), "<home>")], vec![("Zoe Liddell".into(), "<user>"), ("LIDDELL-PC".into(), "<computer>")]);
        let words = "Zoe Liddell here, on liddell-pc.\nIt stops at C:\\Users\\Zoe Liddell\\saves\nZoe\u{200b} Liddell again\nD:\\Private Things\\game: black\npassword=hunter2";
        let (message, title) = post_of(words, &nvidias(), &redactor);
        let saved = told_by(words, &redactor);
        for text in [&message, &title, &saved] {
            let lower = text.to_lowercase();
            for private in ["zoe", "liddell", "private things", "hunter2"] {
                assert!(!lower.contains(private), "{private}: {text}");
            }
        }
        assert_eq!(saved, "<user> here, on <computer>.\nIt stops at <home>\\<path>\n<user> again\nD:\\<path with spaces>: black\npassword=<private>");
        assert!(message.contains("> <user> here") && title.contains("<user> here"));
        assert_eq!(told_by("The screen is black at 60.5 fps.", &redactor), "The screen is black at 60.5 fps.");
        // A name where the words are cut off is no half of a name.
        for before in WORDS - 14..WORDS {
            let told = told_by(&format!("{} Zoe Liddell", "a ".repeat(before / 2)), &redactor);
            assert!(!told.contains("Zoe") && told.chars().count() <= WORDS, "{before}: {told}");
        }
    }

    #[test]
    fn the_form_calls_nobody_and_is_whole() {
        let said = message("Say \"hi\" @everyone\nsecond line", &nvidias());
        assert!(said.ends_with("> Say \"hi\" @everyone\n> second line"));
        let titled = form(&said, Some("Black \"windows\""), "a.zip", b"PK\x03\x04", "line");
        assert!(String::from_utf8_lossy(&titled).contains("{\"thread_name\":\"Black \\\"windows\\\"\",\"content\":"));
        let body = form(&said, None, "a.zip", b"PK\x03\x04", "line");
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("thread_name") && text.contains("\r\n\r\n{\"content\":"));
        assert!(text.contains("\"allowed_mentions\":{\"parse\":[]}") && text.contains("Say \\\"hi\\\" @everyone\\n> second"));
        assert!(text.contains("filename=\"a.zip\"") && text.contains("PK\u{3}\u{4}\r\n--line--\r\n") && text.starts_with("--line\r\n"));
    }
}
