//! Achievements: the game's table, the store of what this PC saw, and the sums and lists both
//! the NVIDIA engine's F1 menu and the launcher show from them (2026-12-22, the owner:
//! "Console-like Xbox achievements native in-game in Mudskipper style", "without a bulk unlock
//! on load", "make the achievements like I can browse through them and click into them").
//!
//! The table ([`TABLE`]: numbers, gamerscore, tiers, steps and which are secret) is from
//! LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657af3d76bd4daaa305663344a59ff32d8b5, GPL-3.0-or-later),
//! `crates/larp-hle/src/achievements/catalog.rs`, with its names and descriptions, which are in
//! the catalogs (`achievement.<number>.name` and `.about`). By that file the names and
//! descriptions are that project's own English summaries, not the game's official words, and
//! the steps are the game's own targets. Everything else here is Mudskipper's own.
//!
//! No text, no window and no dependency: the words come from each side's catalog.
//!
//! **The store.** Two files in a title's data folder:
//!
//! - `achievements.txt`, as before (LarpCity #3313): a number and a percentage a line. The
//!   engine goes on writing it, so older builds and other tools read it as they did.
//! - `achievements-seen.txt` ([`FILE`]): for each number also how it came to be complete, as a
//!   line `<number> <percent> <how> <time>`. `before` is one that was complete when it was first
//!   seen (no time is claimed for it), `unlocked` one seen to become complete while the game ran
//!   (with the time), `open` one not complete. A line `first-look <time>` says that the first
//!   look at this player's state is over; until it is there nothing is announced. The last line
//!   is a checksum of all before it, so a file cut short is known by it.
//!
//! The whole file is written beside, flushed to the disk and renamed over, and the one before is
//! kept as `achievements-seen.bak`. A file that is not whole is passed over for that copy, and
//! what neither knows is taken from `achievements.txt` as `before`: a crash or a damaged file can
//! lose a date, never cause an announcement.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

/// What each achievement is worth beside its score.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Tier {
    Bronze,
    Silver,
    Gold,
    /// The one for having all the others.
    Crown,
}

/// One of the game's achievements.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub id: u32,
    pub score: u16,
    pub tier: Tier,
    /// How many steps make it complete; 1 for one that is done or not.
    pub steps: u32,
    /// Its name and description would give the story away: covered until it is complete.
    pub secret: bool,
}

const fn e(id: u32, score: u16, tier: Tier, steps: u32, secret: bool) -> Entry {
    Entry { id, score, tier, steps, secret }
}

/// The number of the achievement for having all the others. It is LARP More Better's addition,
/// not one the game reports: it is worked out from the rest and never stored.
pub const CROWN: u32 = 1000;

/// The game's 54 achievements (1000 G together) in its own order.
pub const TABLE: [Entry; 54] = {
    use Tier::{Bronze as B, Gold as G, Silver as S};
    [
        e(1, 10, B, 1, true),
        e(2, 10, B, 1, true),
        e(3, 10, B, 1, true),
        e(4, 10, B, 1, true),
        e(5, 15, B, 1, true),
        e(6, 15, B, 1, true),
        e(7, 15, B, 1, true),
        e(8, 15, B, 1, true),
        e(9, 15, B, 1, true),
        e(10, 15, B, 1, true),
        e(11, 15, B, 1, true),
        e(12, 100, G, 1, true),
        e(13, 100, G, 100, false),
        e(14, 40, S, 250, false),
        e(15, 15, B, 9, false),
        e(16, 15, B, 42, false),
        e(17, 15, B, 14, false),
        e(18, 15, B, 20, false),
        e(19, 10, B, 1, false),
        e(20, 10, B, 1, false),
        e(21, 10, B, 1, false),
        e(22, 10, B, 1, false),
        e(23, 10, B, 1, false),
        e(24, 40, S, 8, false),
        e(25, 10, B, 1, false),
        e(26, 10, B, 1, false),
        e(27, 15, B, 18, false),
        e(28, 10, B, 1, false),
        e(29, 15, B, 3, false),
        e(30, 40, S, 100, false),
        e(31, 40, S, 50, false),
        e(32, 10, B, 1, false),
        e(33, 10, B, 1, false),
        e(34, 15, B, 100, false),
        e(35, 10, B, 1, false),
        e(36, 10, B, 1, false),
        e(37, 10, B, 1, false),
        e(38, 10, B, 1, false),
        e(39, 15, B, 5, false),
        e(40, 10, B, 1, false),
        e(41, 40, S, 52, false),
        e(42, 40, S, 9, false),
        e(43, 10, B, 1, false),
        e(44, 10, B, 1, false),
        e(45, 10, B, 1, true),
        e(46, 10, B, 1, true),
        e(47, 20, B, 500, false),
        e(48, 10, B, 1, false),
        e(49, 10, B, 1, false),
        e(50, 10, B, 1, false),
        e(51, 15, B, 250_000, false),
        e(52, 15, B, 100_000, false),
        e(53, 15, B, 8, false),
        e(54, 10, B, 10, false),
    ]
};

/// The one for having them all ([`CROWN`]).
pub const CROWN_ENTRY: Entry = e(CROWN, 0, Tier::Crown, TABLE.len() as u32, false);

/// The table's entry of number `id`, the crown's too.
pub fn entry(id: u32) -> Option<Entry> {
    if id == CROWN { Some(CROWN_ENTRY) } else { TABLE.iter().find(|e| e.id == id).copied() }
}

/// How an achievement came to be as it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    /// Not complete.
    Open,
    /// Complete when it was first seen: no time is claimed.
    Before,
    /// Seen to become complete, at this time (seconds since 1970, UTC).
    Unlocked(u64),
}

/// What the store knows of one achievement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen {
    /// The highest percentage the game has reported.
    pub percent: u8,
    pub how: How,
}

/// Progress by an achievement's number, as `achievements.txt` holds it.
pub type Progress = BTreeMap<u32, u8>;

/// Everything this PC knows of a title's achievements.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Store {
    /// When the first look at the player's state ended (seconds since 1970, UTC); none while it
    /// still goes on.
    pub first_look: Option<u64>,
    pub seen: BTreeMap<u32, Seen>,
}

/// The store's file beside `settings.ini`.
pub const FILE: &str = "achievements-seen.txt";
/// The store before the last write.
pub const BACKUP: &str = "achievements-seen.bak";
/// The numbers and percentages alone, which older builds know.
pub const PLAIN: &str = "achievements.txt";

/// The most numbers kept; the game has tens.
pub const MOST: usize = 1024;
/// The largest file read; the largest one written is under 48 KB.
const MOST_BYTES: u64 = 128 << 10;

const NOTE: &str = "# Mudskipper: what this PC saw of the game's achievements. The last line proves the file whole.\n";
const HEAD: &str = "mudskipper-achievements";
const VERSION: u32 = 1;

/// Why a store's text was not taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    /// Cut short, changed by hand or not a store.
    Damaged,
    /// Written by a later version than this one knows.
    Newer,
}

/// FNV-1a, 64 bits: tells a whole file from a damaged one. No guard against anyone who wants to
/// change it.
fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

impl Store {
    /// The store as its file's text.
    pub fn text(&self) -> String {
        let mut out = format!("{NOTE}{HEAD} {VERSION}\n");
        if let Some(at) = self.first_look {
            out.push_str(&format!("first-look {at}\n"));
        }
        for (id, s) in &self.seen {
            let (how, at) = match s.how {
                How::Open => ("open", 0),
                How::Before => ("before", 0),
                How::Unlocked(at) => ("unlocked", at),
            };
            out.push_str(&format!("{id} {} {how} {at}\n", s.percent));
        }
        let whole = sum(out.as_bytes());
        out.push_str(&format!("sum {whole:016x}\n"));
        out
    }

    /// The store a file's text holds. Every line has to be understood and the last one has to
    /// match what stands before it: half a store is none.
    pub fn parse(text: &str) -> Result<Store, Fault> {
        let mut lines = text.lines().filter(|l| !l.starts_with('#'));
        let head = lines.next().and_then(|l| l.strip_prefix(HEAD)).map(str::trim).ok_or(Fault::Damaged)?;
        // (The version is read before the sum: a later version may prove itself another way.)
        match head.parse::<u32>() {
            Ok(VERSION) => {}
            Ok(v) if v > VERSION => return Err(Fault::Newer),
            _ => return Err(Fault::Damaged),
        }
        let at = text.rfind("sum ").filter(|&i| i > 0 && text.as_bytes()[i - 1] == b'\n').ok_or(Fault::Damaged)?;
        let said = text[at + 4..].strip_suffix('\n').ok_or(Fault::Damaged)?;
        if said.len() != 16 || u64::from_str_radix(said, 16) != Ok(sum(&text.as_bytes()[..at])) {
            return Err(Fault::Damaged);
        }
        let mut out = Store::default();
        for line in text[..at].lines().filter(|l| !l.starts_with('#')).skip(1) {
            let f: Vec<&str> = line.split(' ').collect();
            match f.as_slice() {
                ["first-look", at] => out.first_look = Some(at.parse().map_err(|_| Fault::Damaged)?),
                [id, percent, how, at] => {
                    let id: u32 = id.parse().map_err(|_| Fault::Damaged)?;
                    let percent = percent.parse::<u8>().ok().filter(|p| *p <= 100).ok_or(Fault::Damaged)?;
                    let at: u64 = at.parse().map_err(|_| Fault::Damaged)?;
                    let how = match *how {
                        "open" if percent < 100 => How::Open,
                        "before" if percent == 100 => How::Before,
                        "unlocked" if percent == 100 => How::Unlocked(at),
                        _ => return Err(Fault::Damaged),
                    };
                    if out.seen.len() < MOST {
                        out.seen.insert(id, Seen { percent, how });
                    }
                }
                _ => return Err(Fault::Damaged),
            }
        }
        Ok(out)
    }

    /// Takes what `plain` (the older file) knows and this store does not: a higher percentage is
    /// kept, and one complete there but not here was `before`. Nothing here is ever news.
    pub fn take_in(&mut self, plain: &Progress) -> bool {
        let mut changed = false;
        for (&id, &percent) in plain {
            let percent = percent.min(100);
            let known = self.seen.get(&id).map(|s| s.percent);
            if known.is_some_and(|k| k >= percent) || (known.is_none() && self.seen.len() >= MOST) {
                continue;
            }
            self.seen.insert(id, Seen { percent, how: if percent == 100 { How::Before } else { How::Open } });
            changed = true;
        }
        changed
    }

    /// Number `id` as the store has it, the crown worked out from the rest.
    pub fn of(&self, id: u32) -> Seen {
        if id == CROWN {
            let done: Vec<How> = TABLE.iter().filter_map(|e| self.seen.get(&e.id)).filter(|s| s.percent == 100).map(|s| s.how).collect();
            let percent = (done.len() * 100 / TABLE.len()) as u8;
            // Complete at the time of the last one seen; with none seen, before.
            let last = done.iter().filter_map(|h| if let How::Unlocked(at) = h { Some(*at) } else { None }).max();
            let how = if percent < 100 { How::Open } else { last.map_or(How::Before, How::Unlocked) };
            return Seen { percent, how };
        }
        self.seen.get(&id).copied().unwrap_or(Seen { percent: 0, how: How::Open })
    }

    pub fn is_empty(&self) -> bool {
        self.seen.values().all(|s| s.percent == 0)
    }
}

// ---------------------------------------------------------------- the files

/// Where a store came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum From {
    /// Its own file, whole.
    File,
    /// The copy from before the last write: the file itself was missing or not whole.
    Backup,
    /// Neither: only what the older file knows, if anything.
    Plain,
}

/// A store as read, and what the reader has to know of the reading.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Read {
    pub store: Store,
    pub from: From,
    /// The file is there but cannot be read, or a later version wrote it: it must not be
    /// written over, and nothing may be announced from what is not known.
    pub keep_off: bool,
}

/// A file's text: none where there is no such file; an error where it cannot be read, or is
/// too large to be one of ours.
fn text_of(path: &Path) -> std::io::Result<Option<String>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "too large"));
    }
    Ok(Some(match bytes.as_slice() {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    }))
}

fn utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> String {
    char::decode_utf16(bytes.chunks_exact(2).map(|c| word([c[0], c[1]]))).map(|c| c.unwrap_or('\u{fffd}')).collect()
}

/// `achievements.txt` read by its own rules (the engine's `parse_file`): a number and a
/// percentage a line, `#` lines and blank ones passed over, a line not understood dropped, the
/// highest of a number kept.
pub fn parse_plain(text: &str) -> Progress {
    let mut kept = Progress::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split_whitespace();
        let number = |f: Option<&str>| f.and_then(|f| f.parse::<u32>().ok());
        let (Some(id), Some(percent), None) = (number(f.next()), number(f.next()), f.next()) else { continue };
        let percent = percent.min(100) as u8;
        if let Some(at) = kept.get_mut(&id) {
            *at = (*at).max(percent);
        } else if kept.len() < MOST {
            kept.insert(id, percent);
        }
    }
    kept
}

/// The store in a title's data folder `dir`: its file if that is whole, else the copy kept
/// beside it, and in every case what `achievements.txt` knows more. Reads only.
pub fn read(dir: &Path) -> Read {
    let mut keep_off = false;
    let mut take = |name: &str| match text_of(&dir.join(name)) {
        Ok(Some(text)) => match Store::parse(&text) {
            Ok(store) => Some(store),
            Err(Fault::Newer) => {
                keep_off = true;
                None
            }
            Err(Fault::Damaged) => None,
        },
        Ok(None) => None,
        Err(_) => {
            keep_off = true;
            None
        }
    };
    let (mut store, from) = match take(FILE) {
        Some(store) => (store, From::File),
        None => match take(BACKUP) {
            Some(store) => (store, From::Backup),
            None => (Store::default(), From::Plain),
        },
    };
    if let Ok(Some(text)) = text_of(&dir.join(PLAIN)) {
        store.take_in(&parse_plain(&text));
    }
    Read { store, from, keep_off }
}

/// Writes `store` into `dir` so that at every moment one whole store is there: beside, flushed,
/// the present one copied to the backup if it is whole, then renamed over it.
pub fn write(dir: &Path, store: &Store) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::create_dir_all(dir)?;
    let (file, new, backup) = (dir.join(FILE), dir.join(format!("{FILE}.new")), dir.join(BACKUP));
    let made = (|| {
        let mut f = std::fs::File::create(&new)?;
        f.write_all(store.text().as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Ok(Some(text)) = text_of(&file)
            && Store::parse(&text).is_ok()
        {
            // (A copy cut short here is no loss: the file it was made from is whole.)
            let _ = std::fs::copy(&file, &backup);
        }
        std::fs::rename(&new, &file)
    })();
    if made.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    made
}

/// The title folder under the engine's data folder `data` whose store was written last, if any
/// has one. (The launcher names no title.) Reads only.
pub fn newest(data: &Path) -> Option<std::path::PathBuf> {
    let written = |dir: &Path| {
        [FILE, PLAIN]
            .iter()
            .filter_map(|name| std::fs::metadata(dir.join(name)).ok().filter(std::fs::Metadata::is_file)?.modified().ok())
            .max()
    };
    std::fs::read_dir(data).ok()?.flatten().map(|d| d.path()).filter_map(|dir| Some((written(&dir)?, dir))).max().map(|(_, dir)| dir)
}

// ---------------------------------------------------------------- the sums

/// The sums of a store against the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Totals {
    /// Complete ones, and how many the game has.
    pub complete: u32,
    pub total: u32,
    /// Above 0 and below 100 %, the crown among them: as many as [`Filter::Started`] shows.
    pub started: u32,
    pub score: u32,
    pub score_total: u32,
}

impl Totals {
    /// The share of the achievements that are complete, in whole percent, rounded down (100
    /// only when all are).
    pub fn percent(self) -> u32 {
        (self.complete * 100).checked_div(self.total).unwrap_or(0)
    }
}

/// The sums over the game's own achievements: numbers the table does not have are in none of
/// them, and the crown only counts as under way.
pub fn totals(store: &Store) -> Totals {
    let mut t = Totals { total: TABLE.len() as u32, ..Totals::default() };
    for e in &TABLE {
        let percent = store.of(e.id).percent;
        t.score_total += u32::from(e.score);
        if percent == 100 {
            t.complete += 1;
            t.score += u32::from(e.score);
        } else if percent > 0 {
            t.started += 1;
        }
    }
    t.started += u32::from(t.complete > 0 && t.complete < t.total);
    t
}

/// How many of `steps` a percentage stands for, where it can only stand for one number: the
/// game reports whole percents rounded down, so up to 100 steps each has its own. For more, or
/// a percentage no step gives, none.
pub fn steps_done(steps: u32, percent: u8) -> Option<u32> {
    if !(2..=100).contains(&steps) {
        return None;
    }
    let done = (u32::from(percent.min(100)) * steps).div_ceil(100);
    (done * 100 / steps == u32::from(percent)).then_some(done)
}

// ---------------------------------------------------------------- the lists

/// Which achievements a list shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    All,
    Unlocked,
    /// Begun and not complete.
    Started,
    /// Not complete, begun or not.
    Locked,
}

impl Filter {
    pub const EACH: [Filter; 4] = [Filter::All, Filter::Unlocked, Filter::Started, Filter::Locked];

    pub fn next(self, forward: bool) -> Filter {
        let at = Self::EACH.iter().position(|f| *f == self).unwrap_or(0);
        Self::EACH[(at + if forward { 1 } else { Self::EACH.len() - 1 }) % Self::EACH.len()]
    }
}

/// In which order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Order {
    /// The game's own.
    #[default]
    Game,
    /// Seen to unlock last first, then those complete before, then the nearest to done.
    Recent,
    /// The nearest to done first, the complete ones last.
    Nearest,
    /// The highest gamerscore first.
    Score,
}

impl Order {
    pub const EACH: [Order; 4] = [Order::Game, Order::Recent, Order::Nearest, Order::Score];

    pub fn next(self) -> Order {
        let at = Self::EACH.iter().position(|o| *o == self).unwrap_or(0);
        Self::EACH[(at + 1) % Self::EACH.len()]
    }
}

/// One achievement of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Row {
    pub id: u32,
    /// None for a number the game reported that the table does not have.
    pub entry: Option<Entry>,
    pub seen: Seen,
}

impl Row {
    pub fn complete(&self) -> bool {
        self.seen.percent == 100
    }

    /// Whether its name and description stay covered: a secret one not yet complete.
    pub fn covered(&self) -> bool {
        self.entry.is_some_and(|e| e.secret) && !self.complete()
    }

    pub fn tier(&self) -> Tier {
        self.entry.map_or(Tier::Bronze, |e| e.tier)
    }

    pub fn score(&self) -> u16 {
        self.entry.map_or(0, |e| e.score)
    }

    /// The steps done and how many there are, where the percentage says it ([`steps_done`]).
    pub fn steps(&self) -> Option<(u32, u32)> {
        let steps = self.entry?.steps;
        steps_done(steps, self.seen.percent).map(|done| (done, steps))
    }
}

/// One achievement as the store has it.
pub fn row(store: &Store, id: u32) -> Row {
    Row { id, entry: entry(id), seen: store.of(id) }
}

/// The achievements `filter` lets through, in `order`: the game's 54, then any number it
/// reported that the table does not have, then the crown. Equal ones keep that order.
pub fn list(store: &Store, filter: Filter, order: Order) -> Vec<Row> {
    let known = |id: u32| id == CROWN || TABLE.iter().any(|e| e.id == id);
    let strange = store.seen.keys().copied().filter(|&id| !known(id));
    let mut rows: Vec<Row> = TABLE
        .iter()
        .map(|e| e.id)
        .chain(strange)
        .chain([CROWN])
        .map(|id| row(store, id))
        .filter(|r| match filter {
            Filter::All => true,
            Filter::Unlocked => r.complete(),
            Filter::Started => r.seen.percent > 0 && !r.complete(),
            Filter::Locked => !r.complete(),
        })
        .collect();
    let nearness = |r: &Row| std::cmp::Reverse(r.seen.percent);
    match order {
        Order::Game => {}
        Order::Recent => rows.sort_by_key(|r| match r.seen.how {
            How::Unlocked(at) => (0, std::cmp::Reverse(at), nearness(r)),
            How::Before => (1, std::cmp::Reverse(0), nearness(r)),
            How::Open => (2, std::cmp::Reverse(0), nearness(r)),
        }),
        Order::Nearest => rows.sort_by_key(|r| (r.complete(), nearness(r))),
        Order::Score => rows.sort_by_key(|r| std::cmp::Reverse(r.score())),
    }
    rows
}

// ---------------------------------------------------------------- the time

/// A moment on this PC's clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Local {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

impl Local {
    /// `2026-12-22`: the same in every language, and never read the wrong way round.
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `21:07`.
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

/// Seconds since 1970 (UTC) now; 0 with a clock set before that.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToSystemTime(file: *const u64, system: *mut SystemTime) -> i32;
    fn SystemTimeToTzSpecificLocalTime(zone: *const std::ffi::c_void, utc: *const SystemTime, local: *mut SystemTime) -> i32;
}

/// `unix` (seconds since 1970, UTC) on this PC's clock, by the zone and the summer time of that
/// day.
pub fn local(unix: u64) -> Option<Local> {
    // 100 ns steps since 1601. (A FILETIME is two halves of 32 bits, low first: on this
    // machine's byte order the same eight bytes as a u64.)
    let file = unix.checked_mul(10_000_000)?.checked_add(116_444_736_000_000_000)?;
    let (mut utc, mut here) = (SystemTime::default(), SystemTime::default());
    // SAFETY: plain conversions between structs of ours that outlive the calls; no zone given
    // means the PC's own.
    let done = unsafe { FileTimeToSystemTime(&file, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) != 0 };
    done.then_some(Local { year: here.year, month: here.month, day: here.day, hour: here.hour, minute: here.minute })
}

/// A store for pictures and tests, here and in the crates that show it: some done before it was
/// first looked at, some unlocked since, some under way. The times are of December 2026.
pub fn sample() -> Store {
    let day = 86_400;
    let from = 1_766_000_000 + 360 * day;
    let mut seen = BTreeMap::new();
    for id in [1, 2, 3, 4, 20, 21, 26] {
        seen.insert(id, Seen { percent: 100, how: How::Before });
    }
    for (id, after) in [(25, 3_100), (37, day + 700), (19, 2 * day + 5_000), (28, 3 * day + 9_400), (43, 4 * day + 61_000)] {
        seen.insert(id, Seen { percent: 100, how: How::Unlocked(from + after) });
    }
    for (id, percent) in [(13, 34), (14, 8), (15, 66), (18, 5), (30, 37), (31, 6), (34, 19), (41, 25), (42, 11), (52, 7)] {
        seen.insert(id, Seen { percent, how: How::Open });
    }
    Store { first_look: Some(from), seen }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(percent: u8, how: How) -> Seen {
        Seen { percent, how }
    }

    fn store(rows: &[(u32, u8, How)]) -> Store {
        Store { first_look: Some(1_766_000_000), seen: rows.iter().map(|&(id, p, how)| (id, seen(p, how))).collect() }
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mud-achievements-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The table as LARP More Better v0.8.1 has it: 54 numbers in order, 46 bronze of 560 G, 6
    /// silver of 240 G and 2 gold of 200 G, 1000 G in all, and the game's own targets.
    #[test]
    fn the_table_is_whole() {
        assert!(TABLE.iter().enumerate().all(|(i, e)| e.id == i as u32 + 1));
        let of = |tier| TABLE.iter().filter(|e| e.tier == tier).fold((0, 0), |(n, g), e| (n + 1, g + u32::from(e.score)));
        assert_eq!((of(Tier::Bronze), of(Tier::Silver), of(Tier::Gold)), ((46, 560), (6, 240), (2, 200)));
        let steps: Vec<(u32, u32)> = TABLE.iter().filter(|e| e.steps > 1).map(|e| (e.id, e.steps)).collect();
        assert_eq!(
            steps,
            [
                (13, 100), (14, 250), (15, 9), (16, 42), (17, 14), (18, 20), (24, 8), (27, 18), (29, 3), (30, 100), (31, 50), (34, 100),
                (39, 5), (41, 52), (42, 9), (47, 500), (51, 250_000), (52, 100_000), (53, 8), (54, 10),
            ]
        );
        assert_eq!(TABLE.iter().filter(|e| e.secret).map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 45, 46]);
        assert_eq!((entry(CROWN).unwrap().score, entry(CROWN).unwrap().steps, entry(77)), (0, 54, None));
    }

    #[test]
    fn a_store_reads_back_as_it_was_written() {
        for s in [
            Store::default(),
            store(&[]),
            store(&[(1, 100, How::Before), (13, 4, How::Open), (37, 100, How::Unlocked(1_766_271_350)), (9000, 0, How::Open)]),
        ] {
            assert_eq!(Store::parse(&s.text()), Ok(s.clone()), "{}", s.text());
        }
        let text = store(&[(37, 100, How::Unlocked(1_766_271_350))]).text();
        assert!(text.contains("\nmudskipper-achievements 1\nfirst-look 1766000000\n37 100 unlocked 1766271350\nsum "), "{text}");
    }

    /// Cut anywhere, or any one byte changed, a store is not taken for a whole one.
    #[test]
    fn a_torn_store_is_never_taken() {
        let whole = store(&[(1, 100, How::Before), (13, 4, How::Open), (37, 100, How::Unlocked(1_766_271_350))]).text();
        for cut in 0..whole.len() {
            assert!(Store::parse(&whole[..cut]).is_err(), "cut at {cut}");
        }
        let from = whole.find(HEAD).unwrap();
        for at in from..whole.len() {
            let mut bytes = whole.clone().into_bytes();
            bytes[at] = if bytes[at] == b'7' { b'8' } else { b'7' };
            assert!(Store::parse(&String::from_utf8(bytes).unwrap()).is_err(), "byte {at}");
        }
        // Zeros, as a power cut leaves them.
        assert_eq!(Store::parse(&"\0".repeat(whole.len())), Err(Fault::Damaged));
        assert_eq!(Store::parse(&whole.replace("achievements 1\n", "achievements 2\n")), Err(Fault::Newer));
    }

    /// What was unlocked stays known through a torn file, and nothing the older file knows more
    /// is ever news: it was "before".
    #[test]
    fn a_torn_write_falls_back_and_claims_nothing() {
        let dir = folder("torn");
        let first = store(&[(1, 100, How::Before), (37, 100, How::Unlocked(1_766_271_350)), (41, 3, How::Open)]);
        write(&dir, &first).unwrap();
        let mut second = first.clone();
        second.seen.insert(41, seen(5, How::Open));
        write(&dir, &second).unwrap();
        assert_eq!(read(&dir), Read { store: second.clone(), from: From::File, keep_off: false });

        // The file cut short: the one before it is taken.
        let text = second.text();
        std::fs::write(dir.join(FILE), &text[..text.len() / 2]).unwrap();
        assert_eq!(read(&dir), Read { store: first.clone(), from: From::Backup, keep_off: false });

        // The older file knows of an unlock the backup missed: complete, and no time claimed.
        std::fs::write(dir.join(PLAIN), "# note\n1\t100\n37\t100\n41\t100\n52\t7\n").unwrap();
        let r = read(&dir);
        assert_eq!((r.from, r.store.of(41), r.store.of(52)), (From::Backup, seen(100, How::Before), seen(7, How::Open)));
        assert_eq!(r.store.of(37), seen(100, How::Unlocked(1_766_271_350)), "what was seen keeps its time");

        // A write after that does not put the torn file in the backup's place.
        write(&dir, &r.store).unwrap();
        assert_eq!(Store::parse(&std::fs::read_to_string(dir.join(BACKUP)).unwrap()), Ok(first));
        assert_eq!(read(&dir).from, From::File);

        // Both torn: the older file alone, all of it "before", and the first look not yet over.
        std::fs::write(dir.join(FILE), "mudskipper-achievements 1\n1 100 unlo").unwrap();
        std::fs::write(dir.join(BACKUP), "").unwrap();
        let r = read(&dir);
        assert_eq!((r.from, r.store.first_look, r.keep_off), (From::Plain, None, false));
        assert!(r.store.seen.values().all(|s| !matches!(s.how, How::Unlocked(_))));
        assert_eq!(totals(&r.store).complete, 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_files_an_unknown_version_and_a_folder_in_its_place() {
        let dir = folder("none");
        assert_eq!(read(&dir), Read { store: Store::default(), from: From::Plain, keep_off: false });
        std::fs::write(dir.join(FILE), "mudskipper-achievements 9\nwhat ever\n").unwrap();
        let r = read(&dir);
        assert!(r.keep_off && r.store.seen.is_empty(), "a later version's store is left alone");
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::create_dir(dir.join(FILE)).unwrap();
        assert!(read(&dir).keep_off, "not readable: left alone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_older_file_is_read_by_its_own_rules() {
        let text = "\u{feff}# a note\r\n3 50\r\n\njunk\n3\t90\n4\n5  300\n6\t-1\n7 1 2\n";
        assert_eq!(parse_plain(text), Progress::from([(3, 90), (5, 100)]));
        assert_eq!(parse_plain(""), Progress::new());
    }

    #[test]
    fn the_newest_title_folder_is_found() {
        let dir = folder("newest");
        assert_eq!(newest(&dir), None);
        let (a, b) = (dir.join("0A1B2C3D"), dir.join("4E5F6A7B"));
        write(&a, &store(&[(1, 100, How::Before)])).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join(PLAIN), "1\t100\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let set = |p: &Path, at| std::fs::File::options().write(true).open(p).unwrap().set_modified(at).unwrap();
        set(&b.join(PLAIN), later);
        assert_eq!(newest(&dir), Some(b));
        set(&a.join(FILE), later + std::time::Duration::from_secs(60));
        assert_eq!(newest(&dir), Some(a));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_totals_count_the_games_own_alone() {
        assert_eq!(totals(&Store::default()), Totals { complete: 0, total: 54, started: 0, score: 0, score_total: 1000 });
        // 1 and 37 and 47 complete: 10 + 10 + 20 G. A number the table lacks is in no sum.
        let s = store(&[
            (1, 100, How::Before), (13, 4, How::Open), (37, 100, How::Unlocked(5)), (47, 100, How::Before), (52, 7, How::Open), (60, 100, How::Before), (3, 0, How::Open),
        ]);
        let t = totals(&s);
        assert_eq!(t, Totals { complete: 3, total: 54, started: 3, score: 40, score_total: 1000 }, "13, 52 and the crown are under way");
        assert_eq!(totals(&sample()).started as usize, list(&sample(), Filter::Started, Order::Game).len(), "as many as the list shows");
        assert_eq!(t.percent(), 5);
        let all = store(&TABLE.map(|e| (e.id, 100, How::Before)));
        assert_eq!((totals(&all).score, totals(&all).percent()), (1000, 100));
        let but_one = store(&TABLE[1..].iter().map(|e| (e.id, 100, How::Before)).collect::<Vec<_>>());
        assert_eq!(totals(&but_one).percent(), 98, "100 % only with all of them");
    }

    #[test]
    fn the_crown_is_worked_out() {
        let mut rows: Vec<(u32, u8, How)> = TABLE.iter().map(|e| (e.id, 100, How::Before)).collect();
        assert_eq!(store(&rows).of(CROWN), seen(100, How::Before));
        rows[7].2 = How::Unlocked(70);
        rows[9].2 = How::Unlocked(90);
        assert_eq!(store(&rows).of(CROWN), seen(100, How::Unlocked(90)));
        rows[20] = (21, 99, How::Open);
        assert_eq!(store(&rows).of(CROWN), seen(98, How::Open));
        assert_eq!(Store::default().of(CROWN), seen(0, How::Open));
    }

    /// Every step of every target up to 100 is found again from the percentage the game would
    /// report for it, and a percentage no step gives says nothing.
    #[test]
    fn steps_are_told_only_where_they_are_certain() {
        for steps in 2..=100u32 {
            for done in 0..=steps {
                assert_eq!(steps_done(steps, (done * 100 / steps) as u8), Some(done), "{done} of {steps}");
            }
        }
        assert_eq!((steps_done(9, 11), steps_done(52, 3), steps_done(50, 6)), (Some(1), Some(2), Some(3)));
        assert_eq!((steps_done(9, 12), steps_done(250, 7), steps_done(1, 0)), (None, None, None));
    }

    #[test]
    fn lists_filter_and_order() {
        let s = store(&[
            (1, 100, How::Before), (13, 4, How::Open), (34, 19, How::Open), (37, 100, How::Unlocked(50)), (47, 100, How::Unlocked(90)), (60, 30, How::Open),
        ]);
        let ids = |f, o| list(&s, f, o).iter().map(|r| r.id).collect::<Vec<_>>();
        let all = ids(Filter::All, Order::Game);
        assert_eq!((all.len(), all[0], all[53], all[54], all[55]), (56, 1, 54, 60, CROWN));
        assert_eq!(ids(Filter::Unlocked, Order::Game), [1, 37, 47]);
        assert_eq!(ids(Filter::Unlocked, Order::Recent), [47, 37, 1]);
        assert_eq!(ids(Filter::Started, Order::Nearest), [60, 34, CROWN, 13], "the crown at 3 of 54 is 5 %");
        assert_eq!(ids(Filter::Locked, Order::Score)[..3], [12, 13, 14]);
        let nearest = ids(Filter::All, Order::Nearest);
        assert_eq!((nearest[0], nearest[53..].to_vec()), (60, vec![1, 37, 47]), "the complete ones last");
        // Every order holds the same ones.
        for order in Order::EACH {
            let mut some = ids(Filter::All, order);
            some.sort_unstable();
            let mut every = all.clone();
            every.sort_unstable();
            assert_eq!(some, every, "{order:?}");
        }
        assert_eq!(Filter::All.next(false), Filter::Locked);
        assert_eq!(Order::Score.next(), Order::Game);
    }

    #[test]
    fn a_secret_one_is_covered_until_it_is_complete() {
        let s = store(&[(2, 100, How::Unlocked(9)), (12, 0, How::Open)]);
        assert!(!row(&s, 2).covered() && row(&s, 12).covered() && row(&s, 46).covered() && !row(&s, 13).covered());
        assert!(!row(&s, 60).covered(), "a number the table lacks has nothing to cover");
        assert_eq!(row(&store(&[(41, 3, How::Open)]), 41).steps(), Some((2, 52)));
    }

    #[test]
    fn a_time_is_told_on_this_pcs_clock() {
        // Whatever the zone: a day later is the same time of day a date later (no zone changes
        // its clock between these two winter days).
        let (a, b) = (local(1_766_271_350).unwrap(), local(1_766_271_350 + 86_400).unwrap());
        assert_eq!((a.year, a.month), (2025, 12));
        assert_eq!((a.hour, a.minute, a.day + 1), (b.hour, b.minute, b.day));
        assert_eq!(a.date().len(), 10);
        assert_eq!(a.time().len(), 5);
        assert_eq!(local(u64::MAX), None);
    }
}
