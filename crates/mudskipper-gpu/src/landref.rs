//! Textures right as file and DirectStorage reads land (`MUD_LAND_REFRESH=1`;
//! off by default; with `MUD_AB` naming it, on and off phase by phase).
//!
//! On the console the card reads a texture's memory as it draws: the moment
//! a read has landed there, what it draws is right. Here a texture picked by
//! index is uploaded from title memory when the texture pass gets to its
//! slot, which may be before the bytes land (its view is written as the read
//! is asked for), and was uploaded again only once the notice of the landing
//! had made it due, the frame after the pass took the notice, and shown once
//! that upload had run: of 256 such textures looked at closely (run of
//! 2026-12-11 00:42, `MUD_VOLUME_WRITERS`), 242 showed black for 3 to 10
//! frames. Black parts of near cars, and back.
//!
//! With the switch:
//! - a read the title has enqueued and that has not landed yet is known here
//!   ([`coming`]); a texture whose memory one of them writes is not uploaded
//!   until it lands: its slot shows what it showed ([`in_flight`]; one taken
//!   [`HOLD_MS`] ago or more is not waited for any longer);
//! - as a read lands ([`landed`]), the slots of the textures in its memory
//!   are due in the very pass that takes it, not the frame after, and the
//!   pass beside the lists is asked for at once.
//!
//! Measured (walks of 2026-12-11, `MUD_VOLUME_WRITERS`): from a read landed
//! in a texture's own memory to its upload of the bytes, 0 to 3 frames
//! (40 textures of 40); without, 2 to 3 frames for most and more than 10 for
//! a third. Frames a second the same. What stays is the time before the
//! title asks for the bytes, in which the console shows the memory as it is
//! too. (`MUD_UNWRITTEN_HOLD`, which held such textures until a first write,
//! held none of those that filled later: the title's processor touches
//! their pages first.)

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How long a read on its way holds the textures in its memory back, at the
/// most, in milliseconds (a read dropped or never finished lands nowhere).
const HOLD_MS: u64 = 2_000;

/// Whether textures are kept right as reads land (`MUD_LAND_REFRESH`).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_LAND_REFRESH") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LAND_REFRESH"))
}

/// Reads on their way, by where they write and a number of their own: their
/// end, and when they were taken (ms); with the longest span any of them had.
struct Coming {
    by_at: BTreeMap<(u64, u64), (u64, u64)>,
    next: u64,
    longest: u64,
}

static COMING: Mutex<Coming> = Mutex::new(Coming { by_at: BTreeMap::new(), next: 0, longest: 0 });

/// Ranges landed since the texture pass last took them ([`take_landed`]).
static LANDED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Since the start: reads told coming, landed, not waited for any longer
/// ([`HOLD_MS`]); uploads held back as a read was on its way; slots made due
/// at once as reads landed; passes asked for as they landed; uploads held
/// back as nothing had written the memory yet ([`unwritten`]), and textures
/// uploaded after all once [`HOLD_MS`] had gone by.
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Whether a texture picked by index whose memory reads as zeros, and which
/// no write is known to have reached, is not uploaded until one has
/// (`MUD_UNWRITTEN_HOLD=1`; off by default; with `MUD_AB` naming it, on and
/// off phase by phase): [`unwritten`]. On the console such memory holds zeros
/// or what was there before until its read lands, and the title draws with
/// the texture once it has; here the view was uploaded as it was written,
/// often before the title even asked for the read (the A/B of 2026-12-11
/// 01:05: holding while a read is on its way cut the uploads of zeros by a
/// tenth only).
pub(crate) fn unwritten_hold() -> bool {
    if let Some(on) = crate::ab::pick("MUD_UNWRITTEN_HOLD") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_UNWRITTEN_HOLD"))
}

/// The 4 KiB pages of title memory (below [`WRITTEN_SPAN`]) a write reached
/// since the start ([`wrote`]): a bit each.
const WRITTEN_PAGE: u32 = 12;
const WRITTEN_SPAN: u32 = 38;
static WRITTEN: [AtomicU64; 1 << (WRITTEN_SPAN - WRITTEN_PAGE - 6)] = [const { AtomicU64::new(0) }; 1 << (WRITTEN_SPAN - WRITTEN_PAGE - 6)];

/// A write reached title memory `[at, at + len)`: a file or DirectStorage
/// read landing ([`landed`]), a copy of ours at a submission, or the title's
/// own processor behind the guards (`crate::descriptor::host::page_written`).
/// Kept for [`unwritten`] (with `MUD_UNWRITTEN_HOLD`; at most 1 GiB of one).
pub(crate) fn wrote(at: u64, len: u64) {
    if len != 0 && unwritten_hold() {
        mark(at, len);
    }
}

/// [`wrote`]'s bits set.
fn mark(at: u64, len: u64) {
    let first = at >> WRITTEN_PAGE;
    let last = (at.saturating_add(len - 1) >> WRITTEN_PAGE).min(first + (1 << 18));
    let mut page = first;
    while page <= last {
        let word = page >> 6;
        let lo = page & 63;
        let hi = if last >> 6 == word { last & 63 } else { 63 };
        let mask = (u64::MAX >> (63 - hi)) & (u64::MAX << lo);
        let Some(w) = WRITTEN.get(word as usize) else { break };
        w.fetch_or(mask, Relaxed);
        page = (word + 1) << 6;
    }
}

/// Whether a write reached the 4 KiB page at `at` ([`wrote`]); memory past
/// [`WRITTEN_SPAN`] counts as written.
fn page_written(at: u64) -> bool {
    let page = at >> WRITTEN_PAGE;
    WRITTEN.get((page >> 6) as usize).is_none_or(|w| w.load(Relaxed) & (1 << (page & 63)) != 0)
}

/// The textures held by [`unwritten`], by where their memory starts: since
/// when (ms).
static UNWRITTEN: Mutex<Option<std::collections::HashMap<u64, u64>>> = Mutex::new(None);

/// Whether the upload of a texture picked by index from `[at, at + len)`
/// waits ([`unwritten_hold`]): its memory reads as zeros, or its largest
/// level does (`crate::draw::zero_largest`), and no write is known to have
/// reached its largest level (the page three quarters into it: a read
/// landed, a copy of ours, or the title's processor as the guards or the
/// write journal saw it). At most [`HOLD_MS`] from the first time it waited;
/// a write there makes its slot due at once ([`landed`]).
pub(crate) fn unwritten(at: u64, len: u64) -> bool {
    let forget = |at: u64| {
        if let Some(held) = UNWRITTEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            held.remove(&at);
        }
    };
    if len == 0 || page_written(at + len - len / 4) {
        forget(at);
        return false;
    }
    if !crate::draw::zero_sample(at, len) && !crate::draw::zero_largest(at, len) {
        forget(at);
        return false;
    }
    // The title's processor, as the write journal saw it: written.
    if crate::watch::writes(at as usize, at.saturating_add(len) as usize, true).is_some_and(|(_, pages)| !pages.is_empty()) {
        wrote(at, len);
        forget(at);
        return false;
    }
    let now = crate::host::now_ms();
    let mut held = UNWRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let held = held.get_or_insert_with(Default::default);
    if held.len() > 1 << 16 {
        held.clear();
    }
    // (Held once: a texture given up on is black after all, and each later
    // look at its bytes would hold it another [`HOLD_MS`]; the A/B of
    // 2026-12-11 01:50 gave up 2,500 times on some 25 textures.)
    let since = *held.entry(at).or_insert(now);
    if since == GAVE_UP {
        return false;
    }
    if now.saturating_sub(since) >= HOLD_MS {
        held.insert(at, GAVE_UP);
        let n = COUNTS[7].fetch_add(1, Relaxed);
        if n < 32 {
            tracing::info!(
                address = format_args!("{at:#x}"),
                bytes = len,
                all_zeros = crate::draw::zero_sample(at, len),
                "a texture picked by index whose memory nothing wrote is uploaded as it is after {HOLD_MS} ms (MUD_UNWRITTEN_HOLD)"
            );
        }
        return false;
    }
    COUNTS[6].fetch_add(1, Relaxed);
    true
}

/// [`UNWRITTEN`]'s mark of a texture given up on.
const GAVE_UP: u64 = u64::MAX;

/// The runtime took a read that will write title memory `[at, at + len)`
/// (a DirectStorage request into an address). Locks one mutex of its own and
/// calls nothing.
pub fn coming(at: usize, len: usize) {
    if len == 0 || !on() {
        return;
    }
    note_coming(at as u64, at.saturating_add(len) as u64, crate::host::now_ms());
    COUNTS[0].fetch_add(1, Relaxed);
}

/// [`coming`]: a read into `[start, end)` taken at `now` (ms).
fn note_coming(start: u64, end: u64, now: u64) {
    let mut c = COMING.lock().unwrap_or_else(|e| e.into_inner());
    let n = c.next;
    c.next += 1;
    c.longest = c.longest.max(end - start);
    c.by_at.insert((start, n), (end, now));
}

/// [`landed`]: the read on its way into memory from `start`, if any, is not
/// any longer (one of them: one lands for each taken).
fn arrived(start: u64) {
    let mut c = COMING.lock().unwrap_or_else(|e| e.into_inner());
    let first = c.by_at.range((start, 0)..=(start, u64::MAX)).next().map(|(&k, _)| k);
    if let Some(key) = first {
        c.by_at.remove(&key);
    }
}

/// A file or DirectStorage read landed in title memory `[at, at + len)`: the
/// read on its way there, if any, is not any longer, and the range is kept
/// for the texture pass ([`take_landed`]), which is asked for at once.
pub(crate) fn landed(at: usize, len: usize) {
    // (`MUD_UNWRITTEN_HOLD`: its pages written.)
    wrote(at as u64, len as u64);
    if len == 0 || !on() {
        return;
    }
    let start = at as u64;
    arrived(start);
    COUNTS[1].fetch_add(1, Relaxed);
    {
        let mut landed = LANDED.lock().unwrap_or_else(|e| e.into_inner());
        // (Bounded: the pass takes them every frame.)
        if landed.len() < 1 << 16 {
            landed.push((start, at.saturating_add(len) as u64));
        }
    }
    // The pass beside the lists, now (a pass asked for and not begun yet is
    // not asked for again; and not more often than every [`ASK_MS`]: reads
    // land by the thousand while an area streams in).
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = ASKED.load(Relaxed);
    if now.saturating_sub(was) >= ASK_MS
        && ASKED.compare_exchange(was, now, Relaxed, Relaxed).is_ok()
        && crate::draw::textures_aside()
        && let Some(heap) = crate::descriptor::view_heap_now()
        && crate::host::aside::texture_pass(heap)
    {
        COUNTS[5].fetch_add(1, Relaxed);
    }
}

/// The least time between two passes [`landed`] asks for, in milliseconds.
const ASK_MS: u64 = 2;

/// Whether a read on its way writes title memory `[at, at + len)`: one taken
/// less than [`HOLD_MS`] ago (older ones are let go here).
pub(crate) fn in_flight(at: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    let end = at.saturating_add(len);
    let now = crate::host::now_ms();
    let mut c = COMING.lock().unwrap_or_else(|e| e.into_inner());
    if c.by_at.is_empty() {
        return false;
    }
    let from = at.saturating_sub(c.longest);
    let mut old = Vec::new();
    let mut found = false;
    for (&key, &(e, since)) in c.by_at.range((from, 0)..(end, 0)) {
        if now.saturating_sub(since) >= HOLD_MS {
            old.push(key);
            continue;
        }
        if key.0 < end && e > at {
            found = true;
            break;
        }
    }
    for key in &old {
        c.by_at.remove(key);
    }
    COUNTS[2].fetch_add(old.len() as u64, Relaxed);
    found
}

/// An upload was held back as a read was on its way into its memory.
pub(crate) fn held() {
    COUNTS[3].fetch_add(1, Relaxed);
}

/// The texture pass made `n` slots due at once for ranges [`take_landed`]
/// gave it.
pub(crate) fn made_due(n: usize) {
    COUNTS[4].fetch_add(n as u64, Relaxed);
}

/// The ranges landed since the last call, for the texture pass to make the
/// slots of the textures there due at once ([`made_due`]). Says the counts
/// every ten seconds.
pub(crate) fn take_landed() -> Vec<(u64, u64)> {
    static LINE: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = LINE.load(Relaxed);
    if (on() || unwritten_hold()) && now.saturating_sub(was) >= 10_000 && LINE.compare_exchange(was, now, Relaxed, Relaxed).is_ok() {
        let [coming, landed, expired, held, due, asked, unwritten, gave_up] = COUNTS.each_ref().map(|n| n.load(Relaxed));
        let waiting = COMING.lock().unwrap_or_else(|e| e.into_inner()).by_at.len();
        let waiting_unwritten =
            UNWRITTEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |h| h.values().filter(|&&v| v != GAVE_UP).count());
        tracing::info!(
            "file and DirectStorage reads (MUD_LAND_REFRESH), since the start: {coming} told as they were enqueued, {landed} landed, \
             {expired} not waited for after {HOLD_MS} ms, {waiting} on their way now; uploads held back while a read was on its way \
             into their memory: {held}; slots made due at once as reads landed: {due}; passes asked for as they landed: {asked}; \
             uploads held back as nothing had written their memory yet (MUD_UNWRITTEN_HOLD): {unwritten}, {waiting_unwritten} textures \
             held now, {gave_up} uploaded all the same after {HOLD_MS} ms"
        );
    }
    std::mem::take(&mut *LANDED.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read on its way is found over any part of its memory until it lands;
    /// two taken into the same memory hold it until both have landed; one
    /// taken [`HOLD_MS`] ago is not waited for.
    #[test]
    fn a_read_on_its_way_is_found_until_it_lands() {
        let now = crate::host::now_ms();
        let at = 0x7_0000_0000;
        note_coming(at, at + 0x1_0000, now);
        assert!(in_flight(at + 0x8000, 0x100), "inside");
        assert!(in_flight(at - 0x100, 0x200), "over its start");
        assert!(!in_flight(at + 0x1_0000, 0x100), "past its end");
        arrived(at);
        assert!(!in_flight(at + 0x8000, 0x100), "landed");
        note_coming(at, at + 0x1000, now);
        note_coming(at, at + 0x1000, now);
        arrived(at);
        assert!(in_flight(at, 0x100), "one of two landed");
        arrived(at);
        assert!(!in_flight(at, 0x100), "both landed");
        // (The clock counts from the start of the process.)
        if now >= HOLD_MS {
            note_coming(at + 0x2_0000, at + 0x2_1000, now - HOLD_MS);
            assert!(!in_flight(at + 0x2_0000, 0x100), "taken too long ago");
        }
    }

    /// The pages a write reached are told written, the pages beside them not,
    /// across the words of the bit map; memory past the map counts as written.
    #[test]
    fn written_pages_are_told_by_the_page() {
        let base = 0x31_2345_0000_u64;
        assert!(!page_written(base));
        // 70 pages from the middle of one word into the next.
        mark(base + 0x1800, 70 << 12);
        assert!(!page_written(base), "the page before");
        assert!(page_written(base + 0x1000));
        assert!(page_written(base + 0x1000 + (69 << 12)));
        assert!(page_written(base + 0x1800 + (70 << 12) - 1), "the last byte's page");
        assert!(!page_written(base + 0x1000 + (71 << 12)), "the page after");
        assert!(page_written(1 << WRITTEN_SPAN), "past the map");
    }
}
