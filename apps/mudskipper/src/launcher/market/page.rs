//! Web pages, as far as a list of mods needs them: the page's tree ([`Tree`]),
//! the boxes on it that look alike and each lead to a page of their own
//! ([`list`]), and the files a page leads to ([`files`]).
//!
//! No site is known by name. A page that lists mods shows each in a box of the
//! same kind, with a picture, a title and one address of its own; that is what
//! is looked for. Nothing on a page is run.

use std::collections::{BTreeMap, HashSet};

use super::read::{Listed, Listing, day, host_of, is_file, join, path_of, version_in};

/// One element: its name and what it says of itself, both in small letters but
/// the values.
#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    parent: usize,
    children: Vec<Child>,
}

#[derive(Debug)]
enum Child {
    Element(usize),
    Text(String),
}

/// A page or a feed. Node 0 stands for the whole.
#[derive(Debug, Default)]
pub(super) struct Tree {
    nodes: Vec<Node>,
}

/// Elements with nothing in them. (`link` holds its address as text in a feed.)
const EMPTY: [&str; 13] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "meta", "param", "source", "track", "wbr"];
/// The most elements read of one page, and the deepest they are put.
const MOST_NODES: usize = 60_000;
const DEEPEST: usize = 400;

/// `&amp;`, `&#8211;`, `&#x2013;` and the like as the letters they stand for.
pub(super) fn letters(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let told = end.and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                "ndash" => '–',
                "mdash" => '—',
                "hellip" => '…',
                "rsquo" => '’',
                "lsquo" => '‘',
                "rdquo" => '”',
                "ldquo" => '“',
                "copy" => '©',
                "reg" => '®',
                "trade" => '™',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = number.strip_prefix(['x', 'X']).map_or_else(|| number.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok())?;
                    char::from_u32(code).filter(|c| !c.is_control() || c.is_whitespace())?
                }
            };
            Some((c, end))
        });
        match told {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `html` as plain text in one line.
pub(super) fn plain(html: &str) -> String {
    if !html.contains(['<', '&']) {
        return html.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    Tree::of(html).text(0)
}

impl Tree {
    pub(super) fn of(text: &str) -> Tree {
        let mut tree = Tree { nodes: vec![Node::default()] };
        // (Where we are, from the whole down.)
        let mut open = vec![0usize];
        let mut rest = text;
        while !rest.is_empty() && tree.nodes.len() < MOST_NODES {
            let Some(at) = rest.find('<') else {
                tree.say(open[open.len() - 1], &letters(rest));
                break;
            };
            tree.say(open[open.len() - 1], &letters(&rest[..at]));
            rest = &rest[at..];
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.find("-->").map_or("", |end| &after[end + 3..]);
                continue;
            }
            if let Some(after) = rest.strip_prefix("<![CDATA[") {
                let end = after.find("]]>").unwrap_or(after.len());
                tree.say(open[open.len() - 1], &after[..end]);
                rest = after.get(end + 3..).unwrap_or("");
                continue;
            }
            let Some((name, attrs, ends, len)) = tag(rest) else {
                // (A `<` that begins nothing.)
                if rest.starts_with("<!") || rest.starts_with("<?") || rest.starts_with("</") {
                    rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
                } else {
                    tree.say(open[open.len() - 1], "<");
                    rest = &rest[1..];
                }
                continue;
            };
            rest = &rest[len..];
            if ends == Ends::Closes {
                // (An end without its beginning is passed over.)
                if let Some(at) = open.iter().rposition(|&n| n != 0 && tree.nodes[n].name == name) {
                    open.truncate(at);
                }
                continue;
            }
            // A new one of these ends the one before it, which seldom says so.
            if ["li", "p", "option", "tr", "td", "th", "dt", "dd"].contains(&name.as_str())
                && let Some(&last) = open.last()
                && tree.nodes[last].name == name
            {
                open.pop();
            }
            let parent = open[open.len() - 1];
            let node = tree.nodes.len();
            tree.nodes.push(Node { name: name.clone(), attrs, parent, children: Vec::new() });
            tree.nodes[parent].children.push(Child::Element(node));
            if matches!(name.as_str(), "script" | "style" | "noscript" | "template" | "svg") {
                // (Not looked into: up to its end.)
                let end = format!("</{name}");
                let stop = rest.to_ascii_lowercase().find(&end);
                rest = stop.map_or("", |at| &rest[at..]);
                rest = rest.find('>').map_or("", |at| &rest[at + 1..]);
                continue;
            }
            if ends == Ends::Opens && !EMPTY.contains(&name.as_str()) && open.len() < DEEPEST {
                open.push(node);
            }
        }
        tree
    }

    fn say(&mut self, node: usize, text: &str) {
        if !text.trim().is_empty() || (!text.is_empty() && !self.nodes[node].children.is_empty()) {
            self.nodes[node].children.push(Child::Text(text.to_owned()));
        }
    }

    pub(super) fn attr(&self, node: usize, name: &str) -> Option<&str> {
        self.nodes[node].attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Everything under `node` in the page's order, itself first.
    fn all(&self, node: usize) -> Vec<usize> {
        let (mut out, mut todo) = (Vec::new(), vec![node]);
        while let Some(n) = todo.pop() {
            out.push(n);
            todo.extend(self.nodes[n].children.iter().rev().filter_map(|c| if let Child::Element(e) = c { Some(*e) } else { None }));
        }
        out
    }

    /// The elements under `node` with one of `names`.
    pub(super) fn within(&self, node: usize, names: &[&str]) -> Vec<usize> {
        self.all(node).into_iter().skip(1).filter(|&n| names.contains(&self.nodes[n].name.as_str())).collect()
    }

    pub(super) fn named(&self, names: &[&str]) -> Vec<usize> {
        self.within(0, names)
    }

    /// The text under `node` in one line.
    pub(super) fn text(&self, node: usize) -> String {
        let mut out = String::new();
        self.gather(node, &mut out);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn gather(&self, node: usize, out: &mut String) {
        for child in &self.nodes[node].children {
            match child {
                Child::Text(text) => out.push_str(text),
                Child::Element(e) => {
                    // (Words of two boxes are two words; those of a bold part are not.)
                    let inline = ["a", "b", "i", "em", "strong", "span", "u", "small", "mark", "font", "code"].contains(&self.nodes[*e].name.as_str());
                    if !inline {
                        out.push(' ');
                    }
                    self.gather(*e, out);
                    if !inline {
                        out.push(' ');
                    }
                }
            }
        }
    }

    /// Whether `node` stands in the page's own parts: its menu, its foot.
    fn frame(&self, mut node: usize) -> bool {
        while node != 0 {
            if ["nav", "footer", "aside", "form"].contains(&self.nodes[node].name.as_str()) {
                return true;
            }
            // (The page's own head; that of an article is about the article.)
            if self.nodes[node].name == "header" && !self.under(node, "article") {
                return true;
            }
            node = self.nodes[node].parent;
        }
        false
    }

    fn under(&self, mut node: usize, name: &str) -> bool {
        while node != 0 {
            node = self.nodes[node].parent;
            if self.nodes[node].name == name {
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    Opens,
    Closes,
    Alone,
}

/// The tag `text` begins with: its name, what it says, how it ends and how long
/// it is.
fn tag(text: &str) -> Option<(String, Vec<(String, String)>, Ends, usize)> {
    let bytes = text.as_bytes();
    let closes = bytes.get(1) == Some(&b'/');
    let from = if closes { 2 } else { 1 };
    let name_end = bytes[from.min(bytes.len())..].iter().position(|b| !(b.is_ascii_alphanumeric() || b":-_".contains(b))).map(|n| n + from)?;
    if name_end == from || !bytes[from].is_ascii_alphabetic() {
        return None;
    }
    let name = text[from..name_end].to_ascii_lowercase();
    let (mut at, mut attrs, mut alone) = (name_end, Vec::new(), false);
    loop {
        while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
            at += 1;
        }
        match *bytes.get(at)? {
            b'>' => break,
            b'/' => {
                alone = bytes.get(at + 1) == Some(&b'>');
                at += 1;
                continue;
            }
            _ => {}
        }
        let start = at;
        at += 1;
        while bytes.get(at).is_some_and(|b| !b.is_ascii_whitespace() && !b"=>/".contains(b)) {
            at += 1;
        }
        let key = text.get(start..at)?.to_ascii_lowercase();
        let mut look = at;
        while bytes.get(look).is_some_and(|b| b.is_ascii_whitespace()) {
            look += 1;
        }
        let mut value = "";
        if bytes.get(look) == Some(&b'=') {
            at = look + 1;
            while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
                at += 1;
            }
            match *bytes.get(at)? {
                quote @ (b'"' | b'\'') => {
                    let end = bytes[at + 1..].iter().position(|&b| b == quote)? + at + 1;
                    value = text.get(at + 1..end)?;
                    at = end + 1;
                }
                _ => {
                    let end = bytes[at..].iter().position(|b| b.is_ascii_whitespace() || *b == b'>').map(|n| n + at)?;
                    value = text.get(at..end)?;
                    at = end;
                }
            }
        }
        if attrs.len() < 40 {
            attrs.push((key, letters(value)));
        }
    }
    let ends = if closes {
        Ends::Closes
    } else if alone {
        Ends::Alone
    } else {
        Ends::Opens
    };
    Some((name, attrs, ends, at + 1))
}

/// What a page says its list is found under.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Kind {
    Catalog,
    WordPress,
    Feed,
}

/// The lists the page at `address` names, the best first.
pub(super) fn elsewhere(address: &str, html: &str) -> Vec<(String, Kind)> {
    let tree = Tree::of(html);
    let mut found: Vec<(String, Kind)> = tree
        .named(&["link"])
        .into_iter()
        .filter_map(|n| {
            let of = |name: &str| tree.attr(n, name).unwrap_or("").to_ascii_lowercase();
            let url = join(address, tree.attr(n, "href")?)?;
            let kind = match (of("rel").as_str(), of("type").as_str()) {
                ("https://api.w.org/", _) => Kind::WordPress,
                ("alternate", "application/json") if !url.contains("/wp-json/") => Kind::Catalog,
                ("alternate", "application/rss+xml" | "application/atom+xml") if !url.contains("/comments/") => Kind::Feed,
                _ => return None,
            };
            Some((url, kind))
        })
        .collect();
    // (A WordPress that does not name its lists is known by where its files lie: they are asked for under the
    // page, which may be the site in one of its languages, and at the site's own front.)
    if !found.iter().any(|(_, kind)| *kind == Kind::WordPress) && ["/wp-content/", "/wp-includes/"].iter().any(|place| html.contains(place)) {
        let page = address.split(['?', '#']).next().unwrap_or(address).trim_end_matches('/');
        let mut at = vec![format!("{page}/wp-json/"), format!("https://{}/wp-json/", host_of(address))];
        at.dedup();
        found.extend(at.into_iter().map(|url| (url, Kind::WordPress)));
    }
    found.sort_by_key(|(_, kind)| *kind);
    found.truncate(4);
    found
}

/// A file a page leads to.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::launcher) struct Lead {
    pub(in crate::launcher) url: String,
    pub(in crate::launcher) sha256: Option<String>,
}

/// The files a mod comes as that the page (or the part of one) `html` leads to,
/// each with the SHA-256 that stands beside it, where one file has one.
pub(super) fn files(address: &str, html: &str) -> Vec<Lead> {
    let tree = Tree::of(html);
    let mut seen = HashSet::new();
    let mut found: Vec<Lead> = tree
        .named(&["a"])
        .into_iter()
        .filter(|&n| !tree.frame(n))
        .filter_map(|n| join(address, tree.attr(n, "href")?))
        .filter(|url| is_file(url) && seen.insert(url.clone()))
        .map(|url| Lead { url, sha256: None })
        .collect();
    if let [only] = &mut found[..] {
        let text = tree.text(0);
        let mut sums = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit()));
        if let (Some(sum), None) = (sums.next(), sums.next()) {
            only.sha256 = Some(sum.to_ascii_lowercase());
        }
    }
    found
}

/// The download page a mod's page at `address` has under itself, where it has one: the mod's file
/// is behind it, and what else the page leads to is not the mod.
pub(super) fn way_in(address: &str, html: &str) -> Option<String> {
    const WORDS: [&str; 8] = ["download", "downloads", "telechargement", "descarga", "herunterladen", "pobieranie", "indirme", "files"];
    let under = format!("{}/", address.split(['?', '#']).next()?.trim_end_matches('/'));
    let tree = Tree::of(html);
    let all = tree.named(&["a"]).into_iter().filter_map(|n| join(address, tree.attr(n, "href")?));
    all.filter(|url| !is_file(url)).find(|url| url.strip_prefix(&under).is_some_and(|rest| WORDS.contains(&rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase().as_str())))
}

/// The address of the picture `n`: pictures that come late name it elsewhere.
fn picture_of(tree: &Tree, address: &str, n: usize) -> Option<String> {
    let from_set = |name: &str| tree.attr(n, name).and_then(|set| set.split(',').next()?.split_whitespace().next());
    let src = ["data-src", "data-lazy-src", "data-original"].iter().find_map(|name| tree.attr(n, name)).or_else(|| from_set("data-srcset"));
    let src = src.or_else(|| tree.attr(n, "src").filter(|s| !s.starts_with("data:"))).or_else(|| from_set("srcset"))?;
    let small = ["width", "height"].iter().any(|side| tree.attr(n, side).and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v < 60));
    join(address, src).filter(|url| !small && !path_of(url).to_ascii_lowercase().ends_with(".svg"))
}

pub(super) fn first_picture(address: &str, html: &str) -> Option<String> {
    let tree = Tree::of(html);
    tree.named(&["img"]).into_iter().find_map(|n| picture_of(&tree, address, n))
}

/// Whether `url` leads to one thing on the site of `address`: not to its front,
/// a list, a person or a way in.
fn leads_to_one(address: &str, url: &str) -> bool {
    const LISTS: [&str; 24] = [
        "category", "categories", "tag", "tags", "author", "authors", "user", "users", "member", "members", "profile", "page", "login", "register", "signup", "sign-up", "cart",
        "account", "search", "contact", "about", "privacy", "terms", "comments",
    ];
    let bare = |u: &str| host_of(u).trim_start_matches("www.").to_owned();
    let path = path_of(url).trim_end_matches('/').to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    bare(address) == bare(url) && !parts.is_empty() && path != path_of(address).trim_end_matches('/').to_ascii_lowercase() && !is_file(url) && !parts.iter().any(|p| LISTS.contains(p))
}

/// How far above its link a mod's box may be, and the fewest boxes that make a
/// list.
const LEVELS: usize = 8;
const FEWEST: usize = 3;

/// The mods the page `html` at `address` shows.
pub(super) fn list(address: &str, html: &str) -> Listing {
    let tree = Tree::of(html);
    let base = tree.named(&["base"]).first().and_then(|&n| join(address, tree.attr(n, "href")?)).unwrap_or_else(|| address.to_owned());
    let links: Vec<(usize, String)> = tree.named(&["a"]).into_iter().filter_map(|n| Some((n, join(&base, tree.attr(n, "href")?)?))).collect();
    let mut of_node: BTreeMap<usize, &str> = BTreeMap::new();
    for (n, url) in &links {
        if leads_to_one(address, url) {
            of_node.insert(*n, url.split('?').next().unwrap_or(url));
        }
    }
    // Each link's box: the largest part of the page that leads nowhere else.
    let mut boxes: BTreeMap<usize, &str> = BTreeMap::new();
    for (&link, &url) in &of_node {
        if tree.frame(link) {
            continue;
        }
        let mut at = link;
        for _ in 0..LEVELS {
            let above = tree.nodes[at].parent;
            if above == 0 || ["body", "html", "main"].contains(&tree.nodes[above].name.as_str()) {
                break;
            }
            if tree.all(above).iter().any(|n| of_node.get(n).is_some_and(|other| *other != url)) {
                break;
            }
            at = above;
        }
        boxes.insert(at, url);
    }
    // Boxes of one kind: the same element with the same first class. The kind
    // with the most is the list.
    let mut kinds: BTreeMap<(&str, &str), Vec<Listed>> = BTreeMap::new();
    for (&at, &url) in &boxes {
        if let Some(m) = box_of(&tree, &base, at, url) {
            let class = tree.attr(at, "class").and_then(|c| c.split_whitespace().next()).unwrap_or("");
            let kind = kinds.entry((tree.nodes[at].name.as_str(), class)).or_default();
            if kind.iter().all(|other| other.id != m.id) {
                kind.push(m);
            }
        }
    }
    let mods = kinds.into_values().filter(|kind| kind.len() >= FEWEST).max_by_key(Vec::len).unwrap_or_default();
    let next = links.iter().find(|(n, url)| {
        let rel = tree.attr(*n, "rel").unwrap_or("").to_ascii_lowercase();
        let class = tree.attr(*n, "class").unwrap_or("").to_ascii_lowercase();
        (rel.split_whitespace().any(|r| r == "next") || class.split_whitespace().any(|c| c == "next" || c.ends_with("-next") || c == "next-page")) && host_of(url) == host_of(address) && url != address
    });
    let next = next.map(|(_, url)| url.clone()).or_else(|| {
        let n = tree.named(&["link"]).into_iter().find(|&n| tree.attr(n, "rel") == Some("next"))?;
        join(&base, tree.attr(n, "href")?).filter(|url| host_of(url) == host_of(address))
    });
    let site = tree.named(&["meta"]).into_iter().find(|&n| tree.attr(n, "property") == Some("og:site_name")).and_then(|n| tree.attr(n, "content")).map(str::to_owned);
    let title = || tree.named(&["title"]).first().map(|&n| tree.text(n)).unwrap_or_default();
    let name = site.unwrap_or_else(|| title().split([" - ", " | ", " – "].as_slice().iter().find(|s| title().contains(**s)).copied().unwrap_or(" | ")).last().unwrap_or("").to_owned());
    Listing { name: name.trim().chars().take(40).collect(), next: next.filter(|_| !mods.is_empty()), mods }
}

/// The mod the box `at` shows; `None` where it lacks a picture or a title.
fn box_of(tree: &Tree, base: &str, at: usize, url: &str) -> Option<Listed> {
    let pictures = tree.within(at, &["img"]);
    let picture = pictures.iter().find_map(|&n| picture_of(tree, base, n))?;
    let heading = tree.within(at, &["h1", "h2", "h3", "h4", "h5", "h6"]).into_iter().map(|n| tree.text(n)).find(|t| !t.is_empty());
    let classed = || {
        let named = |n: &usize| tree.attr(*n, "class").is_some_and(|c| c.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "title" || w == "name"));
        tree.all(at).into_iter().skip(1).filter(named).map(|n| tree.text(n)).find(|t| !t.is_empty())
    };
    let linked = || {
        let mut links = tree.within(at, &["a"]);
        links.push(at);
        links.into_iter().filter(|&n| tree.nodes[n].name == "a").map(|n| tree.attr(n, "title").map_or_else(|| tree.text(n), str::to_owned)).max_by_key(|t| t.chars().count().min(120))
    };
    let alt = || pictures.iter().find_map(|&n| tree.attr(n, "alt").map(str::to_owned)).filter(|t| !t.is_empty());
    let title = heading.or_else(classed).or_else(|| linked().filter(|t| t.chars().count() >= 3)).or_else(alt)?;
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    if title.chars().count() < 3 {
        return None;
    }
    let all = tree.text(at);
    let updated = tree.within(at, &["time"]).into_iter().map(|n| day(tree.attr(n, "datetime").unwrap_or(&tree.text(n)))).find(|d| !d.is_empty()).unwrap_or_default();
    let author = tree.all(at).into_iter().skip(1).find(|&n| tree.attr(n, "class").is_some_and(|c| c.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "author")));
    let version = Some(version_in(&title)).filter(|v| !v.is_empty()).unwrap_or_else(|| version_in(&all.replacen(&title, " ", 1)));
    let about = tree.within(at, &["p"]).into_iter().map(|n| tree.text(n)).find(|t| t.chars().count() >= 20 && *t != title).unwrap_or_default();
    Some(Listed {
        id: url.to_owned(),
        title,
        author: author.map(|n| tree.text(n).chars().take(60).collect()).unwrap_or_default(),
        version,
        about: about.chars().take(1_500).collect(),
        updated,
        picture: Some(picture),
        page: Some(url.to_owned()),
        ..Listed::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_comes_out_plain() {
        assert_eq!(plain("a  b"), "a b");
        assert_eq!(plain("<p>One &amp; <b>t</b>wo</p><p>three &#8211; &#x34;</p><script>if (a<b) {}</script>"), "One & two three – 4");
        assert_eq!(plain("5 < 6 & 7 &unknown; 8"), "5 < 6 & 7 &unknown; 8");
    }

    #[test]
    fn broken_pages_are_read_as_far_as_they_go() {
        for text in ["<", "<a", "<a href=", "<a href='x", "</", "<!--", "<![CDATA[", "<li><li></ul></li>", "<a href=é>é</a>", "&", "&#xffffffff;", "<script>", "<p/ >"] {
            let _ = Tree::of(text).text(0);
            let _ = list("https://example.com/", text);
        }
        let deep = "<div>".repeat(5_000);
        assert!(Tree::of(&deep).nodes.len() > 1_000);
    }

    const PAGE: &str = r#"<html><head><title>All mods | Example Mods</title></head><body>
        <header><a href="/"><img src="logo.png"></a><a href="/mods/featured-one"><img src="f.png">Featured</a></header>
        <nav><a href="/category/cars">Cars</a></nav>
        <div class="grid">
          <div class="card big"><a href="/mods/lambo-pack"><img data-src="/img/1.webp" src="data:image/gif;base64,x"></a>
            <h3><a href="/mods/lambo-pack">Car Pack (157 Vehicles)</a></h3><a href="/author/sam" class="author">Sam</a><a href="/category/cars">Cars</a></div>
          <div class="card"><a href="/mods/motels?ref=list"><img srcset="/img/2.webp 1x, /img/2b.webp 2x"></a>
            <h3><a href="/mods/motels">Motels &#8211; Rooms</a></h3><span>0.8.1</span><time datetime="2026-12-21T09:00:00Z">a week ago</time></div>
          <div class="card"><a href="/mods/signs"><img src="/img/3.jpg"></a><h3><a href="/mods/signs">Signs LITE</a></h3><span>v3.0.0</span>
            <p>Real signs, shops and streets for the whole map.</p></div>
        </div>
        <a class="next page-numbers" href="/mods/page/2">Next</a><footer><a href="/mods/old"><img src="o.png">Old</a></footer></body></html>"#;

    #[test]
    fn boxes_that_look_alike_are_the_mods() {
        let l = list("https://example.com/mods", PAGE);
        assert_eq!((l.name.as_str(), l.next.as_deref()), ("Example Mods", Some("https://example.com/mods/page/2")));
        let seen: Vec<_> = l.mods.iter().map(|m| (m.title.as_str(), m.version.as_str(), m.picture.as_deref().unwrap_or(""))).collect();
        assert_eq!(
            seen,
            [
                ("Car Pack (157 Vehicles)", "", "https://example.com/img/1.webp"),
                ("Motels – Rooms", "0.8.1", "https://example.com/img/2.webp"),
                ("Signs LITE", "3.0.0", "https://example.com/img/3.jpg"),
            ]
        );
        assert_eq!((l.mods[0].author.as_str(), l.mods[1].updated.as_str()), ("Sam", "2026-12-21"));
        assert_eq!(l.mods[2].about, "Real signs, shops and streets for the whole map.");
        assert_eq!(l.mods[1].page.as_deref(), Some("https://example.com/mods/motels"));
    }

    #[test]
    fn a_page_without_a_list_has_none() {
        let l = list("https://example.com/", "<body><p>Hello</p><a href='/a'><img src='a.png'>One</a></body>");
        assert!(l.mods.is_empty() && l.next.is_none());
    }

    #[test]
    fn the_files_of_a_page_come_with_their_sum() {
        let sum = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let one = format!("<a href='/dl/a.zip'>Get</a> SHA-256: {sum} <a href='/readme.html'>more</a><footer><a href='/x.zip'>x</a></footer>");
        assert_eq!(files("https://example.com/m", &one), [Lead { url: "https://example.com/dl/a.zip".into(), sha256: Some(sum.into()) }]);
        // Two files and one sum: it is not said whose it is.
        let two = format!("<a href='a.zip'>1</a><a href='b.zip'>2</a> {sum}");
        assert!(files("https://example.com/m", &two).iter().all(|f| f.sha256.is_none()));
    }

    #[test]
    fn a_wordpress_is_known_by_its_files_too() {
        let at = |address: &str, html: &str| elsewhere(address, html).into_iter().filter(|f| f.1 == Kind::WordPress).map(|f| f.0).collect::<Vec<_>>();
        let html = "<img src='https://example.com/wp-content/uploads/a.jpg'>";
        assert_eq!(at("https://example.com/en/?a=1", html), ["https://example.com/en/wp-json/", "https://example.com/wp-json/"]);
        assert_eq!(at("https://example.com/", html), ["https://example.com/wp-json/"]);
        assert!(at("https://example.com/", "<img src='/content/a.jpg'>").is_empty());
    }

    #[test]
    fn a_mods_own_download_page_is_found() {
        let html = "<a href='/download/'>all</a><a href='/en/loader/'>needs</a><a href='https://example.com/other.zip'>x</a>\
            <a href='/en/lamps/comments/'>said</a><a href='/en/lamps/download/17/#now'>Download</a>";
        let way = way_in("https://example.com/en/lamps/", html).unwrap();
        assert!(way.starts_with("https://example.com/en/lamps/download/17/"), "{way}");
        assert_eq!(way_in("https://example.com/en/loader/", html), None);
    }

    #[test]
    fn a_page_names_its_other_lists_best_first() {
        let html = "<link rel='alternate' type='application/rss+xml' href='/feed/'><link rel='https://api.w.org/' href='https://example.com/wp-json/'>\
            <link rel='alternate' type='application/json' href='https://example.com/wp-json/wp/v2/pages/2'><link rel='alternate' type='application/json' href='mods.json'>";
        let found = elsewhere("https://example.com/", html);
        assert_eq!(found.iter().map(|f| f.1).collect::<Vec<_>>(), [Kind::Catalog, Kind::WordPress, Kind::Feed]);
        assert_eq!(found[0].0, "https://example.com/mods.json");
    }
}
