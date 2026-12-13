//! The vehicles' own names for the mod menu (2026-12-12, the user's to-do
//! list: "in mod menu for all vehicles their names should be there instead of
//! car 1 helicopter 1 etc").
//!
//! The game keeps no names in its code or in its model data, only hashes, so
//! the menu named a vehicle by its kind and number ("Car 3 of 233"). What the
//! game shows a player is a text label: a 32-bit key (Jenkins'
//! one-at-a-time hash of the label's name, [`crate::namehash::joaat`]) looked
//! up in its text tables, which live in its package archives as text database
//! resources. Where a vehicle model keeps its name's key is not known from the
//! game's code (its vehicle-name display reads it through two lookups that
//! start from a spawned vehicle, not a model), so it is found once a run:
//!
//! 1. Each vehicle model's data, and what the pointers in it point to, is read
//!    as 32-bit words by their place ([`words_of`]); a word that is the id of
//!    one of the game's named things, or a pointer to one, stands for that
//!    thing's text key (the way the game's own vehicle-name display finds a
//!    name, [`named`]).
//! 2. The game folder's package archives (each up to [`MOST_ARCHIVE`]; the one
//!    that holds the text took about 4 s on the dev PC) are read for their text
//!    tables, keeping the texts of those words only ([`scan`]).
//! 3. The place where most vehicles hold a key the text tables know is the
//!    name's ([`choose`]): a random 32-bit word is a key about once in four
//!    thousand, so a place where half the vehicles' words are keys is no
//!    chance. Its texts name the vehicles; where the languages differ, the
//!    text most of them share.
//!
//! All of it on a thread of its own at the lowest priority, once, after the
//! vehicle list is read in the world. Where no place qualifies, or a vehicle's
//! text is missing or too long for a name, it keeps its kind-and-number name,
//! and the log says what was found. It only reads: nothing is written to the
//! game or to disk. The same module is in the AMD engine (mudskipper-hle's
//! `vehicle_names`, for the F11 menu), as the two menus show the same.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// How much of a model's data is read, and of what each of its pointers
/// points to.
const MODEL_SPAN: usize = 0x800;
const POINTEE_SPAN: usize = 0x100;
/// At most this many of a model's pointers are followed.
const MOST_POINTERS: usize = 96;
/// The largest package archive read for text (the one that holds it is under
/// half of this; the large ones hold the world, its sound and its films).
const MOST_ARCHIVE: u64 = 1 << 30;
/// The largest stream inflated, and how much of an archive is read at once
/// (with a stream's worth past it): 48 MiB at most held while reading.
const STREAM_LIMIT: usize = 16 << 20;
const WINDOW: usize = 32 << 20;
/// A text longer than this (in characters) is not a name: a description, say.
const MOST_NAME: usize = 40;
/// How few vehicles a place may name and still be the names' (as well as
/// half of them).
const FEWEST_NAMED: usize = 8;

/// The package archives' first four bytes, written as byte values: nothing in
/// the repository names the format (the user's rule, 2026-12-11; as
/// mudskipper-game's `package::MAGIC`).
const MAGIC: [u8; 4] = *b"\x39\x46\x50\x52";

/// Where in a vehicle model's data a word is: at `at`, or at `then` in what
/// the pointer at `at` points to; and how it gives a text key ([`How`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Place {
    pub at: u16,
    pub then: Option<u16>,
    pub how: How,
}

/// How a word at a [`Place`] gives a text key: it is one, or it is the id of
/// one of the game's [`Named`] things (whose key that thing holds), or it is
/// the address of one of them (a pointer, at `at`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum How {
    Key,
    Id,
    Item,
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.then {
            None => write!(f, "+{:#x}", self.at)?,
            Some(then) => write!(f, "[+{:#x}]+{then:#x}", self.at)?,
        }
        match self.how {
            How::Key => Ok(()),
            How::Id => write!(f, " (an id in the named things)"),
            How::Item => write!(f, " (a named thing)"),
        }
    }
}

/// The game's table of named things, as its own vehicle-name display reads it
/// (2026-12-12, from that code at image +0x38b2d9: a spawned vehicle's id is
/// looked up in it, and the thing found holds the name's text key):
/// `[+0xa922f20]` is the table, its count at +0x14 and at +0x18 its items'
/// offsets (32-bit) from `[+0xab83ec0]`; an item of kind 1 (its byte at
/// +0x19) has its id at +0x20 and, at +0xC of what its +0x10 points to, its
/// text key.
const NAMED_TABLE: usize = 0xa92_2f20;
const NAMED_BASE: usize = 0xab8_3ec0;
/// At most this many named things are read.
const MOST_NAMED: u32 = 1 << 18;

/// The game's named things' text keys, by their ids and by their addresses
/// (empty where the table cannot be read).
#[derive(Default)]
pub(crate) struct Named {
    pub by_id: HashMap<u32, u32>,
    pub by_address: HashMap<u64, u32>,
}

/// The named things of the title mapped at `base` ([`NAMED_TABLE`]).
fn named(base: usize, read: &dyn Fn(usize, usize) -> Option<Vec<u8>>) -> Named {
    let mut out = Named::default();
    let peek = |at: usize, n: usize| -> Option<u64> {
        let b = read(at, n)?;
        let mut v = [0u8; 8];
        v[..b.len().min(8)].copy_from_slice(&b[..b.len().min(8)]);
        Some(u64::from_le_bytes(v))
    };
    let (Some(table), Some(pool)) = (peek(base + NAMED_TABLE, 8), peek(base + NAMED_BASE, 8)) else { return out };
    let (Some(count), Some(offsets)) = (peek(table as usize + 0x14, 4), peek(table as usize + 0x18, 8)) else { return out };
    let count = (count as u32).min(MOST_NAMED) as usize;
    let Some(offsets) = read(offsets as usize, count * 4) else { return out };
    for o in offsets.chunks_exact(4) {
        let o = u32::from_le_bytes(o.try_into().unwrap_or_default());
        if o == 0 {
            continue;
        }
        let item = pool.wrapping_add(u64::from(o));
        let Some(head) = read(item as usize, 0x28) else { continue };
        if head[0x19] != 1 {
            continue;
        }
        let id = u32::from_le_bytes(head[0x20..0x24].try_into().unwrap_or_default());
        let data = u64::from_le_bytes(head[0x10..0x18].try_into().unwrap_or_default());
        let Some(key) = (data != 0).then(|| peek(data as usize + 0xc, 4)).flatten().map(|k| k as u32).filter(|&k| keylike(k)) else { continue };
        out.by_id.insert(id, key);
        out.by_address.insert(item, key);
    }
    out
}

/// One vehicle model's words that can be text keys, by place.
pub(crate) type Words = Vec<(Place, u32)>;

/// Reads `n` bytes of our own process at an address (the cheats' `read`).
pub(crate) type Reader = fn(usize, usize) -> Option<Vec<u8>>;

/// Whether `w` can be a text key: keys are hashes, so small numbers and all
/// ones are not (they are counts, flags and indices).
fn keylike(w: u32) -> bool {
    w >= 0x1_0000 && w != u32::MAX
}

/// Whether `v` can be a pointer into the process: in user space, 8-aligned.
fn pointerlike(v: u64) -> bool {
    (0x1_0000..0x7fff_0000_0000).contains(&v) && v.is_multiple_of(8)
}

/// The words of the model whose data is at `entry` that can be text keys, by
/// place: its own [`MODEL_SPAN`] bytes, and [`POINTEE_SPAN`] bytes behind
/// each of up to [`MOST_POINTERS`] of its pointers; and, through the game's
/// `named` things, the keys of those whose ids or addresses it holds.
pub(crate) fn words_of(entry: usize, read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, named: &Named) -> Words {
    let Some(data) = read(entry, MODEL_SPAN) else { return Vec::new() };
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap_or_default());
    let mut out: Words = Vec::new();
    // A word as a key, and as a named thing's id.
    let take = |at: u16, then: Option<u16>, w: u32, out: &mut Words| {
        if keylike(w) {
            out.push((Place { at, then, how: How::Key }, w));
        }
        if let Some(&key) = named.by_id.get(&w) {
            out.push((Place { at, then, how: How::Id }, key));
        }
    };
    for (i, b) in data.chunks_exact(4).enumerate() {
        take((i * 4) as u16, None, word(b), &mut out);
    }
    let mut followed = 0;
    for (i, q) in data.chunks_exact(8).enumerate() {
        let v = u64::from_le_bytes(q.try_into().unwrap_or_default());
        if let Some(&key) = named.by_address.get(&v) {
            out.push((Place { at: (i * 8) as u16, then: None, how: How::Item }, key));
        }
        if followed == MOST_POINTERS || !pointerlike(v) || v as usize == entry {
            continue;
        }
        let Some(there) = read(v as usize, POINTEE_SPAN) else { continue };
        followed += 1;
        for (j, b) in there.chunks_exact(4).enumerate() {
            take((i * 8) as u16, Some((j * 4) as u16), word(b), &mut out);
        }
    }
    out
}

/// The package archives in `root` worth reading for text: up to
/// [`MOST_ARCHIVE`] each, smallest first.
fn archives(root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(root) else { return Vec::new() };
    let mut found: Vec<(u64, PathBuf)> = dir
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() || meta.len() > MOST_ARCHIVE {
                return None;
            }
            let mut head = [0u8; 4];
            std::fs::File::open(e.path()).ok()?.read_exact(&mut head).ok()?;
            (head == MAGIC).then(|| (meta.len(), e.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

// The package reading below is mudskipper-game's `package` (2026-12-06, ours),
// copied (2026-12-12) because this crate cannot use that one, with a smaller
// read window ([`WINDOW`]: it was 256 MiB, too much to hold in a running game).

/// Whether the two bytes are a zlib header with a 32 KiB window and no
/// preset dictionary.
fn zlib_header(cmf: u8, flg: u8) -> bool {
    cmf == 0x78 && flg & 0x20 == 0 && (u16::from(cmf) << 8 | u16::from(flg)) % 31 == 0
}

/// The zlib stream at the start of `packed`, inflated, if it ends cleanly
/// within `limit` output bytes.
fn inflate(packed: &[u8], limit: usize) -> Option<Vec<u8>> {
    if packed.len() < 2 || !zlib_header(packed[0], packed[1]) {
        return None;
    }
    let mut state = zlib_rs::Inflate::new(true, 15);
    let mut out = vec![0u8; packed.len().saturating_mul(4).clamp(4096, limit.max(4096))];
    loop {
        let (done_in, done_out) = (state.total_in() as usize, state.total_out() as usize);
        let status = state.decompress(&packed[done_in..], &mut out[done_out..], zlib_rs::InflateFlush::NoFlush).ok()?;
        let (now_in, now_out) = (state.total_in() as usize, state.total_out() as usize);
        match status {
            zlib_rs::Status::StreamEnd => {
                out.truncate(now_out);
                return Some(out);
            }
            _ if now_out == out.len() => {
                if out.len() >= limit {
                    return None;
                }
                out.resize(out.len().saturating_mul(2).min(limit), 0);
            }
            zlib_rs::Status::Ok if now_in != done_in || now_out != done_out => {}
            _ => return None,
        }
    }
}

/// Every zlib stream at a 16-byte aligned offset of `archive`, in order:
/// `found(inflated)`. A stream must inflate to at most [`STREAM_LIMIT`]
/// bytes.
fn streams<R: Read + Seek>(archive: &mut R, mut found: impl FnMut(&[u8])) -> std::io::Result<()> {
    let len = archive.seek(SeekFrom::End(0))?;
    let mut buf = Vec::new();
    let mut start = 0u64;
    while start < len {
        let want = (WINDOW + STREAM_LIMIT).min((len - start) as usize);
        buf.resize(want, 0);
        archive.seek(SeekFrom::Start(start))?;
        archive.read_exact(&mut buf)?;
        let mut at = 0;
        while at < WINDOW.min(want) && at + 2 <= want {
            if zlib_header(buf[at], buf[at + 1])
                && let Some(data) = inflate(&buf[at..], STREAM_LIMIT)
                && !data.is_empty()
            {
                found(&data);
            }
            at += 16;
        }
        start += WINDOW as u64;
    }
    Ok(())
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o.checked_add(4)?).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()))
}

/// A resource pointer (based at 0x5000_0000) as an offset into `d`.
fn pointer(d: &[u8], at: usize) -> Option<usize> {
    let p = u32_at(d, at)?.checked_sub(0x5000_0000)? as usize;
    (p < d.len()).then_some(p)
}

/// The labels of a text database resource: `(label key, text)`, or `None` if
/// `res` is not one. (Its layout is told on mudskipper-game's
/// `package::text_labels`: an open-addressing map in groups of 16 control
/// bytes and 16 slots of 16 bytes, and a pool of NUL-separated texts.)
fn text_labels(res: &[u8]) -> Option<Vec<(u32, String)>> {
    if u32_at(res, 0x10)? != u32::from_le_bytes(*b"0DRP") {
        return None;
    }
    let info = pointer(res, 0x38)?;
    let table_len = u32_at(res, info + 0x24)? as usize;
    let table = pointer(res, info + 0x28)?;
    let pool_len = u32_at(res, info + 0x34)? as usize;
    let pool = pointer(res, info + 0x38)?;
    let pool = res.get(pool..pool.checked_add(pool_len)?)?;
    let texts: Vec<&[u8]> = pool.split(|&b| b == 0).collect();
    let table = res.get(table..table.checked_add(table_len)?)?;
    let mut labels = Vec::new();
    for group in table.chunks_exact(16 + 16 * 16) {
        let (control, slots) = group.split_at(16);
        for (i, slot) in slots.chunks_exact(16).enumerate() {
            if control[i] & 0x80 != 0 {
                continue;
            }
            let key = u32_at(slot, 0)?;
            let (kind, high) = (u32_at(slot, 8)?, u32_at(slot, 12)?);
            if kind & 0xff != 1 {
                continue;
            }
            let text = texts.get((high << 8 | kind >> 24) as usize)?;
            labels.push((key, String::from_utf8_lossy(text).into_owned()));
        }
    }
    Some(labels)
}

/// The texts of the keys in `wanted` from every text table of the
/// `archives`, each key's in the order found, and how many tables there were.
fn scan(archives: &[PathBuf], wanted: &HashSet<u32>) -> (HashMap<u32, Vec<String>>, usize) {
    let (mut texts, mut tables): (HashMap<u32, Vec<String>>, usize) = (HashMap::new(), 0);
    for path in archives {
        let Ok(mut file) = std::fs::File::open(path) else { continue };
        let read = streams(&mut file, |data| {
            if let Some(labels) = text_labels(data) {
                tables += 1;
                for (key, text) in labels {
                    if wanted.contains(&key) {
                        texts.entry(key).or_default().push(text);
                    }
                }
            }
        });
        if let Err(e) = read {
            tracing::debug!(archive = %path.display(), error = %e, "vehicle names: an archive could not be read through");
        }
    }
    (texts, tables)
}

/// The text most of `texts` share (the first found where it is a tie), with
/// its spaces tidied, if it can be a name: not empty, not too long
/// ([`MOST_NAME`]), and without control characters.
fn common(texts: &[String]) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for t in texts {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            continue;
        }
        match counts.iter_mut().find(|c| c.0 == t) {
            Some(c) => c.1 += 1,
            None => counts.push((t, 1)),
        }
    }
    let mut best: Option<(String, usize)> = None;
    for (t, n) in counts {
        if best.as_ref().is_none_or(|b| n > b.1) {
            best = Some((t, n));
        }
    }
    let (name, _) = best?;
    (name.chars().count() <= MOST_NAME && !name.chars().any(char::is_control)).then_some(name)
}

/// A place the names could be at: how many vehicles it names, by how many
/// different keys, and its names' middle length (for the log and the choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tally {
    pub place: Place,
    pub named: usize,
    pub keys: usize,
    pub middle_len: usize,
}

/// Each place's tally over the `vehicles`' words, best first: the most
/// vehicles named, then the shorter names (a name over a description), then
/// the earlier place.
fn tallies(vehicles: &[Words], texts: &HashMap<u32, Option<String>>) -> Vec<Tally> {
    let mut by_place: HashMap<Place, (usize, HashSet<u32>, Vec<usize>)> = HashMap::new();
    for words in vehicles {
        let mut seen: HashSet<Place> = HashSet::new();
        for &(place, w) in words {
            if let Some(Some(name)) = texts.get(&w)
                && seen.insert(place)
            {
                let e = by_place.entry(place).or_default();
                e.0 += 1;
                e.1.insert(w);
                e.2.push(name.chars().count());
            }
        }
    }
    let mut out: Vec<Tally> = by_place
        .into_iter()
        .map(|(place, (named, keys, mut lens))| {
            lens.sort_unstable();
            Tally { place, named, keys: keys.len(), middle_len: lens[lens.len() / 2] }
        })
        .collect();
    out.sort_by(|a, b| b.named.cmp(&a.named).then(a.middle_len.cmp(&b.middle_len)).then(a.place.cmp(&b.place)));
    out
}

/// Whether a place with `t` names the vehicles of `n`: at least half of them
/// and [`FEWEST_NAMED`], mostly by keys of their own (a field every car
/// shares, such as a class, is not their names).
fn qualifies(t: &Tally, n: usize) -> bool {
    t.named >= FEWEST_NAMED && t.named * 2 >= n && t.keys * 2 >= t.named
}

/// The vehicles' names from the place that names them (`Ok`: the place's tally
/// and each vehicle's name, if it has one), or the best places that did not
/// qualify (`Err`, for the log). Names two vehicles share get " (2)", " (3)"
/// after the first, so each row can be told apart.
pub(crate) fn choose(vehicles: &[Words], texts: &HashMap<u32, Vec<String>>) -> Result<(Tally, Vec<Option<String>>), Vec<Tally>> {
    let names: HashMap<u32, Option<String>> = texts.iter().map(|(k, t)| (*k, common(t))).collect();
    let all = tallies(vehicles, &names);
    let Some(best) = all.iter().find(|t| qualifies(t, vehicles.len())).copied() else {
        return Err(all.into_iter().take(5).collect());
    };
    let mut out: Vec<Option<String>> = vehicles
        .iter()
        .map(|words| words.iter().find(|(p, _)| *p == best.place).and_then(|(_, w)| names.get(w).cloned().flatten()))
        .collect();
    let mut count: HashMap<String, usize> = HashMap::new();
    for name in out.iter_mut().flatten() {
        let n = count.entry(name.clone()).or_default();
        *n += 1;
        if *n > 1 {
            *name = format!("{name} ({n})");
        }
    }
    Ok((best, out))
}

/// The names found, by model hash (empty until found, and where none were).
static NAMES: Mutex<Option<HashMap<u64, String>>> = Mutex::new(None);
/// Whether the search was started this run (it runs once).
static STARTED: AtomicBool = AtomicBool::new(false);

/// Vehicle `hash`'s own name, once found.
pub(crate) fn name_of(hash: u64) -> Option<String> {
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&hash).cloned()
}

/// Starts the search for the `vehicles`' names (their model hashes and where
/// their models' data is) on a thread of its own, once a run: the title
/// mapped at `base` gives the game folder; `read` reads our own memory.
pub(crate) fn begin(base: usize, vehicles: Vec<(u64, usize)>, read: Reader) {
    if vehicles.is_empty() || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(root) = crate::runtime::image_path(base).and_then(|p| p.parent().map(Path::to_path_buf)) else {
        tracing::info!("vehicle names: the game's folder is not known; the menu keeps its kind-and-number names");
        return;
    };
    let spawned = std::thread::Builder::new().name("vehicle names".to_owned()).spawn(move || {
        // (The lowest priority: a few seconds of reading, once, while the game runs.)
        // SAFETY: this thread's own priority.
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
        let started = std::time::Instant::now();
        let named = named(base, &read);
        let words: Vec<Words> = vehicles.iter().map(|&(_, entry)| words_of(entry, &read, &named)).collect();
        let wanted: HashSet<u32> = words.iter().flatten().map(|&(_, w)| w).collect();
        let paths = archives(&root);
        let (texts, tables) = scan(&paths, &wanted);
        match choose(&words, &texts) {
            Ok((tally, names)) => {
                let found: HashMap<u64, String> =
                    vehicles.iter().zip(names).filter_map(|(&(hash, _), name)| name.map(|n| (hash, n))).collect();
                tracing::info!(
                    named = found.len(),
                    vehicles = vehicles.len(),
                    place = %tally.place,
                    keys = tally.keys,
                    named_things = named.by_id.len(),
                    archives = paths.len(),
                    tables,
                    secs = format_args!("{:.1}", started.elapsed().as_secs_f32()),
                    "vehicle names: found in the game's text"
                );
                *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
            }
            Err(best) => {
                // The player's own vehicle is looked at once instead ([`probe`]).
                UNNAMED.store(true, Ordering::Relaxed);
                let best: Vec<String> = best.iter().map(|t| format!("{} named {} by {} keys", t.place, t.named, t.keys)).collect();
                tracing::info!(
                    vehicles = vehicles.len(),
                    named_things = named.by_id.len(),
                    archives = paths.len(),
                    tables,
                    keys_with_text = texts.len(),
                    best = %best.join("; "),
                    "vehicle names: no place in the models' data names them; the menu keeps its kind-and-number names"
                );
            }
        }
    });
    if let Err(e) = spawned {
        tracing::info!(error = %e, "vehicle names: the search could not start");
    }
}

/// The names' search ended without names, and whether the player's vehicle
/// was looked at since ([`probe`]).
static UNNAMED: AtomicBool = AtomicBool::new(false);
static PROBED: AtomicBool = AtomicBool::new(false);

/// Whether [`probe`] still wants the player's vehicle: the search found no
/// names, and no vehicle was looked at yet this run.
pub(crate) fn wants_probe() -> bool {
    UNNAMED.load(Ordering::Relaxed) && !PROBED.load(Ordering::Relaxed)
}

/// Looks once a run at the vehicle the player sits in for its name's key,
/// where the models' data named none (2026-12-12 late evening, the user:
/// "cars and all vehichles have no name, i asked for them to be named"; that
/// run's search found no place in 327 models' data, and offline neither half
/// of a model's hash is a key in the game's 3.47 million text labels). The
/// vehicle's own data, and what its pointers point to, is read as words as
/// [`words_of`] reads a model's, and each word the text tables know is said
/// in the log with its place and text: the next build reads the names from
/// that place. Only reads; on a thread of its own at the lowest priority.
pub(crate) fn probe(base: usize, vehicle: usize, read: Reader) {
    if vehicle == 0 || PROBED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(root) = crate::runtime::image_path(base).and_then(|p| p.parent().map(Path::to_path_buf)) else { return };
    let spawned = std::thread::Builder::new().name("vehicle names probe".to_owned()).spawn(move || {
        // SAFETY: this thread's own priority.
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
        let started = std::time::Instant::now();
        let named = named(base, &read);
        let words = words_of(vehicle, &read, &named);
        let wanted: HashSet<u32> = words.iter().map(|&(_, w)| w).collect();
        let (texts, tables) = scan(&archives(&root), &wanted);
        let found: Vec<String> = words
            .iter()
            .filter_map(|(place, w)| texts.get(w).and_then(|t| common(t)).map(|text| format!("{place} {w:#010x} {text:?}")))
            .take(60)
            .collect();
        tracing::info!(
            vehicle = format_args!("{vehicle:#x}"),
            words = words.len(),
            tables,
            with_text = found.len(),
            secs = format_args!("{:.1}", started.elapsed().as_secs_f32()),
            found = %found.join("; "),
            "vehicle names: the player's vehicle looked at for its name's key (the models' data named none)"
        );
    });
    if let Err(e) = spawned {
        tracing::info!(error = %e, "vehicle names: the look at the player's vehicle could not start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(data.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, data, zlib_rs::DeflateConfig::new(9));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    /// A text resource laid out as [`text_labels`] reads, of our own texts.
    fn fake_text(entries: &[(u32, &str)]) -> Vec<u8> {
        let mut res = vec![0u8; 0x60];
        res[0x10..0x14].copy_from_slice(b"0DRP");
        let pool_at = res.len();
        for (_, s) in entries {
            res.extend_from_slice(s.as_bytes());
            res.push(0);
        }
        let pool_len = res.len() - pool_at;
        res.resize(res.len().next_multiple_of(16), 0);
        let table_at = res.len();
        let mut group = vec![0x80u8; 16];
        let mut slots = vec![0u8; 16 * 16];
        for (i, (key, _)) in entries.iter().enumerate() {
            group[i] = (*key & 0x7f) as u8;
            let s = &mut slots[i * 16..i * 16 + 16];
            s[0..4].copy_from_slice(&key.to_le_bytes());
            s[8..12].copy_from_slice(&(((i as u32) & 0xff) << 24 | 1).to_le_bytes());
            s[12..16].copy_from_slice(&((i as u32) >> 8).to_le_bytes());
        }
        res.extend_from_slice(&group);
        res.extend_from_slice(&slots);
        let table_len = res.len() - table_at;
        let info = res.len();
        res.resize(info + 0x40, 0);
        let put = |res: &mut Vec<u8>, at: usize, v: u32| res[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut res, info + 0x24, table_len as u32);
        put(&mut res, info + 0x28, 0x5000_0000 + table_at as u32);
        put(&mut res, info + 0x34, pool_len as u32);
        put(&mut res, info + 0x38, 0x5000_0000 + pool_at as u32);
        put(&mut res, 0x38, 0x5000_0000 + info as u32);
        res
    }

    /// An archive of our own: the magic, noise, then each resource as a zlib
    /// stream at a 16-byte boundary.
    fn fake_archive(resources: &[Vec<u8>]) -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        file.resize(0x40, 0x5a);
        for r in resources {
            file.resize(file.len().next_multiple_of(16) + 16, 0x11);
            file.extend_from_slice(&deflate(r));
        }
        file.resize(file.len() + 37, 0x22);
        file
    }

    #[test]
    fn text_tables_are_read_from_an_archive() {
        let a = fake_text(&[(0x1234_5601, "First"), (0xdead_be02, "Second one")]);
        let b = fake_text(&[(0x1234_5601, "Erste")]);
        let file = fake_archive(&[a, b"not a resource, only noise to inflate".to_vec(), b]);
        let mut found = Vec::new();
        streams(&mut std::io::Cursor::new(&file), |data| {
            if let Some(labels) = text_labels(data) {
                found.extend(labels);
            }
        })
        .unwrap();
        assert_eq!(found, [(0x1234_5601, "First".to_owned()), (0xdead_be02, "Second one".to_owned()), (0x1234_5601, "Erste".to_owned())]);
        assert_eq!(text_labels(b"too short"), None);
    }

    #[test]
    fn archives_are_found_by_their_first_bytes() {
        let dir = std::env::temp_dir().join(format!("cmac-vehicle-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.pack"), fake_archive(&[vec![1; 3000]])).unwrap();
        std::fs::write(dir.join("a.pack"), fake_archive(&[])).unwrap();
        std::fs::write(dir.join("other.bin"), b"not an archive").unwrap();
        let got: Vec<String> = archives(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(got, ["a.pack", "b.pack"], "archives only, smallest first");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_text_most_languages_share_is_the_name() {
        let s = |v: &[&str]| v.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
        assert_eq!(common(&s(&["Speedy", "Schnell", "Speedy"])), Some("Speedy".to_owned()));
        assert_eq!(common(&s(&["  Two   words ", "Zwei"])), Some("Two words".to_owned()), "spaces tidied, first on a tie");
        assert_eq!(common(&s(&["", "  "])), None);
        assert_eq!(common(&s(&["A very long description of a vehicle that is no name at all"])), None);
        assert_eq!(common(&s(&["Line\u{1}"])), None);
    }

    /// A fake process: a model's data at 0x1000 per vehicle, with a pointer
    /// at +0x18 to more data at 0x9_0000 per vehicle.
    fn memory(models: &[(Vec<(usize, u32)>, Vec<(usize, u32)>)]) -> HashMap<usize, Vec<u8>> {
        let mut mem = HashMap::new();
        for (i, (own, behind)) in models.iter().enumerate() {
            let (at, there) = (0x10_0000 + i * 0x1000, 0x90_0000 + i * 0x1000);
            let mut data = vec![0u8; MODEL_SPAN];
            data[0x18..0x20].copy_from_slice(&(there as u64).to_le_bytes());
            for &(o, w) in own {
                data[o..o + 4].copy_from_slice(&w.to_le_bytes());
            }
            let mut more = vec![0u8; POINTEE_SPAN];
            for &(o, w) in behind {
                more[o..o + 4].copy_from_slice(&w.to_le_bytes());
            }
            mem.insert(at, data);
            mem.insert(there, more);
        }
        mem
    }

    /// A place a key is at as it is.
    fn key_at(at: u16, then: Option<u16>) -> Place {
        Place { at, then, how: How::Key }
    }

    #[test]
    fn words_are_read_with_what_pointers_point_to() {
        let mem = memory(&[(vec![(0x40, 0xabcd_0001), (0x44, 7)], vec![(0xc, 0xabcd_0002)])]);
        let read = |at: usize, n: usize| mem.get(&at).map(|d| d[..n.min(d.len())].to_vec());
        let words = words_of(0x10_0000, &read, &Named::default());
        assert!(words.contains(&(key_at(0x40, None), 0xabcd_0001)));
        assert!(!words.iter().any(|&(_, w)| w == 7), "small numbers are not keys");
        assert!(words.contains(&(key_at(0x18, Some(0xc)), 0xabcd_0002)), "{words:x?}");
        assert!(words_of(0x5000, &read, &Named::default()).is_empty(), "nothing to read, no words");
    }

    /// A model that holds a named thing's id, or points at one, gives that
    /// thing's text key (as the game's vehicle-name display finds a name).
    #[test]
    fn named_things_give_their_keys() {
        let mem = memory(&[(vec![(0x60, 0x0042_0000)], vec![])]);
        let read = |at: usize, n: usize| mem.get(&at).map(|d| d[..n.min(d.len())].to_vec());
        let named = Named { by_id: HashMap::from([(0x0042_0000, 0x5100_0001)]), by_address: HashMap::from([(0x90_0000, 0x5100_0002)]) };
        let words = words_of(0x10_0000, &read, &named);
        assert!(words.contains(&(Place { at: 0x60, then: None, how: How::Id }, 0x5100_0001)), "{words:x?}");
        assert!(words.contains(&(Place { at: 0x18, then: None, how: How::Item }, 0x5100_0002)), "{words:x?}");
        assert_eq!(Place { at: 0x60, then: None, how: How::Id }.to_string(), "+0x60 (an id in the named things)");
    }

    /// The named things are read as the game's code reads them: the table's
    /// count and offsets, each item's kind, id and key.
    #[test]
    fn the_named_things_are_read_from_the_table() {
        let base = 0x1000_0000usize;
        let (table, offsets, pool) = (0x2000_0000usize, 0x2100_0000usize, 0x3000_0000usize);
        let mut mem: HashMap<usize, Vec<u8>> = HashMap::new();
        mem.insert(base + NAMED_TABLE, (table as u64).to_le_bytes().to_vec());
        mem.insert(base + NAMED_BASE, (pool as u64).to_le_bytes().to_vec());
        mem.insert(table + 0x14, 3u32.to_le_bytes().to_vec());
        mem.insert(table + 0x18, (offsets as u64).to_le_bytes().to_vec());
        mem.insert(offsets, [0x100u32, 0x200, 0].iter().flat_map(|o| o.to_le_bytes()).collect());
        // The first: kind 1, id 0x77, its data at 0x4000_0000 with key 0x5100_0009.
        let item = |kind: u8, id: u32, data: u64| {
            let mut h = vec![0u8; 0x28];
            h[0x10..0x18].copy_from_slice(&data.to_le_bytes());
            h[0x19] = kind;
            h[0x20..0x24].copy_from_slice(&id.to_le_bytes());
            h
        };
        mem.insert(pool + 0x100, item(1, 0x77, 0x4000_0000));
        mem.insert(pool + 0x200, item(2, 0x88, 0x4000_0000));
        mem.insert(0x4000_000c, 0x5100_0009u32.to_le_bytes().to_vec());
        let read = |at: usize, n: usize| mem.get(&at).filter(|d| d.len() >= n.min(8)).map(|d| d[..n.min(d.len())].to_vec());
        let found = named(base, &read);
        assert_eq!(found.by_id, HashMap::from([(0x77, 0x5100_0009)]), "kind 1 only");
        assert_eq!(found.by_address, HashMap::from([((pool + 0x100) as u64, 0x5100_0009)]));
        assert!(named(0x5000_0000, &read).by_id.is_empty(), "no table, nothing");
    }

    #[test]
    fn the_place_most_vehicles_hold_a_name_key_at_names_them() {
        // Twelve vehicles: each's name key behind its pointer at +0xc, a class
        // key (one for all) at +0x40, and noise that is no key.
        let n = 12u32;
        let mut texts: HashMap<u32, Vec<String>> = HashMap::new();
        let mut vehicles = Vec::new();
        for i in 0..n {
            let key = 0x5100_0000 + i;
            texts.insert(key, vec![format!("Model {}", i % 11), format!("Modell {}", i % 11), format!("Model {}", i % 11)]);
            vehicles.push(vec![
                (key_at(0x40, None), 0x7777_0000),
                (key_at(0x18, Some(0xc)), key),
                (key_at(0x80, None), 0x9000_0000 + i),
            ]);
        }
        texts.insert(0x7777_0000, vec!["Sports".to_owned()]);
        // The thirteenth has no name key.
        vehicles.push(vec![(key_at(0x40, None), 0x7777_0000)]);
        let (tally, names) = choose(&vehicles, &texts).expect("found");
        assert_eq!(tally.place, key_at(0x18, Some(0xc)), "not the class every car shares");
        assert_eq!(tally.named, 12);
        assert_eq!(names[0].as_deref(), Some("Model 0"));
        assert_eq!(names[11].as_deref(), Some("Model 0 (2)"), "a shared name told apart");
        assert_eq!(names[12], None, "no key, no name: kind and number kept");
    }

    #[test]
    fn too_few_named_keeps_the_numbers() {
        let mut texts: HashMap<u32, Vec<String>> = HashMap::new();
        texts.insert(0x5100_0000, vec!["Lucky".to_owned()]);
        let mut vehicles = vec![vec![(key_at(0x20, None), 0x5100_0000)]];
        vehicles.extend((0..20).map(|i| vec![(key_at(0x20, None), 0x6000_0000 + i)]));
        let best = choose(&vehicles, &texts).expect_err("one chance key names nothing");
        assert_eq!(best[0].named, 1);
        assert!(choose(&[], &HashMap::new()).is_err());
    }
}
