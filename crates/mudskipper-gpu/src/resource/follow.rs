//! Card copies of textures follow the title's own page map
//! (`MUD_TEX_FOLLOW_TITLE`; on by default since 2026-12-13 (the user's fast
//! drive with the memory set: no collapse; the user: make what we have right
//! now default); `0` or `off` turns it off; `MUD_AB` can pick it). The
//! decompile plan's R2.1 (chapter 9, P1), 2026-12-11.
//!
//! The title owns its textures' residency. Its texture level pool (6,236 MB on
//! a Series X, allocated whole at boot) is mapped 64 KiB at a time into its
//! page windows: the processor's view with `XMemMapPhysicalPagesScatter`, the
//! GPU's with the queue's page-mapping copies (`CopyPageMappingsBatchX`, title
//! +0xf2c470), which is where its textures live. It never lets go of a level
//! it has mapped by age: it lowers a level by rewriting the view first and
//! unmaps the level's pages two frames later, and it moves a texture to new
//! memory and unmaps the old pages once the move's batch is retired. In play
//! it uses 3.0-3.5 GB of the pool, while our copies of its textures took
//! 7.6-9.9 GB of the card (holes, duplicates, copies of memory it took back,
//! and copies let go by age and made again: black cars).
//!
//! With the switch:
//! - **The page map.** A bit per 64 KiB page of each page window says whether
//!   the title has it mapped, set and cleared as the title asks, in its
//!   page-mapping copies ([`pages_copied`], `crate::queue`) and its scattered
//!   maps ([`title_page_scattered`], `mudskipper_hle`'s xmem). A window is the
//!   title's reservation (1 GiB or more) that such a call first maps into.
//!   With the layer's pager (`MUD_PAGER`, on by default) the title's pager
//!   and its windows are replaced by one arena whose pages the pager commits
//!   at a hand-out and decommits at a release: those are the maps and unmaps
//!   (`crate::arena::set`), and the arena is the window.
//!   Kept from the start while the switch is set or `MUD_AB` names it, and
//!   for the windows' half (`MUD_WINDOWS_FOLLOW_TITLE`, `crate::shadow`'s
//!   `follow`, which reads it on 1 MiB cells, [`cells_mapped`]).
//! - **Never by age while mapped.** The sweep (`super::let_go_idle`) passes
//!   over a copy of a placed texture any page of whose levels the title has
//!   mapped ([`keeps`]), whatever its idle time or the line's plan; only
//!   textures outside the page windows (memory of their own, the title's
//!   FUN_14193de10 path) and copies of memory the title unmapped go by age.
//!   (Under the commit's floor, `crate::commit::pressed`, the sweep's valve
//!   stands: everything that can be made again goes, as before.)
//! - **Let go at the unmap.** An unmapped page that a placed texture's memory
//!   starts in is noted; two frames later ([`DUE_FRAMES`], the title's own
//!   delay) the sweep looks at every placed texture starting in it ([`pass`]):
//!   a copy none of whose levels' pages the title has mapped (our page map
//!   and our own mappings agree: `crate::vram::Backing::Gone`) is let go at
//!   once, as `MUD_TEXTURES_FOLLOW_PAGER` lets go of one (its placed slots made
//!   due and shown the old copy until the texture pass makes them again from
//!   what the title's records name now, `super::unpin::RELEASED`); one with
//!   pages still mapped holds levels the title keeps (`Partly`): the levels it
//!   let go of are cut by `super::shrink_held`, which with the switch looks
//!   under the line too, every 2 s ([`shrink_due`]).
//! - **Small textures share 64 KiB pages** (the pager's 4 KiB slots): each
//!   page keeps a count of the placed textures that start in it
//!   ([`Window::starts`]), and every one of them is looked at when the page
//!   goes. A page stays mapped while any of its textures lives, so a copy of
//!   less than a page keeps the age sweep ([`keeps`]): the title may have let
//!   go of it on a page others keep.
//!
//! `MUD_TEXTURES_FOLLOW_PAGER` let go of copies over memory the title took
//! back only after 30 s unused and over the line; its copies grew from 3.6 to
//! 7.9 GB while the pool stayed at 2.6-2.9 GB (play-1796982349). The missing
//! half was letting go at the unmap; this is it.
//!
//! The line ([`title_pool_line`], every 5 s with the title streaming probe's):
//! the title's pool in use against the blocks of textures, the pages mapped,
//! the copies let go at unmaps and made again, the copies the age sweep
//! passed over.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering};
use std::sync::{Mutex, OnceLock};

use super::{HostTexture, Resource, This};

/// The switch's name, for `MUD_AB`.
const NAME: &str = "MUD_TEX_FOLLOW_TITLE";

/// The title's pages.
const PAGE: usize = 64 << 10;
/// Page windows followed at most (the title has two of 24 GiB: the
/// processor's view and the GPU's).
const WINDOWS: usize = 4;
/// The smallest reservation taken for a page window.
const LEAST_WINDOW: usize = 1 << 30;
/// The most pages a window is followed for (64 GiB: the pager's arena is
/// 48).
const MOST_PAGES: usize = (64 << 30) / PAGE;
/// Frames after an unmap before its textures are looked at: the title lets
/// go of a level's pages two frames after its view moved.
const DUE_FRAMES: u64 = 2;
/// Frames an unmap is looked at again while our own mappings still show its
/// pages (page-mapping copies done beside the title, `MUD_ASYNC_ALIAS`).
const AGAIN_FRAMES: u64 = 300;
/// Unmaps noted and not yet looked at, at most.
const MOST_PENDING: usize = 1 << 20;
/// The most bytes of levels the title let go of that are cut a look under
/// the line (`super::shrink_held`), and how often it looks there (its look
/// takes up to 2 ms of the submitting thread).
pub(super) const SHRINK_MOST: u64 = 128 << 20;
const SHRINK_EVERY_MS: u64 = 2_000;

/// Whether the switch is on and a look of `super::shrink_held` under the
/// line is due ([`SHRINK_EVERY_MS`]).
pub(super) fn shrink_due() -> bool {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return false;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    now >= last + SHRINK_EVERY_MS && LAST.compare_exchange(last, now, Relaxed, Relaxed).is_ok()
}

/// Whether the switch is on now: `MUD_AB`'s phase, else `MUD_TEX_FOLLOW_TITLE`
/// as set ([`default_on`]: on unless `0` or `off`).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick(NAME) {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = default_on(std::env::var(NAME).ok().as_deref());
        if on {
            tracing::info!(
                "texture copies follow the title's page map: none let go by age while the title has it mapped, each let go when \
                 the title unmaps it (MUD_TEX_FOLLOW_TITLE)"
            );
        }
        on
    })
}

/// [`on`], [`levels_on`] and the windows' switch ([`WINDOWS_NAME`],
/// `crate::shadow::follow::on`) as set: on unless `0` or `off`. Mud's merge
/// (a5094fe) made the first two on by default; off by default again on
/// 2026-12-12 at the user's word; all three on by default since 2026-12-13
/// (the user's fast drive with the memory set: no collapse; the user: make
/// what we have right now default).
pub(crate) fn default_on(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// The switch of the windows' half (`crate::shadow`'s `follow`), which
/// reads the same page map.
pub(crate) const WINDOWS_NAME: &str = "MUD_WINDOWS_FOLLOW_TITLE";

/// Whether the page map is kept: this switch or the windows' set
/// ([`WINDOWS_NAME`]), or `MUD_AB` turning one of them on and off (the map
/// must be whole when a phase turns it on).
pub fn tracking() -> bool {
    static KEPT: OnceLock<bool> = OnceLock::new();
    *KEPT.get_or_init(|| {
        default_on(std::env::var(NAME).ok().as_deref())
            || default_on(std::env::var(WINDOWS_NAME).ok().as_deref())
            || [NAME, WINDOWS_NAME].iter().any(|&name| crate::ab::bit(name).is_some())
    })
}

/// One of the title's page windows: a bit a page, mapped; and a count a page
/// of the placed textures whose memory starts in it.
struct Window {
    base: usize,
    pages: usize,
    mapped: Box<[AtomicU64]>,
    /// Never lowered: placed textures are kept for the run
    /// (`super::PLACED_TEXTURES`). Saturates.
    starts: Box<[AtomicU16]>,
}

impl Window {
    fn new(base: usize, len: usize) -> Window {
        let pages = (len / PAGE).min(MOST_PAGES);
        Window {
            base,
            pages,
            mapped: (0..pages.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            starts: (0..pages).map(|_| AtomicU16::new(0)).collect(),
        }
    }

    fn end(&self) -> usize {
        self.base + self.pages * PAGE
    }

    /// The page `at` lies in, if in this window.
    fn page(&self, at: usize) -> Option<usize> {
        (at >= self.base && at < self.end()).then(|| (at - self.base) / PAGE)
    }

    /// Pages `[first, last)` mapped (`mapped`) or unmapped; for each page
    /// unmapped that was mapped, `unmapped` with its address and the count
    /// of placed textures starting in it. The pages that changed.
    fn change(&self, first: usize, last: usize, mapped: bool, mut unmapped: impl FnMut(usize, u16)) -> i64 {
        let mut changed = 0;
        for page in first..last.min(self.pages) {
            let (word, bit) = (&self.mapped[page / 64], 1u64 << (page % 64));
            if mapped {
                if word.fetch_or(bit, Relaxed) & bit == 0 {
                    changed += 1;
                }
            } else if word.fetch_and(!bit, Relaxed) & bit != 0 {
                changed -= 1;
                unmapped(self.base + page * PAGE, self.starts.get(page).map_or(0, |n| n.load(Relaxed)));
            }
        }
        changed
    }

    fn is_mapped(&self, page: usize) -> bool {
        page < self.pages && self.mapped[page / 64].load(Relaxed) >> (page % 64) & 1 != 0
    }

    /// Whether any page of `[at, at + len)` is mapped (the part in this window).
    fn any_mapped(&self, at: usize, len: usize) -> bool {
        let Some(first) = self.page(at) else { return false };
        let last = (at.saturating_add(len.max(1)).min(self.end()) - self.base).div_ceil(PAGE);
        (first..last).any(|page| self.is_mapped(page))
    }

    /// Whether every page of `[at, at + len)` is mapped (all of it in this
    /// window).
    fn all_mapped(&self, at: usize, len: usize) -> bool {
        let Some(first) = self.page(at) else { return false };
        let end = at.saturating_add(len.max(1));
        end <= self.end() && (first..(end - self.base).div_ceil(PAGE)).all(|page| self.is_mapped(page))
    }

    /// Of `[at, end)` (in this window): its [`CELL`]s, and those with a page
    /// mapped.
    fn cells_mapped(&self, at: usize, end: usize) -> (u32, u32) {
        let (first, last) = (at / CELL, end.div_ceil(CELL));
        let mapped = (first..last).filter(|&cell| {
            let (from, to) = ((cell * CELL).max(at), ((cell + 1) * CELL).min(end));
            self.any_mapped(from, to - from)
        });
        ((last - first) as u32, mapped.count() as u32)
    }

    /// A placed texture's memory starts at `at`.
    fn start(&self, at: usize) {
        if let Some(page) = self.page(at) {
            let _ = self.starts[page].fetch_update(Relaxed, Relaxed, |n| n.checked_add(1));
        }
    }
}

/// The page windows found so far, in order; [`WINDOWS_FOUND`] of them.
static FOUND: [OnceLock<Window>; WINDOWS] = [const { OnceLock::new() }; WINDOWS];
static WINDOWS_FOUND: AtomicUsize = AtomicUsize::new(0);
/// Taken to find a window; the GiB-aligned places no reservation of 1 GiB or
/// more was found for (not asked again).
static FINDING: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The page window `at` lies in, among those found.
fn window_of(at: usize) -> Option<&'static Window> {
    let n = WINDOWS_FOUND.load(Ordering::Acquire).min(WINDOWS);
    FOUND[..n].iter().filter_map(OnceLock::get).find(|w| w.page(at).is_some())
}

/// The page window `at` lies in, found among the title's reservations
/// (`crate::reservations`) the first time the title maps a page there: the
/// largest of 1 GiB or more that holds it.
fn window_for(at: usize) -> Option<&'static Window> {
    if let Some(w) = window_of(at) {
        return Some(w);
    }
    let mut refused = FINDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = window_of(at) {
        return Some(w);
    }
    let place = at >> 30;
    if refused.contains(&place) {
        return None;
    }
    let n = WINDOWS_FOUND.load(Relaxed);
    // (The layer's pager's arena, `MUD_PAGER`: its commits and decommits are
    // the title's maps, `crate::arena::set`.)
    let arena = crate::arena::range().filter(|&(base, len)| base <= at && at - base < len).map(|(base, len)| (base, len, 0));
    let found = arena.or_else(|| {
        crate::reservations::all()
            .into_iter()
            .filter(|&(base, len, _)| base <= at && at - base < len && len >= LEAST_WINDOW)
            .max_by_key(|r| r.1)
    });
    // (Past the most pages a window is followed for: not again.)
    let again = |base: usize| FOUND[..n].iter().filter_map(OnceLock::get).any(|w| w.base == base);
    let Some((base, len, protect)) = found.filter(|&(base, _, _)| n < WINDOWS && !again(base)) else {
        refused.push(place);
        return None;
    };
    let _ = FOUND[n].set(Window::new(base, len));
    WINDOWS_FOUND.store(n + 1, Ordering::Release);
    drop(refused);
    let w = FOUND[n].get()?;
    // The placed textures made before (a texture made from now on counts
    // itself, [`placed`]; one counted twice only makes its page looked at).
    let mut textures = 0;
    for shard in &super::PLACED_TEXTURES {
        let map = shard.lock().unwrap_or_else(|e| e.into_inner());
        for &(address, _) in map.range((w.base as u64, [0; 14])..(w.end() as u64, [0; 14])).map(|(k, _)| k) {
            w.start(address as usize);
            textures += 1;
        }
    }
    tracing::info!(
        base = format_args!("{base:#x}"),
        mb = len >> 20,
        protect = format_args!("{protect:#x}"),
        textures,
        "the title's page window followed (MUD_TEX_FOLLOW_TITLE)"
    );
    Some(w)
}

/// Pages the title has mapped now, in all its page windows.
static MAPPED_NOW: AtomicU64 = AtomicU64::new(0);
/// Unmaps of pages placed textures start in, not yet looked at: the page,
/// the frame of the unmap. And those dropped for want of room.
static PENDING: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// `[at, at + len)` mapped (`mapped`) or unmapped, as the title asks.
fn changed(at: usize, len: usize, mapped: bool) {
    let end = at.saturating_add(len);
    let mut next = at - at % PAGE;
    let frame = crate::frame::current();
    while next < end {
        let Some(w) = window_for(next) else {
            // (Refused for its GiB: the next one.)
            next = ((next >> 30) + 1) << 30;
            continue;
        };
        let Some(first) = w.page(next) else { break };
        let last = (end.min(w.end()) - w.base).div_ceil(PAGE);
        let mut noted: Vec<usize> = Vec::new();
        // (`MUD_TEX_FOLLOW_LEVELS`: every unmapped page, also those no
        // texture starts in: a texture's larger levels lie after its smaller
        // ones, so a lowering or a move unmaps pages inside it, which the look
        // back from the run finds it by.)
        let every = levels_on();
        let delta = w.change(first, last, mapped, |page, starts| {
            if starts > 0 || every {
                noted.push(page);
            }
        });
        if delta >= 0 {
            MAPPED_NOW.fetch_add(delta as u64, Relaxed);
        } else {
            let _ = MAPPED_NOW.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(delta.unsigned_abs())));
        }
        if !noted.is_empty() {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let room = MOST_PENDING.saturating_sub(pending.len());
            DROPPED.fetch_add(noted.len().saturating_sub(room) as u64, Relaxed);
            pending.extend(noted.into_iter().take(room).map(|page| (page, frame)));
        }
        next = w.base + last * PAGE;
    }
}

/// The title's page-mapping copy (`crate::queue`'s `CopyPageMappingsBatchX`)
/// maps (`mapped`) or unmaps `[at, at + len)` of its tiled heap.
pub(crate) fn pages_copied(at: u64, len: u64, mapped: bool) {
    if tracking() && len > 0 {
        changed(at as usize, len as usize, mapped);
    }
}

/// The title's `XMemMapPhysicalPagesScatter` maps a page at `at` (`mapped`:
/// a page number other than 0) or unmaps it (told by `mudskipper_hle`'s xmem,
/// as the title asks, whatever our own mapping does with it).
pub fn title_page_scattered(at: usize, mapped: bool) {
    if tracking() {
        changed(at - at % PAGE, PAGE, mapped);
    }
}

/// A placed texture was made at `address` (`super::texture_at_locked`).
pub(super) fn placed(address: u64) {
    if tracking()
        && let Some(w) = window_of(address as usize)
    {
        w.start(address as usize);
    }
}

/// Whether the title has any page of `[at, at + len)` mapped in a page
/// window; false outside them.
fn any_mapped(at: usize, len: usize) -> bool {
    window_of(at).is_some_and(|w| w.any_mapped(at, len))
}

/// Whether the title has every page of `[at, at + len)` mapped in a page
/// window; false outside them.
fn all_mapped(at: usize, len: usize) -> bool {
    window_of(at).is_some_and(|w| w.all_mapped(at, len))
}

/// `MUD_TEX_FOLLOW_LEVELS` (on by default since 2026-12-13 (the user's fast
/// drive with the memory set: no collapse; the user: make what we have right
/// now default); `0` or `off` turns it off; `MUD_AB` can pick it; with
/// `MUD_TEX_FOLLOW_TITLE` on): copies follow the page map level by level,
/// not by any page.
///
/// In drive D (play-1797040901, 2026-12-12, 02:04:05-35) the title's pool
/// stayed at 3.0-3.3 GB in use while the copies of its placed textures went
/// from 4.9 to 8.0 GB and the card ran out (frames 25 ms to 70-95 ms). The
/// line over the plan let go of 34-117 MB each 5 s, all of small copies: the
/// age sweep passed over copies the title "has mapped" 811,000 times in those
/// 25 s ([`keeps`]: any page of their levels mapped), and 1,548 more copies
/// were found with pages still mapped at an unmap and kept whole (`Partly`).
/// The title moves a texture to new memory and unmaps the old pages, and
/// lowers one in place by unmapping its larger levels' pages; with the
/// pager's 4 KiB slots a texture's first and last pages are mostly shared
/// with its neighbours, which stay. Such a copy was never let go: the page
/// its memory starts in stayed mapped (or, if it went, others did), and the
/// sweep spared it for that page.
///
/// With the switch:
/// - the sweep spares a copy only while every page of its levels is mapped
///   and unchanged since its last use (`super::title_backing`: `Held`);
///   others go by age over the line, as copies outside the page windows do;
/// - an unmap looks also at the textures that start before the unmapped
///   pages and reach into them ([`LOOK_BACK`]), not only those starting in
///   them;
/// - a copy with pages still mapped at an unmap ([`partly`]): made again
///   now without the levels the title let go of where the title views it from
///   a later level (`super::title_excess`: a lowering in place; as
///   `super::shrink_held` does, without its second look a second later,
///   the unmap having been looked at [`DUE_FRAMES`] after it happened); let go
///   where its largest level is not all mapped (the title moved it or dropped
///   it) and no slot shaders pick by index views it any more, or one does but
///   nothing has used the copy for [`STALE_IDLE_MS`] (a stale slot; watched
///   until then, [`Partly::Watch`]); its slots, if any, are made again as for
///   a copy the title released; kept otherwise;
/// - every unmapped page is noted (2026-12-12), not only those a texture
///   starts in, and the look back passes over up to [`BACK_SCAN`] records of
///   textures that no longer reach into the run (drive E: the copies of
///   placed textures peaked at 8.4 GB against 4.7 GB the title had mapped).
fn levels_on() -> bool {
    const LEVELS: &str = "MUD_TEX_FOLLOW_LEVELS";
    if let Some(on) = crate::ab::pick(LEVELS) {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| default_on(std::env::var(LEVELS).ok().as_deref()))
}

/// How far before an unmapped run a texture that reaches into it may start
/// ([`levels_on`]): a 4096x4096 BC7 texture with its levels takes 21 MiB.
const LOOK_BACK: usize = 32 << 20;
/// Textures that reach into an unmapped run taken in each shard of the
/// placed textures, the nearest first.
const BACK_EACH: usize = 4;
/// Records looked at before an unmapped run in each shard to find them: the
/// placed textures are kept for the run, so records of textures that were
/// once at addresses before the run (moved or released since) lie between
/// it and the texture that holds it now (drive E, 2026-12-12: 336,000
/// records; with only the 4 nearest looked at, a large texture's own
/// record was mostly not reached).
const BACK_SCAN: usize = 64;

/// What [`let_go_if_gone`] does with a copy some pages of whose levels the
/// title still has mapped ([`levels_on`]). Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Partly {
    /// The title views it from a later level and let go of the larger ones'
    /// memory: made again without them.
    Shrink,
    /// Its largest level is not all mapped and no slot views it, or one does
    /// but nothing has used it for [`STALE_IDLE_MS`]: let go.
    LetGo,
    /// Its largest level is not all mapped, a slot views it and it was used
    /// lately: looked at again ([`STALE`]).
    Watch,
    /// Kept.
    Keep,
}

/// [`Partly`] of a copy: whether the title let go of its larger levels
/// (`excess`), whether a slot views it, whether its largest level's pages
/// are all mapped, whether nothing has used it for [`STALE_IDLE_MS`]
/// (`idle`). Pure.
///
/// A slot can view the old memory of a texture the title moved or dropped:
/// the title rewrites the views it draws with before it unmaps, but leaves
/// the rest of its heap as it was, so such a slot is stale. On the console
/// it costs nothing; here it kept the copy whole (drive E, 2026-12-12: kept
/// so 120,000 times; the copies of placed textures 8.4 GB at the peak
/// against the title's 4.7 GB mapped). Once nothing uses the copy, it goes;
/// a later use makes it again from the title's memory as it is then, which
/// is what the console's read finds.
fn partly(excess: bool, viewed: bool, largest_mapped: bool, idle: bool) -> Partly {
    if excess {
        Partly::Shrink
    } else if largest_mapped {
        Partly::Keep
    } else if !viewed || idle {
        Partly::LetGo
    } else {
        Partly::Watch
    }
}

/// How long a copy whose largest level the title unmapped, and which a slot
/// still views, must have gone unused to be let go ([`Partly::Watch`]).
const STALE_IDLE_MS: u64 = 1_000;
/// Watched copies are looked at again this often.
const STALE_EVERY_MS: u64 = 500;
/// A watched copy still in use after this long is kept (the title draws
/// with it: its slots are not stale).
const STALE_MOST_MS: u64 = 120_000;
/// The most copies watched at once.
const STALE_MOST: usize = 1 << 16;
/// Copies watched ([`Partly::Watch`]): the placed texture, when first.
static STALE: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
/// Since the start: copies watched, those let go once unused, those kept
/// as in use for [`STALE_MOST_MS`], those dropped from a full watch.
static STALE_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Notes copy `at` as watched ([`Partly::Watch`]), if not already.
fn watch(at: usize, now: u64) {
    let mut stale = STALE.lock().unwrap_or_else(|e| e.into_inner());
    if stale.iter().any(|&(a, _)| a == at) {
        return;
    }
    if stale.len() >= STALE_MOST {
        STALE_COUNTS[3].fetch_add(1, Relaxed);
        return;
    }
    STALE_COUNTS[0].fetch_add(1, Relaxed);
    stale.push((at, now));
}

/// Every [`STALE_EVERY_MS`]: the watched copies looked at again.
fn look_at_watched(now: u64) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let last = LAST.load(Relaxed);
    if now < last + STALE_EVERY_MS || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let watched = std::mem::take(&mut *STALE.lock().unwrap_or_else(|e| e.into_inner()));
    let mut kept = Vec::new();
    for (at, since) in watched {
        match let_go_if_gone(at, now) {
            Look::Watched if now < since + STALE_MOST_MS => kept.push((at, since)),
            Look::Watched => {
                STALE_COUNTS[2].fetch_add(1, Relaxed);
            }
            Look::Freed => {
                STALE_COUNTS[1].fetch_add(1, Relaxed);
            }
            // (Made again without levels, mapped again, released, or looked
            // at again by an unmap: out of the watch.)
            _ => {}
        }
    }
    if !kept.is_empty() {
        STALE.lock().unwrap_or_else(|e| e.into_inner()).extend(kept);
    }
}

/// Whether the sweep spares a copy: `levels` ([`levels_on`]): every page of
/// its levels mapped (`all`) and the title's memory unchanged since its last
/// use (`held`); without it, any page mapped (`any`). Pure.
fn spared(levels: bool, any: bool, all: bool, held: bool) -> bool {
    if levels { all && held } else { any }
}

/// Since the start ([`levels_on`]): copies made again without levels the
/// title let go of at an unmap, the bytes so given back; copies let go as
/// moved or dropped, their bytes; copies with pages mapped kept; textures
/// found reaching into unmapped pages from before them; copies the sweep did
/// not spare for pages not all mapped, and for memory changed since their use.
static LEVELS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// The cells windows of title memory are looked at by
/// (`MUD_WINDOWS_FOLLOW_TITLE`, `crate::shadow`'s `follow`).
pub(crate) const CELL: usize = 1 << 20;

/// Of `[at, at + len)`, if the page map is kept and the range lies wholly in
/// a page window: its [`CELL`]s (on the 1 MiB grid), and how many of them
/// hold a page the title has mapped.
pub(crate) fn cells_mapped(at: usize, len: usize) -> Option<(u32, u32)> {
    if !tracking() || len == 0 {
        return None;
    }
    let w = window_of(at)?;
    let end = at.checked_add(len).filter(|&end| end <= w.end())?;
    Some(w.cells_mapped(at, end))
}

/// The bytes of title memory copy `host` of placed texture `r` holds, from
/// `r`'s address (its levels from `host.base` on, as
/// `super::title_backing` reads them).
fn copy_bytes(r: &Resource, host: &HostTexture) -> Option<u64> {
    super::placed_bytes_from(&r.desc.words(), host.base)
}

/// Since the start: the age sweep passed over a copy the title has mapped
/// ([`keeps`]), and its bytes, each time.
static SPARED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether the sweep keeps copy `host` of `r` whatever its age: the switch
/// on, `r` a placed texture, a page of the levels the copy holds mapped by the
/// title. Not under the commit's floor (`crate::commit::pressed`), and not
/// for copies of less than a page: small textures share 64 KiB pages (the
/// pager's 4 KiB slots, `MUD_PAGER`), and one the title let go of lies on a
/// page others keep mapped; they keep the age sweep, as before.
pub(super) fn keeps(r: &Resource, host: &HostTexture) -> bool {
    if !on() || !r.host.placed.load(Relaxed) || crate::commit::pressed() {
        return false;
    }
    let Some(bytes) = copy_bytes(r, host).filter(|&b| b >= PAGE as u64) else { return false };
    let at = r.data() as usize;
    let any = any_mapped(at, bytes as usize);
    let levels = levels_on();
    let all = levels && any && all_mapped(at, bytes as usize);
    let held = all && super::title_backing(r, host) == crate::vram::Backing::Held;
    let kept = spared(levels, any, all, held);
    if levels && any && !kept {
        LEVELS[if all { 7 } else { 6 }].fetch_add(1, Relaxed);
    }
    if kept {
        SPARED[0].fetch_add(1, Relaxed);
        SPARED[1].fetch_add(host.bytes, Relaxed);
    }
    kept
}

/// Since the start: copies let go at an unmap and their bytes; textures
/// looked at whose copy still has pages mapped (levels the title keeps);
/// looks put off while our own mappings still showed the pages, and those
/// given up; copies made again after being let go here, their bytes, the
/// milliseconds between in all, the longest.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
/// The textures let go of here, and when (ms), until made again.
static FREED_AT: std::sync::LazyLock<Mutex<HashMap<usize, u64>>> = std::sync::LazyLock::new(Default::default);

/// Texture `at`'s copy made again (`bytes`): counted if this let its last
/// one go.
pub(super) fn made_again(at: usize, bytes: u64) {
    if COUNTS[0].load(Relaxed) == 0 {
        return;
    }
    let Some(went) = FREED_AT.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) else { return };
    let ms = crate::host::now_ms().saturating_sub(went);
    COUNTS[5].fetch_add(1, Relaxed);
    COUNTS[6].fetch_add(bytes, Relaxed);
    COUNTS[7].fetch_add(ms, Relaxed);
    COUNTS[8].fetch_max(ms, Relaxed);
}

/// Sorted, distinct page addresses as runs `[start, end)` of whole pages.
fn runs(pages: &[usize]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &page in pages {
        match out.last_mut() {
            Some(run) if run.1 == page => run.1 += PAGE,
            _ => out.push((page, page + PAGE)),
        }
    }
    out
}

/// What [`let_go_if_gone`] did with a texture.
#[derive(Debug, PartialEq, Eq)]
enum Look {
    /// No copy, or not one this follows.
    Nothing,
    /// Let go.
    Freed,
    /// Pages of its levels still mapped.
    Partly,
    /// Pages of its levels still mapped, made again without the levels the
    /// title let go of ([`levels_on`]); the title memory its slots look at
    /// again.
    Shrunk(usize, usize),
    /// Our own mappings still show it: looked at again later.
    Again,
    /// Its largest level unmapped, a slot views it, used lately: watched
    /// ([`Partly::Watch`]).
    Watched,
}

/// Every half tenth of a second at most, on the sweep's thread
/// (`super::let_go_idle`): the textures starting in pages the title unmapped
/// [`DUE_FRAMES`] frames ago or more, their copies let go where none of
/// their levels is mapped any more.
pub(super) fn pass() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !tracking() {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + 50 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let frame = crate::frame::current();
    if on() && levels_on() {
        look_at_watched(now);
    }
    let due: Vec<(usize, u64)> = {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if !on() {
            // (A phase without it: what it would have looked at is not kept.)
            pending.clear();
            STALE.lock().unwrap_or_else(|e| e.into_inner()).clear();
            return;
        }
        let (due, wait): (Vec<_>, Vec<_>) = pending.drain(..).partition(|&(_, at)| at + DUE_FRAMES <= frame);
        *pending = wait;
        due
    };
    if due.is_empty() {
        return;
    }
    // When each page was unmapped first, for looks put off.
    let mut since: HashMap<usize, u64> = HashMap::new();
    for &(page, at) in &due {
        let e = since.entry(page).or_insert(at);
        *e = (*e).min(at);
    }
    // Mapped again since: the title's again.
    let mut pages: Vec<usize> = since.keys().copied().filter(|&page| !any_mapped(page, PAGE)).collect();
    pages.sort_unstable();
    let runs = runs(&pages);
    let mut found: Vec<usize> = Vec::new();
    let back = levels_on();
    for shard in &super::PLACED_TEXTURES {
        let map = shard.lock().unwrap_or_else(|e| e.into_inner());
        for &(start, end) in &runs {
            found.extend(map.range((start as u64, [0; 14])..(end as u64, [0; 14])).map(|(_, &r)| r));
            // (`MUD_TEX_FOLLOW_LEVELS`: and those that start before and reach
            // into it.)
            if back {
                let from = start.saturating_sub(LOOK_BACK) as u64;
                let reaching = map
                    .range((from, [0; 14])..(start as u64, [0; 14]))
                    .rev()
                    .take(BACK_SCAN)
                    .filter(|((at, desc), _)| at + super::placed_bytes(desc).unwrap_or(0) > start as u64)
                    .take(BACK_EACH);
                for (_, &r) in reaching {
                    LEVELS[5].fetch_add(1, Relaxed);
                    found.push(r);
                }
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    let mut again: Vec<(usize, u64)> = Vec::new();
    for at in found {
        match let_go_if_gone(at, now) {
            Look::Partly => {
                COUNTS[2].fetch_add(1, Relaxed);
            }
            Look::Shrunk(start, len) => {
                COUNTS[2].fetch_add(1, Relaxed);
                // Its slots looked at again (as `super::shrink_held` has them).
                crate::descriptor::host::remapped(start, len);
            }
            Look::Again => {
                // SAFETY: placed textures are kept for the run.
                let r = unsafe { &*(at as *const Resource) };
                let page = r.data() as usize - r.data() as usize % PAGE;
                let first = since.get(&page).copied().unwrap_or(frame);
                if first + AGAIN_FRAMES > frame {
                    COUNTS[3].fetch_add(1, Relaxed);
                    again.push((page, first));
                } else {
                    COUNTS[4].fetch_add(1, Relaxed);
                }
            }
            Look::Watched => watch(at, now),
            Look::Freed | Look::Nothing => {}
        }
    }
    if !again.is_empty() {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(again);
    }
}

/// Lets go of the copy of placed texture `at` if the title has none of the
/// pages of its levels mapped and our own mappings agree
/// (`super::title_backing`: `Gone`), as `super::follow_held` lets go of one.
fn let_go_if_gone(at: usize, now: u64) -> Look {
    use crate::vram::Backing;
    // SAFETY: placed textures are kept for the run (nothing releases the
    // resources of `super::PLACED_TEXTURES`).
    let r = unsafe { &*(at as *const Resource) };
    if !super::fills(&r.desc) || !r.host.placed.load(Relaxed) || crate::texture::host_wrote(at) || super::alias_of(at as This).is_some() {
        return Look::Nothing;
    }
    let old = {
        let mut made = r.host.made.lock().unwrap_or_else(|e| e.into_inner());
        let Some((host, _)) = made.as_ref() else { return Look::Nothing };
        if host.tiled.is_some() || host.prefill.lock().is_ok_and(|p| p.is_some()) {
            return Look::Nothing;
        }
        let Some(bytes) = copy_bytes(r, host) else { return Look::Nothing };
        let start = r.data() as usize;
        if any_mapped(start, bytes as usize) {
            if !levels_on() {
                return Look::Partly;
            }
            let excess = super::title_excess(r, host);
            let viewed = crate::descriptor::host::first_viewed(start as u64).is_some();
            // The copy's largest level lies after its smaller ones.
            let smaller = super::placed_bytes_from(&r.desc.words(), host.base + 1).unwrap_or(0).min(bytes);
            let largest_mapped = all_mapped(start + smaller as usize, (bytes - smaller) as usize);
            let idle = crate::host::long_ago(r.host.used.load(Relaxed), STALE_IDLE_MS, 4);
            match partly(excess.is_some(), viewed, largest_mapped, idle) {
                Partly::Keep => {
                    LEVELS[4].fetch_add(1, Relaxed);
                    return Look::Partly;
                }
                Partly::Watch => return Look::Watched,
                Partly::Shrink => {
                    let (Some((base, without)), Some(old)) = (excess, made.take()) else { return Look::Partly };
                    LEVELS[0].fetch_add(1, Relaxed);
                    LEVELS[1].fetch_add(old.0.bytes.saturating_sub(without), Relaxed);
                    crate::vram::SHRUNK[0].fetch_add(1, Relaxed);
                    crate::vram::SHRUNK[1].fetch_add(old.0.bytes.saturating_sub(without), Relaxed);
                    // As `super::shrink_held` replaces one, under the lock.
                    crate::texture::unstage(at as This);
                    r.host.wanted.store(base, Relaxed);
                    r.host.grown.store(true, Relaxed);
                    *r.host.replaced.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::downgrade(&old.0));
                    super::unpin::noted(&old.0, super::unpin::REPLACED);
                    super::REPLACED.lock().unwrap_or_else(|e| e.into_inner()).push((crate::host::moment(), old));
                    let len = super::footprint(&r.desc).map_or(1, |f| f.size);
                    return Look::Shrunk(start, len as usize);
                }
                Partly::LetGo => {
                    LEVELS[2].fetch_add(1, Relaxed);
                    LEVELS[3].fetch_add(host.bytes, Relaxed);
                }
            }
        } else if super::title_backing(r, host) != Backing::Gone {
            return Look::Again;
        }
        // Under the lock, as in `super::let_go_idle`: the next use must not
        // find the staging state of the copy let go.
        crate::texture::unstage(at as This);
        r.host.wanted.store(u32::MAX, Relaxed);
        made.take()
    };
    let Some((host, _)) = old else { return Look::Nothing };
    r.host.gone.store(true, Relaxed);
    // Its slots made due and shown the copy until made again, as for a
    // texture the title released.
    super::unpin::noted(&host, super::unpin::RELEASED);
    COUNTS[0].fetch_add(1, Relaxed);
    COUNTS[1].fetch_add(host.bytes, Relaxed);
    {
        let mut freed = FREED_AT.lock().unwrap_or_else(|e| e.into_inner());
        // (Bounded: one never made again is forgotten with the rest.)
        if freed.len() >= 1 << 18 {
            freed.clear();
        }
        freed.insert(at, now);
    }
    crate::host::retire(host);
    Look::Freed
}

/// The line said with the title streaming probe's, every 5 s
/// (`mudskipper_hle`'s title_stream): the title's texture level pool in use
/// (`used` of `limit` bytes) against the blocks of textures, and what this
/// did, with the switch on or off.
pub fn title_pool_line(used: u64, limit: u64) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let u = crate::pool::usage();
    let blocks = u.bytes();
    let c: [u64; 9] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let pages = MAPPED_NOW.load(Relaxed);
    format!(
        "texture copies against the title's page map (MUD_TEX_FOLLOW_TITLE {}): the title's texture level pool {:.0} MB in use of {:.0}; \
         blocks of textures {:.0} MB ({:.2} times the pool's use; {:.0} MB of copies in them, {:.0} MB of holes); pages the title \
         has mapped in its page windows {} ({:.0} MB, {} windows followed{}); since the start: copies let go as the title unmapped \
         their memory {} ({:.0} MB), made again {} ({:.0} MB) {} ms after on average and {} ms at most; textures whose copy still \
         had levels mapped at an unmap {}; looks put off while our mappings still showed the pages {} (given up {}); unmaps \
         waiting {} (dropped {}); copies the title has mapped that the age sweep passed over {} times ({:.0} MB){}{}",
        if on() { "on" } else if tracking() { "off now" } else { "off" },
        mb(used),
        mb(limit),
        mb(blocks),
        blocks as f64 / used.max(1) as f64,
        mb(u.live),
        mb(u.holes),
        pages,
        mb(pages * PAGE as u64),
        WINDOWS_FOUND.load(Relaxed),
        if tracking() { "" } else { ", not kept" },
        c[0],
        mb(c[1]),
        c[5],
        mb(c[6]),
        c[7] / c[5].max(1),
        c[8],
        c[2],
        c[3],
        c[4],
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).len(),
        DROPPED.load(Relaxed),
        SPARED[0].load(Relaxed),
        mb(SPARED[1].load(Relaxed)),
        levels_line(),
        crate::shadow::follow::line(),
    )
}

/// [`title_pool_line`]'s part for [`levels_on`] (empty without it).
fn levels_line() -> String {
    if !levels_on() {
        return String::new();
    }
    let l: [u64; 8] = std::array::from_fn(|i| LEVELS[i].load(Relaxed));
    let w: [u64; 4] = std::array::from_fn(|i| STALE_COUNTS[i].load(Relaxed));
    format!(
        "; level by level (MUD_TEX_FOLLOW_LEVELS on): at unmaps, copies made again without the levels the title let go of {} ({} MB          given back), let go as moved or dropped (their largest level not all mapped, no slot views them or none used them for {} ms) {} ({} MB), kept with          pages mapped {}, textures found reaching into the unmapped pages from before them {}; watched while a slot used them: {} (let go once unused {}, kept as in use for {} s {}, not watched for a full watch {}, watched now {}); the age sweep did not spare copies with          pages not all mapped {} times, with their memory changed since their use {} times",
        l[0],
        l[1] >> 20,
        STALE_IDLE_MS,
        l[2],
        l[3] >> 20,
        l[4],
        l[5],
        w[0],
        w[1],
        STALE_MOST_MS / 1000,
        w[2],
        w[3],
        STALE.lock().unwrap_or_else(|e| e.into_inner()).len(),
        l[6],
        l[7],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_unless_zero_or_off() {
        // The page map, its levels and the windows' half
        // (MUD_TEX_FOLLOW_TITLE, MUD_TEX_FOLLOW_LEVELS,
        // MUD_WINDOWS_FOLLOW_TITLE): on by default since 2026-12-13 (the
        // user's fast drive with the memory set: no collapse; the user: make
        // what we have right now default).
        assert!(default_on(None) && default_on(Some("1")) && default_on(Some(" 2 ")) && default_on(Some(" ")));
        assert!(!default_on(Some("0")) && !default_on(Some(" off ")));
    }

    #[test]
    fn a_window_follows_maps_and_unmaps_by_page() {
        let base = 0x7_0000_0000;
        let w = Window::new(base, 4 << 20);
        assert_eq!(w.pages, 64);
        assert!(!w.any_mapped(base, PAGE) && !w.any_mapped(base - PAGE, PAGE), "outside: never");
        assert_eq!(w.change(2, 6, true, |_, _| panic!("nothing unmapped")), 4);
        // Mapped again: no change.
        assert_eq!(w.change(2, 3, true, |_, _| panic!("nothing unmapped")), 0);
        assert!(w.any_mapped(base + 2 * PAGE + 100, 16) && w.any_mapped(base, 3 * PAGE) && !w.any_mapped(base, 2 * PAGE));
        assert!(w.any_mapped(base + 5 * PAGE, 1) && !w.any_mapped(base + 6 * PAGE, 10 * PAGE));
        // Two small textures share page 3, one starts in page 5.
        w.start(base + 3 * PAGE + 0x1000);
        w.start(base + 3 * PAGE + 0x8000);
        w.start(base + 5 * PAGE);
        w.start(base + (64 << 20));
        let mut unmapped = Vec::new();
        assert_eq!(w.change(0, 8, false, |page, starts| unmapped.push((page, starts))), -4);
        assert_eq!(unmapped, vec![(base + 2 * PAGE, 0), (base + 3 * PAGE, 2), (base + 4 * PAGE, 0), (base + 5 * PAGE, 1)]);
        assert!(!w.any_mapped(base, 64 * PAGE));
        // Past the window's end: clipped.
        assert_eq!(w.change(60, 200, true, |_, _| {}), 4);
        assert!(w.any_mapped(base + 63 * PAGE, PAGE) && !w.any_mapped(base + 64 * PAGE, PAGE));
    }

    /// `MUD_TEX_FOLLOW_LEVELS`: a range is all mapped only if every page of
    /// it is, inside the window.
    #[test]
    fn all_of_a_range_is_mapped_only_page_by_page() {
        let base = 0x8_0000_0000;
        let w = Window::new(base, 1 << 20);
        w.change(0, 4, true, |_, _| {});
        assert!(w.all_mapped(base, 4 * PAGE) && w.all_mapped(base + 100, 3 * PAGE));
        assert!(!w.all_mapped(base, 4 * PAGE + 1), "a byte into page 4");
        assert!(w.all_mapped(base + 3 * PAGE, 0), "an empty range: its page");
        w.change(2, 3, false, |_, _| {});
        assert!(!w.all_mapped(base, 4 * PAGE) && w.any_mapped(base, 4 * PAGE));
        assert!(w.all_mapped(base + 3 * PAGE, PAGE));
        assert!(!w.all_mapped(base + 15 * PAGE, 2 * PAGE), "past the window");
        assert!(!w.all_mapped(base - PAGE, PAGE), "before it");
    }

    /// `MUD_TEX_FOLLOW_LEVELS`: what an unmap does with a copy that still has
    /// pages mapped, and what the age sweep spares.
    #[test]
    fn a_copy_with_pages_left_is_cut_let_go_or_kept() {
        // Lowered in place (viewed from a later level, the larger ones'
        // memory let go): cut, whatever else holds.
        for idle in [false, true] {
            assert_eq!(partly(true, true, false, idle), Partly::Shrink);
            assert_eq!(partly(true, false, false, idle), Partly::Shrink);
            // Moved or dropped: no slot views it, its largest level not all
            // there.
            assert_eq!(partly(false, false, false, idle), Partly::LetGo);
            // Its largest level all mapped (a neighbour's pages went): kept.
            assert_eq!(partly(false, false, true, idle), Partly::Keep);
            assert_eq!(partly(false, true, true, idle), Partly::Keep);
        }
        // A slot still views it, its largest level gone: watched while used
        // lately (the slot may be the title's live one), let go once unused
        // (a stale slot).
        assert_eq!(partly(false, true, false, false), Partly::Watch);
        assert_eq!(partly(false, true, false, true), Partly::LetGo);
        // Without the switch: any page mapped spares it. With it: all of
        // them, and unchanged.
        assert!(spared(false, true, false, false));
        assert!(!spared(false, false, false, false));
        assert!(spared(true, true, true, true));
        assert!(!spared(true, true, false, false), "pages not all mapped");
        assert!(!spared(true, true, true, false), "changed since its use");
    }

    #[test]
    fn the_last_page_of_a_range_counts() {
        let base = 0x9_0000_0000;
        let w = Window::new(base, 1 << 20);
        w.change(15, 16, true, |_, _| {});
        // A texture of one page and some bytes reaches page 15.
        assert!(w.any_mapped(base + 14 * PAGE + 0x100, PAGE));
        assert!(!w.any_mapped(base + 13 * PAGE, PAGE));
    }

    #[test]
    fn windows_are_looked_at_by_cells_of_a_mib() {
        let base = 0x6_0000_0000;
        let w = Window::new(base, 64 << 20);
        // A page in the second MiB, and one in the fourth.
        w.change(17, 18, true, |_, _| {});
        w.change(63, 64, true, |_, _| {});
        assert_eq!(w.cells_mapped(base, base + (4 << 20)), (4, 2));
        assert_eq!(w.cells_mapped(base + (2 << 20), base + (3 << 20)), (1, 0));
        // A window not on the grid: its cells are the grid's it meets.
        assert_eq!(w.cells_mapped(base + 0x8_0000, base + 0x18_0000), (2, 1));
        assert_eq!(w.cells_mapped(base + 0x8_0000, base + 0x10_0000), (1, 0));
    }

    #[test]
    fn unmapped_pages_make_runs() {
        assert_eq!(runs(&[]), vec![]);
        assert_eq!(runs(&[0x10000, 0x20000, 0x30000, 0x50000]), vec![(0x10000, 0x40000), (0x50000, 0x60000)]);
    }

    #[test]
    fn a_window_counts_starts_to_a_ceiling() {
        let w = Window::new(0x5_0000_0000, PAGE);
        for _ in 0..70_000 {
            w.start(0x5_0000_0000);
        }
        assert_eq!(w.starts[0].load(Relaxed), u16::MAX);
    }
}
