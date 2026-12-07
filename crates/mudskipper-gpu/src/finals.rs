//! Final ranges of title memory (`MUD_FINALS`): bytes the title said,
//! through one of its own calls, it will not write until a later call of its
//! own says otherwise. Host copies take them once per generation and then
//! neither ask the write watch or the guards about them nor copy them again.
//! Ported from larp (cnf-amd 2026.12.05-amd-4.2, `larp-gpu/src/finals.rs`,
//! GPL-3.0-or-later), for Mudskipper's copies (`crate::shadow`).
//!
//! Two classes, each with its switch:
//! - the write-combined heap's buffers (`crate::wcheap`, `MUD_FINALS`):
//!   from the end of a write lock of the title's (or a creation with
//!   initial data) to the next lock, the buffer's release, or a fresh
//!   allocation over it;
//! - streamed resources' physical chunks (`crate::streamed`,
//!   `MUD_STREAMED_FINAL`): from their placement to their release, the
//!   title's own pager kept.
//!
//! The title's events come from detours of its own functions
//! (`apps/mudskipper` `hooks.rs`), which keep the functions as they were.
//!
//! A final range has a generation no other range has had. A new event over
//! a final range replaces it; the class's own ends end it. A host copy
//! (`crate::shadow::Shadow`) takes the bytes of a final range from title
//! memory once per generation, and from then on neither asks the write
//! watch or the guards about them nor copies them again ([`refresh`]).
//! Outside final ranges, and for a range that stopped being final,
//! everything is as before (`crate::watch`).
//!
//! **The layer's own writes.** The title's statements are about its CPU.
//! The layer writes title memory too: a storage read, a title copy carried
//! out in title memory, what shaders wrote put back after a submission. A
//! final range such a write touches stops being final before the write
//! ([`written`], from `crate::watch`), and the write watch and the guards
//! cover it as before.
//!
//! Off (`MUD_FINALS` and `MUD_STREAMED_FINAL` unset) nothing is ever made final: every answer here
//! is "none", without a lock.
//!
//! Diagnostics builds with `MUD_FINALS_CHECK=1` (and either switch) check the title's
//! statement: a checksum of each final range's title bytes is taken at its
//! first copy and again, once a frame, whenever a copy of it is passed over,
//! and when a lock of the title's opens over it; a difference is said once
//! per range.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// `MUD_FINALS=1`: the write-combined heap's buffers are final between the
/// title's write windows, and buffers it gives the GPU alone are its
/// (`crate::wcheap`). Off by default.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_FINALS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "final ranges (MUD_FINALS=1): the write-combined heap's buffers are copied once per write window \
                 of the title's, and buffers only its GPU writes stay on the card"
            );
        }
        on
    })
}

/// The classes of final ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Class {
    /// A buffer of the write-combined heap (`crate::wcheap`).
    WcHeap = 0,
    /// A streamed resource's physical chunk (`crate::streamed`).
    Streamed = 1,
}

/// A final range: title addresses `[start, end)`.
pub(crate) struct Final {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// No other range has had it.
    pub(crate) generation: u64,
    pub(crate) class: Class,
    /// Where the class's title calls name it: a write-combined buffer's
    /// memory (its allocation, which a release names); a streamed chunk's
    /// address in window A.
    pub(crate) origin: usize,
    /// Which title event made it final (the check says it).
    #[cfg(feature = "diagnostics")]
    how: &'static str,
    #[cfg(feature = "diagnostics")]
    check: check::State,
}

/// Final ranges by start; they never overlap.
static FINALS: RwLock<BTreeMap<usize, Arc<Final>>> = RwLock::new(BTreeMap::new());
/// The lowest start and highest end any final range had (never narrowed):
/// most ranges asked about lie outside, and are answered without a lock.
static SPAN: [AtomicUsize; 2] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)];
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn finals() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.read().unwrap_or_else(|e| e.into_inner())
}

fn finals_mut() -> std::sync::RwLockWriteGuard<'static, BTreeMap<usize, Arc<Final>>> {
    FINALS.write().unwrap_or_else(|e| e.into_inner())
}

/// Whether `[from, to)` may share a byte with a final range. No lock.
#[inline]
pub(crate) fn touches(from: usize, to: usize) -> bool {
    from < to && from < SPAN[1].load(Relaxed) && to > SPAN[0].load(Relaxed)
}

/// The final ranges sharing a byte with `[from, to)`, in address order.
fn overlapping(map: &BTreeMap<usize, Arc<Final>>, from: usize, to: usize) -> Vec<Arc<Final>> {
    // Ranges do not overlap, so their ends rise with their starts.
    let mut v: Vec<Arc<Final>> =
        map.range(..to).rev().take_while(|(_, f)| f.end > from).map(|(_, f)| f.clone()).collect();
    v.reverse();
    v
}

/// Why final ranges stopped being final.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub(crate) enum Ended {
    /// An event of the title's over them.
    Replaced,
    /// A write of ours that puts what shaders wrote back into title memory.
    CopiedBack,
    /// Any other write of ours: a storage read, a title copy carried out in
    /// title memory, a change of what the memory shows.
    Written,
    /// A write lock of the title's opened over them (`tex_lock`).
    LockOpened,
    /// The buffer's memory went back to the heap (`gbuf_release_parts`).
    BufferReleased,
    /// A buffer's fresh allocation over them (`gbuf_create_resource`
    /// without initial data, or a buffer the GPU is given).
    Allocated,
    /// A streamed chunk went back to the pager
    /// (`xmem_stream_free_single_chunk_q`).
    Released,
    /// A streamed chunk of a map released other than through that function
    /// (`xmem_resource_map_release_q`: tiny chunks, maps going back whole).
    ReleasedInMap,
}

const ENDS: usize = 8;

/// The counts of the recorder's FINALS line ([`line`]): ranges made and
/// their bytes, ended by [`Ended`], bytes copied once, bytes passed over;
/// then of the ranges made, the streamed chunks and their bytes.
static COUNTS: [AtomicU64; 6 + ENDS] = [const { AtomicU64::new(0) }; 6 + ENDS];
const MADE: usize = 0;
const MADE_BYTES: usize = 1;
const COPIED: usize = 2;
const PASSED: usize = 3;
const ENDED: usize = 4;
const STREAMED: usize = 4 + ENDS;
const STREAMED_BYTES: usize = 5 + ENDS;

fn count(what: usize, n: u64) {
    COUNTS[what].fetch_add(n, Relaxed);
}

/// Takes the final ranges sharing a byte with `[from, to)` out of the
/// registry and counts them under `why`.
fn end_in(map: &mut BTreeMap<usize, Arc<Final>>, from: usize, to: usize, why: Ended) {
    for f in overlapping(map, from, to) {
        map.remove(&f.start);
        count(ENDED + why as usize, 1);
    }
}

/// Ends the final ranges sharing a byte with `[from, to)`, counted under
/// `why`; the write lock only if there are any.
pub(crate) fn end(from: usize, to: usize, why: Ended) {
    if !touches(from, to) {
        return;
    }
    let over = overlapping(&finals(), from, to);
    if over.is_empty() {
        return;
    }
    // A lock of the title's is open and its pointer not yet back with the
    // title: the last moment the range's bytes are as its event left them.
    #[cfg(feature = "diagnostics")]
    if matches!(why, Ended::LockOpened) {
        for f in &over {
            check::again(f, "the next lock");
        }
    }
    drop(over);
    end_in(&mut finals_mut(), from, to, why);
}

/// Ends the final ranges of `class` whose origin is `origin`, from `origin`
/// on in address order (a buffer's: they lie in its allocation, which
/// starts at its origin and holds no other buffer's).
pub(crate) fn end_origin(class: Class, origin: usize, why: Ended) {
    if !touches(origin, usize::MAX) {
        return;
    }
    let mine = |map: &BTreeMap<usize, Arc<Final>>| -> Vec<usize> {
        map.range(origin..)
            .take_while(|(_, f)| f.class == class && f.origin == origin)
            .map(|(&start, _)| start)
            .collect()
    };
    if mine(&finals()).is_empty() {
        return;
    }
    let mut map = finals_mut();
    for start in mine(&map) {
        if map.remove(&start).is_some() {
            count(ENDED + why as usize, 1);
        }
    }
}

/// `[start, end)` is final from now on, of `class`, with a new generation,
/// in place of any final range it overlaps. `how` names the title event
/// (the check says it). Returns the range's generation.
pub(crate) fn make(class: Class, start: usize, end: usize, origin: usize, how: &'static str) -> u64 {
    let generation = GENERATION.fetch_add(1, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = how;
    let mut map = finals_mut();
    end_in(&mut map, start, end, Ended::Replaced);
    count(MADE, 1);
    count(MADE_BYTES, (end - start) as u64);
    if class == Class::Streamed {
        count(STREAMED, 1);
        count(STREAMED_BYTES, (end - start) as u64);
    }
    map.insert(
        start,
        Arc::new(Final {
            start,
            end,
            generation,
            class,
            origin,
            #[cfg(feature = "diagnostics")]
            how,
            #[cfg(feature = "diagnostics")]
            check: Default::default(),
        }),
    );
    SPAN[0].fetch_min(start, Relaxed);
    SPAN[1].fetch_max(end, Relaxed);
    generation
}

/// A write of ours into title memory `[at, at + len)` is about to be made
/// (`crate::watch`: our writes, the kernel's writes for the title, a change
/// of what the memory shows); `copy_back`: it puts what shaders wrote back.
/// What is final there stops being so: the write watch and the guards see
/// the write, as everywhere else.
pub(crate) fn written(at: usize, len: usize, copy_back: bool) {
    if len == 0 {
        return;
    }
    let why = if copy_back { Ended::CopiedBack } else { Ended::Written };
    end(at, at.saturating_add(len), why);
    // A write through the streaming pager's CPU window meets a chunk's range
    // at its GPU window's address (`crate::streamed`).
    if let Some(bound) = crate::streamed::alias(at) {
        end(bound, bound.saturating_add(len), why);
    }
}

/// What a host copy holds of final ranges: per range (by start), its
/// generation and the parts of it copied at that generation, in order and
/// apart.
#[derive(Default)]
pub(crate) struct Held(Mutex<BTreeMap<usize, (u64, Vec<(usize, usize)>)>>);

impl Held {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<usize, (u64, Vec<(usize, usize)>)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `[a, b)` of `f` is in the copy now, at `f`'s generation.
    fn mark(&self, f: &Final, a: usize, b: usize) {
        let mut held = self.lock();
        let entry = held.entry(f.start).or_insert_with(|| (f.generation, Vec::new()));
        if entry.0 != f.generation {
            // Another generation took the entry meanwhile: what was copied
            // here is not its bytes.
            return;
        }
        let parts = &mut entry.1;
        parts.push((a, b));
        parts.sort_unstable();
        let mut joined: Vec<(usize, usize)> = Vec::with_capacity(parts.len());
        for &(x, y) in parts.iter() {
            match joined.last_mut() {
                Some(last) if x <= last.1 => last.1 = last.1.max(y),
                _ => joined.push((x, y)),
            }
        }
        *parts = joined;
    }

    /// Whether the copy holds all of `[from, to)` as final ranges at their
    /// current generations: nothing there can be new.
    pub(crate) fn holds_all(&self, from: usize, to: usize) -> bool {
        if !touches(from, to) {
            return false;
        }
        let finals = overlapping(&finals(), from, to);
        let held = self.lock();
        let mut at = from;
        for f in &finals {
            if f.start > at {
                return false;
            }
            let (a, b) = (at, f.end.min(to));
            match held.get(&f.start) {
                Some((generation, parts)) if *generation == f.generation && missing(parts, a, b).is_empty() => {}
                _ => return false,
            }
            at = b;
            if at >= to {
                return true;
            }
        }
        at >= to
    }
}

/// `[a, b)` without `parts` (in order, apart).
fn missing(parts: &[(usize, usize)], a: usize, b: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = a;
    for &(x, y) in parts {
        if y <= at {
            continue;
        }
        if x >= b {
            break;
        }
        if x > at {
            out.push((at, x));
        }
        at = at.max(y);
        if at >= b {
            break;
        }
    }
    if at < b {
        out.push((at, b));
    }
    out
}

/// Brings `[from, to)` of a host copy up to date as far as final ranges
/// go: the parts of final ranges the copy does not hold at their current
/// generation are copied with `copy` (from title memory into the copy) and
/// noted in `held`; the parts it holds are left alone, nothing asked.
/// Returns the parts outside final ranges, in order, for the caller to
/// bring up to date as before, and the bytes copied. `None` if no final
/// range meets `[from, to)`: nothing was done.
pub(crate) fn refresh(
    held: &Held,
    from: usize,
    to: usize,
    mut copy: impl FnMut(usize, usize),
) -> Option<(Vec<(usize, usize)>, usize)> {
    if !touches(from, to) {
        return None;
    }
    let finals = overlapping(&finals(), from, to);
    if finals.is_empty() {
        return None;
    }
    let mut plain = Vec::new();
    let mut upload: Vec<(usize, usize, &Arc<Final>)> = Vec::new();
    #[cfg(feature = "diagnostics")]
    let mut passed: Vec<&Arc<Final>> = Vec::new();
    {
        let mut h = held.lock();
        // Entries of ranges no longer final, inside what is asked: gone.
        h.retain(|&start, (generation, _)| {
            !(from <= start && start < to) || finals.iter().any(|f| f.start == start && f.generation == *generation)
        });
        let mut at = from;
        for f in &finals {
            let (a, b) = (f.start.max(from), f.end.min(to));
            if at < a {
                plain.push((at, a));
            }
            let entry = h.entry(f.start).or_insert_with(|| (f.generation, Vec::new()));
            if entry.0 != f.generation {
                *entry = (f.generation, Vec::new());
            }
            let wanted = missing(&entry.1, a, b);
            let taking: usize = wanted.iter().map(|r| r.1 - r.0).sum();
            if taking < b - a {
                count(PASSED, (b - a - taking) as u64);
                #[cfg(feature = "diagnostics")]
                passed.push(f);
            }
            upload.extend(wanted.into_iter().map(|(x, y)| (x, y, f)));
            at = b;
        }
        if at < to {
            plain.push((at, to));
        }
    }
    let mut copied = 0;
    for &(a, b, f) in &upload {
        copy(a, b);
        copied += b - a;
        held.mark(f, a, b);
        #[cfg(feature = "diagnostics")]
        check::taken(f);
    }
    count(COPIED, copied as u64);
    #[cfg(feature = "diagnostics")]
    for f in passed {
        check::passed(f);
    }
    Some((plain, copied))
}

/// The recorder's FINALS line every ten seconds while recording (called
/// from the class's events): what was made final, ended and why, copied
/// once and passed over since the line before, and the taken buffers
/// (`crate::wcheap`).
pub(crate) fn line() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let last = LAST.load(Relaxed);
    if secs < last + 10 || LAST.compare_exchange(last, secs, Relaxed, Relaxed).is_err() {
        return;
    }
    let c: [u64; 6 + ENDS] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let (taken, taken_bytes, uploads) = crate::wcheap::taken_counts();
    let text = format!(
        "FINALS (MUD_FINALS, MUD_STREAMED_FINAL): made final {} ({:.1} MB), of them streamed chunks {} ({:.1} MB); \
         copied once {:.1} MB, passed over {:.1} MB; ended by an event over them {}, our copy-backs {}, our other \
         writes {}, a write lock {}, a release {}, an allocation {}, a chunk's release {}, a release in a map {}; \
         buffers the GPU has alone {} ({:.1} MB), sent up whole at a write lock's close {}",
        c[MADE],
        mb(c[MADE_BYTES]),
        c[STREAMED],
        mb(c[STREAMED_BYTES]),
        mb(c[COPIED]),
        mb(c[PASSED]),
        c[ENDED + Ended::Replaced as usize],
        c[ENDED + Ended::CopiedBack as usize],
        c[ENDED + Ended::Written as usize],
        c[ENDED + Ended::LockOpened as usize],
        c[ENDED + Ended::BufferReleased as usize],
        c[ENDED + Ended::Allocated as usize],
        c[ENDED + Ended::Released as usize],
        c[ENDED + Ended::ReleasedInMap as usize],
        taken,
        mb(taken_bytes),
        uploads,
    );
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

/// `MUD_FINALS_CHECK=1` (diagnostics builds): whether the title's bytes of
/// final ranges stay what their first copy took.
#[cfg(feature = "diagnostics")]
mod check {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use std::sync::{Mutex, OnceLock};

    use super::Final;

    fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let on = (super::on() || crate::streamed::on())
                && std::env::var_os("MUD_FINALS_CHECK").is_some_and(|v| v == "1");
            if on {
                tracing::info!(
                    "final ranges checked (MUD_FINALS_CHECK=1): each final range's title bytes are checksummed at its \
                     first copy and again, once a frame, whenever a copy of it is passed over, and when a lock opens \
                     over it"
                );
            }
            on
        })
    }

    /// Ranges whose title bytes changed while final, since the start.
    static CHANGED: AtomicU64 = AtomicU64::new(0);

    /// A final range's checksum and what the check did with it.
    #[derive(Default)]
    pub(super) struct State {
        /// Taken at the range's first copy: `None` not yet, `Some(None)` its
        /// bytes could not be read.
        sum: Mutex<Option<Option<u64>>>,
        /// The frame (plus one) it was last checksummed again in.
        frame: AtomicU64,
        /// Its difference was said.
        said: AtomicBool,
    }

    /// The checksum of title memory `[start, end)`; `None` if a page of it
    /// cannot be read.
    fn sum(start: usize, end: usize) -> Option<u64> {
        let mut bytes = vec![0u8; end - start];
        if !crate::host::read_into(start as *const u8, &mut bytes) {
            return None;
        }
        let hash = blake3::hash(&bytes);
        let mut first = [0u8; 8];
        first.copy_from_slice(&hash.as_bytes()[..8]);
        Some(u64::from_le_bytes(first))
    }

    /// A copy took part of `f` from title memory: its checksum is taken if
    /// it has none.
    pub(super) fn taken(f: &Final) {
        if !on() {
            return;
        }
        let mut kept = f.check.sum.lock().unwrap_or_else(|e| e.into_inner());
        if kept.is_none() {
            *kept = Some(sum(f.start, f.end));
        }
    }

    /// A copy passed over part of `f`: once a frame, its title bytes are
    /// checksummed again and held against the first.
    pub(super) fn passed(f: &Final) {
        if !on() {
            return;
        }
        let frame = crate::frame::current() + 1;
        if f.check.frame.swap(frame, Relaxed) == frame {
            return;
        }
        again(f, "a copy passing over it");
    }

    /// `f`'s title bytes are checksummed again and held against the first
    /// (`found`: at what).
    pub(super) fn again(f: &Final, found: &'static str) {
        if !on() {
            return;
        }
        let Some(Some(first)) = *f.check.sum.lock().unwrap_or_else(|e| e.into_inner()) else {
            return;
        };
        let Some(now) = sum(f.start, f.end) else { return };
        // The range ended while its bytes were read: what was read may be
        // the next write, which says nothing about this range.
        if now != first && !super::finals().get(&f.start).is_some_and(|g| g.generation == f.generation) {
            return;
        }
        if now != first && !f.check.said.swap(true, Relaxed) {
            let n = CHANGED.fetch_add(1, Relaxed) + 1;
            tracing::warn!(
                address = format_args!("{:#x}", f.start),
                buffer = format_args!("{:#x}", f.origin),
                size = f.end - f.start,
                generation = f.generation,
                made_final_by = f.how,
                found_at = found,
                ranges_so_far = n,
                "final ranges: a final range's title bytes changed with no lock of the title's open on it \
                 (MUD_FINALS_CHECK; said once per range)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The registry is global: the tests use addresses of their own.
    const AT: usize = 0x7000_0000_0000;

    #[test]
    fn a_range_is_copied_once_per_generation() {
        let held = Held::default();
        let (from, to) = (AT, AT + 0x1000);
        make(Class::WcHeap, AT + 0x100, AT + 0x300, AT + 0x100, "a test");
        let mut copies = Vec::new();
        let (plain, copied) = refresh(&held, from, to, |a, b| copies.push((a, b))).unwrap();
        assert_eq!(copies, [(AT + 0x100, AT + 0x300)]);
        assert_eq!(copied, 0x200);
        assert_eq!(plain, [(AT, AT + 0x100), (AT + 0x300, AT + 0x1000)]);
        assert!(held.holds_all(AT + 0x100, AT + 0x300));
        assert!(!held.holds_all(AT, AT + 0x300));
        // Held: passed over, nothing copied.
        copies.clear();
        let (_, copied) = refresh(&held, from, to, |a, b| copies.push((a, b))).unwrap();
        assert!(copies.is_empty());
        assert_eq!(copied, 0);
        // A new generation (an unlock over it) is copied again.
        make(Class::WcHeap, AT + 0x100, AT + 0x300, AT + 0x100, "a test");
        assert!(!held.holds_all(AT + 0x100, AT + 0x300));
        refresh(&held, from, to, |a, b| copies.push((a, b))).unwrap();
        assert_eq!(copies, [(AT + 0x100, AT + 0x300)]);
    }

    #[test]
    fn writes_locks_and_releases_end_ranges() {
        let base = AT + 0x10_0000;
        make(Class::WcHeap, base, base + 0x100, base, "a test");
        make(Class::WcHeap, base + 0x100, base + 0x200, base, "a test");
        assert!(touches(base, base + 1));
        // Our write ends what it meets, before it is made.
        written(base + 0x10, 4, false);
        assert!(overlapping(&finals(), base, base + 0x100).is_empty());
        assert_eq!(overlapping(&finals(), base + 0x100, base + 0x200).len(), 1);
        // A release ends the buffer's ranges by their origin.
        end_origin(Class::WcHeap, base, Ended::BufferReleased);
        assert!(overlapping(&finals(), base, base + 0x200).is_empty());
        // A lock over a range ends it; a range outside is left.
        make(Class::WcHeap, base + 0x400, base + 0x500, base + 0x400, "a test");
        make(Class::WcHeap, base + 0x600, base + 0x700, base + 0x600, "a test");
        end(base + 0x480, base + 0x490, Ended::LockOpened);
        assert!(overlapping(&finals(), base + 0x400, base + 0x500).is_empty());
        assert_eq!(overlapping(&finals(), base + 0x600, base + 0x700).len(), 1);
        // A range made over another replaces it.
        make(Class::WcHeap, base + 0x5F0, base + 0x680, base + 0x5F0, "a test");
        let now = overlapping(&finals(), base + 0x600, base + 0x700);
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].start, base + 0x5F0);
    }

    #[test]
    fn a_copy_takes_a_final_range_once_and_the_rest_as_before() {
        // "Title memory" and its copy, both ours.
        let mut title = vec![1u8; 0x2000];
        let mut copy = vec![0u8; 0x2000];
        let start = title.as_mut_ptr() as usize;
        let shadow = crate::shadow::Shadow::unbacked(start as u64, copy.as_mut_ptr(), 0x2000, false);
        make(Class::WcHeap, start + 0x100, start + 0x300, start + 0x100, "a test");
        assert_eq!(shadow.update(start, 0x2000), 0x2000);
        assert!(copy.iter().all(|&b| b == 1));
        assert!(shadow.nothing_new(start + 0x100, 0x200));
        // Bytes changed in the final range (against the title's word) and
        // outside it: only those outside are taken again.
        title.fill(2);
        shadow.update(start, 0x2000);
        assert!(copy[0x100..0x300].iter().all(|&b| b == 1));
        assert!(copy[..0x100].iter().chain(&copy[0x300..]).all(|&b| b == 2));
        // A new generation is taken again.
        make(Class::WcHeap, start + 0x100, start + 0x300, start + 0x100, "a test");
        assert!(!shadow.nothing_new(start + 0x100, 0x200));
        shadow.update(start, 0x2000);
        assert!(copy.iter().all(|&b| b == 2));
        end_origin(Class::WcHeap, start + 0x100, Ended::BufferReleased);
        drop(title);
    }

    #[test]
    fn streamed_chunks_are_final_from_placement_to_release() {
        use crate::streamed::Windows;
        let w = Windows { cpu: AT + 0x10_0000, size: 0x10_0000, gpu: AT + 0x400_0000 };
        let (a, b) = (w.cpu + 0x2000, w.gpu + 0x2000);
        make(Class::Streamed, w.bound(a), w.bound(a) + 0x1000, a, "a test");
        assert_eq!(overlapping(&finals(), b, b + 0x1000).len(), 1);
        // A placement over it replaces it; a release ends it.
        make(Class::Streamed, b + 0x800, b + 0x1800, a + 0x800, "a test");
        assert_eq!(overlapping(&finals(), b, b + 0x2000).len(), 1);
        end(w.bound(a + 0x800), w.bound(a + 0x800) + 0x1000, Ended::Released);
        assert!(overlapping(&finals(), b, b + 0x2000).is_empty());
    }

    #[test]
    fn missing_is_what_parts_leave() {
        assert_eq!(missing(&[], 0, 10), [(0, 10)]);
        assert_eq!(missing(&[(2, 4), (6, 8)], 0, 10), [(0, 2), (4, 6), (8, 10)]);
        assert!(missing(&[(0, 10)], 2, 8).is_empty());
        assert_eq!(missing(&[(0, 5)], 3, 9), [(5, 9)]);
    }
}
