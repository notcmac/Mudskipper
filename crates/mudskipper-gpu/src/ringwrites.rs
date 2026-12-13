//! The title's constant ring: which of its bytes the title's CPU wrote, from
//! its own allocator instead of the kernel's write watch
//! (`MUD_RING_FROM_TITLE`; off by default; `MUD_AB` can pick it; the decompile
//! plan's CPU item 4, 2026-12-12). `check` compares, at each sync of the
//! twin (`crate::port::twin`), what the allocator says with what the kernel
//! found, and changes nothing. `1` uses it: the twin's sync leaves the ring's
//! pages out of the kernel's walk (and out of `MUD_TWIN_COLD`'s read-only
//! blocks, where every write would fault) and sends the bytes the contexts
//! allocated since its last sync, in whole 64-byte lines ([`take_runs`]);
//! ring pages others' askings noted in the write watch's journal go as well.
//! For a run of `1` only after a `check` run showed no misses.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets): one
//! ring of pages (+0x247ac20 sets it up: base +0x75df1b8, page records of
//! 0x58 bytes at +0x75df1c0, page count +0x75df1c8, page size +0x75df1cc)
//! that each graphics and compute context of a renderer (+0x12780 and
//! +0x12300) allocates from top down: +0x4d9d9a0 takes
//! `(cursor - size) & !(align - 1)` from the context's cursor (+0x90) while
//! its bytes left (+0x98) allow, else +0x4d9f450 (+0x4e32460 for compute)
//! takes another page (+0x49b0, +0x31b90 for compute: the context's page
//! record at +0x88, cursor and bytes left set from the new page by the
//! caller after). Every user of the ring found in the decompile writes what
//! it allocated at once, on the context's thread, before the list is
//! closed:
//! - constants copied in (+0x378c0 through +0x4e3d460's 290 call sites,
//!   +0x248d6d0's callback, +0x4d9f510, +0x4c100, +0x248d780, +0x4eeccb0),
//!   or filled by a callback (+0x4e51a90, +0x4e32330);
//! - copies' sources (+0x4f4210: memcpy, then a buffer or texture copy from
//!   it) and structured views of copied bytes (+0x4d9f200, +0x4eecb40);
//! - descriptor tables (+0x2484aa0 and its compute twin), filled by the
//!   table fillers as the draw's state is flushed;
//! - the page's own records of the lists that used it (+0x188430, 24 bytes,
//!   the CPU's alone);
//! - one allocation is not written by the CPU at all: +0x555e570's 100 bytes,
//!   bound by address for the card (+0x4f80240);
//! - the allocator's callback for list memory (+0x555df10, +0x555dea0) is
//!   never called here: our allocators ignore it (`crate::list`).
//!
//! So the bytes a context allocated between two of its list closes are the
//! bytes its CPU wrote for them, and they are final at the close: the
//! context's cursor at each close (+0x7270 graphics, +0x10e0b0 compute, at
//! their return) and before each page it takes gives them exactly.
//! `mudskipper_loader::ring_writes` hooks those four places.
//!
//! `check`: each look of the twin's sync at the kernel's 4 KiB pages written
//! in the ring is matched with the pages the allocations since named. A page
//! the kernel found that no allocation names within [`WINDOW`] syncs is a
//! write the allocator does not see (the shortcut would miss it); a page an
//! allocation names that the kernel never found was allocated and not
//! written by the CPU. Every 5 s a line says both.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The ring's globals (image offsets, the title's executable 1.0.2.1).
const BASE: usize = 0x75d_f1b8;
const RECORDS: usize = 0x75d_f1c0;
const PAGES: usize = 0x75d_f1c8;
const PAGE_SIZE: usize = 0x75d_f1cc;
/// A page record's size.
const RECORD: usize = 0x58;
/// A context's page record, cursor.
const CONTEXT_PAGE: usize = 0x88;
const CONTEXT_CURSOR: usize = 0x90;

/// The kernel's page.
const PART: usize = 4096;

/// Syncs a page may wait to be matched (about a frame and a half: a list's
/// allocations are closed within its frame, and a ring page is taken again
/// only after the card has run the lists that used it, frames later).
const WINDOW: u64 = 12;

/// The ring, as the title set it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ring {
    base: usize,
    end: usize,
    page: usize,
    records: usize,
    pages: usize,
}

impl Ring {
    /// From the globals' values; `None` where they are not a ring (yet).
    fn of(base: usize, records: usize, pages: usize, page: usize) -> Option<Ring> {
        let fits = base != 0 && records != 0 && (1..=4096).contains(&pages) && page >= PART && page.is_power_of_two();
        fits.then(|| Ring { base, end: base + pages * page, page, records, pages })
    }

    /// The top of the page a context with page record `record` and cursor
    /// `cursor` allocates from (its record says which; the cursor, where the
    /// record is not one).
    fn top(&self, record: usize, cursor: usize) -> Option<usize> {
        let by_record = record
            .checked_sub(self.records)
            .filter(|off| off % RECORD == 0 && off / RECORD < self.pages)
            .map(|off| off / RECORD);
        let index = by_record.or_else(|| (cursor > self.base && cursor <= self.end).then(|| (cursor - 1 - self.base) / self.page))?;
        let top = self.base + (index + 1) * self.page;
        (cursor >= top - self.page && cursor <= top).then_some(top)
    }
}

/// The ring, read from the title's globals once they make one.
fn ring() -> Option<Ring> {
    static RING: OnceLock<Ring> = OnceLock::new();
    if let Some(ring) = RING.get() {
        return Some(*ring);
    }
    let image = crate::titlecalls::image_base()?;
    // SAFETY: globals of the title's mapped image.
    let ring = unsafe {
        Ring::of(
            std::ptr::read_volatile((image + BASE) as *const u64) as usize,
            std::ptr::read_volatile((image + RECORDS) as *const u64) as usize,
            std::ptr::read_volatile((image + PAGES) as *const u32) as usize,
            std::ptr::read_volatile((image + PAGE_SIZE) as *const u32) as usize,
        )
    }?;
    let _ = RING.set(ring);
    tracing::info!(
        base = format_args!("{:#x}", ring.base),
        pages = ring.pages,
        page_kib = ring.page / 1024,
        "the title's constant ring found (MUD_RING_FROM_TITLE)"
    );
    Some(ring)
}

/// What the switch asks: 0 nothing, [`CHECK`], [`USE`].
fn asked_mode(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("check") => CHECK,
        Some("1") => USE,
        _ => 0,
    }
}

/// `check`: matched with the kernel's, nothing changed.
const CHECK: u8 = 1;
/// `1`: the ring's pages left out of the twin's kernel walk, the
/// allocations' bytes sent instead ([`take_runs`]).
const USE: u8 = 2;

/// What the switch says: the mode for the run, or `MUD_AB`'s bit and the
/// mode its phases with the bit turn on (`check` unless `1` is asked).
fn bit() -> &'static Result<u8, (u32, u8)> {
    static BIT: OnceLock<Result<u8, (u32, u8)>> = OnceLock::new();
    BIT.get_or_init(|| {
        let mode = asked_mode(std::env::var("MUD_RING_FROM_TITLE").ok().as_deref());
        match crate::ab::bit("MUD_RING_FROM_TITLE") {
            Some(bit) => Err((bit, if mode == USE { USE } else { CHECK })),
            None => Ok(mode),
        }
    })
}

/// The mode now.
fn mode() -> u8 {
    match bit() {
        Ok(mode) => *mode,
        Err((bit, mode)) => if crate::ab::on(*bit) { *mode } else { 0 },
    }
}

/// Whether it is on now (either mode).
pub(crate) fn on() -> bool {
    mode() != 0
}

/// Whether the loader is to hook the title's closes and page takes: the
/// switch is on, or `MUD_AB` may turn it on.
pub fn asked() -> bool {
    !matches!(bit(), Ok(0))
}

/// Each context's last look: its page record and cursor; and the byte ranges
/// its allocations named since the last sync.
#[derive(Default)]
struct Contexts {
    last: HashMap<usize, (usize, usize)>,
    named: Vec<(usize, usize)>,
    /// Every context looked at (`check`: their lists still being recorded,
    /// [`open_ranges`]).
    seen: std::collections::HashSet<usize>,
}

/// With `check`: what each context seen has allocated since its last look
/// (its list still being recorded), read now from its page record and cursor.
fn open_ranges(contexts: &Contexts, ring: &Ring) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &ctx in &contexts.seen {
        // SAFETY: a context of the title's renderers (they live as long as
        // the title), read while its thread may write it: a torn pair is
        // refused by `Ring::top` or names a few bytes wrongly, for a count.
        let (record, cursor) = unsafe {
            (
                std::ptr::read_volatile((ctx + CONTEXT_PAGE) as *const u64) as usize,
                std::ptr::read_volatile((ctx + CONTEXT_CURSOR) as *const u64) as usize,
            )
        };
        let Some(top) = ring.top(record, cursor) else { continue };
        let high = match contexts.last.get(&ctx) {
            Some(&(r, c)) if r == record && c >= cursor && c <= top => c,
            _ => top,
        };
        if cursor < high {
            out.push((cursor, high));
        }
    }
    out
}

static CONTEXTS: Mutex<Option<Contexts>> = Mutex::new(None);

/// A look at context `ctx` (`record`, `cursor`: its page record and cursor
/// now) on ring `ring`: the bytes allocated since its last look on the same
/// page, or down from the page's top. `fresh`: the context takes another page
/// next (its next look begins at that page's top).
fn look(contexts: &mut Contexts, ring: &Ring, ctx: usize, record: usize, cursor: usize, fresh: bool) {
    contexts.seen.insert(ctx);
    let Some(top) = ring.top(record, cursor) else {
        contexts.last.remove(&ctx);
        return;
    };
    let high = match contexts.last.get(&ctx) {
        Some(&(r, c)) if r == record && c >= cursor && c <= top => c,
        _ => top,
    };
    if cursor < high {
        contexts.named.push((cursor, high));
    }
    if fresh {
        contexts.last.remove(&ctx);
    } else {
        contexts.last.insert(ctx, (record, cursor));
    }
}

/// Reads context `ctx`'s page record and cursor and looks ([`look`]).
fn sample(ctx: u64, fresh: bool) {
    if !on() || ctx == 0 {
        return;
    }
    let Some(ring) = ring() else { return };
    let ctx = ctx as usize;
    // SAFETY: the title's context, which the hooked function was given.
    let (record, cursor) = unsafe {
        (
            std::ptr::read_volatile((ctx + CONTEXT_PAGE) as *const u64) as usize,
            std::ptr::read_volatile((ctx + CONTEXT_CURSOR) as *const u64) as usize,
        )
    };
    let mut contexts = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    let contexts = contexts.get_or_insert_with(Contexts::default);
    look(contexts, &ring, ctx, record, cursor, fresh);
    // (Taken at every sync of a twin that holds the ring; with none that
    // does, kept bounded.)
    if contexts.named.len() > MOST_NAMED {
        DROPPED.fetch_add(contexts.named.len() as u64, Relaxed);
        contexts.named.clear();
    }
    LOOKS.fetch_add(1, Relaxed);
}

/// Since the start: looks at contexts; ranges let go with no sync to take
/// them.
static LOOKS: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// The most ranges kept between two syncs (a frame names a few hundred).
const MOST_NAMED: usize = 1 << 16;

/// The bytes of a line of the twin's (`crate::port::twin`'s `LINE`): ranges
/// are sent in whole lines.
const LINE: usize = 64;

/// Where `[start, end)` (a twin's region) holds the ring and [`USE`] is on
/// now: the ring, which the twin's sync leaves out of its kernel walk and
/// takes from [`take_runs`].
pub(crate) fn ring_in(start: usize, end: usize) -> Option<(usize, usize)> {
    if mode() != USE {
        return None;
    }
    let ring = ring()?;
    (ring.base >= start && ring.end <= end).then_some((ring.base, ring.end))
}

/// The ring's bytes the allocations named since the last call, in whole
/// lines, joined and in order, as runs (title address, bytes), for the sync
/// that left the ring out of its walk ([`ring_in`]).
pub(crate) fn take_runs(ring: (usize, usize)) -> Vec<(usize, usize)> {
    let named = {
        let mut contexts = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut contexts.get_or_insert_with(Contexts::default).named)
    };
    let runs = lines_of(ring, named);
    SENT[0].fetch_add(1, Relaxed);
    SENT[1].fetch_add(runs.len() as u64, Relaxed);
    SENT[2].fetch_add(runs.iter().map(|r| r.1 as u64).sum(), Relaxed);
    said_sent();
    runs
}

/// `ranges` (from, to) inside `ring`, out to whole [`LINE`]s, joined where
/// they touch, in order: runs (title address, bytes).
fn lines_of(ring: (usize, usize), mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    for r in &mut ranges {
        r.0 = (r.0 & !(LINE - 1)).max(ring.0);
        r.1 = r.1.next_multiple_of(LINE).min(ring.1);
    }
    ranges.retain(|r| r.0 < r.1);
    ranges.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (from, to) in ranges {
        match runs.last_mut() {
            Some((at, len)) if from <= *at + *len => *len = (*len).max(to - *at),
            _ => runs.push((from, to - from)),
        }
    }
    runs
}

/// Since the last line: syncs that took the ring's runs, the runs, bytes.
static SENT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Every 5 s, with [`USE`]: what the syncs took.
fn said_sent() {
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_some_and(|at| at.elapsed().as_secs() < 5) {
        return;
    }
    let first = said.is_none();
    *said = Some(Instant::now());
    if first {
        return;
    }
    let [syncs, runs, bytes] = SENT.each_ref().map(|a| a.swap(0, Relaxed));
    let per = |n: u64| n as f64 / syncs.max(1) as f64;
    tracing::info!(
        "the ring's pages left out of the twin's kernel walk, its allocations' bytes sent instead (MUD_RING_FROM_TITLE=1): {} \
         syncs, {:.1} runs and {:.1} KB a sync; ranges let go with no sync since the start {}",
        syncs,
        per(runs),
        per(bytes) / 1024.0,
        DROPPED.load(Relaxed),
    );
}

/// A context's list close returned (`mudskipper_loader::ring_writes`; the
/// title's thread): `ctx` is the graphics or compute context.
pub extern "system" fn closed(ctx: u64) {
    sample(ctx, false);
}

/// A context is about to take another page of the ring (the same).
pub extern "system" fn page_taken(ctx: u64) {
    sample(ctx, true);
}

/// Since the last line, with `check`: the submissions' askings of the write
/// watch (`crate::watch`'s one asking and its view batch), the ranges of
/// them in the ring, and their bytes there.
static ASKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A submission's asking of the write watch about `ranges` (title memory,
/// from and to): with `check`, counted where they lie in the ring. By the
/// code they should not: the ring lies in renderer port 1's twin, whose
/// buffers have no host copy for a submission to refresh, so the ring's
/// pages reach the write watch only through the twin's sync. A drive with
/// `check` says so, or names what does ask.
pub(crate) fn submission_asked(ranges: &[(usize, usize)]) {
    if mode() != CHECK {
        return;
    }
    let Some(ring) = ring() else { return };
    ASKED[0].fetch_add(1, Relaxed);
    for &(from, to) in ranges {
        let (from, to) = (from.max(ring.base), to.min(ring.end));
        if from < to {
            ASKED[1].fetch_add(1, Relaxed);
            ASKED[2].fetch_add((to - from) as u64, Relaxed);
        }
    }
}

/// The 4 KiB pages of `ranges` inside the ring.
fn parts_of(ring: &Ring, ranges: &[(usize, usize)]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for &(from, to) in ranges {
        let (from, to) = (from.max(ring.base), to.min(ring.end));
        let mut part = from & !(PART - 1);
        while part < to {
            out.push(part);
            part += PART;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The matching of the kernel's pages with the allocations' ([`kernel_saw`]).
#[derive(Default)]
struct Check {
    sync: u64,
    /// Pages the kernel found that no allocation named yet, by sync.
    unnamed: HashMap<usize, u64>,
    /// Pages allocations named that the kernel has not found yet, by sync.
    unfound: HashMap<usize, u64>,
    /// Pages the kernel found inside the allocations of lists still being
    /// recorded ([`open_ranges`]), by sync: named once those lists close.
    open: HashMap<usize, u64>,
    /// Since the last line: syncs, kernel pages, allocation pages, matched,
    /// kernel pages never named (misses), allocation pages never found,
    /// kernel pages found in open allocations, those named later.
    counts: [u64; 8],
    /// Some of the misses since the last line: their pages.
    missed: Vec<usize>,
}

/// Syncs a page found in an open allocation may wait for its list to close
/// (about two seconds).
const OPEN_WINDOW: u64 = 600;

impl Check {
    /// One sync: the kernel's ring pages `kernel`, the allocations' `named`
    /// and the pages of allocations still open `open`, all sorted.
    fn sync(&mut self, kernel: &[usize], named: &[usize], open: &[usize]) {
        self.sync += 1;
        let now = self.sync;
        self.counts[0] += 1;
        self.counts[1] += kernel.len() as u64;
        self.counts[2] += named.len() as u64;
        for page in kernel {
            if named.binary_search(page).is_ok() || self.unfound.remove(page).is_some() {
                self.counts[3] += 1;
            } else if open.binary_search(page).is_ok() {
                self.counts[6] += 1;
                self.open.entry(*page).or_insert(now);
            } else {
                self.unnamed.entry(*page).or_insert(now);
            }
        }
        for page in named {
            if kernel.binary_search(page).is_ok() {
                continue;
            }
            if self.open.remove(page).is_some() {
                self.counts[7] += 1;
            } else if self.unnamed.remove(page).is_some() {
                self.counts[3] += 1;
            } else {
                self.unfound.entry(*page).or_insert(now);
            }
        }
        let (mut missed, mut extra) = (0, 0);
        let samples = &mut self.missed;
        self.unnamed.retain(|page, at| {
            let keep = now - *at <= WINDOW;
            if !keep && samples.len() < 8 {
                samples.push(*page);
            }
            missed += u64::from(!keep);
            keep
        });
        self.open.retain(|page, at| {
            let keep = now - *at <= OPEN_WINDOW;
            if !keep && samples.len() < 8 {
                samples.push(*page);
            }
            missed += u64::from(!keep);
            keep
        });
        self.unfound.retain(|_, at| {
            let keep = now - *at <= WINDOW;
            extra += u64::from(!keep);
            keep
        });
        self.counts[4] += missed;
        self.counts[5] += extra;
    }
}

static MATCHED: Mutex<Option<Check>> = Mutex::new(None);

/// The twin's sync of region `[start, end)` asked the kernel, which named the
/// 4 KiB runs `runs` (title address, bytes) as written since its last sync:
/// matched with what the allocations named since ([`Check`]). Nothing where
/// the ring is not in the region or the switch is off.
pub(crate) fn kernel_saw(start: usize, end: usize, runs: &[(usize, usize)]) {
    if mode() != CHECK {
        return;
    }
    let Some(ring) = ring() else { return };
    if ring.base < start || ring.end > end {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::info!("the title's constant ring is not in this twin's region: not checked here (MUD_RING_FROM_TITLE)"));
        return;
    }
    let (named, open) = {
        let mut contexts = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
        let contexts = contexts.get_or_insert_with(Contexts::default);
        (std::mem::take(&mut contexts.named), open_ranges(contexts, &ring))
    };
    let named = parts_of(&ring, &named);
    let open = parts_of(&ring, &open);
    let ranges: Vec<(usize, usize)> = runs.iter().map(|&(from, len)| (from, from + len)).collect();
    let kernel = parts_of(&ring, &ranges);
    let mut check = MATCHED.lock().unwrap_or_else(|e| e.into_inner());
    let check = check.get_or_insert_with(Check::default);
    check.sync(&kernel, &named, &open);
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_none_or(|at| at.elapsed().as_secs() >= 5) {
        *said = Some(Instant::now());
        let c = std::mem::take(&mut check.counts);
        let missed = std::mem::take(&mut check.missed);
        let asked = ASKED.each_ref().map(|a| a.swap(0, Relaxed));
        tracing::info!("{}{}{}", words(&c, LOOKS.load(Relaxed)), missed_words(&ring, &missed), asked_words(&asked));
    }
}

/// [`kernel_saw`]'s line.
fn words(c: &[u64; 8], looks: u64) -> String {
    let per = |n: u64| n as f64 / c[0].max(1) as f64;
    format!(
        "the ring's writes as its allocator names them (MUD_RING_FROM_TITLE=check), per sync of {} syncs: the kernel found {:.1} \
         pages of 4 KiB, the allocations named {:.1}, matched {:.1}; found in the allocations of lists still being recorded {:.1} \
         (named when they closed {:.1}); pages the kernel found that no allocation named within {} syncs, or {} for lists being \
         recorded (writes the allocator does not see) {}, pages named the kernel never found {}; looks at contexts since the start {}",
        c[0],
        per(c[1]),
        per(c[2]),
        per(c[3]),
        per(c[6]),
        per(c[7]),
        WINDOW,
        OPEN_WINDOW,
        c[4],
        c[5],
        looks,
    )
}

/// Some missed pages: their ring page and offset in it (KiB).
fn missed_words(ring: &Ring, missed: &[usize]) -> String {
    if missed.is_empty() {
        return String::new();
    }
    let at: Vec<String> = missed
        .iter()
        .map(|&p| {
            let off = p.saturating_sub(ring.base);
            format!("{:#x} (ring page {}, +{} KiB)", p, off / ring.page, (off % ring.page) / 1024)
        })
        .collect();
    format!("; some of them: {}", at.join(", "))
}

/// [`submission_asked`]'s part of the line.
fn asked_words(a: &[u64; 3]) -> String {
    format!(
        "; the submissions' askings of the write watch: {}, {} of their ranges in the ring ({:.1} KB)",
        a[0],
        a[1],
        a[2] as f64 / 1024.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> Ring {
        Ring::of(0x10_0000_0000, 0x7000_0000, 64, 0x4_0000).unwrap()
    }

    #[test]
    fn a_ring_is_read_from_its_globals() {
        let r = ring();
        assert_eq!(r.end, 0x10_0000_0000 + 64 * 0x4_0000);
        assert!(Ring::of(0, 1, 64, 0x4_0000).is_none(), "not set up yet");
        assert!(Ring::of(1, 1, 0, 0x4_0000).is_none());
        assert!(Ring::of(1, 1, 64, 0x3000).is_none(), "not a power of two");
    }

    #[test]
    fn a_page_top_comes_from_the_record_then_the_cursor() {
        let r = ring();
        let page = |k: usize| r.base + k * r.page;
        // The record of page 3: its top, whatever the cursor in it.
        assert_eq!(r.top(r.records + 3 * RECORD, page(3) + 0x100), Some(page(4)));
        // A full page: the cursor at its bottom, the record still says which.
        assert_eq!(r.top(r.records + 3 * RECORD, page(3)), Some(page(4)));
        // An empty one: the cursor at its top.
        assert_eq!(r.top(r.records + 3 * RECORD, page(4)), Some(page(4)));
        // No record: by the cursor (its top when on a boundary).
        assert_eq!(r.top(0, page(5) + 8), Some(page(6)));
        assert_eq!(r.top(0, page(6)), Some(page(6)));
        // A cursor outside the record's page, or outside the ring: nothing.
        assert_eq!(r.top(r.records + 3 * RECORD, page(7)), None);
        assert_eq!(r.top(0, r.end + 16), None);
        assert_eq!(r.top(r.records + 1, page(2) + 8), Some(page(3)), "a record not on one: by the cursor");
    }

    #[test]
    fn looks_name_what_was_allocated_between_them() {
        let r = ring();
        let rec = |k: usize| r.records + k * RECORD;
        let page = |k: usize| r.base + k * r.page;
        let mut c = Contexts::default();
        // First look: from the page's top.
        look(&mut c, &r, 1, rec(2), page(3) - 0x300, false);
        assert_eq!(c.named, [(page(3) - 0x300, page(3))]);
        // Then from the last look down.
        look(&mut c, &r, 1, rec(2), page(3) - 0x1000, false);
        assert_eq!(c.named[1], (page(3) - 0x1000, page(3) - 0x300));
        // Nothing allocated: nothing named.
        look(&mut c, &r, 1, rec(2), page(3) - 0x1000, false);
        assert_eq!(c.named.len(), 2);
        // Before a page is taken: down to the cursor, then the new page from its top.
        look(&mut c, &r, 1, rec(2), page(2) + 0x40, true);
        assert_eq!(c.named[2], (page(2) + 0x40, page(3) - 0x1000));
        look(&mut c, &r, 1, rec(9), page(10) - 0x80, false);
        assert_eq!(c.named[3], (page(10) - 0x80, page(10)));
        // Another context keeps its own.
        look(&mut c, &r, 2, rec(9), page(10) - 0x80, false);
        assert_eq!(c.named[4], (page(10) - 0x80, page(10)));
        // A page changed unseen: from the new page's top.
        look(&mut c, &r, 1, rec(11), page(12) - 0x10, false);
        assert_eq!(c.named[5], (page(12) - 0x10, page(12)));
        // Outside the ring: forgotten, nothing named.
        look(&mut c, &r, 1, 0, r.end + 64, false);
        assert_eq!(c.named.len(), 6);
        assert!(!c.last.contains_key(&1));
    }

    #[test]
    fn the_switch_says_check_or_use() {
        assert_eq!(asked_mode(None), 0);
        assert_eq!(asked_mode(Some("0")), 0);
        assert_eq!(asked_mode(Some(" check ")), CHECK);
        assert_eq!(asked_mode(Some("1")), USE);
        assert_eq!(asked_mode(Some("yes")), 0);
    }

    #[test]
    fn named_ranges_go_up_in_whole_lines_joined() {
        let ring = (0x1000, 0x9000);
        // Out to lines, inside the ring, in order, touching ones joined.
        let runs = lines_of(ring, vec![(0x2010, 0x2050), (0x1f00, 0x2000), (0x0800, 0x1010), (0x8ff0, 0x9100), (0x3000, 0x3000)]);
        assert_eq!(runs, [(0x1000, 0x40), (0x1f00, 0x180), (0x8fc0, 0x40)]);
        assert!(lines_of(ring, Vec::new()).is_empty());
        // Overlapping ones: one run.
        assert_eq!(lines_of(ring, vec![(0x4000, 0x4100), (0x4080, 0x4400)]), [(0x4000, 0x400)]);
    }

    #[test]
    fn pages_of_ranges_inside_the_ring() {
        let r = ring();
        let parts = parts_of(&r, &[(r.base + 0x10, r.base + 0x1010), (r.base + 0xff0, r.base + 0x1000), (r.base - 0x2000, r.base + 1)]);
        assert_eq!(parts, [r.base, r.base + 0x1000]);
        assert!(parts_of(&r, &[(r.end, r.end + 0x1000)]).is_empty());
    }

    #[test]
    fn kernel_pages_are_matched_with_named_ones_across_syncs() {
        let mut c = Check::default();
        // Matched at once.
        c.sync(&[1, 2], &[1, 2], &[]);
        assert_eq!(c.counts[3], 2);
        // Written before the list closed: the kernel first, named a sync later.
        c.sync(&[3], &[], &[]);
        c.sync(&[], &[3], &[]);
        assert_eq!(c.counts[3], 3);
        // Named first, found a sync later.
        c.sync(&[], &[4], &[]);
        c.sync(&[4], &[], &[]);
        assert_eq!(c.counts[3], 4);
        // Found in an allocation of a list still being recorded: named when
        // it closes, after the short window: no miss.
        c.sync(&[5], &[], &[5, 6]);
        for _ in 0..=WINDOW {
            c.sync(&[], &[], &[]);
        }
        c.sync(&[], &[5], &[]);
        assert_eq!((c.counts[6], c.counts[7], c.counts[4]), (1, 1, 0));
        // Never named: a miss after the window; never found: an extra.
        c.sync(&[7], &[8], &[]);
        for _ in 0..=WINDOW {
            c.sync(&[], &[], &[]);
        }
        assert_eq!((c.counts[4], c.counts[5]), (1, 1));
        assert_eq!(c.missed, [7]);
        assert!(c.unnamed.is_empty() && c.unfound.is_empty());
        let line = words(&c.counts, 5);
        assert!(line.contains("(writes the allocator does not see) 1, pages named the kernel never found 1"), "{line}");
        let r = ring();
        assert!(missed_words(&r, &[r.base + r.page + 0x3000]).contains("ring page 1, +12 KiB"));
    }
}
