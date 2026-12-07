//! The title's graphics heap fed from its own statements of what it wrote
//! (`MUD_HEAP_FEED`, off by default). Ported from larp (cnf-amd
//! 2026.12.05-amd-4.2, `larp-gpu/src/heapfeed.rs`, GPL-3.0-or-later) onto
//! Mudskipper's twin of the heap (`crate::port::twin`).
//!
//! With renderer port 1's twin, the heap's bytes the card reads lie in the
//! card's own memory, and what the title's CPU wrote goes up before each of
//! its submissions: the 4 KiB pages the kernel's write watch names, whole
//! (`Twin::sync_parts`). A page holds the title's constants beside vertices
//! the skinning passes wrote on the card, so a whole page sends the CPU's
//! stale copy of those over them (the twin's own notes, runs port-twin-*).
//!
//! Here the title says, through its own functions (17 detours in
//! `apps/mudskipper` `heap_events`, all or none, which keep each function
//! as it was), which byte ranges of the heap it wrote: a cache write-back,
//! the frame heaps' flip, transient pages at a kick, a release and an
//! enqueue, the material constants, the record pool, a view's instance
//! lists. Each range is copied from title memory into the twin at once, on
//! the announcing thread ([`written`]): exactly those bytes, never a page
//! around them, and never into the ranges the card alone writes (the frame
//! heaps 4 and 5, [`cards_own`]). The twin then takes nothing from the write
//! watch. Writes of ours into title memory go up the same way
//! ([`layer_wrote`]).
//!
//! The twin is a buffer the CPU writes across the bus (a resizable BAR):
//! a copy lands in the card's memory with the CPU's store, ahead of any
//! submission recorded after it, so no copy queue and no wait are needed
//! (larp's card buffer was fed by copies on a queue of its own). As on the
//! console, where the title's memory is the card's, bytes the title
//! announces are what a list submitted after the announcement reads.
//!
//! `MUD_HEAP_FEED=1`: the fed twin where the twin is on (an NVIDIA card's
//! settings, `MUD_PORT_TWIN=1`); in place (an AMD card's default) the heap
//! stays in place. `MUD_HEAP_FEED=2`: the twin is turned on for it on any
//! card (with renderer port 1, `MUD_PORT_CONSTANTS=1`), so in place and
//! the fed twin can be compared on the same card. Without all 17 hooks
//! (another build) nothing changes: the twin, where on, syncs as before.
//!
//! Diagnostics builds, `MUD_HEAP_FEED_CHECK=1`: a model in the PC's memory
//! of every byte the feed put in the twin, compared with title memory at
//! each flip ([`flipped`]) over the twin's range less the transient pool
//! (whose pages of contexts still recording differ rightly) and the card's
//! own ranges. A difference is a CPU write no announcement carried.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// What the title's announcement was (for the counts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A cache write-back of cached heap memory.
    WriteBack,
    /// The frame heaps' flip: what was allocated after the write-back job.
    Flip,
    /// A transient page released.
    TransientRelease,
    /// A kept transient page at a kick, up to its cursor.
    TransientKick,
    /// A transient page its context retired and still holds, at the enqueue
    /// of lists that read it.
    TransientRetired,
    /// The material constants pool.
    Material,
    /// The record pool.
    RecordPool,
    /// The instance lists a view's finish job fills (frame heap 5).
    InstanceLists,
    /// A write of ours into title memory ([`layer_wrote`]).
    Layer,
}

const EVENTS: usize = 9;
const WORDS: [&str; EVENTS] = [
    "write-backs",
    "flips",
    "transient releases",
    "transient kicks",
    "retired transient pages",
    "material constants",
    "the record pool",
    "views' instance lists",
    "writes of ours",
];

/// `MUD_HEAP_FEED`: 0 off (unset), 1 the fed twin where the twin is on, 2
/// the twin turned on for it.
fn level() -> u8 {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    *LEVEL.get_or_init(|| match std::env::var("MUD_HEAP_FEED").as_deref().map(str::trim) {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 0,
    })
}

/// Whether the feed is asked for (`MUD_HEAP_FEED`): the hooks are placed.
pub fn wanted() -> bool {
    level() > 0
}

/// Whether the twin is turned on for the feed (`MUD_HEAP_FEED=2`, all the
/// hooks in): `crate::port::twin::on`.
pub(crate) fn twin_wanted() -> bool {
    level() == 2 && on()
}

/// Set once the 17 hooks are in ([`hooked`]).
static HOOKED: AtomicBool = AtomicBool::new(false);

/// The title-side hooks are all in: announcements will come, and the twin
/// takes nothing from the write watch.
pub fn hooked() {
    if wanted() {
        HOOKED.store(true, Relaxed);
    }
}

/// Whether the heap is fed: the hooks are all in.
pub fn on() -> bool {
    HOOKED.load(Relaxed)
}

/// A named part of the heap's title memory, `[from, to)`, for the check's
/// report ([`regions`]).
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub name: &'static str,
    pub from: usize,
    pub to: usize,
}

/// What the feed holds, under one lock: an announcement copies its bytes
/// under it, so copies of the same bytes land in the order they were taken,
/// whatever threads announce; a twin is filled and listed under it too
/// ([`hold`]), so no announcement falls between its fill and its listing.
struct Feed {
    /// The ranges the card alone writes, `[from, to)`, sorted and apart.
    cards_own: Vec<(usize, usize)>,
    #[cfg(feature = "diagnostics")]
    regions: Vec<Region>,
    /// With the check: per twin, title memory `[.0, .0 + .1.len())` as the
    /// feed put it in the twin.
    #[cfg(feature = "diagnostics")]
    model: Vec<(usize, Vec<u8>)>,
}

static FEED: Mutex<Feed> = Mutex::new(Feed {
    cards_own: Vec::new(),
    #[cfg(feature = "diagnostics")]
    regions: Vec::new(),
    #[cfg(feature = "diagnostics")]
    model: Vec::new(),
});

fn feed() -> MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The feed's lock, held while a twin is filled and listed ([`hold`]).
pub(crate) struct Held(MutexGuard<'static, Feed>);

impl Held {
    /// A twin over title memory `[start, start + bytes)` was filled from it:
    /// with the check, the model of that twin starts from those bytes.
    pub(crate) fn filled(&mut self, start: usize, bytes: usize) {
        #[cfg(feature = "diagnostics")]
        if check_on() {
            // SAFETY: the committed title memory the twin was just filled
            // from (the caller's).
            let now = unsafe { std::slice::from_raw_parts(start as *const u8, bytes) }.to_vec();
            self.0.model.retain(|(at, m)| at + m.len() <= start || *at >= start + bytes);
            self.0.model.push((start, now));
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = (&self.0, start, bytes);
    }
}

/// With the heap fed: the feed's lock, for a twin's fill and listing (lock
/// order: the feed, then the twins).
pub(crate) fn hold() -> Option<Held> {
    on().then(|| Held(feed()))
}

/// The twins over `[at, end)` are forgotten: the check's models of them go.
pub(crate) fn forgotten(at: usize, end: usize) {
    #[cfg(feature = "diagnostics")]
    if on() {
        feed().model.retain(|(start, m)| start + m.len() <= at || *start >= end);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (at, end);
}

/// The transient pool's title range `[from, to)` ([`transient_pool`]).
static TRANSIENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the last line: per event, announcements and bytes put in the twin;
/// bytes refused (the card's own); announcements outside any twin; flips.
static COUNTS: [AtomicU64; 2 * EVENTS + 3] = [const { AtomicU64::new(0) }; 2 * EVENTS + 3];
const REFUSED: usize = 2 * EVENTS;
const OUTSIDE: usize = 2 * EVENTS + 1;
const FLIPS: usize = 2 * EVENTS + 2;

fn count(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Relaxed);
}

/// The parts of `[from, to)` outside `own` (sorted, apart).
fn outside(from: usize, to: usize, own: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = from;
    for &(a, b) in own {
        if b <= at {
            continue;
        }
        if a >= to {
            break;
        }
        if a > at {
            out.push((at, a.min(to)));
        }
        at = at.max(b);
        if at >= to {
            break;
        }
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// The title says it wrote `[address, address + len)` of its heap: what of
/// it lies in a twin and outside the card's own ranges goes into the twin
/// now, from title memory.
pub fn written(address: usize, len: usize, event: Event) {
    put(address, len, event, true);
}

/// [`written`]; `cut`: not into the card's own ranges.
fn put(address: usize, len: usize, event: Event, cut: bool) {
    if len == 0 || !on() {
        return;
    }
    let end = address.saturating_add(len);
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_mut))]
    let mut feed = feed();
    let pieces = if cut { outside(address, end, &feed.cards_own) } else { vec![(address, end)] };
    let kept: usize = pieces.iter().map(|&(a, b)| b - a).sum();
    let mut put = 0;
    for &(a, b) in &pieces {
        put += crate::port::twin::fed(a, b);
        #[cfg(feature = "diagnostics")]
        for (start, model) in feed.model.iter_mut().filter(|(start, m)| a < start + m.len() && b > *start) {
            let (a, b) = (a.max(*start), b.min(*start + model.len()));
            // SAFETY: title memory a twin holds (committed: its region).
            let bytes = unsafe { std::slice::from_raw_parts(a as *const u8, b - a) };
            model[a - *start..b - *start].copy_from_slice(bytes);
        }
    }
    drop(feed);
    count(2 * event as usize, 1);
    count(2 * event as usize + 1, put as u64);
    count(REFUSED, (len - kept) as u64);
    if put == 0 && kept > 0 {
        count(OUTSIDE, 1);
    }
}

/// We wrote title memory `[at, at + len)` on the CPU, just now (a copy
/// carried out in title memory, a value a list writes when it has run, a
/// file read into it): what of it lies in a twin goes up as an announcement
/// does. Into the card's own ranges too, unlike larp's: title memory holds
/// there exactly what we wrote, as the twin did without the feed
/// (`crate::port::twin::wrote_through`).
pub(crate) fn layer_wrote(at: usize, len: usize) {
    if on() {
        put(at, len, Event::Layer, false);
    }
}

/// Writes of ours about to be made ([`layer_will_write`]), put in the twin
/// at the next submission ([`layer_writes_due`]).
static DUE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
static ANY_DUE: AtomicBool = AtomicBool::new(false);

/// We are about to write title memory `[at, at + len)` on the CPU (the
/// write watch's `writing`, said before the write): what of it lies in a
/// twin goes up at the next submission, ours or the title's
/// ([`layer_writes_due`]), outside the card's own ranges (which the card may
/// have written by then).
pub(crate) fn layer_will_write(at: usize, len: usize) {
    if len == 0 || !on() {
        return;
    }
    let mut due = DUE.lock().unwrap_or_else(|e| e.into_inner());
    if due.len() < 4096 {
        due.push((at, at.saturating_add(len)));
    } else if let Some(last) = due.last_mut() {
        // (Many: one span over the last and this, rather than none.)
        *last = (last.0.min(at), last.1.max(at.saturating_add(len)));
    }
    ANY_DUE.store(true, Relaxed);
}

/// Before a submission: the writes of ours said before they were made go
/// into the twin now (done by now: the calls that made them have returned).
pub(crate) fn layer_writes_due() {
    if !ANY_DUE.swap(false, Relaxed) {
        return;
    }
    let due = std::mem::take(&mut *DUE.lock().unwrap_or_else(|e| e.into_inner()));
    for (a, b) in due {
        put(a, b - a, Event::Layer, true);
    }
}

/// The ranges `[from, to)` the card alone writes (the title's frame heaps 4
/// and 5) are now `ranges`: what an announcement holds there is not put in
/// the twin. The hooks tell it at each flip.
pub fn cards_own(ranges: &[(usize, usize)]) {
    let mut own: Vec<(usize, usize)> = ranges.iter().copied().filter(|&(a, b)| a < b).collect();
    own.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(own.len());
    for (a, b) in own {
        match joined.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    feed().cards_own = joined;
}

/// The heap's named parts are now `named`, for the check's report.
pub fn regions(named: &[Region]) {
    #[cfg(feature = "diagnostics")]
    if check_on() {
        feed().regions = named.to_vec();
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = named;
}

/// The title's transient pool is `[range.0, range.1)`: the check leaves it
/// out.
pub fn transient_pool(range: (usize, usize)) {
    TRANSIENT[0].store(range.0 as u64, Relaxed);
    TRANSIENT[1].store(range.1 as u64, Relaxed);
}

/// The title's frame heaps flipped (after the flip's own [`written`]): the
/// line, and with the check title memory compared with what went up.
pub fn flipped() {
    count(FLIPS, 1);
    #[cfg(feature = "diagnostics")]
    if check_on() && on() {
        check();
    }
    line();
}

/// `MUD_HEAP_FEED_CHECK=1` (diagnostics builds).
#[cfg(feature = "diagnostics")]
fn check_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_HEAP_FEED_CHECK").is_some_and(|v| v == "1"))
}

/// Title memory against the model, at a flip: the differing bytes outside
/// the transient pool and the card's own ranges, by named part, said in one
/// line (the first 64 flips with a difference, then every 64th).
#[cfg(feature = "diagnostics")]
fn check() {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let feed = feed();
    let transient = (TRANSIENT[0].load(Relaxed) as usize, TRANSIENT[1].load(Relaxed) as usize);
    let mut skip = feed.cards_own.clone();
    skip.push(transient);
    skip.sort_unstable();
    let mut differ = 0u64;
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (start, model) in &feed.model {
        let (start, end) = (*start, *start + model.len());
        for (a, b) in outside(start, end, &skip) {
            // SAFETY: title memory of the twin's region (committed).
            let title = unsafe { std::slice::from_raw_parts(a as *const u8, b - a) };
            let ours = &model[a - start..b - start];
            differ += differing(title, ours, a, &mut runs);
        }
    }
    if differ == 0 {
        return;
    }
    let said = SAID.fetch_add(1, Relaxed);
    if said >= 64 && !said.is_multiple_of(64) {
        return;
    }
    let named = |at: usize| feed.regions.iter().find(|r| r.from <= at && at < r.to).map_or("", |r| r.name);
    let text: Vec<String> = runs.iter().map(|&(a, b)| format!("{a:#x}+{:#x} {}", b - a, named(a))).collect();
    tracing::warn!(
        differ,
        runs = %text.join(", "),
        "fed graphics heap check (MUD_HEAP_FEED_CHECK): title memory differs from what the feed put in the twin (a CPU write no announcement carried)"
    );
}

/// The bytes of `title` (at title address `at`) that differ from `ours`;
/// the first 16 runs of them, `[from, to)`, added to `runs`.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
fn differing(title: &[u8], ours: &[u8], at: usize, runs: &mut Vec<(usize, usize)>) -> u64 {
    let mut differ = 0;
    let mut i = 0;
    while i < title.len() {
        // (Whole 4 KiB pieces alike at a compare's speed.)
        let piece = (i + 4096).min(title.len());
        if title[i..piece] == ours[i..piece] {
            i = piece;
            continue;
        }
        while i < piece {
            if title[i] == ours[i] {
                i += 1;
                continue;
            }
            let from = i;
            while i < title.len() && title[i] != ours[i] {
                i += 1;
            }
            differ += (i - from) as u64;
            if runs.len() < 16 {
                runs.push((at + from, at + i));
            }
        }
    }
    differ
}

/// The recorder's HEAPFEED line every ten seconds while recording (from the
/// flips).
fn line() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let last = LAST.load(Relaxed);
    if secs < last + 10 || LAST.compare_exchange(last, secs, Relaxed, Relaxed).is_err() {
        return;
    }
    let c: [u64; 2 * EVENTS + 3] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let flips = c[FLIPS].max(1) as f64;
    let mb = |b: u64| b as f64 / (1 << 20) as f64 / flips;
    let by: Vec<String> =
        (0..EVENTS).filter(|&e| c[2 * e] > 0).map(|e| format!("{} {:.1} ({:.2} MB)", WORDS[e], c[2 * e] as f64 / flips, mb(c[2 * e + 1]))).collect();
    let text = format!(
        "HEAPFEED (MUD_HEAP_FEED): per frame, ranges the title said it wrote put in the heap's twin by what said it: {}; the card's own bytes \
         passed over {:.2} MB, announcements in no twin {:.1}",
        if by.is_empty() { "none".to_owned() } else { by.join(", ") },
        mb(c[REFUSED]),
        c[OUTSIDE] as f64 / flips,
    );
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

#[cfg(test)]
mod tests {
    use super::{differing, outside};

    #[test]
    fn differing_bytes_are_found_in_runs() {
        let ours = vec![0u8; 10_000];
        let mut title = ours.clone();
        assert_eq!(differing(&title, &ours, 0x1000, &mut Vec::new()), 0);
        title[5] = 1;
        title[4095] = 1;
        title[4096] = 1;
        title[9_999] = 1;
        let mut runs = Vec::new();
        assert_eq!(differing(&title, &ours, 0x1000, &mut runs), 4);
        assert_eq!(runs, [(0x1005, 0x1006), (0x1000 + 4095, 0x1000 + 4097), (0x1000 + 9_999, 0x1000 + 10_000)]);
    }

    #[test]
    fn the_cards_own_ranges_are_cut_out() {
        assert_eq!(outside(0, 100, &[]), [(0, 100)]);
        assert_eq!(outside(0, 100, &[(10, 20), (50, 60)]), [(0, 10), (20, 50), (60, 100)]);
        assert_eq!(outside(15, 55, &[(10, 20), (50, 60)]), [(20, 50)]);
        assert_eq!(outside(12, 18, &[(10, 20)]), []);
        assert_eq!(outside(0, 10, &[(10, 20)]), [(0, 10)]);
        assert_eq!(outside(30, 40, &[(10, 20), (50, 60)]), [(30, 40)]);
    }

    #[test]
    fn nothing_is_fed_without_the_hooks() {
        // (The hooks are never placed in tests: announcements do nothing.)
        super::written(0x1000, 16, super::Event::WriteBack);
        super::layer_wrote(0x1000, 16);
        super::layer_will_write(0x1000, 16);
        super::layer_writes_due();
        assert!(!super::on());
        assert!(super::DUE.lock().unwrap().is_empty());
        assert!(super::COUNTS.iter().all(|c| c.load(std::sync::atomic::Ordering::Relaxed) == 0));
    }
}
