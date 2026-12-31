//! The Marketplace (2026-12-28): mods from the sources the player
//! adds, installed with one click like the components, kept up to date and
//! taken out again. The page is `window::page_market`; what a source says is
//! read by [`read`]; where a mod goes is `window::library::shop`'s to say.
//!
//! It comes with the sources it was built with ([`built_in`]; none unless the
//! build names some), and lists what the player names beside them. How it asks:
//!
//! - HTTPS only, and only named hosts of the open web ([`web`]); every redirect
//!   is asked the same.
//! - A site's `robots.txt` holds for its pages, and a host is asked at most once
//!   a second. Nothing is asked before the page is opened.
//! - A file is checked by its SHA-256 where its source gives one, and is never
//!   run: it is unpacked, looked at and put into the mods folder.
//! - Where a site gives its files only to a browser, the mod's page is opened
//!   and the file is taken from the Downloads folder once it is there.
//!
//! What is kept is in the launcher's folder: `market-sources.txt`,
//! `market-mods.txt`, and `market` for pictures and files on their way.

mod page;
pub(super) mod pictures;
pub(super) mod read;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use mudskipper_core::i18n::{format as tf, text as t};

use super::{addons, settings_file};
use super::window::library::shop::{self, Place};
pub(super) use page::Lead;
pub(super) use read::{Listed, newer};
use read::{FILES, Listing, host_of, path_of, web};

/// `href` as it is meant at `base` ([`read::join`]), for the downloader's redirects.
pub(super) fn join(base: &str, href: &str) -> Option<String> {
    read::join(base, href)
}

/// Told whenever something changed (from any thread).
pub(super) type Tell = Arc<dyn Fn() + Send + Sync>;
/// A source's address and the mod's name there.
pub(super) type Key = (String, String);

/// A source the player added.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Source {
    pub(super) address: String,
    pub(super) name: String,
}

/// What is known of a source in this session.
#[derive(Clone, Debug, Default)]
pub(super) struct Shelf {
    pub(super) mods: Vec<Listed>,
    pub(super) next: Option<String>,
    pub(super) reading: bool,
    /// It was asked, whatever came of it.
    pub(super) asked: bool,
    pub(super) trouble: Option<String>,
}

/// A mod installed from here.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub(super) key: Key,
    pub(super) title: String,
    pub(super) version: String,
    pub(super) updated: String,
    pub(super) picture: Option<String>,
    pub(super) page: Option<String>,
    pub(super) place: Place,
    /// The name of its record (`shop`).
    pub(super) name: String,
}

/// How far an install is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Step {
    Asking,
    Loading(u64, Option<u64>),
    Placing,
    /// The mod's page is open in the browser: its file is waited for.
    Waiting,
    /// Its page has more than one file: the player's to say which.
    Choose(Vec<Lead>),
    Failed(String),
}

impl Step {
    /// Something is being done.
    pub(super) fn busy(&self) -> bool {
        !matches!(self, Step::Choose(_) | Step::Failed(_))
    }
}

/// Said to the player once, by the window.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Said {
    Good(String),
    Bad(String),
    /// A page for the browser.
    Open(String),
}

#[derive(Default)]
pub(super) struct Market {
    loaded: bool,
    /// What the two lists were when they were read or written last ([`together`]).
    was: (Vec<Source>, Vec<Kept>),
    pub(super) sources: Vec<Source>,
    pub(super) shelves: HashMap<String, Shelf>,
    pub(super) kept: Vec<Kept>,
    /// Installs under way, each with the number of its run.
    busy: HashMap<Key, (u64, Step)>,
    /// The address being looked at before it becomes a source.
    pub(super) adding: Option<String>,
    said: Vec<Said>,
}

static MARKET: Mutex<Option<Market>> = Mutex::new(None);

/// The market, held: a short look from the window's thread, or a short change.
pub(super) struct Held(MutexGuard<'static, Option<Market>>);

impl std::ops::Deref for Held {
    type Target = Market;
    fn deref(&self) -> &Market {
        self.0.as_ref().expect("made where it is held")
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut Market {
        self.0.as_mut().expect("made where it is held")
    }
}

pub(super) fn market() -> Held {
    let mut held = MARKET.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_with(Market::default);
    Held(held)
}

/// The launcher's folder; none in the tests, which write nothing of the player's.
fn home() -> Option<PathBuf> {
    #[cfg(test)]
    return trial();
    #[cfg(not(test))]
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("mudskipper"))
}

/// In the tests, the folder that stands for the launcher's own; nowhere where
/// a test did not name one, so that no test writes into the player's.
#[cfg(test)]
static TRIAL: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(test)]
pub(super) fn trial() -> Option<PathBuf> {
    TRIAL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

const SOURCES: &str = "market-sources.txt";
const KEPT: &str = "market-mods.txt";
/// The most sources, and the most one answer of a source or a page may weigh.
const MOST_SOURCES: usize = 40;
const PAGE_LIMIT: u64 = 16 << 20;
/// The most a mod's file may weigh.
const FILE_LIMIT: u64 = 2 << 30;

/// One part of a line in a file of ours: no tab and no new line in it.
fn part(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sources_of(text: &str) -> Vec<Source> {
    let mut found: Vec<Source> = Vec::new();
    for line in text.lines() {
        let (address, name) = line.split_once('\t').unwrap_or((line, ""));
        let address = address.trim();
        if web(address) && found.len() < MOST_SOURCES && found.iter().all(|s| s.address != address) {
            let name = if name.trim().is_empty() { host_of(address) } else { name.trim() };
            found.push(Source { address: address.to_owned(), name: name.to_owned() });
        }
    }
    found
}

/// The first line of a list that has had the sources this program comes with: one of them the
/// player took out stays out.
const GIVEN: &str = "# given 1";

/// The sources this program was built with, in `MUD_MARKET_SOURCES`: `address|name`, more of them
/// behind a `;`. Named at build time and not here: this file is public, and an address may name
/// what is not to be named in it.
fn built_in(named: Option<&str>) -> Vec<Source> {
    sources_of(&named.unwrap_or_default().replace(';', "\n").replace('|', "\t"))
}

/// The list as it was kept, with `given` in front where it never had them.
fn with_given(kept: &str, given: Vec<Source>) -> (Vec<Source>, bool) {
    let mut sources = sources_of(kept);
    if given.is_empty() || kept.lines().next().is_some_and(|l| l.trim() == GIVEN) {
        return (sources, false);
    }
    let new: Vec<Source> = given.into_iter().filter(|g| sources.iter().all(|s| s.address != g.address)).collect();
    sources.splice(0..0, new);
    sources.truncate(MOST_SOURCES);
    (sources, true)
}

fn sources_text(sources: &[Source]) -> String {
    let lines: String = sources.iter().map(|s| format!("{}\t{}\n", s.address, part(&s.name))).collect();
    format!("{GIVEN}\n{lines}")
}

fn kept_of(text: &str) -> Vec<Kept> {
    let read = |line: &str| {
        let p: Vec<&str> = line.split('\t').collect();
        let [source, id, title, version, updated, picture, page, place, name] = p[..] else { return None };
        let link = |s: &str| Some(s.to_owned()).filter(|s| web(s));
        Some(Kept {
            key: (source.to_owned(), id.to_owned()),
            title: title.to_owned(),
            version: version.to_owned(),
            updated: updated.to_owned(),
            picture: link(picture),
            page: link(page),
            place: Place::of(place)?,
            name: name.to_owned(),
        })
    };
    text.lines().filter_map(read).collect()
}

fn kept_text(kept: &[Kept]) -> String {
    let link = |l: &Option<String>| l.clone().unwrap_or_default();
    let line = |k: &Kept| [part(&k.key.0), part(&k.key.1), part(&k.title), part(&k.version), part(&k.updated), link(&k.picture), link(&k.page), k.place.word().to_owned(), k.name.clone()].join("\t");
    kept.iter().map(|k| line(k) + "\n").collect()
}

/// `ours`, with what another launcher has done to the list since it `was` read or written here:
/// what stands new in `theirs` comes in, and what we have left alone is as it is there, or gone.
fn together<T: Clone + PartialEq>(was: &[T], ours: &[T], theirs: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<T> {
    let of = |list: &[T], one: &T| list.iter().find(|other| same(other, one)).cloned();
    let left_alone = |one: &T| of(was, one).as_ref() == Some(one);
    let kept = ours.iter().filter_map(|one| if left_alone(one) { of(theirs, one) } else { Some(one.clone()) });
    kept.chain(theirs.iter().filter(|one| of(was, one).is_none() && of(ours, one).is_none()).cloned()).collect()
}

impl Market {
    /// A mod's newest listing.
    pub(super) fn listed(&self, key: &Key) -> Option<&Listed> {
        self.shelves.get(&key.0)?.mods.iter().find(|m| m.id == key.1)
    }

    pub(super) fn kept(&self, key: &Key) -> Option<&Kept> {
        self.kept.iter().find(|k| k.key == *key)
    }

    pub(super) fn step(&self, key: &Key) -> Option<&Step> {
        self.busy.get(key).map(|(_, step)| step)
    }

    /// The listing `k` is behind: a newer version, or a later day where no
    /// version is said.
    pub(super) fn update_of(&self, k: &Kept) -> Option<&Listed> {
        let now = self.listed(&k.key)?;
        let versions = !now.version.is_empty() && !k.version.is_empty();
        let later = !now.updated.is_empty() && !k.updated.is_empty() && now.updated > k.updated;
        (if versions { newer(&now.version, &k.version) } else { later }).then_some(now)
    }

    pub(super) fn updates(&self) -> Vec<Key> {
        self.kept.iter().filter(|k| self.update_of(k).is_some()).map(|k| k.key.clone()).collect()
    }

    fn save(&mut self) {
        if let Some(home) = home() {
            self.save_in(&home);
        }
    }

    /// Reads the lists kept in `home`, with the `given` sources where they never had them; whether
    /// that made them others. Where one cannot be opened neither is taken: what is not known must
    /// not be written over (2026-12-30: it was taken for an empty one).
    fn read_in(&mut self, home: &Path, given: Vec<Source>) -> Result<bool> {
        let read = |name: &str| settings_file::to_change(&home.join(name)).with_context(|| format!("opening {name}"));
        let (sources, kept) = (read(SOURCES)?, read(KEPT)?);
        self.was = (sources_of(&sources), kept_of(&kept));
        let (sources, new) = with_given(&sources, given);
        (self.sources, self.kept, self.loaded) = (sources, self.was.1.clone(), true);
        Ok(new)
    }

    /// Takes in what another launcher has written into the lists since (2026-12-31: the one that
    /// wrote last put its own over it, and what the other had installed was in no list any more).
    /// A list that is not there says nothing.
    fn take_in(&mut self, home: &Path) -> Result<()> {
        let read = |name: &str| -> Result<Option<String>> {
            let file = home.join(name);
            if !file.exists() {
                return Ok(None);
            }
            settings_file::to_change(&file).map(Some).with_context(|| format!("opening {name}"))
        };
        if let Some(text) = read(SOURCES)? {
            self.sources = together(&self.was.0, &self.sources, &sources_of(&text), |a, b| a.address == b.address);
            self.sources.truncate(MOST_SOURCES);
        }
        if let Some(text) = read(KEPT)? {
            self.kept = together(&self.was.1, &self.kept, &kept_of(&text), |a, b| a.key == b.key);
        }
        Ok(())
    }

    fn write_in(&mut self, home: &Path) -> Result<()> {
        ensure!(self.loaded, "{KEPT} could not be opened before, so it is left as it is");
        std::fs::create_dir_all(home)?;
        self.take_in(home)?;
        let write = |name: &str, text: &str| settings_file::write(&home.join(name), text).with_context(|| format!("writing {name}"));
        write(SOURCES, &sources_text(&self.sources))?;
        self.was.0.clone_from(&self.sources);
        write(KEPT, &kept_text(&self.kept))?;
        self.was.1.clone_from(&self.kept);
        Ok(())
    }

    fn save_in(&mut self, home: &Path) {
        if let Err(e) = self.write_in(home) {
            tracing::warn!(error = %e, "the Marketplace's list could not be written");
            self.said.push(Said::Bad(e.to_string()));
        }
    }

    /// For the window: what is to be said since it asked last.
    pub(super) fn take_said(&mut self) -> Vec<Said> {
        std::mem::take(&mut self.said)
    }
}

/// The page is opened: what is kept is read, and each source that was not
/// asked in this session is.
pub(super) fn opened(tell: &Tell) {
    let mut m = market();
    let mut unread = false;
    if !m.loaded
        && let Some(home) = home()
    {
        match m.read_in(&home, built_in(option_env!("MUD_MARKET_SOURCES"))) {
            Ok(new) => {
                if new {
                    m.save();
                }
                clear_coming(&home, alive);
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "the Marketplace's list could not be read");
                m.said.push(Said::Bad(format!("{e:#}")));
                unread = true;
            }
        }
    }
    // (Taken out on the Mods page, or by hand: not ours any more. Not asked while a mod is put in
    // or taken out: an update's old one is away for a moment.)
    if home().is_some()
        && let Some(_turn) = shop::idle()
    {
        let before = m.kept.len();
        m.kept.retain(|k| shop::there(k.place, &k.name).is_some());
        if m.kept.len() != before {
            m.save();
        }
    }
    let todo: Vec<String> = m.sources.iter().map(|s| s.address.clone()).filter(|a| !m.shelves.get(a).is_some_and(|s| s.asked || s.reading)).collect();
    drop(m);
    if unread {
        tell();
    }
    ask(todo, tell);
}

/// Every source asked anew.
pub(super) fn refresh(tell: &Tell) {
    let todo = market().sources.iter().map(|s| s.address.clone()).collect();
    ask(todo, tell);
}

/// Asks each of `sources`, one after the other, on a thread of its own.
fn ask(sources: Vec<String>, tell: &Tell) {
    let mut m = market();
    let todo: Vec<String> = sources.into_iter().filter(|a| !m.shelves.get(a).is_some_and(|s| s.reading)).collect();
    for address in &todo {
        m.shelves.entry(address.clone()).or_default().reading = true;
    }
    drop(m);
    if todo.is_empty() {
        return;
    }
    let tell = tell.clone();
    std::thread::spawn(move || {
        for address in todo {
            let said = read::open(&address, &polite);
            let mut m = market();
            if m.sources.iter().all(|s| s.address != address) {
                m.shelves.remove(&address);
                continue;
            }
            let shelf = m.shelves.entry(address.clone()).or_default();
            (shelf.reading, shelf.asked) = (false, true);
            match said {
                Ok(listing) => {
                    shelf.trouble = listing.mods.is_empty().then(|| t("launcher.market.no_mods").to_owned());
                    (shelf.mods, shelf.next) = (listing.mods, listing.next);
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), host = host_of(&address), "a source of mods did not answer");
                    shelf.trouble = Some(e.to_string());
                }
            }
            drop(m);
            tell();
        }
    });
}

/// More of the list of `source`.
pub(super) fn more(source: &str, tell: &Tell) {
    let mut m = market();
    let Some(shelf) = m.shelves.get_mut(source).filter(|s| !s.reading) else { return };
    let Some(next) = shelf.next.take() else { return };
    shelf.reading = true;
    drop(m);
    let (tell, source) = (tell.clone(), source.to_owned());
    std::thread::spawn(move || {
        let said = read::open(&next, &polite);
        let mut m = market();
        if let Some(shelf) = m.shelves.get_mut(&source) {
            shelf.reading = false;
            match said {
                Ok(listing) => add_to(shelf, listing, &next),
                Err(e) => {
                    shelf.next = Some(next);
                    m.said.push(Said::Bad(e.to_string()));
                }
            }
        }
        drop(m);
        tell();
    });
}

/// The next part of a list at the end of `shelf`; it ends where nothing new comes.
fn add_to(shelf: &mut Shelf, listing: Listing, from: &str) {
    let before = shelf.mods.len();
    for m in listing.mods {
        if shelf.mods.iter().all(|other| other.id != m.id) {
            shelf.mods.push(m);
        }
    }
    shelf.next = listing.next.filter(|next| next != from && shelf.mods.len() > before && before < 5_000);
}

/// What the player typed as an address, whole.
pub(super) fn address_of(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let rest = typed.split_once("://").map_or(typed, |(_, rest)| rest);
    let whole = join("https://none.invalid.example/", &format!("https://{rest}"))?;
    (typed.contains('.') && !typed.contains(char::is_whitespace)).then_some(whole)
}

/// Why `typed` cannot be added, where it cannot.
pub(super) fn address_fault(typed: &str) -> Option<String> {
    let Some(address) = address_of(typed) else { return Some(t("launcher.market.add.bad").to_owned()) };
    let m = market();
    if m.sources.iter().any(|s| s.address == address) {
        return Some(t("launcher.market.add.there").to_owned());
    }
    (m.sources.len() >= MOST_SOURCES).then(|| t("launcher.market.add.many").to_owned())
}

/// Looks at `address` and makes it a source where it has mods to show.
pub(super) fn add(address: String, tell: &Tell) {
    let mut m = market();
    if m.adding.is_some() {
        return;
    }
    m.adding = Some(address.clone());
    drop(m);
    let tell = tell.clone();
    std::thread::spawn(move || {
        let said = read::open(&address, &polite);
        let mut m = market();
        m.adding = None;
        match said {
            Ok(listing) if !listing.mods.is_empty() => {
                m.said.push(Said::Good(tf("launcher.market.added", &[&listing.name])));
                m.sources.push(Source { address: address.clone(), name: listing.name });
                m.shelves.insert(address, Shelf { mods: listing.mods, next: listing.next, asked: true, ..Shelf::default() });
                m.save();
            }
            Ok(_) => m.said.push(Said::Bad(tf("launcher.market.add.none", &[&host_of(&address)]))),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), host = host_of(&address), "a source of mods could not be added");
                m.said.push(Said::Bad(tf("launcher.market.add.failed", &[&host_of(&address), &e])));
            }
        }
        drop(m);
        tell();
    });
}

/// Forgets a source; the mods from it stay, and what an install from it failed at goes.
pub(super) fn forget(address: &str) {
    let mut m = market();
    m.sources.retain(|s| s.address != address);
    m.shelves.remove(address);
    m.busy.retain(|key, (_, step)| key.0 != address || step.busy());
    m.save();
}

// ---- asking ------------------------------------------------------------

/// When each host may be asked next, and what its `robots.txt` says.
static TURNS: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
static ROBOTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Waits until it is the launcher's turn at `host`: once a second.
fn turn(host: &str) {
    let now = Instant::now();
    let mut held = TURNS.lock().unwrap_or_else(|e| e.into_inner());
    let turns = held.get_or_insert_with(HashMap::new);
    let at = turns.get(host).copied().filter(|at| *at > now).unwrap_or(now);
    turns.insert(host.to_owned(), at + Duration::from_secs(1));
    drop(held);
    std::thread::sleep(at - now);
}

/// The whole answer of `url`, at most `limit` bytes.
fn answer(url: &str, limit: u64) -> Result<Vec<u8>> {
    turn(host_of(url));
    let mut bytes = Vec::new();
    addons::web_get(url, limit, &web, &mut |chunk, _| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(bytes)
}

/// A page or a list of a source, where the site lets it be read.
fn polite(url: &str) -> Result<Vec<u8>> {
    let host = host_of(url).to_owned();
    // (GitHub's own interface is there to be asked.)
    if host != "api.github.com" {
        let known = ROBOTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&host).cloned();
        let rules = known.unwrap_or_else(|| {
            // (No such file: no rules.)
            let rules = answer(&format!("https://{host}/robots.txt"), 512 << 10).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            ROBOTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(host.clone(), rules.clone());
            rules
        });
        ensure!(read::robots_let(&rules, path_of(url)), "{}", tf("launcher.market.robots", &[&host]));
    }
    answer(url, PAGE_LIMIT)
}

// ---- installing --------------------------------------------------------

static RUN: AtomicU64 = AtomicU64::new(1);

/// Said for an install that was called off: nothing is told of it.
#[derive(Debug)]
struct CalledOff;

impl std::fmt::Display for CalledOff {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("called off")
    }
}

impl std::error::Error for CalledOff {}

/// One install on its way.
struct Run {
    key: Key,
    number: u64,
    tell: Tell,
    /// When the window was told last: a download tells often.
    told: Mutex<Instant>,
}

impl Run {
    /// Says how far it is; an error where it was called off.
    fn at(&self, step: Step) -> Result<()> {
        let mut m = market();
        let Some(now) = m.busy.get_mut(&self.key).filter(|(number, _)| *number == self.number) else { bail!(CalledOff) };
        let same = matches!((&now.1, &step), (Step::Loading(..), Step::Loading(..)) | (Step::Waiting, Step::Waiting));
        now.1 = step;
        drop(m);
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        if !same || told.elapsed() > Duration::from_millis(60) {
            *told = Instant::now();
            drop(told);
            (self.tell)();
        }
        Ok(())
    }
}

/// Installs the mod `key` (or its update): its file, or the one of `from`
/// where the player chose among several.
pub(super) fn install(key: &Key, from: Option<Lead>, tell: &Tell) {
    let mut m = market();
    let Some(listed) = m.listed(key).cloned() else {
        // (Its source was taken out, or lists it no more, 2026-12-31: nothing was said.)
        let title = m.kept(key).map_or(&key.1, |k| &k.title);
        let said = tf("launcher.market.failed", &[title, &t("launcher.market.no_file")]);
        m.said.push(Said::Bad(said));
        drop(m);
        return tell();
    };
    if m.step(key).is_some_and(Step::busy) {
        return;
    }
    let number = RUN.fetch_add(1, Ordering::Relaxed);
    m.busy.insert(key.clone(), (number, Step::Asking));
    let old = m.kept(key).cloned();
    drop(m);
    tell();
    let run = Run { key: key.clone(), number, tell: tell.clone(), told: Mutex::new(Instant::now()) };
    std::thread::spawn(move || {
        let done = carry_out(&run, &listed, from, old.as_ref());
        let mut m = market();
        let ours = m.busy.get(&run.key).is_some_and(|(number, _)| *number == run.number);
        match done {
            Ok(Some(put)) => {
                if ours {
                    m.busy.remove(&run.key);
                }
                m.kept.retain(|k| k.key != run.key);
                m.kept.push(Kept {
                    key: run.key.clone(),
                    title: listed.title.clone(),
                    version: listed.version.clone(),
                    updated: listed.updated.clone(),
                    picture: listed.picture.clone(),
                    page: listed.page.clone(),
                    place: put.place,
                    name: put.name,
                });
                m.kept.sort_by_key(|k| k.title.to_lowercase());
                m.save();
                let said = if put.vise_on { "launcher.market.installed_vise" } else { "launcher.mods.zip.installed" };
                m.said.push(Said::Good(tf(said, &[&listed.title])));
            }
            // (The player's to choose.)
            Ok(None) => {}
            Err(e) if e.is::<CalledOff>() || !ours => {}
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), host = host_of(&run.key.0), "a mod was not installed");
                m.busy.insert(run.key.clone(), (run.number, Step::Failed(e.to_string())));
                m.said.push(Said::Bad(tf("launcher.market.failed", &[&listed.title, &e])));
            }
        }
        drop(m);
        (run.tell)();
    });
}

/// Calls off an install, or closes what one that failed said.
pub(super) fn call_off(key: &Key) {
    market().busy.remove(key);
}

/// Takes an installed mod out again.
pub(super) fn take(key: &Key) -> Result<()> {
    let Some(kept) = market().kept(key).cloned() else { return Ok(()) };
    take_now(kept.place, &kept.name)?;
    let mut m = market();
    m.kept.retain(|k| k.key != *key);
    m.save();
    Ok(())
}

/// [`shop::take`], but not while a mod is put in: waited for, that held the window (2026-12-31).
fn take_now(place: Place, name: &str) -> Result<()> {
    ensure!(shop::idle().is_some(), "{}", t("launcher.mods.busy"));
    shop::take(place, name)
}

/// Where files on their way are kept, each install in a folder of its own.
fn coming(number: u64) -> Result<PathBuf> {
    let dir = coming_in(&home().context("the launcher's folder is not known")?, number);
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// (With this process in its name, 2026-12-30: a second launcher counts its installs from 1 too.)
fn coming_in(home: &Path, number: u64) -> PathBuf {
    home.join("market").join("coming").join(format!("{}-{number}", std::process::id()))
}

/// Removes what installs that were cut off left on their way; not what another launcher that is
/// running (`alive`) has there.
fn clear_coming(home: &Path, alive: impl Fn(u32) -> bool) {
    for entry in std::fs::read_dir(home.join("market").join("coming")).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let of = name.split_once('-').and_then(|(pid, _)| pid.parse().ok());
        if !of.is_some_and(|pid| pid != std::process::id() && alive(pid)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether the process `pid` is running, as far as Windows says.
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: a process asked for by its number, only to see whether it has ended; the handle is
    // closed once.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let runs = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        CloseHandle(process);
        runs
    }
}

/// What a file is, by how it begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Zip,
    /// Unpacked by Windows' own `tar`: 7z and RAR.
    Packed,
    Dll,
    Script,
    Page,
    Unknown,
}

fn form_of(head: &[u8], name: &str) -> Form {
    let start = String::from_utf8_lossy(&head[..head.len().min(512)]).trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
    let lower = name.to_ascii_lowercase();
    if head.starts_with(b"PK\x03\x04") {
        Form::Zip
    } else if head.starts_with(b"7z\xbc\xaf\x27\x1c") || head.starts_with(b"Rar!\x1a\x07") {
        Form::Packed
    } else if head.starts_with(b"MZ") && [".asi", ".dll"].iter().any(|end| lower.ends_with(end)) {
        Form::Dll
    } else if start.starts_with("<!doctype html") || start.starts_with("<html") {
        Form::Page
    } else if [".luau", ".lua"].iter().any(|end| lower.ends_with(end)) {
        Form::Script
    } else {
        Form::Unknown
    }
}

/// The name of the file at `url`.
fn file_name(url: &str) -> String {
    let last = path_of(url).rsplit('/').next().unwrap_or("");
    let name: String = last.replace("%20", " ").chars().filter(|c| !c.is_control() && !"<>:\"|?*\\/%".contains(*c)).take(80).collect();
    let name = name.trim().trim_end_matches('.').to_owned();
    if name.is_empty() { "mod".to_owned() } else { name }
}

/// The install itself. `None`: the player has to choose a file first.
fn carry_out(run: &Run, listed: &Listed, from: Option<Lead>, old: Option<&Kept>) -> Result<Option<shop::Put>> {
    let dir = coming(run.number)?;
    let done = (|| {
        let mut at = listed.page.clone();
        let lead = match from.or_else(|| listed.file.clone().map(|url| Lead { url, sha256: listed.sha256.clone() })) {
            Some(lead) => Some(lead),
            None if !listed.files.is_empty() => {
                run.at(Step::Choose(listed.files.clone()))?;
                return Ok(None);
            }
            None => match find_file(listed)? {
                Found::One(lead) => Some(lead),
                Found::Several(leads) => {
                    run.at(Step::Choose(leads))?;
                    return Ok(None);
                }
                Found::Behind(page) => {
                    at = Some(page);
                    None
                }
            },
        };
        let loaded = lead.map(|lead| load(run, &lead, &dir)).transpose()?.flatten();
        let file = match loaded {
            Some(file) => file,
            // Its site gives files to a browser alone.
            None => from_browser(run, listed, at)?,
        };
        run.at(Step::Placing)?;
        let files = open(run, &file, &dir)?;
        run.at(Step::Placing)?;
        shop::put(&listed.title, files, old.map(|k| (k.place, k.name.as_str()))).map(Some)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    done
}

/// What a mod's own page has for it.
enum Found {
    One(Lead),
    Several(Vec<Lead>),
    /// For a browser alone: the page that has it.
    Behind(String),
}

fn find_file(listed: &Listed) -> Result<Found> {
    let Some(url) = &listed.page else { bail!("{}", t("launcher.market.no_file")) };
    // (A page that does not answer the launcher, or is not for programs, may answer a browser.)
    let Ok(said) = polite(url) else { return Ok(Found::Behind(url.clone())) };
    let said = String::from_utf8_lossy(&said).into_owned();
    let (url, said) = match page::way_in(url, &said) {
        None => (url.clone(), said),
        Some(way) => match polite(&way) {
            Ok(said) => (way, String::from_utf8_lossy(&said).into_owned()),
            Err(_) => return Ok(Found::Behind(way)),
        },
    };
    let mut files = page::files(&url, &said);
    Ok(match files.len() {
        0 => Found::Behind(url),
        1 => Found::One(files.remove(0)),
        _ => {
            files.truncate(12);
            Found::Several(files)
        }
    })
}

/// Downloads `lead`; `None` where a page came and not a file.
fn load(run: &Run, lead: &Lead, dir: &Path) -> Result<Option<PathBuf>> {
    use std::io::Write as _;
    let to = dir.join(file_name(&lead.url));
    let mut file = std::fs::File::create(&to).with_context(|| format!("writing {}", to.display()))?;
    let (mut done, mut head) = (0u64, Vec::new());
    run.at(Step::Loading(0, None))?;
    turn(host_of(&lead.url));
    let got = addons::web_get(&lead.url, FILE_LIMIT, &web, &mut |chunk, total| {
        file.write_all(chunk)?;
        if head.len() < 512 {
            head.extend_from_slice(&chunk[..chunk.len().min(512)]);
        }
        done += chunk.len() as u64;
        run.at(Step::Loading(done, total))
    });
    drop(file);
    if let Err(e) = got {
        // (Not for the launcher: "forbidden", "sign in first", "are you a person?".)
        let shut = ["HTTP 401", "HTTP 403", "HTTP 429", "HTTP 503"].iter().any(|word| e.to_string().contains(word));
        return if shut { Ok(None) } else { Err(e) };
    }
    if form_of(&head, &to.to_string_lossy()) == Form::Page {
        return Ok(None);
    }
    if let Some(pin) = &lead.sha256 {
        let got = addons::sha256_read(std::fs::File::open(&to)?, FILE_LIMIT)?;
        ensure!(got.eq_ignore_ascii_case(pin), "{}", t("launcher.market.wrong_sum"));
    }
    Ok(Some(to))
}

/// The files in the file `from`, each with its bytes.
fn open(run: &Run, from: &Path, dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    use std::io::Read as _;
    let name = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut head = vec![0u8; 512];
    let n = std::fs::File::open(from).with_context(|| format!("opening {}", from.display()))?.read(&mut head)?;
    match form_of(&head[..n], &name) {
        Form::Zip => addons::read_zip(from),
        Form::Packed => {
            let to = dir.join("unpacked");
            unpack(run, from, &to)?;
            shop::folder(&to)
        }
        Form::Dll | Form::Script => Ok(vec![(name, std::fs::read(from)?)]),
        Form::Page | Form::Unknown => bail!("{}", t("launcher.market.no_mod")),
    }
}

/// The most files and folders a 7z or RAR may unpack to, as a ZIP's.
const MOST_FILES: usize = 4_000;

/// How large `dir` is by now, and how many files and folders it holds.
fn weight(dir: &Path) -> (u64, usize) {
    let mut all = (0, 0);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        let (bytes, files) = if meta.is_dir() { weight(&entry.path()) } else { (meta.len(), 0) };
        all = (all.0 + bytes, all.1 + files + 1);
        if all.0 > FILE_LIMIT || all.1 > MOST_FILES {
            break;
        }
    }
    all
}

/// Whether `dir` is more than a mod may be.
fn too_much(dir: &Path) -> bool {
    let (bytes, files) = weight(dir);
    bytes > FILE_LIMIT || files > MOST_FILES
}

/// Unpacks a 7z or RAR file into the new folder `to` with Windows' own `tar`,
/// which keeps what it unpacks inside; stopped where it grows too large, has too
/// many files or the install is called off.
fn unpack(run: &Run, from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    /// No console window of its own.
    const NO_WINDOW: u32 = 0x0800_0000;
    std::fs::create_dir(to).with_context(|| format!("making {}", to.display()))?;
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut tar = Command::new(windows.join("System32").join("tar.exe"));
    tar.arg("-xf").arg(from).arg("-C").arg(to).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW);
    let mut child = tar.spawn().with_context(|| t("launcher.market.no_7z"))?;
    loop {
        if let Some(end) = child.try_wait()? {
            ensure!(end.success(), "{}", t("launcher.market.no_7z"));
            return Ok(());
        }
        let fault = run.at(Step::Placing).err().or_else(|| too_much(to).then(|| anyhow::anyhow!("{}", t("launcher.mods.import.large"))));
        if let Some(e) = fault {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

// ---- from the browser --------------------------------------------------

/// How long a file is waited for.
const PATIENCE: Duration = Duration::from_secs(20 * 60);

/// An install that waits for its file from the browser.
struct Waiter {
    /// Its run's.
    number: u64,
    page: String,
    title: String,
}

/// The installs that wait, and the files that were taken, each with when: a file is one mod's.
#[derive(Default)]
struct Waiting {
    now: Vec<Waiter>,
    taken: Vec<(PathBuf, SystemTime)>,
}

static WAITING: Mutex<Waiting> = Mutex::new(Waiting { now: Vec::new(), taken: Vec::new() });

fn waiting() -> MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

impl Waiting {
    /// Lets the install `number` wait, where none does for a file of the same site.
    fn enter(&mut self, number: u64, page: &str, title: &str) -> bool {
        let free = self.now.iter().all(|w| site(&w.page) != site(page));
        if free {
            self.now.push(Waiter { number, page: page.to_owned(), title: title.to_owned() });
        }
        free
    }

    /// Whether the file `name` with the browser's `mark` is the one `number` waits for: it is from
    /// its site, or from no other waiting install's and has more words of its title in its name
    /// than of another's. (A site may give its files from one that is not its own.)
    fn theirs(&self, number: u64, mark: &str, name: &str) -> bool {
        let Some(own) = self.now.iter().find(|w| w.number == number) else { return false };
        let from: Vec<String> = mark.lines().filter_map(|l| l.strip_prefix("ReferrerUrl=").or_else(|| l.strip_prefix("HostUrl="))).filter(|u| u.starts_with("http")).map(site).collect();
        if from.contains(&site(&own.page)) {
            return true;
        }
        let mut others = self.now.iter().filter(|w| w.number != number);
        let words = words_in(&own.title, name);
        words > 0 && others.all(|w| !from.contains(&site(&w.page)) && words_in(&w.title, name) < words)
    }

    /// Whether `file` went to an install since `since`.
    fn is_taken(&self, file: &Path, since: SystemTime) -> bool {
        self.taken.iter().any(|(taken, at)| taken == file && *at >= since)
    }
}

/// How many of the longer words of `title` are in the file's `name` (in small letters).
fn words_in(title: &str, name: &str) -> usize {
    title.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| word.chars().count() >= 4 && name.contains(word)).count()
}

/// The site of `url` without its `www.` and the like: files stand on a host beside it.
fn site(url: &str) -> String {
    let host = host_of(url).to_ascii_lowercase();
    let parts: Vec<&str> = host.split('.').collect();
    let keep = if parts.len() > 2 && parts[parts.len() - 2].len() <= 3 { 3 } else { 2 };
    parts[parts.len().saturating_sub(keep)..].join(".")
}

/// A place among the [`Waiting`], given back when it is dropped.
struct InLine(u64);

impl Drop for InLine {
    fn drop(&mut self) {
        waiting().now.retain(|w| w.number != self.0);
    }
}

fn wait_for(number: u64, page: &str, title: &str) -> Option<InLine> {
    waiting().enter(number, page, title).then_some(InLine(number))
}

/// Opens the page `at` (the mod's, or the one its file is behind) in the
/// browser and gives the file once it is in the Downloads folder.
fn from_browser(run: &Run, listed: &Listed, at: Option<String>) -> Result<PathBuf> {
    let Some(page) = &at else { bail!("{}", t("launcher.market.no_file")) };
    let downloads = downloads().with_context(|| t("launcher.market.no_downloads"))?;
    // (One of a site at a time: whose file it is could not be told.)
    let _place = loop {
        if let Some(place) = wait_for(run.number, page, &listed.title) {
            break place;
        }
        run.at(Step::Asking)?;
        std::thread::sleep(Duration::from_millis(400));
    };
    let since = SystemTime::now();
    run.at(Step::Waiting)?;
    market().said.push(Said::Open(page.clone()));
    (run.tell)();
    let (began, mut last) = (Instant::now(), HashMap::new());
    while began.elapsed() < PATIENCE {
        std::thread::sleep(Duration::from_millis(800));
        run.at(Step::Waiting)?;
        let mut waiting = waiting();
        let now = come(&downloads, since, &waiting, run.number);
        // (Whole: as large as at the last look.)
        if let Some((file, _)) = now.iter().find(|(file, size)| last.get(*file) == Some(*size)) {
            waiting.taken.push((file.clone(), SystemTime::now()));
            return Ok(file.clone());
        }
        last = now;
    }
    bail!("{}", t("launcher.market.waited"))
}

/// The files that came into `downloads` since `since`, are the mod's the install `number` waits for
/// ([`Waiting::theirs`]) and no other install's.
fn come(downloads: &Path, since: SystemTime, waiting: &Waiting, number: u64) -> HashMap<PathBuf, u64> {
    let entries = std::fs::read_dir(downloads).into_iter().flatten().flatten();
    let mut found = HashMap::new();
    for entry in entries {
        let (path, name) = (entry.path(), entry.file_name().to_string_lossy().to_ascii_lowercase());
        let Ok(meta) = entry.metadata() else { continue };
        let new = meta.modified().is_ok_and(|at| at >= since) || meta.created().is_ok_and(|at| at >= since);
        if !meta.is_file() || meta.len() == 0 || !new || !FILES.iter().any(|end| name.ends_with(end)) {
            continue;
        }
        // (The mark Windows' browsers leave: where the file is from.)
        let mark = std::fs::read(format!("{}:Zone.Identifier", path.display())).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        if !waiting.is_taken(&path, since) && waiting.theirs(number, &mark, &name) {
            found.insert(path, meta.len());
        }
    }
    found
}

fn downloads() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: a known folder's name and a place for the text, which is freed below.
    let got = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut text) };
    let path = (got >= 0 && !text.is_null()).then(|| {
        // SAFETY: a NUL-terminated text Windows gave us.
        let len = (0..).take_while(|&n| unsafe { *text.add(n) } != 0).count();
        // SAFETY: that many characters of it.
        PathBuf::from(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(text, len) }))
    });
    // SAFETY: Windows' own text or null, freed once.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

/// For the page's pictures and tests: a market with something of everything.
#[cfg(test)]
pub(super) fn sample(empty: bool) {
    let mut m = market();
    *m = Market { loaded: true, ..Market::default() };
    if empty {
        return;
    }
    let (one, two) = ("https://mods.example.com/list.json".to_owned(), "https://github.com/some-one/night-drive".to_owned());
    m.sources = vec![Source { address: one.clone(), name: "Example mods".into() }, Source { address: two.clone(), name: "night-drive".into() }];
    let listed = |n: usize, title: &str, version: &str| Listed {
        id: format!("mod-{n}"),
        title: title.into(),
        author: "Someone".into(),
        version: version.into(),
        about: "More light at night, with a brightness of its own for each kind of lamp. Works by day too.".into(),
        needs: if n == 1 { vec!["A menu".into()] } else { vec![] },
        updated: format!("2026-12-{:02}", 27 - n),
        page: Some(format!("https://mods.example.com/{n}")),
        file: Some(format!("https://mods.example.com/{n}.zip")),
        ..Listed::default()
    };
    let titles = ["Car Pack (157 Vehicles)", "Neon Motels: Rooms, Signs and a Very Long Name That Does Not Fit", "Brand Signs LITE", "Cinema", "Beach Camp Tents", "Working Radios", "First Person Hands", "Better Rain"];
    let mods = titles.iter().enumerate().map(|(n, title)| listed(n, title, ["2.0", "0.8.1", "3.0.0", ""][n % 4])).collect();
    m.shelves.insert(one.clone(), Shelf { mods, next: Some("https://mods.example.com/2".into()), asked: true, ..Shelf::default() });
    m.shelves.insert(two.clone(), Shelf { asked: true, trouble: Some("example.com answered HTTP 500".into()), ..Shelf::default() });
    let kept = |n: usize, title: &str, version: &str| Kept {
        key: (one.clone(), format!("mod-{n}")),
        title: title.into(),
        version: version.into(),
        updated: "2026-12-01".into(),
        picture: None,
        page: Some("https://mods.example.com/1".into()),
        place: Place::Mods,
        name: title.into(),
    };
    m.kept = vec![kept(1, titles[1], "0.8.0"), kept(2, titles[2], "3.0.0")];
    m.busy.insert((one.clone(), "mod-0".into()), (1, Step::Loading(31 << 20, Some(88 << 20))));
    m.busy.insert((one.clone(), "mod-3".into()), (2, Step::Waiting));
    let lead = |name: &str| Lead { url: format!("https://mods.example.com/files/{name}"), sha256: None };
    m.busy.insert((one.clone(), "mod-4".into()), (3, Step::Choose(vec![lead("camp-small.zip"), lead("camp-large.zip")])));
    m.busy.insert((one, "mod-5".into()), (4, Step::Failed("mods.example.com answered HTTP 500".into())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_comes_back_as_it_was() {
        let sources = vec![Source { address: "https://example.com/list.json".into(), name: "Example".into() }, Source { address: "https://example.com/b".into(), name: "B".into() }];
        assert_eq!(sources_of(&sources_text(&sources)), sources);
        // No address of the player's own network, and none twice.
        assert_eq!(sources_of("https://192.168.0.1/\tx\nhttps://example.com/a\nhttps://example.com/a\tagain\n").len(), 1);
        // The sources of the build: there at the first start and beside those of an older list,
        // once; one the player took out stays out. A build that names none changes nothing.
        let given = || built_in(Some("https://example.com/mods/|Some mods;https://192.168.0.1/|x"));
        assert_eq!(given(), [Source { address: "https://example.com/mods/".into(), name: "Some mods".into() }]);
        assert_eq!(with_given("", given()), (given(), true));
        let (both, new) = with_given("https://example.com/a\tMine\n", given());
        assert!(new && both.len() == 2 && both[0] == given()[0]);
        assert_eq!(with_given(&sources_text(&both), given()), (both, false));
        assert_eq!(with_given(&sources_text(&[]), given()), (Vec::new(), false));
        assert_eq!(with_given("", built_in(None)), (Vec::new(), false));
        let kept = vec![Kept {
            key: ("https://example.com/list.json".into(), "camp".into()),
            title: "Beach Camp".into(),
            version: "1.10".into(),
            updated: "2026-12-20".into(),
            picture: Some("https://example.com/c.webp".into()),
            page: None,
            place: Place::Vise,
            name: "Beach Camp (2)".into(),
        }];
        assert_eq!(kept_of(&kept_text(&kept)), kept);
        assert!(kept_of("one\ttwo\n\n").is_empty());
    }

    #[test]
    fn an_archive_of_too_many_files_is_too_much() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("a").join("b");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("one"), b"12345").unwrap();
        assert_eq!(weight(dir.path()), (5, 3));
        for n in 0..MOST_FILES - 3 {
            std::fs::write(inside.join(n.to_string()), b"").unwrap();
        }
        assert!(!too_much(dir.path()));
        std::fs::write(dir.path().join("more"), b"").unwrap();
        assert!(too_much(dir.path()));
    }

    #[test]
    fn an_address_is_made_whole() {
        assert_eq!(address_of(" example.com ").as_deref(), Some("https://example.com/"));
        assert_eq!(address_of("http://Example.com/Mods?x=1").as_deref(), Some("https://example.com/Mods?x=1"));
        for bad in ["", "mods", "my mods.com", "https://localhost/a", "https://10.0.0.2/", "file:///C:/x"] {
            assert_eq!(address_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_update_is_a_newer_version_or_a_later_day() {
        let source = "https://example.com/a".to_owned();
        let kept = |id: &str, version: &str| Kept {
            key: (source.clone(), id.into()),
            title: id.into(),
            version: version.into(),
            updated: "2026-12-01".into(),
            picture: None,
            page: None,
            place: Place::Mods,
            name: id.into(),
        };
        let listed = |id: &str, version: &str, updated: &str| Listed { id: id.into(), version: version.into(), updated: updated.into(), ..Listed::default() };
        let mut m = Market { kept: vec![kept("a", "1.9"), kept("b", "2.0"), kept("c", ""), kept("d", "1.0"), kept("gone", "1.0")], ..Market::default() };
        let mods = vec![listed("a", "1.10", "2026-12-01"), listed("b", "2.0", "2026-12-20"), listed("c", "", "2026-12-20"), listed("d", "", "2026-11-20")];
        m.shelves.insert(source.clone(), Shelf { mods, ..Shelf::default() });
        assert_eq!(m.updates().into_iter().map(|k| k.1).collect::<Vec<_>>(), ["a", "c"]);
    }

    #[test]
    fn a_list_goes_on_until_nothing_new_comes() {
        let listed = |id: &str| Listed { id: id.into(), ..Listed::default() };
        let mut shelf = Shelf { mods: vec![listed("a")], ..Shelf::default() };
        add_to(&mut shelf, Listing { mods: vec![listed("a"), listed("b")], next: Some("https://e.com/3".into()), ..Listing::default() }, "https://e.com/2");
        assert_eq!((shelf.mods.len(), shelf.next.as_deref()), (2, Some("https://e.com/3")));
        add_to(&mut shelf, Listing { mods: vec![listed("b")], next: Some("https://e.com/4".into()), ..Listing::default() }, "https://e.com/3");
        assert_eq!((shelf.mods.len(), shelf.next), (2, None));
    }

    /// The whole way with a real source, into a folder of its own: added, a
    /// file chosen, installed, kept, taken out again. (A plain library stands
    /// for the mod.) Run it by hand, in a process of its own:
    /// The sources this build comes with answer the launcher, and an install there ends at a file
    /// or at a page for the browser.
    #[test]
    #[ignore = "asks the network"]
    fn the_built_in_sources_answer_over_the_net() {
        for source in built_in(option_env!("MUD_MARKET_SOURCES")) {
            let asked = |url: &str| {
                let said = polite(url);
                eprintln!("asked {}: {}", path_of(url), said.as_ref().map_or_else(|e| format!("{e:#}"), |b| format!("{} KiB", b.len() >> 10)));
                said
            };
            let l = read::open(&source.address, &asked).unwrap();
            let with = |has: &dyn Fn(&Listed) -> bool| l.mods.iter().filter(|m| has(m)).count();
            eprintln!(
                "{}: {} mods, {} with a picture, {} with an author, {} with a day, {} with words, more: {}",
                source.name,
                l.mods.len(),
                with(&|m| m.picture.is_some()),
                with(&|m| !m.author.is_empty()),
                with(&|m| !m.updated.is_empty()),
                with(&|m| !m.about.is_empty()),
                l.next.is_some()
            );
            assert!(l.mods.len() >= 10 && with(&|m| m.page.is_some()) == l.mods.len());
            let way = match find_file(&l.mods[0]).unwrap() {
                Found::One(_) => "a file".to_owned(),
                Found::Several(files) => format!("{} files", files.len()),
                Found::Behind(page) => format!("the browser, at the page {}", if Some(&page) == l.mods[0].page.as_ref() { "of the mod" } else { "the file is behind" }),
            };
            let page = l.mods[0].page.as_deref().and_then(|p| asked(p).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let under = page::way_in(l.mods[0].page.as_deref().unwrap_or_default(), &page).map(|w| path_of(&w).to_owned());
            eprintln!("the first is installed by {way}; its download page: {under:?}");
        }
    }

    /// `cargo test -p mudskipper over_the_net -- --ignored`.
    #[test]
    #[ignore = "asks the network, and changes the folders of the whole test process"]
    fn a_mod_is_installed_over_the_net() {
        let dir = std::env::temp_dir().join(format!("mudskipper-market-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        *TRIAL.lock().unwrap() = Some(dir.clone());
        market().loaded = true;
        let tell: Tell = std::sync::Arc::new(|| {});
        let until = |what: &str, done: &dyn Fn(&Market) -> bool| {
            let from = Instant::now();
            while !done(&market()) {
                let said: Vec<String> = market().take_said().into_iter().filter_map(|s| if let Said::Bad(text) = s { Some(text) } else { None }).collect();
                assert!(said.is_empty(), "{what}: {said:?}");
                assert!(from.elapsed() < Duration::from_secs(90), "{what}: not in time");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let source = address_of("github.com/google/brotli").unwrap();
        add(source.clone(), &tell);
        until("the source", &|m| m.sources.len() == 1);
        let key = (source.clone(), market().shelves[&source].mods[0].id.clone());
        install(&key, None, &tell);
        until("the files", &|m| matches!(m.step(&key), Some(Step::Choose(_))));
        let Some(Step::Choose(leads)) = market().step(&key).cloned() else { unreachable!() };
        eprintln!("{} files to choose from: {}", leads.len(), leads.iter().map(|l| l.url.rsplit('/').next().unwrap()).collect::<Vec<_>>().join(", "));
        let lead = leads.iter().find(|l| l.url.ends_with("x64-windows-dynamic.zip")).expect("the file for this PC").clone();
        install(&key, Some(lead), &tell);
        until("the install", &|m| m.kept(&key).is_some());
        let kept = market().kept(&key).unwrap().clone();
        eprintln!("{} {} is in as {:?}", kept.title, kept.version, kept.name);
        assert_eq!(shop::there(kept.place, &kept.name), Some(true));
        assert!(market().step(&key).is_none() && std::fs::read_to_string(dir.join(KEPT)).unwrap().contains(&kept.version));
        assert!(std::fs::read_dir(dir.join("market").join("coming")).unwrap().next().is_none(), "nothing is left on the way");
        take(&key).unwrap();
        assert!(market().kept(&key).is_none() && shop::there(kept.place, &kept.name).is_none());
        *TRIAL.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_known_by_how_it_begins() {
        assert_eq!(form_of(b"PK\x03\x04..", "download"), Form::Zip);
        assert_eq!(form_of(b"7z\xbc\xaf\x27\x1c", "a.zip"), Form::Packed);
        assert_eq!(form_of(b"Rar!\x1a\x07\x01\x00", "a.rar"), Form::Packed);
        assert_eq!(form_of(b"MZ..", "a.asi"), Form::Dll);
        assert_eq!(form_of(b"MZ..", "setup.exe"), Form::Unknown);
        assert_eq!(form_of(b"\n<!DOCTYPE html><html>", "a.zip"), Form::Page);
        assert_eq!(form_of(b"print('hello')", "a.luau"), Form::Script);
        assert_eq!(file_name("https://example.com/files/Beach%20Camp.zip?key=1"), "Beach Camp.zip");
        assert_eq!(file_name("https://example.com/"), "mod");
    }

    #[test]
    fn only_the_mods_own_file_is_taken_from_the_downloads() {
        let page = "https://www.mods.example.com/camp";
        let one = |title: &str| {
            let mut waiting = Waiting::default();
            assert!(waiting.enter(1, page, title));
            waiting
        };
        let theirs = |mark: &str, name: &str, title: &str| one(title).theirs(1, mark, name);
        assert!(theirs("[ZoneTransfer]\nZoneId=3\nReferrerUrl=https://mods.example.com/camp\nHostUrl=https://cdn.other.net/x", "x.zip", "Camp"));
        assert!(theirs("", "beach-camp-1.2.zip", "Beach Camp"));
        assert!(!theirs("[ZoneTransfer]\nHostUrl=https://bank.net/a", "statement.zip", "Beach Camp"));
        assert!(!theirs("", "a.zip", "A B"));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("beach-camp.zip"), b"x").unwrap();
        std::fs::write(dir.path().join("beach-camp.zip.crdownload"), b"x").unwrap();
        std::fs::write(dir.path().join("beach-camp.txt"), b"x").unwrap();
        let since = SystemTime::now() - Duration::from_secs(60);
        assert_eq!(come(dir.path(), since, &one("Beach Camp"), 1).len(), 1);
        assert!(come(dir.path(), SystemTime::now() + Duration::from_secs(60), &one("Beach Camp"), 1).is_empty());
    }

    /// Several installs that wait: each file goes to one of them, and to the right one.
    #[test]
    fn a_download_is_one_mods_and_the_right_ones() {
        let mut waiting = Waiting::default();
        assert!(waiting.enter(1, "https://mods.example.com/1", "Beach Camp"));
        assert!(waiting.enter(2, "https://other.example.org/2", "Camp Fire"));
        // A second one of a site waits until the first has its file.
        assert!(!waiting.enter(3, "https://www.mods.example.com/3", "Neon Motels"));
        let of = |mark: &str, name: &str| [1, 2, 3].into_iter().filter(|&n| waiting.theirs(n, mark, name)).collect::<Vec<_>>();
        // By its site, whatever its name says.
        assert_eq!(of("ReferrerUrl=https://other.example.org/2", "beach-camp.zip"), [2]);
        assert_eq!(of("HostUrl=https://files.mods.example.com/x", "x.zip"), [1]);
        // From neither site: the one whose title fits better, and none where that is not clear.
        for mark in ["", "ReferrerUrl=https://files.example.net/x"] {
            assert_eq!(of(mark, "beach-camp.zip"), [1]);
            assert_eq!(of(mark, "camp-fire.zip"), [2]);
            assert_eq!(of(mark, "camp.zip"), [0; 0]);
        }

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("beach-camp.zip");
        std::fs::write(&file, b"x").unwrap();
        let since = SystemTime::now() - Duration::from_secs(60);
        assert_eq!(come(dir.path(), since, &waiting, 1).len(), 1);
        waiting.taken.push((file, SystemTime::now()));
        assert!(come(dir.path(), since, &waiting, 1).is_empty(), "taken once");
        waiting.now.retain(|w| w.number != 1);
        assert!(come(dir.path(), since, &waiting, 2).is_empty(), "taken by another");
        assert!(waiting.enter(3, "https://www.mods.example.com/3", "Neon Motels"));
    }

    /// A list that cannot be opened is neither emptied nor written over, and is read at the next
    /// look; a damaged one is kept beside it.
    #[test]
    fn the_lists_of_the_marketplace_are_never_lost() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut first = Market { loaded: true, ..Market::default() };
        first.sources = vec![Source { address: "https://example.com/a".into(), name: "A".into() }];
        first.kept = vec![Kept {
            key: ("https://example.com/a".into(), "camp".into()),
            title: "Camp".into(),
            version: "1".into(),
            updated: String::new(),
            picture: None,
            page: None,
            place: Place::Vise,
            name: "Camp".into(),
        }];
        first.save_in(home);
        assert!(first.take_said().is_empty());
        let list = std::fs::read(home.join(KEPT)).unwrap();

        let held = std::fs::File::options().read(true).share_mode(2 | 4).open(home.join(KEPT)).unwrap();
        let mut m = Market::default();
        assert!(m.read_in(home, Vec::new()).is_err() && !m.loaded);
        drop(held);
        m.save_in(home);
        assert!(matches!(m.take_said()[..], [Said::Bad(_)]));
        assert_eq!(std::fs::read(home.join(KEPT)).unwrap(), list);
        assert!(!m.read_in(home, Vec::new()).unwrap() && m.loaded);
        assert_eq!((&m.sources, &m.kept), (&first.sources, &first.kept));

        let bad = [&list[..], b"\xFF\tcut"].concat();
        std::fs::write(home.join(KEPT), &bad).unwrap();
        m.read_in(home, Vec::new()).unwrap();
        assert_eq!(m.kept, first.kept, "its whole lines");
        assert_eq!(std::fs::read(home.join(format!("{KEPT}.bak"))).unwrap(), bad);
    }

    /// Two launchers open at once: what one adds, changes or takes out stays so when the other
    /// writes the lists, and a list that is gone takes nothing with it.
    #[test]
    fn two_launchers_keep_each_others_mods() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let source = |name: &str| Source { address: format!("https://example.com/{name}"), name: name.to_owned() };
        let kept = |name: &str, version: &str| Kept {
            key: ("https://example.com/a".into(), name.into()),
            title: name.into(),
            version: version.into(),
            updated: String::new(),
            picture: None,
            page: None,
            place: Place::Vise,
            name: name.into(),
        };
        let names = |m: &Market| {
            let mut all: Vec<String> = m.kept.iter().map(|k| format!("{} {}", k.name, k.version)).chain(m.sources.iter().map(|s| s.name.clone())).collect();
            all.sort();
            all.join(", ")
        };
        let mut start = Market { loaded: true, ..Market::default() };
        (start.sources, start.kept) = (vec![source("A"), source("B")], vec![kept("camp", "1"), kept("lamps", "1"), kept("tent", "1")]);
        start.save_in(home);
        let [mut one, mut two] = std::array::from_fn(|_| {
            let mut m = Market::default();
            assert!(!m.read_in(home, Vec::new()).unwrap());
            m
        });
        // One installs a mod, brings another up to date and takes a source out...
        one.kept.retain(|k| k.name != "lamps");
        one.kept.extend([kept("boat", "1"), kept("lamps", "2")]);
        one.sources.retain(|s| s.name != "B");
        one.save_in(home);
        // ...the other installs one too, takes one out and adds a source.
        two.kept.retain(|k| k.name != "tent");
        two.kept.push(kept("kite", "1"));
        two.sources.push(source("C"));
        two.save_in(home);
        assert_eq!(names(&two), "A, C, boat 1, camp 1, kite 1, lamps 2");
        one.save_in(home);
        assert_eq!(names(&one), names(&two));
        let mut read = Market::default();
        read.read_in(home, Vec::new()).unwrap();
        assert_eq!(names(&read), names(&two));

        std::fs::remove_file(home.join(KEPT)).unwrap();
        one.save_in(home);
        assert_eq!((names(&one), one.take_said().is_empty()), (names(&two), true));
        assert!(std::fs::read_to_string(home.join(KEPT)).unwrap().contains("boat"));
    }

    /// What is on its way in another launcher that runs stays; what was cut off goes.
    #[test]
    fn two_launchers_do_not_share_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str| dir.path().join("market").join("coming").join(name);
        let own = coming_in(dir.path(), 1);
        assert_eq!(own, of(&format!("{}-1", std::process::id())));
        for folder in [&own, &of("1"), &of("7-1"), &of("8-1")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        clear_coming(dir.path(), |pid| pid == 7);
        assert_eq!(std::fs::read_dir(of("")).unwrap().map(|e| e.unwrap().path()).collect::<Vec<_>>(), [of("7-1")]);
        assert!(alive(std::process::id()) && !alive(u32::MAX - 3));
    }

    /// While a mod is put in or taken out nothing else is, and the list is not asked what is there.
    #[test]
    fn mods_are_put_in_one_at_a_time() {
        let until = Instant::now() + Duration::from_secs(20);
        let turn = loop {
            if let Some(turn) = shop::idle() {
                break turn;
            }
            assert!(Instant::now() < until);
        };
        let dir = tempfile::tempdir().unwrap();
        *TRIAL.lock().unwrap() = Some(dir.path().to_owned());
        let mut dll = vec![0u8; 256];
        dll[..2].copy_from_slice(b"MZ");
        dll[0x3c] = 0x80;
        dll[0x80..0x86].copy_from_slice(b"PE\0\0\x64\x86");
        let into = std::thread::spawn(move || shop::put("Lamps", vec![("lamps.asi".to_owned(), dll)], None).map(|put| put.place));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!into.is_finished() && !dir.path().join("mods").exists(), "put in beside another");
        drop(turn);
        assert_eq!(into.join().unwrap().unwrap(), Place::Mods);

        let turn = shop::idle().expect("nothing is put in any more");
        assert_eq!(take_now(Place::Mods, "Lamps").unwrap_err().to_string(), t("launcher.mods.busy"), "said at once, not waited for");
        let out = std::thread::spawn(|| shop::take(Place::Mods, "Lamps"));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!out.is_finished() && shop::there(Place::Mods, "Lamps").is_some(), "taken out beside another");
        drop(turn);
        out.join().unwrap().unwrap();
        assert!(shop::there(Place::Mods, "Lamps").is_none());
        *TRIAL.lock().unwrap() = None;
    }
}
