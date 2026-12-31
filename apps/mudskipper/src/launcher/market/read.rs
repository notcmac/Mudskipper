//! What a source of mods says, whatever its form, as one list ([`Listed`]).
//!
//! Five forms are read, told apart by what comes back and not by the address:
//! a mod catalog (one JSON file anyone can write: a name and `mods`, each with
//! an `id` and a `title` and what more there is), the releases of a GitHub
//! repository, a WordPress site's posts, an RSS or Atom feed, and a web page
//! that shows mods as boxes that look alike ([`super::page`]).
//!
//! Nothing here opens a connection: `get` is given, so the tests need none.

use anyhow::{Result, bail, ensure};

use super::super::update::json::{self, Json};
use super::page;

/// A mod as its source lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::launcher) struct Listed {
    /// Tells it apart in its source, and stays the same from one reading to the next.
    pub(in crate::launcher) id: String,
    pub(in crate::launcher) title: String,
    pub(in crate::launcher) author: String,
    pub(in crate::launcher) version: String,
    pub(in crate::launcher) about: String,
    /// What the mod needs beside itself, as its source says it.
    pub(in crate::launcher) needs: Vec<String>,
    /// `2026-12-28`, or nothing.
    pub(in crate::launcher) updated: String,
    pub(in crate::launcher) picture: Option<String>,
    /// Its own page.
    pub(in crate::launcher) page: Option<String>,
    /// The file itself, where the list has it.
    pub(in crate::launcher) file: Option<String>,
    pub(in crate::launcher) sha256: Option<String>,
    /// Its files, where the list has more than one: the player's to choose from.
    pub(in crate::launcher) files: Vec<page::Lead>,
}

/// One reading of a source.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::launcher) struct Listing {
    pub(in crate::launcher) name: String,
    pub(in crate::launcher) mods: Vec<Listed>,
    /// Where the list goes on.
    pub(in crate::launcher) next: Option<String>,
}

/// The most mods taken from one reading.
const MOST: usize = 500;
/// The files a mod comes as.
pub(super) const FILES: [&str; 7] = [".zip", ".7z", ".rar", ".asi", ".dll", ".luau", ".lua"];

/// The host of `url`, in small letters.
pub(super) fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or("")
}

/// The path of `url`, without what is asked of it.
pub(super) fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    path.split(['?', '#']).next().unwrap_or("/")
}

/// Whether `url` is asked at all: HTTPS to a named host on the open web. An
/// address of a machine by its number, a port of its own or a name inside a
/// home or office network is refused, so that no source on the web can have the
/// launcher ask something in the player's own network.
pub(in crate::launcher) fn web(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let last = host.rsplit('.').next().unwrap_or("");
    // (GitHub's signed download addresses are over a thousand letters long.)
    url.len() <= 6_000
        && !url.chars().any(|c| c.is_control() || c == ' ')
        && host.contains('.')
        && !host.contains(['@', ':', '[', ']'])
        && host.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        && last.bytes().any(|b| b.is_ascii_alphabetic())
        && !["localhost", "local", "lan", "home", "internal", "intranet", "corp", "arpa", "test"].contains(&last)
}

/// `href` as it is meant on the page `base`; `None` where it is no web address.
pub(super) fn join(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    let lower = href.to_ascii_lowercase();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let host = host_of(base);
    let whole = if lower.starts_with("https://") {
        format!("https://{}", &href[8..])
    } else if lower.starts_with("http://") {
        format!("https://{}", &href[7..])
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.split(['/', '?', '#']).next().is_some_and(|start| start.contains(':')) {
        return None;
    } else if href.starts_with('/') {
        format!("https://{host}{href}")
    } else if href.starts_with('?') {
        format!("https://{host}{}{href}", path_of(base))
    } else {
        let path = path_of(base);
        format!("https://{host}{}{href}", &path[..path.rfind('/').map_or(0, |at| at + 1)])
    };
    let whole = whole.split('#').next().unwrap_or_default();
    let (front, asked) = whole.split_once('?').map_or((whole, None), |(front, asked)| (front, Some(asked)));
    let (host, path) = (host_of(front).to_ascii_lowercase(), path_of(front));
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/').skip(1) {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut url = format!("https://{host}/{}", parts.join("/"));
    if let Some(asked) = asked {
        url.push('?');
        url.push_str(asked);
    }
    // (What an address may not hold as it stands.)
    let mut clean = String::with_capacity(url.len());
    for c in url.chars() {
        if c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}') {
            clean.push(c);
        } else {
            for byte in c.to_string().bytes() {
                clean.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    web(&clean).then_some(clean)
}

/// Whether `url` leads to a file a mod comes as.
pub(super) fn is_file(url: &str) -> bool {
    let path = path_of(url).to_ascii_lowercase();
    FILES.iter().any(|end| path.ends_with(end))
}

/// `text` in one line, at most `most` letters of it.
fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let cut: String = line.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// A day out of a time as the web writes it: `2026-12-28T10:00:00Z`, or
/// `Mon, 28 Dec 2026 10:00:00 +0000`.
pub(super) fn day(text: &str) -> String {
    let text = text.trim();
    let head: Vec<&str> = text.get(..10).map(|d| d.split('-').collect()).unwrap_or_default();
    if head.len() == 3 && head.iter().all(|part| part.bytes().all(|b| b.is_ascii_digit())) && head[0].len() == 4 {
        return head.join("-");
    }
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let words: Vec<String> = text.split([' ', ',']).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect();
    let month = words.iter().find_map(|w| MONTHS.iter().position(|m| w.starts_with(m)));
    let of = |least: u32, most: u32| words.iter().filter_map(|w| w.parse::<u32>().ok()).find(|n| (least..=most).contains(n));
    match (of(2000, 2200), month, of(1, 31)) {
        (Some(year), Some(month), Some(day)) => format!("{year}-{:02}-{day:02}", month + 1),
        _ => String::new(),
    }
}

/// The first version number in `text`: `1.2`, `v3`, `2.0.1-beta`. A lone number
/// counts only behind a `v` or the word itself.
pub(super) fn version_in(text: &str) -> String {
    let mut before = String::new();
    for word in text.split(|c: char| c.is_whitespace() || "()[]|,;:".contains(c)).filter(|w| !w.is_empty()) {
        let lower = word.to_ascii_lowercase();
        let bare = lower.strip_prefix("version").or_else(|| lower.strip_prefix("ver.")).or_else(|| lower.strip_prefix('v')).unwrap_or(&lower);
        let bare = bare.trim_matches(['.', '-', '_']);
        let digits = bare.starts_with(|c: char| c.is_ascii_digit());
        let named = bare.len() < lower.trim_matches(['.', '-', '_']).len() || ["version", "ver", "ver.", "v"].contains(&before.as_str());
        let form = bare.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c));
        if digits && form && bare.len() <= 24 && (named || bare.split(['-', '+']).next().is_some_and(|n| n.contains('.') && n.bytes().all(|b| b.is_ascii_digit() || b == b'.'))) {
            return bare.to_owned();
        }
        before = lower;
    }
    String::new()
}

/// Whether version `a` is newer than `b`: number by number (`1.10` after `1.9`),
/// and a test version before the one it is a test of.
pub(in crate::launcher) fn newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> (Vec<u64>, bool) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let (numbers, rest) = v.split_at(v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len()));
        let mut numbers: Vec<u64> = numbers.split('.').filter_map(|n| n.parse().ok()).collect();
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        let rest = rest.to_ascii_lowercase();
        (numbers, !["alpha", "beta", "rc", "pre", "test"].iter().any(|word| rest.contains(word)))
    }
    !a.trim().is_empty() && !b.trim().is_empty() && parts(a) > parts(b)
}

/// Whether a site's `robots.txt` lets a reader without a name of its own see `path`.
pub(super) fn robots_let(robots: &str, path: &str) -> bool {
    let (mut ours, mut named, mut best) = (false, false, (0usize, true));
    for line in robots.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(':') else { continue };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if key == "user-agent" {
            // (Several names in a row share the rules that follow.)
            ours = (named && ours) || value == "*";
            named = true;
            continue;
        }
        named = false;
        if !ours || !matches!(key.as_str(), "allow" | "disallow") || value.is_empty() {
            continue;
        }
        let (rule, whole) = value.strip_suffix('$').map_or((value, false), |rule| (rule, true));
        let mut at = Some(0);
        for (n, part) in rule.split('*').enumerate() {
            at = at.and_then(|from: usize| {
                let rest = path.get(from..)?;
                if n == 0 { rest.starts_with(part).then_some(from + part.len()) } else { rest.find(part).map(|i| from + i + part.len()) }
            });
        }
        let (fits, lets) = (at.is_some_and(|end| !whole || end == path.len()), key == "allow");
        // (The longest rule counts, and of two as long the one that lets.)
        if fits && (rule.len() > best.0 || (rule.len() == best.0 && lets)) {
            best = (rule.len(), lets);
        }
    }
    best.1
}

fn word(of: &Json, key: &str) -> String {
    of.get(key).and_then(Json::text).unwrap_or("").to_owned()
}

/// The SHA-256 a source gives for a file. One that is none stays as it is given (2026-12-31): no
/// file has it, so its file is refused as one with a wrong sum is.
fn sha(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_ascii_lowercase())
}

/// A mod catalog.
fn catalog(address: &str, all: &Json) -> Listing {
    let mods = all.get("mods").map(Json::items).unwrap_or_default().iter().take(MOST).filter_map(|m| {
        let (id, title) = (word(m, "id"), short(&page::plain(&word(m, "title")), 120));
        if id.is_empty() || title.is_empty() {
            return None;
        }
        // The newest of its versions, where it lists them and says no more.
        let first = m.get("versions").map(Json::items).unwrap_or_default().iter().fold(None, |best: Option<&Json>, v| match best {
            Some(b) if !newer(&word(v, "version"), &word(b, "version")) => Some(b),
            _ => Some(v),
        });
        let of = |key: &str| Some(word(m, key)).filter(|w| !w.is_empty()).or_else(|| first.map(|v| word(v, key))).unwrap_or_default();
        let version = of("version");
        // (The file and its SHA-256 belong together: both of the mod, or both of the version.)
        let from = if word(m, "download_url").is_empty() { first.filter(|v| word(v, "version") == version) } else { Some(m) };
        let picture = ["thumbnails", "screenshots"].iter().find_map(|key| m.get(key).map(Json::items).unwrap_or_default().first()?.text());
        let adult = m.get("adult").is_some_and(|a| matches!(a, Json::Bool(true)));
        Some(Listed {
            id,
            title,
            author: short(&page::plain(&word(m, "author")), 60),
            version,
            about: short(&page::plain(&Some(word(m, "description")).filter(|d| !d.is_empty()).unwrap_or_else(|| word(m, "summary"))), 1_500),
            needs: m.get("requires").map(Json::items).unwrap_or_default().iter().filter_map(Json::text).map(|n| short(n, 80)).take(8).collect(),
            updated: day(&of("updated_at")),
            picture: picture.filter(|_| !adult).and_then(|p| join(address, p)),
            page: join(address, &word(m, "homepage")),
            file: from.and_then(|v| join(address, &word(v, "download_url"))),
            sha256: from.map_or_else(|| word(m, "sha256"), |v| word(v, "sha256")).as_str().pipe(sha),
            files: Vec::new(),
        })
    });
    Listing { name: short(&word(all, "name"), 40), mods: mods.collect(), next: all.get("next").and_then(Json::text).and_then(|n| join(address, n)) }
}

/// (`x.pipe(f)` is `f(x)`: for the end of a chain.)
trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl Pipe for &str {}

/// The owner and the name of a GitHub repository's address.
fn repository(address: &str) -> Option<(&str, &str)> {
    if !["github.com", "www.github.com"].contains(&host_of(address)) {
        return None;
    }
    let mut parts = path_of(address).split('/').filter(|p| !p.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    let plain = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    (plain(owner) && plain(name)).then_some((owner, name))
}

/// Whether a release's file is for another system or no program at all, as its
/// name says: `x-linux.zip`, `x-win-arm64.zip`, `x-source.zip`.
fn elsewhere(name: &str) -> bool {
    const OTHER: [&str; 15] = ["arm", "arm64", "aarch64", "linux", "ubuntu", "macos", "osx", "darwin", "android", "ios", "source", "src", "symbols", "pdb", "pdbs"];
    let name = name.to_ascii_lowercase();
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    // (`x86_64` is this one; `x86` alone is the older 32 bits.)
    words.iter().any(|w| OTHER.contains(w)) || (words.contains(&"x86") && !words.contains(&"64"))
}

/// The files of a release that can be a mod; those for other systems only
/// where there is nothing else.
fn files_of(release: &Json) -> Vec<page::Lead> {
    let all = release.get("assets").map(Json::items).unwrap_or_default();
    let named: Vec<_> = all.iter().map(|a| (word(a, "name"), a)).filter(|(name, _)| FILES.iter().any(|end| name.to_ascii_lowercase().ends_with(end))).collect();
    let here = named.iter().filter(|(name, _)| !elsewhere(name)).count();
    let leads = named.iter().filter(|(name, _)| here == 0 || !elsewhere(name));
    leads.filter_map(|(_, a)| Some(page::Lead { url: join("https://github.com/", &word(a, "browser_download_url"))?, sha256: word(a, "digest").strip_prefix("sha256:").and_then(sha) })).take(12).collect()
}

/// A repository's releases: one mod, the newest release that has a file for
/// it; one its author calls a preview only where there is no other.
fn releases(owner: &str, name: &str, all: &Json) -> Listing {
    let is = |r: &Json, key: &str| matches!(r.get(key), Some(Json::Bool(true)));
    let of = |preview: bool| all.items().iter().filter(|r| !is(r, "draft") && is(r, "prerelease") == preview).map(|r| (r, files_of(r))).find(|(_, files)| !files.is_empty());
    let found = of(false).or_else(|| of(true));
    let page = format!("https://github.com/{owner}/{name}");
    let mods = found.map(|(r, mut files)| Listed {
        id: format!("{owner}/{name}"),
        title: short(&name.replace(['-', '_'], " "), 120),
        author: owner.to_owned(),
        version: word(r, "tag_name").trim_start_matches(['v', 'V']).to_owned(),
        about: short(&word(r, "body"), 1_500),
        updated: day(&word(r, "published_at")),
        page: Some(page),
        // (Last: what stays in `files` is more than one.)
        file: (files.len() == 1).then(|| files[0].url.clone()),
        sha256: if files.len() == 1 { files.remove(0).sha256 } else { None },
        files,
        ..Listed::default()
    });
    Listing { name: name.to_owned(), mods: mods.into_iter().collect(), next: None }
}

/// How many entries of a WordPress are asked for at a time, and where a site that keeps its mods
/// apart from its posts has them.
const AT_A_TIME: usize = 50;
const OWN_LIST: &str = "/wp/v2/mods?";

/// The list `which` (`posts`, `mods`) of the WordPress at `url`.
fn wordpress(url: &str, which: &str) -> String {
    format!("{}/wp/v2/{which}?per_page={AT_A_TIME}&_embed=1", url.trim_end_matches('/'))
}

/// Where the list at `address` goes on after `came` entries.
fn next_page(address: &str, came: usize) -> Option<String> {
    let (base, page) = address.rsplit_once("&page=").and_then(|(base, n)| Some((base, n.parse::<u32>().ok()?))).unwrap_or((address, 1));
    (came == AT_A_TIME && base.contains(&format!("per_page={AT_A_TIME}&"))).then(|| format!("{base}&page={}", page + 1))
}

/// A WordPress site's posts, or its mods where they are a list of their own.
fn posts(address: &str, all: &Json) -> Listing {
    // (There the file is on the mod's page; what its words lead to may be what it needs.)
    let own = address.contains(OWN_LIST);
    let shown = |p: &Json, key: &str| p.get(key).and_then(|v| v.get("rendered")).and_then(Json::text).unwrap_or("").to_owned();
    let mods = all.items().iter().take(MOST).filter_map(|p| {
        let title = short(&page::plain(&shown(p, "title")), 120);
        let link = join(address, &word(p, "link"))?;
        if title.is_empty() {
            return None;
        }
        let within = p.get("_embedded");
        // (The size made for a list, where the site has one.)
        let sized = |m: &Json, size: &str| m.get("media_details")?.get("sizes")?.get(size).map(|s| word(s, "source_url")).filter(|url| !url.is_empty());
        let picture = within.and_then(|e| e.get("wp:featuredmedia")).map(Json::items).unwrap_or_default().first();
        let picture = picture.map(|m| sized(m, "medium_large").or_else(|| sized(m, "medium")).unwrap_or_else(|| word(m, "source_url")));
        let body = shown(p, "content");
        let file = if own { None } else { page::files(&link, &body).into_iter().next() };
        let about = shown(p, "excerpt");
        Some(Listed {
            id: link.clone(),
            version: version_in(&title),
            title,
            author: within.and_then(|e| e.get("author")).map(Json::items).unwrap_or_default().first().map(|a| short(&word(a, "name"), 60)).unwrap_or_default(),
            about: short(&page::plain(if about.is_empty() { &body } else { &about }), 1_500),
            updated: day(&word(p, "modified")),
            picture: picture.and_then(|p| join(address, &p)),
            page: Some(link),
            sha256: file.as_ref().and_then(|f| f.sha256.clone()),
            file: file.map(|f| f.url),
            ..Listed::default()
        })
    });
    Listing { mods: mods.collect(), next: next_page(address, all.items().len()), ..Listing::default() }
}

/// An RSS or Atom feed.
fn feed(address: &str, text: &str) -> Listing {
    let tree = page::Tree::of(text);
    let entries: Vec<usize> = tree.named(&["item", "entry"]);
    let mods = entries.iter().take(MOST).filter_map(|&e| {
        let of = |names: &[&str]| tree.within(e, names).first().map(|&n| tree.text(n)).unwrap_or_default();
        let title = short(&page::plain(&of(&["title"])), 120);
        let link = tree.within(e, &["link"]).iter().find_map(|&n| tree.attr(n, "href").map(str::to_owned).or_else(|| Some(tree.text(n)).filter(|t| !t.trim().is_empty())));
        let link = join(address, &link?)?;
        if title.is_empty() {
            return None;
        }
        let body = of(&["content:encoded", "content", "description", "summary"]);
        let file = tree.within(e, &["enclosure"]).iter().find_map(|&n| join(&link, tree.attr(n, "url")?).filter(|u| is_file(u)));
        let picture = tree.within(e, &["media:content", "media:thumbnail"]).iter().find_map(|&n| join(&link, tree.attr(n, "url")?)).or_else(|| page::first_picture(&link, &body));
        Some(Listed {
            id: link.clone(),
            version: version_in(&title),
            title,
            author: short(&page::plain(&of(&["dc:creator", "author"])), 60),
            about: short(&page::plain(&body), 1_500),
            updated: day(&of(&["updated", "pubdate", "published"])),
            picture,
            file: file.or_else(|| page::files(&link, &body).into_iter().next().map(|f| f.url)),
            page: Some(link),
            ..Listed::default()
        })
    });
    let mods = mods.collect();
    let name = tree.named(&["title"]).first().map(|&n| short(&page::plain(&tree.text(n)), 40)).unwrap_or_default();
    Listing { name, mods, next: None }
}

/// Reads the source at `address`. `get` gives what an address answers.
pub(in crate::launcher) fn open(address: &str, get: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<Listing> {
    ensure!(web(address), "not a web address the launcher asks: {address}");
    let text = |url: &str| -> Result<String> { Ok(String::from_utf8_lossy(&get(url)?).trim_start_matches('\u{feff}').to_owned()) };
    if let Some((owner, name)) = repository(address) {
        return Ok(releases(owner, name, &json::parse(&text(&format!("https://api.github.com/repos/{owner}/{name}/releases?per_page=20"))?)?));
    }
    let said = match text(address) {
        // (A WordPress says so where a list ended with a full page.)
        Err(e) if address.contains("&page=") && e.to_string().contains("HTTP 400") => return Ok(Listing::default()),
        said => said?,
    };
    let mut listing = read(address, &said)?;
    // A page may name its catalog, its WordPress or its feed.
    let others = if said.trim_start().starts_with('<') { page::elsewhere(address, &said) } else { Vec::new() };
    // (Mods kept as a list of their own: all of them, where a front page shows a few.)
    for (url, _) in others.iter().filter(|(_, kind)| *kind == page::Kind::WordPress) {
        let from = wordpress(url, "mods");
        match text(&from).and_then(|t| read(&from, &t)) {
            Ok(found) if !found.mods.is_empty() => {
                listing = Listing { name: listing.name, ..found };
                break;
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %format!("{e:#}"), "no list of mods of its own"),
        }
    }
    if listing.mods.is_empty() {
        for (url, kind) in others {
            let from = match kind {
                page::Kind::WordPress => wordpress(&url, "posts"),
                _ => url,
            };
            if let Ok(found) = text(&from).and_then(|t| read(&from, &t))
                && !found.mods.is_empty()
            {
                let name = if found.name.is_empty() { listing.name } else { found.name };
                listing = Listing { name, ..found };
                break;
            }
        }
    }
    if listing.name.trim().is_empty() {
        listing.name = host_of(address).trim_start_matches("www.").to_owned();
    }
    Ok(listing)
}

/// What `address` answered, by its form.
fn read(address: &str, said: &str) -> Result<Listing> {
    let start = said.trim_start();
    if start.starts_with(['{', '[']) {
        let all = json::parse(start)?;
        if all.get("mods").is_some() {
            return Ok(catalog(address, &all));
        }
        if all.items().first().is_some_and(|p| p.get("title").is_some_and(|t| t.get("rendered").is_some())) {
            return Ok(posts(address, &all));
        }
        bail!("this file is no list of mods");
    }
    let head: String = start.chars().take(600).collect::<String>().to_ascii_lowercase();
    if head.contains("<rss") || head.contains("<feed") || head.contains("<rdf:rdf") {
        return Ok(feed(address, said));
    }
    Ok(page::list(address, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_hosts_of_the_open_web_are_asked() {
        for good in ["https://example.com", "https://mods.example.co.uk/list.json?a=1", "https://a-b.example.com/x"] {
            assert!(web(good), "{good}");
        }
        for bad in [
            "http://example.com/",
            "https://localhost/x",
            "https://router.lan/",
            "https://printer.local/",
            "https://127.0.0.1/",
            "https://192.168.1.1/a",
            "https://[::1]/",
            "https://example.com:8443/",
            "https://me@example.com/",
            "https://example/",
            "https://example.com/a b",
            "file:///C:/x",
        ] {
            assert!(!web(bad), "{bad}");
        }
    }

    #[test]
    fn addresses_are_joined_as_a_browser_does() {
        let base = "https://example.com/mods/list/index.html?page=2";
        for (href, whole) in [
            ("a.zip", "https://example.com/mods/list/a.zip"),
            ("../b.zip", "https://example.com/mods/b.zip"),
            ("../../../../b.zip", "https://example.com/b.zip"),
            ("/c d.zip", "https://example.com/c%20d.zip"),
            ("//cdn.example.com/e.png", "https://cdn.example.com/e.png"),
            ("http://example.com/f", "https://example.com/f"),
            ("?page=3", "https://example.com/mods/list/index.html?page=3"),
            ("https://Example.com/G#top", "https://example.com/G"),
        ] {
            assert_eq!(join(base, href).as_deref(), Some(whole), "{href}");
        }
        for none in ["#top", "", "javascript:void(0)", "mailto:a@example.com", "https://10.0.0.1/x"] {
            assert_eq!(join(base, none), None, "{none}");
        }
    }

    #[test]
    fn versions_are_found_and_compared_by_their_numbers() {
        assert_eq!(version_in("Beach Camp v1.10 (final)"), "1.10");
        assert_eq!(version_in("Real Lamps 2.0.1-beta"), "2.0.1-beta");
        assert_eq!(version_in("Version 3"), "3");
        assert_eq!(version_in("Pack of 157 cars"), "");
        assert!(newer("1.10", "1.9") && newer("v2", "1.9.9") && newer("1.0", "1.0-beta"));
        assert!(!newer("1.0", "1.0.0") && !newer("1.0-beta", "1.0") && !newer("", "1") && !newer("1", ""));
    }

    #[test]
    fn days_come_out_of_both_ways_to_write_them() {
        assert_eq!(day("2026-12-28T10:00:00Z"), "2026-12-28");
        assert_eq!(day("Mon, 28 Dec 2026 10:00:00 +0000"), "2026-12-28");
        assert_eq!(day("yesterday"), "");
    }

    #[test]
    fn a_sites_robots_rules_hold() {
        let rules = "User-agent: other\nDisallow: /\n\nUser-agent: a\nUser-agent: *\nDisallow: /private/\nAllow: /private/mods\nDisallow: /*.cgi$\n";
        assert!(robots_let(rules, "/mods/"));
        assert!(!robots_let(rules, "/private/x"));
        assert!(robots_let(rules, "/private/mods/1"));
        assert!(!robots_let(rules, "/a/b.cgi") && robots_let(rules, "/a/b.cgi/c"));
        assert!(robots_let("", "/") && !robots_let("User-agent: *\nDisallow: /", "/"));
    }

    const CATALOG: &str = r#"{"name":"Example catalog","next":"more.json","mods":[
        {"id":"camp","title":"Beach <b>Camp</b>","author":"Someone","summary":"A tent.","requires":["A script loader"],
         "thumbnails":["img/camp.webp"],"homepage":"https://example.com/camp","updated_at":"2026-12-20",
         "versions":[{"version":"1.9","download_url":"camp-1.9.zip","sha256":"aa"},
                     {"version":"1.10","download_url":"camp-1.10.zip","sha256":"9F86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}]},
        {"id":"","title":"no id"},{"id":"x","title":"Night","adult":true,"thumbnails":["a.png"],"download_url":"https://192.168.0.1/x.zip"}]}"#;

    #[test]
    fn a_catalog_gives_its_mods_with_the_newest_file() {
        let l = read("https://example.com/mods/catalog.json", CATALOG).unwrap();
        assert_eq!((l.name.as_str(), l.mods.len(), l.next.as_deref()), ("Example catalog", 2, Some("https://example.com/mods/more.json")));
        let m = &l.mods[0];
        assert_eq!((m.title.as_str(), m.version.as_str(), m.updated.as_str()), ("Beach Camp", "1.10", "2026-12-20"));
        assert_eq!(m.file.as_deref(), Some("https://example.com/mods/camp-1.10.zip"));
        assert_eq!(m.sha256.as_deref(), Some("9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"));
        assert_eq!(m.picture.as_deref(), Some("https://example.com/mods/img/camp.webp"));
        assert_eq!(m.needs, ["A script loader"]);
        // No picture of an adult one, and no file from inside the player's network.
        assert_eq!((l.mods[1].picture.clone(), l.mods[1].file.clone()), (None, None));
    }

    /// A sum that is there and is none is no missing one: its file must not come in unchecked.
    #[test]
    fn a_damaged_sum_is_not_a_missing_one() {
        let of = |sum: &str| {
            let catalog = CATALOG.replace("9F86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", sum);
            read("https://example.com/mods/catalog.json", &catalog).unwrap().mods[0].sha256.clone()
        };
        assert_eq!((of(""), of(" ")), (None, None));
        for bad in ["9f86d0", "not known", "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a0g"] {
            assert_eq!(of(bad).as_deref(), Some(bad));
        }
    }

    #[test]
    fn a_repository_is_one_mod_with_its_newest_file() {
        let get = |url: &str| -> Result<Vec<u8>> {
            assert_eq!(url, "https://api.github.com/repos/some-one/night-drive/releases?per_page=20");
            Ok(br#"[{"tag_name":"v2.0","draft":false,"assets":[{"name":"notes.txt","browser_download_url":"https://github.com/n.txt"}]},
                {"tag_name":"v1.5","published_at":"2026-12-01T00:00:00Z","body":"Better lamps.","assets":[{"name":"night-drive.zip",
                 "browser_download_url":"https://github.com/some-one/night-drive/releases/download/v1.5/night-drive.zip"}]}]"#
                .to_vec())
        };
        let l = open("https://github.com/some-one/night-drive", &get).unwrap();
        assert_eq!((l.mods.len(), l.mods[0].version.as_str(), l.mods[0].title.as_str()), (1, "1.5", "night drive"));
        assert!(l.mods[0].file.as_deref().is_some_and(|f| f.ends_with("/v1.5/night-drive.zip")));
        assert!(l.mods[0].files.is_empty());
    }

    #[test]
    fn of_several_files_those_for_this_pc_are_offered() {
        let release = |tag: &str, preview: bool, names: &[&str]| {
            let files: Vec<String> = names.iter().map(|n| format!(r#"{{"name":"{n}","browser_download_url":"https://github.com/a/b/releases/download/{tag}/{n}"}}"#)).collect();
            format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":{preview},"assets":[{}]}}"#, files.join(","))
        };
        let read = |all: &[String]| open("https://github.com/a/b", &|_: &str| Ok(format!("[{}]", all.join(",")).into_bytes())).unwrap().mods.remove(0);
        let new = release("v3.0-beta", true, &["b.zip"]);
        let old = release("v2.0", false, &["b-win-arm64.zip", "b-win-x64.zip", "b-linux.zip", "b-x86.zip", "b-source.zip"]);
        // The preview is newer, but it is one; of the other's files one is for this PC.
        let m = read(&[new.clone(), old]);
        assert_eq!((m.version.as_str(), m.file.as_deref(), m.files.len()), ("2.0", Some("https://github.com/a/b/releases/download/v2.0/b-win-x64.zip"), 0));
        // Two that both can be meant: the player's to choose.
        let m = read(&[release("v2.1", false, &["lamps-small.zip", "lamps-large.zip", "readme.txt"])]);
        assert_eq!((m.file.as_deref(), m.files.len()), (None, 2));
        // Nothing but a preview: that one.
        assert_eq!(read(&[new]).version, "3.0-beta");
        assert!(!elsewhere("mod_x86_64.zip") && !elsewhere("Armored Cars.zip") && elsewhere("mod-x86.zip"));
    }

    #[test]
    fn posts_and_feeds_are_lists_of_mods() {
        let wp = r#"[{"link":"https://example.com/lamps/","title":{"rendered":"Lamps &#8211; v1.2"},"modified":"2026-12-02T01:00:00",
            "excerpt":{"rendered":"<p>More light.</p>"},"content":{"rendered":"<a href=\"/files/lamps.zip\">get</a>"},
            "_embedded":{"author":[{"name":"Someone"}],"wp:featuredmedia":[{"source_url":"https://example.com/l.jpg"}]}}]"#;
        let l = read("https://example.com/wp-json/wp/v2/posts", wp).unwrap();
        let m = &l.mods[0];
        assert_eq!((m.title.as_str(), m.version.as_str(), m.about.as_str(), m.author.as_str()), ("Lamps – v1.2", "1.2", "More light.", "Someone"));
        assert_eq!(m.file.as_deref(), Some("https://example.com/files/lamps.zip"));
        let rss = r#"<?xml version="1.0"?><rss><channel><title>Example</title><item><title><![CDATA[Night & Day 2.1]]></title>
            <link>https://example.com/night</link><pubDate>Mon, 28 Dec 2026 10:00:00 +0000</pubDate>
            <description>&lt;p&gt;Dark &lt;img src="n.png"&gt;&lt;/p&gt;</description></item></channel></rss>"#;
        let l = read("https://example.com/feed", rss).unwrap();
        let m = &l.mods[0];
        assert_eq!((l.name.as_str(), m.title.as_str(), m.version.as_str(), m.updated.as_str()), ("Example", "Night & Day 2.1", "2.1", "2026-12-28"));
        assert_eq!((m.about.as_str(), m.picture.as_deref()), ("Dark", Some("https://example.com/n.png")));
    }

    #[test]
    fn a_page_leads_to_the_list_it_names() {
        let get = |url: &str| -> Result<Vec<u8>> {
            Ok(match url {
                "https://example.com/" => b"<html><title>Example mods</title><link rel=alternate type='application/json' href='/mods/catalog.json'></html>".to_vec(),
                "https://example.com/mods/catalog.json" => CATALOG.as_bytes().to_vec(),
                other => bail!("not there: {other}"),
            })
        };
        let l = open("https://example.com/", &get).unwrap();
        assert_eq!((l.name.as_str(), l.mods.len()), ("Example catalog", 2));
        assert!(open("https://example.com/other", &get).is_err() && open("http://example.com/", &get).is_err());
    }

    #[test]
    fn a_sites_own_list_of_mods_comes_before_its_front_page_and_goes_on() {
        let entry = |n: usize| {
            format!(
                r#"{{"link":"https://example.com/en/mod-{n}/","title":{{"rendered":"Mod {n}"}},"modified":"2026-12-28T18:35:12",
                "content":{{"rendered":"Needs <a href=\"https://example.com/loader.zip\">this</a>"}},"_embedded":{{"wp:featuredmedia":[{{
                "source_url":"https://example.com/large.webp","media_details":{{"sizes":{{"medium":{{"source_url":"https://example.com/small.webp"}}}}}}}}]}}}}"#
            )
        };
        let first = format!("[{}]", (0..50).map(entry).collect::<Vec<_>>().join(","));
        let list = "https://example.com/en/wp-json/wp/v2/mods?per_page=50&_embed=1";
        let get = |url: &str| -> Result<Vec<u8>> {
            Ok(match url {
                "https://example.com/en/" => {
                    let boxes: String = (0..4).map(|n| format!("<div><a href='/en/new-{n}/'><img src='/{n}.jpg'><h3>New {n}</h3></a></div>")).collect();
                    format!("<html><title>Example</title><link rel='https://api.w.org/' href='https://example.com/en/wp-json/'><body>{boxes}</body></html>").into_bytes()
                }
                u if u == list => first.clone().into_bytes(),
                u if u == format!("{list}&page=2") => format!("[{}]", entry(50)).into_bytes(),
                u if u == format!("{list}&page=3") => bail!("example.com: HTTP 400"),
                other => bail!("not there: {other}"),
            })
        };
        let l = open("https://example.com/en/", &get).unwrap();
        assert_eq!((l.name.as_str(), l.mods.len(), l.mods[0].picture.as_deref()), ("Example", 50, Some("https://example.com/small.webp")));
        // What a mod needs is not the mod: its own page has the file.
        assert_eq!((l.mods[0].file.as_deref(), l.mods[0].page.as_deref()), (None, Some("https://example.com/en/mod-0/")));
        let more = open(l.next.as_deref().unwrap(), &get).unwrap();
        assert_eq!((more.mods.len(), more.next), (1, None));
        assert!(open(&format!("{list}&page=3"), &get).unwrap().mods.is_empty(), "the end, not a fault");
    }
}
