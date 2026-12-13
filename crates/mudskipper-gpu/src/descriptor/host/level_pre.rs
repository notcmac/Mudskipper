//! `MUD_LEVEL_MOVE_KEEP=2` (off unless set): as `1` (`level_move`: a move
//! the title told of keeps the old level shown until the new one is on the
//! card), and the new memory's host copy of each move the title has listed
//! is made and uploaded as soon as its batch is done, so that the title's
//! write of the slot at retire finds it on the card and shows the new level
//! at once, as the console does.
//!
//! The title's issued job lists (image +0x9c3d818, a chain of lists of its
//! pool at +0x92a7f50: 64 of 0x98 bytes) are retired at its end of frame
//! (+0x121f20) once the count of batches it found done (+0x9c3e0a0, from
//! `FUN_1400065c0`) reaches a list's batch (+0x58). A list's entries lie in a
//! ring (+0x60: the ring, its entries at +0 and their count at +0x10) from
//! +0x68 to +0x6c, 16 bytes each: the job, tagged with the levels it holds
//! now (bits 0-2) and wants (bits 61-63), then the new memory. An entry
//! that wants some goes to the level mover (`FUN_1443c4bf0`, or the
//! pager's replacement of it, `MUD_PAGER`), which, where the levels held or
//! wanted reload whole by its class (`level_move::moves`), points the
//! texture at the new memory and writes its slot again.
//!
//! When a DirectStorage status entry is written ([`wake`]; and while one is
//! held for the card, `swap_hold`), a thread of ours walks the lists ([`scan`],
//! holding no lock but its own): for the move entries of the batches done
//! and not retired yet (as many after the title's count of those it found
//! done as status entries were written since that count last changed, and
//! one more for an entry held), the texture (the stream table at +0x9c3e108,
//! by the job's stream index at +6) and its slot (texture +0x28, its view;
//! view +0x18) give the view the title will write: the slot's view now, at
//! the new memory, from the level as many levels before as the entry adds
//! (`FUN_1443c4bf0`: its most detailed level is the texture's levels less
//! those resident). That texture's host copy is made and its first upload
//! sent on the copy queue of `crate::texture::ahead` at once. Whether it is
//! on the card when the title writes the slot is the slot's own look
//! (`crate::resource::there_now`, which also finds a copy read before the
//! batch's bytes were all there not to hold them): if it is not,
//! `level_move` keeps the old level as with `1`.
//!
//! With `MUD_LEVEL_SWAP_HOLD` on too, the status entry being written waits
//! for those uploads ([`settled`]), at most its cap.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on: `MUD_LEVEL_MOVE_KEEP=2` (with `MUD_AB` naming
/// `MUD_LEVEL_MOVE_KEEP`, in its phases that keep).
pub(crate) fn on() -> bool {
    static TWO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    (*TWO.get_or_init(|| std::env::var("MUD_LEVEL_MOVE_KEEP").is_ok_and(|v| v.trim() == "2"))
        && crate::ab::pick("MUD_LEVEL_MOVE_KEEP").unwrap_or(true))
        || super::swap_hold::reads()
}

/// The last placed shader view written into each slot (`MUD_LEVEL_SWAP_HOLD=reads`,
/// 2026-12-12): a listed move whose slot shows no placed view now (the
/// title's null view: nothing resident, a texture loaded from nothing; or
/// a slot freed and taken again, whose new texture's view the title wrote at
/// its creation, its memory 0) goes by it. By slot handle, in shards.
const SHARDS: usize = 16;
type Remembered = std::collections::HashMap<u64, ([u32; 14], [u32; 16])>;
static LAST_PLACED: [Mutex<Option<Remembered>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];

fn shard(handle: u64) -> usize {
    ((handle >> 5).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 60) as usize % SHARDS
}

/// A placed shader view `(resource, desc)` was written into slot `handle`
/// (`crate::descriptor`'s `create_placed_srv`): remembered for [`scan`].
pub(crate) fn note_placed(handle: u64, resource: &[u32; 14], desc: &[u32; 16]) {
    if !on() {
        return;
    }
    let mut g = LAST_PLACED[shard(handle)].lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Default::default).insert(handle, (*resource, *desc));
}

fn remembered(handle: u64) -> Option<([u32; 14], [u32; 16])> {
    LAST_PLACED[shard(handle)].lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&handle).copied()
}

/// The 2D view dimension, and 2D arrays (`D3D12_SRV_DIMENSION_*`).
const TEXTURE2D: u32 = 4;
const TEXTURE2D_ARRAY: u32 = 5;

/// The most detailed level of the view the title writes after a move to
/// `after` resident levels, by a view of the same texture it wrote before
/// (`desc`: most detailed level at word 4, its levels at 5): the texture's
/// levels less those resident (`FUN_1443c4bf0`). `None` where the view names
/// all levels (-1: the count not in it). Arrays are read whole (0), as the
/// texture pass reads them (`crate::resource::read_from`). Pure.
fn first_by_levels(desc: &[u32], after: u32) -> Option<u32> {
    match desc.get(1).copied() {
        Some(TEXTURE2D_ARRAY) => Some(0),
        Some(TEXTURE2D) => {
            let (first, levels) = (*desc.get(4)?, *desc.get(5)?);
            (levels != u32::MAX).then(|| (first + levels).saturating_sub(after))
        }
        _ => None,
    }
}

// The title's globals (image offsets, the executable 1.0.2.1).
/// The issued job lists' chain.
const LISTS_ISSUED: u64 = 0x9c3_d818;
/// The job lists' pool (a pointer to 64 lists of 0x98 bytes).
const LIST_POOL: u64 = 0x92a_7f50;
const LISTS: u64 = 64;
const LIST_BYTES: u64 = 0x98;
/// The count of batches the title found done.
const RETIRED: u64 = 0x9c3_e0a0;
/// The stream table: 16 bytes a streamed texture, the texture at +0.
const STREAM_TABLE: u64 = 0x9c3_e108;
/// The most entries looked at in one list.
const MOST_ENTRIES: u64 = 4096;

/// A move entry of an issued list: its job, the new memory, the levels
/// before and after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Listed {
    job: u64,
    new: u64,
    before: u32,
    after: u32,
}

/// The move entries of the issued lists whose batch is done and not retired
/// (the `done` batches after the count the title found done), read through
/// `read` (`n` bytes at an address); empty where a word is not there or a
/// list is not one of the pool's. Pure but for `read`.
fn listed_moves(base: u64, done: u64, read: impl Fn(u64, usize) -> Option<u64>) -> Vec<Listed> {
    let mut out = Vec::new();
    let (Some(pool), Some(retired), Some(mut at)) =
        (read(base + LIST_POOL, 8), read(base + RETIRED, 8), read(base + LISTS_ISSUED, 8))
    else {
        return out;
    };
    // (batch, ring, start, end) of each list.
    let mut lists = Vec::new();
    for _ in 0..LISTS {
        if at == 0 {
            break;
        }
        if at.checked_sub(pool).is_none_or(|o| o >= LISTS * LIST_BYTES || !o.is_multiple_of(LIST_BYTES)) {
            return out;
        }
        let (Some(batch), Some(ring), Some(start), Some(end), Some(next)) =
            (read(at + 0x58, 8), read(at + 0x60, 8), read(at + 0x68, 4), read(at + 0x6c, 4), read(at, 8))
        else {
            return out;
        };
        lists.push((batch, ring, start, end));
        at = next;
    }
    for &(_, ring, start, end) in lists.iter().filter(|l| l.0 > retired && l.0 <= retired.saturating_add(done)) {
        let (Some(entries), Some(count)) = (read(ring, 8), read(ring + 0x10, 4)) else {
            continue;
        };
        if entries == 0 || count == 0 || start >= count || end >= count {
            continue;
        }
        let mut i = start;
        for _ in 0..MOST_ENTRIES {
            if i == end {
                break;
            }
            let at = entries + i * 16;
            if let (Some(tagged), Some(new)) = (read(at, 8), read(at + 8, 8)) {
                // (The levels held now, bits 0-2, and wanted, bits 61-63; a
                // move as the mover makes it: `level_move::moves`.)
                let (before, after) = ((tagged & 7) as u32, (tagged >> 61) as u32);
                let job = tagged & 0x1fff_ffff_ffff_fff8;
                let whole = super::level_move::whole_levels(base, job, &read);
                if new != 0 && after != 0 && whole.is_some_and(|whole| super::level_move::moves(before, after, whole)) {
                    out.push(Listed { job, new, before, after });
                }
            }
            i = (i + 1) % count;
        }
    }
    out
}

/// The most detailed level of the view the title writes after a move from
/// `before` resident levels to `after`, of a view from `first` now. Pure.
fn first_after(first: u32, before: u32, after: u32) -> u32 {
    (first + before).saturating_sub(after)
}

/// `n` little-endian bytes of title memory at `at`, if there.
fn read_le(at: u64, n: usize) -> Option<u64> {
    let mut bytes = [0u8; 8];
    (at != 0 && n <= 8 && crate::host::read_there(at as *const u8, &mut bytes[..n]) == n)
        .then(|| u64::from_le_bytes(bytes))
}

/// An upload sent ahead: the view's memory, resource words and first level,
/// and when (ms).
struct Sent {
    at: u64,
    resource: [u32; 14],
    first: u32,
    when: u64,
    /// The texture (`crate::object::This` as a number), for why it was
    /// given up ([`GIVEN_UP_WHY`]).
    texture: usize,
    /// The number of the scan that sent it ([`settled`]).
    scan: u64,
}

/// The moves looked at lately ((job, new memory) to when, ms), and the
/// uploads sent whose copy is not known on the card yet.
#[derive(Default)]
struct State {
    seen: std::collections::HashMap<(u64, u64), u64>,
    sent: Vec<Sent>,
    /// The scans ended lately, in order: number, when it began (ms).
    scans: std::collections::VecDeque<(u64, u64)>,
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(Mutex::default);

/// The uploads sent not known on the card yet (for the line).
static UNSETTLED: AtomicU64 = AtomicU64::new(0);

/// Held by a scan from its start to its end, so that scans end in the order
/// they begin (the hold's thread and this module's run them): the uploads
/// of a scan are among the sent ones once a later scan has ended.
static SCANNING: Mutex<()> = Mutex::new(());
/// The last scan's number.
static SCAN_NUMBER: AtomicU64 = AtomicU64::new(0);
/// How long ended scans are remembered (ms): longer than a status entry is
/// held at most (`swap_hold`'s cap, 2,000 ms at most).
const SCANS_KEPT_MS: u64 = 5_000;

/// Since the start: scans, moves listed, uploads sent, moves without a view
/// to go by (no slot, another dimension), uploads the copy queue turned
/// down, uploads found on the card, given up; then (`reads`) moves gone by
/// the slot's last placed view, moves with none remembered (or one naming
/// all levels), moves of another view dimension.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// How long an upload sent is waited for (ms).
const SENT_MS: u64 = 2_000;

/// Since the start, the uploads given up after [`SENT_MS`] by what
/// `crate::resource::there_now` said of them then (no copy, filling,
/// changed since its read), and of all of them those whose copy-queue job
/// had run (`crate::texture::ahead::there`). Runs 5 and 6 (2026-12-12): 95%
/// "changed since its read", and compared by their digests none held what
/// title memory held then: the uploads read the new memory before their
/// batch's bytes were all there (`done_since` takes batches to end in the
/// order they began, which the title's 33 DirectStorage queues do not keep).
/// A hold that waits for them needs each batch's own landing from the
/// runtime. 2026-12-12, run 3: 13,902 sent,
/// none ever found on the card, so every held status entry waited out its
/// cap (`swap_hold`'s `ready` asks [`settled`]).
static GIVEN_UP_WHY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];


/// The scan's thread is asked for ([`scan`] on it soon).
static ASKED: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());

/// The title's count of batches found done when last looked at, and the
/// status entries written since it last changed: the batches done that it
/// has not found yet (taken to end in the order they began, as its ring
/// mostly does; one too many costs an upload the slot's own look then
/// finds stale).
static DONE: Mutex<(u64, u64)> = Mutex::new((0, 0));

/// The batches done and not found so far ([`DONE`]).
fn done_since() -> u64 {
    DONE.lock().unwrap_or_else(|e| e.into_inner()).1
}

/// A DirectStorage status entry was written: a batch is done; the thread of
/// [`scan`] is woken (made at the first).
pub(crate) fn wake() {
    if !on() {
        return;
    }
    if let Some(retired) = crate::titlecalls::image_base().and_then(|base| read_le(base as u64 + RETIRED, 8)) {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.0 != retired {
            *done = (retired, 0);
        }
        done.1 += 1;
    }
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("mudskipper-level-pre".into()).spawn(|| {
            loop {
                {
                    let mut asked = ASKED.0.lock().unwrap_or_else(|e| e.into_inner());
                    while !*asked {
                        asked = ASKED.1.wait(asked).unwrap_or_else(|e| e.into_inner());
                    }
                    *asked = false;
                }
                scan(0);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(%e, "no thread sends the uploads of listed moves ahead (MUD_LEVEL_MOVE_KEEP=2)");
        }
    });
    *ASKED.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    ASKED.1.notify_one();
}

/// Walks the issued lists and sends the first upload of the new memory's
/// copy of each move of the batches done and not retired (with `extra` more:
/// 1 for a status entry held, done but not written yet), not looked at
/// before; looks at the uploads sent. On a thread that holds no lock of the
/// runtime's or of the heaps'.
pub(crate) fn scan(extra: u64) {
    if !on() {
        return;
    }
    let Some(base) = crate::titlecalls::image_base().map(|b| b as u64) else {
        return;
    };
    let _scanning = SCANNING.lock().unwrap_or_else(|e| e.into_inner());
    let number = SCAN_NUMBER.fetch_add(1, Relaxed) + 1;
    COUNTS[0].fetch_add(1, Relaxed);
    let now = crate::host::now_ms();
    let moves = listed_moves(base, done_since() + extra, read_le);
    let fresh: Vec<Listed> = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.seen.len() >= 1 << 16 {
            state.seen.retain(|_, &mut when| now.saturating_sub(when) < 10_000);
        }
        moves.into_iter().filter(|m| state.seen.insert((m.job, m.new), now).is_none()).collect()
    };
    let mut sent = Vec::new();
    for m in fresh {
        COUNTS[1].fetch_add(1, Relaxed);
        // The texture, its slot, and the view the slot shows now (of the
        // old memory): the one the title writes is that view at the new
        // memory, from its new level.
        let slot = read_le(m.job + 6, 2)
            .and_then(|index| read_le(base + STREAM_TABLE, 8).filter(|&t| t != 0).map(|table| table + index * 16))
            .and_then(|entry| read_le(entry, 8))
            .filter(|&t| t != 0)
            .and_then(|texture| read_le(texture + 0x28, 8))
            .filter(|&v| v != 0)
            .and_then(|view| read_le(view + 0x18, 8))
            .filter(|&h| h != 0);
        // (2D arrays too: the car textures of drive D, 2026-12-12; read
        // whole from level 0, as the texture pass reads arrays.)
        let shown = slot.and_then(crate::descriptor::view);
        let (resource, first) = match shown {
            Some(View::Placed(false, resource, desc)) if resource[0] != 1 && matches!(desc[1], TEXTURE2D | TEXTURE2D_ARRAY) => {
                let first =
                    if desc[1] == TEXTURE2D { first_after(crate::resource::first_mip(&desc), m.before, m.after) } else { 0 };
                (resource, first)
            }
            Some(View::Placed(false, resource, desc)) if resource[0] != 1 => {
                // (Another dimension.)
                let _ = desc;
                COUNTS[9].fetch_add(1, Relaxed);
                continue;
            }
            // `MUD_LEVEL_SWAP_HOLD=reads`: no placed view there now (the
            // title's null view): the last placed one written into the slot.
            _ if super::swap_hold::reads() => {
                let found = slot
                    .and_then(remembered)
                    .filter(|(r, _)| r[0] != 1)
                    .and_then(|(r, d)| first_by_levels(&d, m.after).map(|f| (r, f)));
                match found {
                    Some(found) => {
                        COUNTS[7].fetch_add(1, Relaxed);
                        found
                    }
                    None => {
                        COUNTS[8].fetch_add(1, Relaxed);
                        continue;
                    }
                }
            }
            _ => {
                COUNTS[3].fetch_add(1, Relaxed);
                continue;
            }
        };
        let Some(texture) = crate::resource::texture_at(m.new, &resource) else {
            COUNTS[3].fetch_add(1, Relaxed);
            continue;
        };
        crate::resource::want_level(texture, first);
        match crate::texture::ahead::take_now(texture, first) {
            Some(crate::texture::ahead::Taken::New(job)) => {
                crate::texture::ahead::send(&job);
                COUNTS[2].fetch_add(1, Relaxed);
                sent.push(Sent { at: m.new, resource, first, when: now, texture: texture as usize, scan: number });
            }
            Some(crate::texture::ahead::Taken::Known(_)) => {
                sent.push(Sent { at: m.new, resource, first, when: now, texture: texture as usize, scan: number });
            }
            None => {
                COUNTS[4].fetch_add(1, Relaxed);
            }
        }
    }
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.sent.extend(sent);
    }
    look();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    while state.scans.front().is_some_and(|&(_, began)| now.saturating_sub(began) > SCANS_KEPT_MS) {
        state.scans.pop_front();
    }
    state.scans.push_back((number, now));
}

/// The uploads sent that are on the card now, or waited for too long, are
/// let go.
fn look() {
    let now = crate::host::now_ms();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.sent.retain(|s| {
        if crate::resource::there_now(s.at, &s.resource, s.first) == crate::resource::There::Yes {
            COUNTS[5].fetch_add(1, Relaxed);
            return false;
        }
        if now.saturating_sub(s.when) >= SENT_MS {
            COUNTS[6].fetch_add(1, Relaxed);
            let why = crate::resource::there_now(s.at, &s.resource, s.first);
            GIVEN_UP_WHY[(why as usize).clamp(1, 3) - 1].fetch_add(1, Relaxed);
            if crate::texture::ahead::there(s.texture as crate::object::This) {
                GIVEN_UP_WHY[3].fetch_add(1, Relaxed);
            }
            return false;
        }
        true
    });
    UNSETTLED.store(state.sent.len() as u64, Relaxed);
}

/// Whether a status entry held since `since` (ms) may be written as far as
/// these uploads go: the moves of its batch were listed before it was held,
/// so the first scan that began since then sent their uploads (or an earlier
/// one did); that scan has ended, and none of the uploads it or an earlier
/// scan sent waits. Uploads sent by later scans are later batches': before
/// 2026-12-12 every upload anywhere counted, so with batches streaming
/// (10-50 a second, run 3) some always waited and every held entry was held
/// for the cap.
pub(crate) fn settled(since: u64) -> bool {
    if !on() {
        return true;
    }
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    settled_of(since, &state.scans, state.sent.iter().map(|s| s.scan))
}

/// [`settled`] of the scans ended (number, began, in order) and the scan
/// numbers of the uploads waiting. Pure.
fn settled_of(since: u64, scans: &std::collections::VecDeque<(u64, u64)>, mut waiting: impl Iterator<Item = u64>) -> bool {
    let Some(&(first, _)) = scans.iter().find(|&&(_, began)| began >= since) else {
        return false;
    };
    waiting.all(|scan| scan > first)
}

/// Once a frame: the uploads sent looked at; every 5 s, the line.
pub(crate) fn tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    look();
    let now = crate::host::now_ms();
    if now.saturating_sub(LAST.load(Relaxed)) < 5_000 {
        return;
    }
    LAST.store(now, Relaxed);
    let c: [u64; 10] = std::array::from_fn(|k| COUNTS[k].load(Relaxed));
    tracing::info!(
        "listed texture level moves sent ahead (MUD_LEVEL_MOVE_KEEP=2 or MUD_LEVEL_SWAP_HOLD=reads), since the start: {} scans of the issued \
         lists, {} moves listed, {} uploads sent ahead, {} without a view to go by, {} turned down by the copy queue; {} found on the card, \
         {} given up after {} ms; {} waited for now; by the slot's last placed view (none shown now: loaded from nothing, or a slot freed \
         and taken again) {}, none remembered {}, another dimension {}; of those given up, by what the copy showed then: no copy {}, \
         its upload not run or not known {}, title memory changed since its read {}; their copy-queue job had run {}",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        c[6],
        SENT_MS,
        UNSETTLED.load(Relaxed),
        c[7],
        c[8],
        c[9],
        GIVEN_UP_WHY[0].load(Relaxed),
        GIVEN_UP_WHY[1].load(Relaxed),
        GIVEN_UP_WHY[2].load(Relaxed),
        GIVEN_UP_WHY[3].load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_waits_only_for_the_scans_up_to_the_first_since_it_was_held() {
        let scans: std::collections::VecDeque<(u64, u64)> = [(1, 100), (2, 102), (3, 104)].into();
        // Held at 101: scan 2 (began at 102) is its first; uploads of scans
        // 1 and 2 count, later ones do not.
        assert!(settled_of(101, &scans, [3, 4].into_iter()));
        assert!(!settled_of(101, &scans, [2, 4].into_iter()));
        assert!(!settled_of(101, &scans, [1].into_iter()));
        assert!(settled_of(101, &scans, std::iter::empty()));
        // No scan has begun since it was held: not yet.
        assert!(!settled_of(105, &scans, std::iter::empty()));
        // A scan that began at the same moment counts.
        assert!(settled_of(104, &scans, [4].into_iter()));
    }

    #[test]
    fn the_moves_of_the_oldest_batch_not_retired_are_read() {
        let base = 0x1000_0000u64;
        let pool = 0x50_0000u64;
        let mut words: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
        words.insert(base + LIST_POOL, pool);
        words.insert(base + RETIRED, 7);
        // Two lists: the second (batch 8) then the first (batch 9).
        let (a, b) = (pool + LIST_BYTES, pool);
        words.insert(base + LISTS_ISSUED, a);
        for (list, batch, next, ring) in [(a, 8, b, 0x60_0000u64), (b, 9, 0, 0x61_0000)] {
            words.insert(list, next);
            words.insert(list + 0x58, batch);
            words.insert(list + 0x60, ring);
            words.insert(list + 0x68, 3);
            words.insert(list + 0x6c, 1);
            words.insert(ring, ring + 0x100);
            words.insert(ring + 0x10, 4);
            // Entries 3 and 0 (the ring wraps): a raise from 1 level to 2,
            // a new texture (none held yet).
            words.insert(ring + 0x100 + 3 * 16, 0x9000 | 1 | 2 << 61);
            words.insert(ring + 0x100 + 3 * 16 + 8, 0xd_1000_0000 + batch);
            words.insert(ring + 0x100, 0xa000 | 3 << 61);
            words.insert(ring + 0x100 + 8, 0xd_2000_0000);
        }
        // The jobs' class 5, which reloads 2 levels whole.
        words.insert(0x9000, 5);
        words.insert(0xa000, 5);
        words.insert(base + super::super::level_move::CLASSES + 56 * 5 + 4, 2 << 24);
        let read = |at: u64, _: usize| words.get(&at).copied();
        // One batch done since the count: batch 8's list alone.
        assert_eq!(listed_moves(base, 1, read), vec![Listed { job: 0x9000, new: 0xd_1000_0008, before: 1, after: 2 }]);
        // Two: both lists'.
        assert_eq!(listed_moves(base, 2, read).len(), 2);
        // None: nothing.
        assert!(listed_moves(base, 0, read).is_empty());
        // A list outside the pool: nothing.
        words.insert(base + LISTS_ISSUED, pool + 1);
        assert!(listed_moves(base, 2, |at, _| words.get(&at).copied()).is_empty());
    }

    #[test]
    fn a_view_written_before_gives_the_first_level_after_a_load() {
        // A 2D view from level 3 of 8 levels (5 resident): loaded to 7
        // resident, from level 1.
        let mut d = [0u32; 16];
        d[1] = TEXTURE2D;
        d[4] = 3;
        d[5] = 5;
        assert_eq!(first_by_levels(&d, 7), Some(1));
        assert_eq!(first_by_levels(&d, 9), Some(0), "never below the first level");
        // All levels named: the count is not in it.
        d[5] = u32::MAX;
        assert_eq!(first_by_levels(&d, 7), None);
        // Arrays are read whole.
        d[1] = TEXTURE2D_ARRAY;
        assert_eq!(first_by_levels(&d, 7), Some(0));
        // Other dimensions: none.
        d[1] = 9;
        assert_eq!(first_by_levels(&d, 7), None);
    }

    #[test]
    fn a_raise_views_from_as_many_levels_before() {
        // Two levels more: the view starts two levels before.
        assert_eq!(first_after(5, 1, 3), 3);
        // Fewer: after.
        assert_eq!(first_after(2, 3, 1), 4);
        assert_eq!(first_after(0, 1, 4), 0);
    }
}
