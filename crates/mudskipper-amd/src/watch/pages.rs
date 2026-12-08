//! Which pages of title memory were written, and when (spec:
//! `spec-memory.md` 1.2, 3.3).
//!
//! The kernel's write watch is a single dirty bit per page that asking
//! clears, so one copy's asking would hide a write from every other copy of
//! the same bytes. So every asking is numbered, and what it found is kept
//! here: page `p` was last seen written at asking `WRITTEN[p]`. A copy that
//! took a page at asking `c` takes it again when `WRITTEN[p] > c`.
//!
//! Memory the kernel does not watch (physical-page views, the page pool,
//! memory of our own) is always taken as written, and counted: correct,
//! only slower.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

/// Pages are the kernel's: 4 KiB.
pub(crate) const PAGE: u64 = 4096;

/// The number of the last asking.
static ASKING: AtomicU64 = AtomicU64::new(1);

/// Page (address / PAGE) to the asking it was last seen written at.
static WRITTEN: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

/// Ranges forgotten (freed, remapped, written by the kernel), as page
/// ranges `start -> (end, asking)`, kept apart and disjoint: a free of a
/// gigabyte is one entry, not a quarter of a million.
static FORGOTTEN: Mutex<std::collections::BTreeMap<u64, (u64, u64)>> = Mutex::new(std::collections::BTreeMap::new());

/// Bytes asked about in memory the kernel does not watch (taken whole).
static UNWATCHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn unwatched_bytes() -> u64 {
    UNWATCHED.load(Relaxed)
}

/// Asks the kernel which pages of `[start, start + len)` were written since
/// the last asking, notes them, and returns this asking's number and, for
/// each page of the range, the asking it was last seen written at
/// (`u64::MAX` where the kernel does not watch the memory: always new).
pub(crate) fn ask(start: u64, len: u64) -> (u64, Vec<u64>) {
    let first = start / PAGE;
    let last = (start + len.max(1)).div_ceil(PAGE);
    let n = ASKING.fetch_add(1, Relaxed) + 1;
    let mut found = vec![0u64; (last - first) as usize];
    let mut written = Vec::new();
    let mut unwatched = Vec::new();
    kernel_written(first * PAGE, (last - first) * PAGE, &mut written, &mut unwatched);
    let mut map = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let map = map.get_or_insert_with(HashMap::new);
    for p in written {
        map.insert(p, n);
    }
    for (k, slot) in found.iter_mut().enumerate() {
        *slot = map.get(&(first + k as u64)).copied().unwrap_or(0);
    }

    {
        let forgotten = FORGOTTEN.lock().unwrap_or_else(PoisonError::into_inner);
        let from = forgotten.range(..first).next_back().map_or(first, |(&a, _)| a);
        for (&a, &(b, at)) in forgotten.range(from..last) {
            for p in a.max(first)..b.min(last) {
                let slot = &mut found[(p - first) as usize];
                *slot = (*slot).max(at);
            }
        }
    }
    for (a, b) in unwatched {
        UNWATCHED.fetch_add((b - a) * PAGE, Relaxed);
        for p in a.max(first)..b.min(last) {
            found[(p - first) as usize] = u64::MAX;
        }
    }
    (n, found)
}

/// Our own write of `[start, start + len)` (a copy back from the card, a
/// title buffer copy done on the CPU): every copy of those bytes takes them
/// again.
pub(crate) fn wrote(start: u64, len: u64) {
    let n = ASKING.fetch_add(1, Relaxed) + 1;
    let mut map = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let map = map.get_or_insert_with(HashMap::new);
    for p in start / PAGE..(start + len.max(1)).div_ceil(PAGE) {
        map.insert(p, n);
    }
}

/// The title freed or remapped `[start, start + len)`: what was noted of it
/// is not true of what comes there next.
pub(crate) fn forget(start: u64, len: u64) {
    let (a, b) = (start / PAGE, (start + len.max(1)).div_ceil(PAGE));
    let mut f = FORGOTTEN.lock().unwrap_or_else(PoisonError::into_inner);
    // Numbered under the lock: forget times stay in order.
    let n = ASKING.fetch_add(1, Relaxed) + 1;
    // Older ranges lose what the new one covers (it is newer everywhere).
    let from = f.range(..a).next_back().map_or(a, |(&s, _)| s);
    let met: Vec<(u64, (u64, u64))> = f.range(from..b).map(|(&s, &e)| (s, e)).collect();
    for (s, (e, at)) in met {
        if e <= a {
            continue;
        }
        f.remove(&s);
        if s < a {
            f.insert(s, (a, at));
        }
        if e > b {
            f.insert(b, (e, at));
        }
    }
    f.insert(a, (b, n));
    let mut times = FORGET_TIMES.lock().unwrap_or_else(PoisonError::into_inner);
    let now = super::frames::millis();
    if times.len() >= FORGET_TIMES_MAX {
        times.drain(..FORGET_TIMES_MAX / 2);
    }
    times.push((n, now));
}

/// When forgets happened: (asking, milliseconds), in order; the oldest half
/// goes when full (a range forgotten that long ago has settled anyway).
static FORGET_TIMES: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
const FORGET_TIMES_MAX: usize = 1 << 16;

/// The time of the forget at asking `n` (0 if too old to be kept).
fn forget_time(n: u64) -> u64 {
    let times = FORGET_TIMES.lock().unwrap_or_else(PoisonError::into_inner);
    times.binary_search_by_key(&n, |t| t.0).map_or(0, |i| times[i].1)
}

/// The newest forget of part of `[start, start + len)` after asking
/// `since`, as (asking, milliseconds), if any.
pub(crate) fn newest_forget_since(start: u64, len: u64, since: u64) -> Option<(u64, u64)> {
    let (first, last) = (start / PAGE, (start + len.max(1)).div_ceil(PAGE));
    let f = FORGOTTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let from = f.range(..first).next_back().map_or(first, |(&a, _)| a);
    let newest = f.range(from..last).filter(|(_, (end, at))| *end > first && *at > since).map(|(_, (_, at))| *at).max()?;
    drop(f);
    Some((newest, forget_time(newest)))
}

/// Ranges kept for forgotten memory (for the log: stays small).
pub(crate) fn forgotten_ranges() -> usize {
    FORGOTTEN.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// The pages the kernel saw written in `[start, start + len)` (page
/// numbers, their bits cleared), and the page ranges it does not watch.
#[cfg(windows)]
fn kernel_written(start: u64, len: u64, written: &mut Vec<u64>, unwatched: &mut Vec<(u64, u64)>) {
    use windows_sys::Win32::System::Memory::{GetWriteWatch, MEMORY_BASIC_INFORMATION, VirtualQuery};
    const WRITE_WATCH_FLAG_RESET: u32 = 1;
    let end = start + len;
    let mut at = start;
    let mut addresses = vec![std::ptr::null_mut::<core::ffi::c_void>(); 4096];
    while at < end {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query of our own process's address space.
        let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 {
            unwatched.push((at / PAGE, end.div_ceil(PAGE)));
            return;
        }
        let region_end = (info.BaseAddress as u64 + info.RegionSize as u64).min(end);
        let piece = region_end.max(at + PAGE) - at;
        let mut from = at;
        let mut ok = true;
        // Asked in turns: the kernel returns at most `addresses.len()` at a time.
        loop {
            let mut count = addresses.len();
            let mut granularity = 0u32;
            // SAFETY: the range lies in one region; the buffer holds `count`.
            let r = unsafe {
                GetWriteWatch(WRITE_WATCH_FLAG_RESET, from as *const _, (at + piece - from) as usize, addresses.as_mut_ptr(), &mut count, &mut granularity)
            };
            if r != 0 {
                ok = false;
                break;
            }
            written.extend(addresses[..count].iter().map(|&a| a as u64 / PAGE));
            if count < addresses.len() {
                break;
            }
            from = addresses[count - 1] as u64 + PAGE;
            if from >= at + piece {
                break;
            }
        }
        if !ok {
            unwatched.push((at / PAGE, (at + piece).div_ceil(PAGE)));
        }
        at += piece;
    }
}

#[cfg(not(windows))]
fn kernel_written(start: u64, len: u64, _: &mut Vec<u64>, unwatched: &mut Vec<(u64, u64)>) {
    unwatched.push((start / PAGE, (start + len).div_ceil(PAGE)));
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
    const MEM_WRITE_WATCH: u32 = 0x0020_0000;

    #[test]
    fn a_remap_after_an_asking_is_seen() {
        // Far from any real memory: these page numbers are this test's own.
        let base = 0x7f00_0000_0000u64;
        let before = ASKING.load(Relaxed);
        assert!(newest_forget_since(base, PAGE, before).is_none());
        forget(base + PAGE, PAGE);
        assert!(newest_forget_since(base, 4 * PAGE, before).is_some());
        // Outside the range, or before the asking: not seen.
        assert!(newest_forget_since(base + 8 * PAGE, PAGE, before).is_none());
        assert!(newest_forget_since(base, 4 * PAGE, ASKING.load(Relaxed)).is_none());
    }

    #[test]
    fn watched_writes_are_seen_once_and_kept_for_every_copy() {
        // SAFETY: a fresh watched allocation, freed at the end.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 16 * PAGE as usize, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as u64;
        assert_ne!(base, 0);
        let (first, _) = ask(base, 16 * PAGE);
        // SAFETY: inside the allocation.
        unsafe { ((base + 3 * PAGE + 8) as *mut u8).write(1) };
        let (n, pages) = ask(base, 16 * PAGE);
        assert!(n > first);
        assert_eq!(pages[3], n);
        assert!(pages[2] < n && pages[4] < n);
        // Asking again: the kernel has nothing new, but the page keeps its
        // number for a copy that took it before.
        let (m, pages) = ask(base, 16 * PAGE);
        assert!(m > n && pages[3] == n);
        wrote(base + 5 * PAGE, 1);
        assert!(ask(base, 16 * PAGE).1[5] > m);
        // SAFETY: our allocation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    #[test]
    fn forgotten_ranges_stay_disjoint_and_newest_wins() {
        let base = 0x7f00_0000_0000u64;
        forget(base, 16 * PAGE);
        let (_, first) = ask_forgotten(base, 16);
        forget(base + 4 * PAGE, 4 * PAGE);
        let (_, second) = ask_forgotten(base, 16);
        assert!(second[4] > first[4] && second[7] > first[7]);
        assert_eq!(second[3], first[3]);
        assert_eq!(second[8], first[8]);
        let f = FORGOTTEN.lock().unwrap();
        let mine: Vec<_> = f.range(base / PAGE..(base / PAGE + 16)).map(|(&a, &(b, _))| (a - base / PAGE, b - base / PAGE)).collect();
        assert_eq!(mine, [(0, 4), (4, 8), (8, 16)]);
    }

    /// What `ask` reports from the forgotten ranges alone (no kernel).
    fn ask_forgotten(start: u64, pages: u64) -> (u64, Vec<u64>) {
        let first = start / PAGE;
        let f = FORGOTTEN.lock().unwrap();
        let found = (first..first + pages).map(|p| f.range(..=p).next_back().filter(|(_, (e, _))| *e > p).map_or(0, |(_, (_, n))| *n)).collect();
        (0, found)
    }

    #[test]
    fn the_newest_forget_has_its_time() {
        let base = 0x7e00_0000_0000u64;
        let before = ASKING.load(Relaxed);
        forget(base, 4 * PAGE);
        let (n, ms) = newest_forget_since(base, PAGE, before).expect("forgotten");
        assert!(n > before);
        assert!(ms <= super::super::frames::millis());
        assert_eq!(newest_forget_since(base, PAGE, n), None, "nothing newer");
        assert_eq!(newest_forget_since(base + 4 * PAGE, PAGE, before), None, "past the range");
    }

    #[test]
    fn unwatched_memory_is_always_new() {
        let v = vec![0u8; 3 * PAGE as usize];
        let (_, pages) = ask(v.as_ptr() as u64, v.len() as u64);
        assert!(pages.iter().all(|&p| p == u64::MAX));
    }
}
