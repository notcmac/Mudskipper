//! Speed item A2, `MUD_ASK_COLD=<frames>` (off by default; `1`: on at
//! [`AFTER`] frames; another number that many, 2 at least; `MUD_AB` can pick
//! it, on at the number given): renderer port 1's quiet blocks
//! (`MUD_TWIN_COLD`, `crate::port::twin`) for all the write-watched title
//! memory the kernel is asked about.
//!
//! Why: before each submission the line asks the kernel which pages of the
//! title's memory were written ([`super::ask_once`]). Measured on
//! 2026-12-11: 355-380 kernel calls a frame walked about 1.55 GB and found
//! about 16 MB written (some 4,000 pages): 99% of what was walked had not
//! changed. That walking cost the line about 2.5 ms a frame (its "asking
//! ahead") and 12.5-14 ms of thread time on all threads, beside the game's.
//!
//! What it does: every 64 KiB block of title memory the kernel is asked about
//! has a state here ([`TABLE`]). A submission's asking (`counted`:
//! [`super::ask_run`] and the ranges [`super::ask_rest`] asks alone) counts
//! a block that it walked and found unwritten one frame quieter (at most
//! once a frame); any asking that finds a page of a block written makes it
//! quiet for no frame. A block quiet for `<frames>` frames is made read-only
//! when a submission's asking plans its walk (its exact protection noted
//! first, write-combined included, and given back exactly), **cold**, and no
//! kernel asking walks it any more ([`plan`], [`walk_runs`]): a cold block
//! counts as unwritten, and the asking answers for its whole range as before.
//!
//! Why nothing is lost. A cold block cannot be written without its
//! protection given back first: a write of the title's or ours faults, and
//! the handler (`super::install`, after the twin's) opens the block and has
//! the write made again ([`fault`]); a write of the kernel's (a file read,
//! which would fail on a read-only page, not fault) is told before it begins
//! ([`kernel_writes`], from `super::kernel_writing` and `super::writing`) and
//! opens it first; the runtime's changes of what title memory is (freed,
//! decommitted, committed again, mapped, unmapped) are told before or right
//! after them and forget the blocks there ([`forget`]). A block is made hot
//! before its protection is given back, so an asking that saw it cold saw it
//! so before any write could land; and the kernel's write watch goes on under
//! the protection (measured for the twin, 2026-12-11), so the next asking,
//! which walks the block again, names the page. A block is made cold only
//! when the asking that does so walks it after the protection is set: a write
//! from before is found by that asking. The blocks being made cold are
//! walked as hot ones until they are ([`SETTLING`]).
//!
//! An asking cut into several runs does not reset the kernel's notes as it
//! walks: if one run were refused after another was walked and reset, what
//! that one found would be lost with the refused answer. It walks them all,
//! and only when the kernel answered for every run are the pages found reset
//! ([`walk_runs`], as `MUD_ASK_NORESET` does). A refused run fails the whole
//! asking, as the one call would have failed; and every block left out is
//! write-watched private memory known unwritten, so an asking that succeeds
//! is exact even where its one call would have been refused.
//!
//! Left out (never made cold): renderer port 1's private graphics heap (the
//! twin's region, `MUD_TWIN_COLD`'s own), the blocks the view guards (port 6)
//! hold or know as views, GPU-only memory, the pager's arena, and every block
//! that is not wholly committed private memory, read-write (with no modifier
//! but write-combined or uncached): views and the runtime's table's pages
//! among them.
//!
//! Routes by which the kernel writes title memory (checked 2026-12-11, risk
//! 1): the HLE's `ReadFile`, `ReadFileEx`, `ReadFileScatter` (per page),
//! `DeviceIoControl`'s output, `fread`, `recv`, `recvfrom`, and DirectStorage
//! into an address (`kernel_writing` held around the read; its retries
//! through `kernel_will_write`) all tell first. DirectStorage into physical
//! pages writes through views of the runtime's own (not write-watched, never
//! cold). The write-combined heap committed on demand (`MUD_WC_DEMAND`, on by
//! default) commits and decommits its pages with no notice: it now tells
//! [`super::title_memory_recommitting`] first (a commit sets the protection
//! of pages already committed, which would leave a cold block writable). An
//! asynchronous call's `OVERLAPPED`, which the kernel writes at completion
//! after the call returned, is opened at the call and kept from going cold
//! for a second ([`super::kernel_will_complete`], the HLE's file calls). Not
//! covered, as for the twin and the view guards: the title's own
//! `VirtualProtect` and `VirtualQuery` of its memory and `kernel32`'s
//! `VirtualAlloc`, which the HLE does not take (its `XMemVirtualAlloc` and
//! `VirtualFree` tell), and a socket address `recvfrom` fills.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_NOCACHE, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualProtect,
    VirtualQuery,
};

use super::{KERNEL_PAGE, PAGE};

/// Frames of a block quiet before it goes cold by default (`MUD_ASK_COLD=1`):
/// about a second. The twin's 480 syncs (some 60 frames) gave 0.1 faults a
/// frame; at 16 syncs blocks churned (88 a frame faulted back). Keeping a
/// block walked costs about 0.06 µs an asking; a fault some 30 µs.
const AFTER: u32 = 60;

/// Cold blocks between two runs to walk, as few as this, are walked too: a
/// call to the kernel costs about as much as walking 1 MiB (as the twin's).
const GAP: usize = 16;

/// A block's state: cold (read-only by our hand), its protection before in
/// the low 16 bits.
const COLD: u32 = 1 << 31;
/// With [`COLD`]: being made read-only now (under [`LOCK`]); walked as a hot
/// block, opened before a write as a cold one.
const SETTLING: u32 = 1 << 30;
/// Hot: the block was cold once (a fault there may find it opened by another
/// thread a moment before).
const WAS_COLD: u32 = 1 << 30;
/// Hot: the frame of its last change, in bits 16 to 29, and its quiet frames
/// below.
const FRAME_SHIFT: u32 = 16;
const FRAME_MASK: u32 = (1 << 14) - 1;
const QUIET_MOST: u32 = 0xffff;
const PROTECT_MASK: u32 = 0xffff;

/// Blocks of a piece of the table: 4 GiB.
const PIECE_BLOCKS: usize = 1 << 16;
/// Pieces: 128 TiB, what a process has.
const PIECES: usize = 1 << 15;
const BLOCKS_MOST: usize = PIECES * PIECE_BLOCKS;

/// Each block's state, by piece; a piece is made when a submission's asking
/// first walks one of its blocks, and never freed.
struct Table([AtomicPtr<AtomicU32>; PIECES]);

static TABLE: Table = Table([const { AtomicPtr::new(std::ptr::null_mut()) }; PIECES]);

impl Table {
    fn piece(&self, piece: usize) -> Option<&'static [AtomicU32]> {
        let at = self.0.get(piece)?.load(Ordering::Acquire);
        // SAFETY: null, or a piece of `PIECE_BLOCKS` states made by `make`,
        // which is never freed.
        (!at.is_null()).then(|| unsafe { std::slice::from_raw_parts(at, PIECE_BLOCKS) })
    }

    fn get(&self, block: usize) -> Option<&'static AtomicU32> {
        self.piece(block / PIECE_BLOCKS).map(|states| &states[block % PIECE_BLOCKS])
    }

    fn make(&self, block: usize) -> Option<&'static AtomicU32> {
        let place = self.0.get(block / PIECE_BLOCKS)?;
        if place.load(Ordering::Acquire).is_null() {
            let piece: Box<[AtomicU32]> = (0..PIECE_BLOCKS).map(|_| AtomicU32::new(0)).collect();
            let piece = Box::into_raw(piece).cast::<AtomicU32>();
            if place.compare_exchange(std::ptr::null_mut(), piece, Ordering::AcqRel, Ordering::Acquire).is_err() {
                // SAFETY: made just now, and another thread's is there.
                drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(piece, PIECE_BLOCKS)) });
            }
            USED.store(true, Ordering::SeqCst);
        }
        self.get(block)
    }
}

/// `f(block, state)` for each block of `[first, last)` whose piece is made.
fn each(first: usize, last: usize, mut f: impl FnMut(usize, &'static AtomicU32)) {
    let last = last.min(BLOCKS_MOST);
    let mut block = first;
    while block < last {
        let piece = block / PIECE_BLOCKS;
        let until = ((piece + 1) * PIECE_BLOCKS).min(last);
        if let Some(states) = TABLE.piece(piece) {
            for b in block..until {
                f(b, &states[b % PIECE_BLOCKS]);
            }
        }
        block = until;
    }
}

/// Held while a block goes cold or is opened, with its protection changed
/// under it. Nothing holding it writes title memory or waits for another
/// lock but the kernel's writes' list (`super::kernel_left_alone_in`).
static LOCK: Mutex<()> = Mutex::new(());
/// A piece of the table was made (a quick look for the hot paths).
static USED: AtomicBool = AtomicBool::new(false);
/// A block was ever made cold (a quick look for the fault handler).
static ANY_COLD: AtomicBool = AtomicBool::new(false);
/// Blocks cold now, and of them write-combined.
static COUNT: AtomicUsize = AtomicUsize::new(0);
static COUNT_WC: AtomicUsize = AtomicUsize::new(0);
/// The switch was on at a planning (its going off opens every block once).
static WAS_ON: AtomicBool = AtomicBool::new(false);

/// Since the last line, by the names below.
static STATS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// Askings walked in part, KiB left out, the runs they walked, the resets
/// of the pages found after an asking of several runs (kernel calls).
const S_ASKINGS: usize = 0;
const S_SKIPPED_KIB: usize = 1;
const S_RUNS: usize = 2;
const S_RESETS: usize = 3;
/// Blocks made cold.
const S_COOLED: usize = 4;
/// Blocks opened by a write's fault, our handler's nanoseconds for them,
/// faults on a block another thread had opened.
const S_FAULTS: usize = 5;
const S_FAULT_NS: usize = 6;
const S_FAULT_FOUND_OPEN: usize = 7;
/// Blocks opened for a write of the kernel's or ours, as title memory changed
/// (freed, mapped, committed again), after an asking that failed, and as the
/// switch went off.
const S_WRITES: usize = 8;
const S_CHANGED: usize = 9;
const S_UNDONE: usize = 10;
const S_OFF: usize = 11;
/// Protections refused; found changed by another hand (left as found);
/// blocks found unfit to go cold (another protection, not private, not all
/// committed); askings of several runs refused (nothing reset).
const S_REFUSED: usize = 12;
const S_NOT_OURS: usize = 13;
const S_UNFIT: usize = 14;
const S_FAILED: usize = 15;

fn add(what: usize, n: u64) {
    STATS[what].fetch_add(n, Ordering::Relaxed);
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The frames a block must be quiet before it goes cold; 0: off.
fn after_set() -> u32 {
    static SET: std::sync::OnceLock<(u32, Option<u32>)> = std::sync::OnceLock::new();
    let (set, bit) = *SET.get_or_init(|| (after_of(std::env::var("MUD_ASK_COLD").ok().as_deref()), crate::ab::bit("MUD_ASK_COLD")));
    match bit {
        Some(bit) if crate::ab::on(bit) => {
            if set == 0 {
                AFTER
            } else {
                set
            }
        }
        Some(_) => 0,
        None => set,
    }
}

/// [`after_set`] as set: unset, `0` or not a number off (0); `1` [`AFTER`];
/// another number that many frames (2 at least).
fn after_of(value: Option<&str>) -> u32 {
    match value.map(str::trim).map(str::parse::<u32>) {
        None | Some(Err(_)) | Some(Ok(0)) => 0,
        Some(Ok(1)) => AFTER,
        Some(Ok(n)) => n.max(2),
    }
}

#[cfg(test)]
thread_local! {
    /// [`after_set`] for this thread's askings (the switch as a test sets it).
    static AFTER_IN_TEST: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// The frame this thread's askings and openings see.
    static FRAME_IN_TEST: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

fn frame() -> u64 {
    #[cfg(test)]
    if let Some(frame) = FRAME_IN_TEST.get() {
        return frame;
    }
    crate::frame::current()
}

fn hot(was_cold: bool, frame: u64, quiet: u32) -> u32 {
    (if was_cold { WAS_COLD } else { 0 }) | (((frame as u32) & FRAME_MASK) << FRAME_SHIFT) | quiet.min(QUIET_MOST)
}

fn is_cold(state: u32) -> bool {
    state & COLD != 0
}

/// Left out of a walk: cold, and not settling.
fn skipped(state: u32) -> bool {
    state & (COLD | SETTLING) == COLD
}

fn was_cold(state: u32) -> bool {
    state & (COLD | WAS_COLD) != 0
}

fn quiet(state: u32) -> u32 {
    state & QUIET_MOST
}

fn frame_bits(state: u32) -> u32 {
    (state >> FRAME_SHIFT) & FRAME_MASK
}

/// The protection a cold block has: as before, read-only (write-combined or
/// uncached as it was).
fn cold_protect(protect: u32) -> u32 {
    (protect & !0xff) | PAGE_READONLY
}

/// Whether memory of this kind may go cold: committed private memory,
/// read-write, with no modifier but write-combined or uncached.
fn fit(info: &MEMORY_BASIC_INFORMATION) -> bool {
    info.State == MEM_COMMIT
        && info.Type == MEM_PRIVATE
        && (info.Protect & 0xff) == PAGE_READWRITE
        && (info.Protect & !0xff & !(PAGE_NOCACHE | PAGE_WRITECOMBINE)) == 0
}

fn query(at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) } != 0).then_some(info)
}

/// Whether `at` is committed memory that can be written now (write-combined
/// or uncached too).
fn writable_now(at: usize) -> bool {
    query(at).is_some_and(|info| info.State == MEM_COMMIT && (info.Protect & 0xff) == PAGE_READWRITE)
}

/// Never made cold: the twin's region (its own cold blocks), what the view
/// guards hold or know as views, GPU-only memory, the pager's arena.
fn excluded(block: usize) -> bool {
    let (at, end) = (block * PAGE, (block + 1) * PAGE);
    crate::port::twin::private_heap().is_some_and(|(start, stop)| at < stop && start < end)
        || super::PROTECTED.any(block, block + 1)
        || super::VIEWS.any(block, block + 1)
        || super::PUBLISHED.any(block, block + 1)
        || super::gpu_only(at, end)
        || crate::arena::meets(at, PAGE)
}

/// What a kernel asking of pages `[first, last)` walks ([`plan`]).
pub(super) struct Walk {
    /// The runs to walk; `None`: all of it, as before.
    runs: Option<Vec<(usize, usize)>>,
    /// Blocks its planning made cold: opened again if the asking fails.
    cooled: Vec<(usize, usize)>,
    /// A submission's asking, with the switch on: what it walks is counted.
    counted: bool,
}

impl Walk {
    pub(super) fn runs(&self) -> Option<&[(usize, usize)]> {
        self.runs.as_deref()
    }
}

/// Before a kernel asking of pages `[first, last)`: what it walks (every
/// block that is not cold, runs closer than [`GAP`] joined; `None`, all of
/// it, with none cold there or the switch off). With `counted` (a
/// submission's asking), the blocks quiet long enough are made cold first,
/// and walked by this asking once more (what came before their protection).
pub(super) fn plan(first: usize, last: usize, counted: bool) -> Walk {
    let set = after_set();
    #[cfg(test)]
    let after = AFTER_IN_TEST.get().map_or(set, |n| n.max(1));
    #[cfg(not(test))]
    let after = set;
    if set > 0 {
        if !WAS_ON.load(Ordering::Relaxed) {
            WAS_ON.store(true, Ordering::Relaxed);
        }
    } else if counted && WAS_ON.load(Ordering::Relaxed) && WAS_ON.swap(false, Ordering::Relaxed) {
        // Gone off (`MUD_AB`): every cold block opened, once.
        open_all();
    }
    let mut walk = Walk { runs: None, cooled: Vec::new(), counted: counted && after > 0 && first < last };
    if after == 0 || first >= last {
        return walk;
    }
    // (From the blocks as they are before any is made cold here.)
    if COUNT.load(Ordering::SeqCst) > 0 {
        walk.runs = hot_runs(first, last);
    }
    if walk.counted {
        walk.cooled = cool(first, last, after);
    }
    walk
}

/// The runs of `[first, last)` to walk, if a block there is cold.
fn hot_runs(first: usize, last: usize) -> Option<Vec<(usize, usize)>> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut any = false;
    let mut walk = |from: usize, to: usize| match runs.last_mut() {
        Some((_, end)) if from - *end <= GAP => *end = to,
        _ => runs.push((from, to)),
    };
    let mut block = first;
    while block < last {
        let piece = block / PIECE_BLOCKS;
        let until = ((piece + 1) * PIECE_BLOCKS).min(last);
        match TABLE.piece(piece) {
            None => walk(block, until),
            Some(states) => {
                for b in block..until {
                    if skipped(states[b % PIECE_BLOCKS].load(Ordering::SeqCst)) {
                        any = true;
                    } else {
                        walk(b, b + 1);
                    }
                }
            }
        }
        block = until;
    }
    any.then_some(runs)
}

/// The kernel asked about `runs` (in order, apart) with `ask(first, last,
/// defer)` (`defer`: its notes not reset yet): one run asked as before; of
/// several, all walked and then the pages found reset, or none if the kernel
/// refuses one (as it would have refused the one call). No run: nothing to
/// ask, all of it cold.
pub(super) fn walk_runs(
    runs: &[(usize, usize)],
    ask: impl Fn(usize, usize, bool) -> Option<Vec<(usize, u16)>>,
) -> Option<Vec<(usize, u16)>> {
    match runs {
        [] => Some(Vec::new()),
        &[(first, last)] => ask(first, last, false),
        _ => {
            let mut pages = Vec::new();
            for &(first, last) in runs {
                match ask(first, last, true) {
                    Some(found) => pages.extend(found),
                    None => {
                        add(S_FAILED, 1);
                        return None;
                    }
                }
            }
            reset(&pages);
            Some(pages)
        }
    }
}

/// The kernel's notes of the 4 KiB pages named in `pages` (in order) reset,
/// a run of neighbours a call.
fn reset(pages: &[(usize, u16)]) {
    let found: Vec<usize> = pages
        .iter()
        .flat_map(|&(page, parts)| (0..PAGE / KERNEL_PAGE).filter(move |part| (parts >> part) & 1 != 0).map(move |part| page * PAGE + part * KERNEL_PAGE))
        .collect();
    let calls = found.iter().enumerate().filter(|&(i, &at)| i == 0 || found[i - 1] + KERNEL_PAGE != at).count();
    add(S_RESETS, calls as u64);
    super::reset_found(&found);
}

/// After a kernel asking of `[first, last)` planned as `walk`: `answer`, the
/// pages found written and their parts (`None`: refused). A block found
/// written is quiet for no frame; with a submission's asking, each block it
/// walked and found unwritten is a frame quieter. Refused, the blocks its
/// planning made cold are opened again.
pub(super) fn asked(first: usize, last: usize, walk: &Walk, answer: Option<&[(usize, u16)]>) {
    let Some(pages) = answer else {
        if !walk.cooled.is_empty() {
            let _held = lock();
            for &(from, to) in &walk.cooled {
                open_held(from, to, Why::Undone);
            }
        }
        return;
    };
    if let Some(runs) = &walk.runs {
        let walked: usize = runs.iter().map(|r| r.1 - r.0).sum();
        add(S_ASKINGS, 1);
        add(S_SKIPPED_KIB, ((last - first).saturating_sub(walked) * (PAGE >> 10)) as u64);
        add(S_RUNS, runs.len() as u64);
    }
    if !walk.counted && !USED.load(Ordering::Acquire) {
        return;
    }
    let now = frame();
    for &(page, _) in pages {
        if let Some(state) = TABLE.get(page) {
            let s = state.load(Ordering::Acquire);
            let next = hot(was_cold(s), now, 0);
            if !is_cold(s) && next != s {
                let _ = state.compare_exchange(s, next, Ordering::AcqRel, Ordering::Acquire);
            }
        }
    }
    if !walk.counted {
        return;
    }
    let mut found = pages.iter().map(|p| p.0).peekable();
    let mut quieter = |block: usize| {
        while found.peek().is_some_and(|&page| page < block) {
            found.next();
        }
        if found.peek() == Some(&block) {
            return;
        }
        let Some(state) = TABLE.make(block) else {
            return;
        };
        let s = state.load(Ordering::Acquire);
        // (Once a frame at most.)
        if is_cold(s) || frame_bits(s) == ((now as u32) & FRAME_MASK) {
            return;
        }
        let _ = state.compare_exchange(s, hot(was_cold(s), now, quiet(s) + 1), Ordering::AcqRel, Ordering::Acquire);
    };
    match &walk.runs {
        None => (first..last).for_each(&mut quieter),
        Some(runs) => runs.iter().for_each(|&(from, to)| (from..to).for_each(&mut quieter)),
    }
}

/// The blocks of `[first, last)` quiet for `after` frames made cold, those
/// that may be; the runs made so.
fn cool(first: usize, last: usize, after: u32) -> Vec<(usize, usize)> {
    let now = frame();
    // (Looked at without the lock: what the exclusions look at takes locks
    // of its own.)
    let mut ready: Vec<(usize, usize)> = Vec::new();
    each(first, last, |block, state| {
        let s = state.load(Ordering::Acquire);
        if is_cold(s) || quiet(s) < after {
            return;
        }
        if excluded(block) {
            // Looked at again `after` frames from now.
            let _ = state.compare_exchange(s, hot(was_cold(s), now, 0), Ordering::AcqRel, Ordering::Acquire);
            return;
        }
        match ready.last_mut() {
            Some((_, end)) if *end == block => *end = block + 1,
            _ => ready.push((block, block + 1)),
        }
    });
    if ready.is_empty() {
        return Vec::new();
    }
    let mut cooled = Vec::new();
    let _held = lock();
    for (from, to) in ready {
        cool_run(from, to, after, now, &mut cooled);
    }
    cooled
}

/// With [`LOCK`] held: the blocks of `[from, to)` made cold where the
/// memory is fit for it and they are still quiet.
fn cool_run(from: usize, to: usize, after: u32, now: u64, cooled: &mut Vec<(usize, usize)>) {
    let mut at = from;
    while at < to {
        let Some(info) = query(at * PAGE) else {
            unfit(at, at + 1, now);
            at += 1;
            continue;
        };
        // Whole blocks of one kind of memory.
        let end = ((info.BaseAddress as usize).saturating_add(info.RegionSize) / PAGE).min(to);
        if end <= at || !fit(&info) {
            let past = end.max(at + 1);
            unfit(at, past, now);
            at = past;
            continue;
        }
        let protect = info.Protect;
        // Claimed by a change of each state: a write that notes its blocks
        // after this finds them settling and waits for the lock
        // ([`kernel_writes`]); one that noted them before made them quiet
        // for no frame, and they are not claimed.
        let mut claimed: Vec<(usize, usize)> = Vec::new();
        for block in at..end {
            let Some(state) = TABLE.get(block) else {
                continue;
            };
            let s = state.load(Ordering::SeqCst);
            if is_cold(s) || quiet(s) < after {
                continue;
            }
            if state.compare_exchange(s, COLD | SETTLING | protect, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                match claimed.last_mut() {
                    Some((_, e)) if *e == block => *e = block + 1,
                    _ => claimed.push((block, block + 1)),
                }
            }
        }
        // (The kernel's writes under way, `kernel_writing`, noted before
        // their blocks are looked at: left alone, as the twin does.)
        let busy = super::kernel_left_alone_in(at, end);
        // (Before the protection: a write that faults after it finds the
        // handler looking.)
        ANY_COLD.store(true, Ordering::SeqCst);
        for (a, b) in claimed {
            let mut x = a;
            while x < b {
                let in_busy = |block: usize| busy.iter().any(|&(p, q)| (p..q).contains(&block));
                let mut y = x + 1;
                while y < b && in_busy(y) == in_busy(x) {
                    y += 1;
                }
                if in_busy(x) {
                    settle_hot(x, y, now);
                } else {
                    protect_run(x, y, protect, now, cooled);
                }
                x = y;
            }
        }
        at = end;
    }
}

/// With [`LOCK`] held: claimed blocks `[from, to)` made read-only, cold.
fn protect_run(from: usize, to: usize, protect: u32, now: u64, cooled: &mut Vec<(usize, usize)>) {
    let mut old = 0;
    // SAFETY: committed private title memory, read-write as just looked at;
    // only its protection changes, and it is given back as it was.
    let done = unsafe { VirtualProtect((from * PAGE) as *const _, (to - from) * PAGE, cold_protect(protect), &mut old) } != 0;
    if done && old == protect {
        for block in from..to {
            if let Some(state) = TABLE.get(block) {
                state.store(COLD | protect, Ordering::SeqCst);
            }
        }
        COUNT.fetch_add(to - from, Ordering::SeqCst);
        if protect & PAGE_WRITECOMBINE != 0 {
            COUNT_WC.fetch_add(to - from, Ordering::Relaxed);
        }
        add(S_COOLED, (to - from) as u64);
        cooled.push((from, to));
        return;
    }
    if done {
        // Changed by another hand since the look: as it was found.
        let mut was = 0;
        // SAFETY: as above.
        unsafe { VirtualProtect((from * PAGE) as *const _, (to - from) * PAGE, old, &mut was) };
        add(S_NOT_OURS, 1);
    } else {
        add(S_REFUSED, 1);
    }
    settle_hot(from, to, now);
}

/// Claimed blocks `[from, to)` hot again, quiet for no frame.
fn settle_hot(from: usize, to: usize, now: u64) {
    for block in from..to {
        if let Some(state) = TABLE.get(block) {
            state.store(hot(false, now, 0), Ordering::SeqCst);
        }
    }
}

/// Blocks `[from, to)` found unfit to go cold: looked at again `after`
/// frames from now.
fn unfit(from: usize, to: usize, now: u64) {
    add(S_UNFIT, (to - from) as u64);
    for block in from..to {
        if let Some(state) = TABLE.get(block) {
            let s = state.load(Ordering::Acquire);
            if !is_cold(s) {
                let _ = state.compare_exchange(s, hot(was_cold(s), now, 0), Ordering::AcqRel, Ordering::Acquire);
            }
        }
    }
}

/// Why blocks are opened (for the counts, and what a refusal leaves).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    Fault,
    Writes,
    Changed,
    Undone,
    Off,
}

/// With [`LOCK`] held: the cold blocks of `[first, last)` opened, their
/// protection given back exactly; how many. (No allocation: the fault
/// handler calls it.)
fn open_held(first: usize, last: usize, why: Why) -> usize {
    let now = frame();
    let mut opened = 0;
    // The run of cold blocks of one protection under way.
    let mut run: Option<(usize, usize, u32)> = None;
    each(first, last, |block, state| {
        let s = state.load(Ordering::SeqCst);
        let cold = is_cold(s).then_some(s & PROTECT_MASK);
        match (run, cold) {
            (Some((a, b, p)), Some(q)) if b == block && p == q => run = Some((a, block + 1, p)),
            (_, cold) => {
                if let Some((a, b, p)) = run.take() {
                    opened += open_run(a, b, p, why, now);
                }
                run = cold.map(|q| (block, block + 1, q));
            }
        }
    });
    if let Some((a, b, p)) = run {
        opened += open_run(a, b, p, why, now);
    }
    opened
}

/// With [`LOCK`] held: cold blocks `[from, to)` of protection `protect`
/// opened; how many.
fn open_run(from: usize, to: usize, protect: u32, why: Why, now: u64) -> usize {
    // Hot before the protection is given back: an asking that saw it cold
    // saw it so before any write could land. Opened after a refused asking,
    // still as quiet as it was: the askings of its halves that the kernel
    // answers make it cold (walk N3, 2026-12-11: reset to quiet, the blocks
    // of runs the kernel refuses whole, `super::ask_run`'s first try, went
    // cold and were opened again some 21 a frame, and never stayed cold).
    let quiet = if why == Why::Undone { QUIET_MOST } else { 0 };
    for block in from..to {
        if let Some(state) = TABLE.get(block) {
            state.store(hot(true, now, quiet), Ordering::SeqCst);
        }
    }
    let mut old = 0;
    // SAFETY: title memory we made read-only, given its protection back.
    let done = unsafe { VirtualProtect((from * PAGE) as *const _, (to - from) * PAGE, protect, &mut old) } != 0;
    if done && old != cold_protect(protect) {
        // Not what we left there: changed by another hand (a commit of the
        // title's, say), and kept as found.
        let mut was = 0;
        // SAFETY: as above.
        unsafe { VirtualProtect((from * PAGE) as *const _, (to - from) * PAGE, old, &mut was) };
        add(S_NOT_OURS, 1);
    }
    if !done {
        add(S_REFUSED, 1);
        if to - from > 1 {
            // One by one: a block the system refuses keeps no other cold.
            return (from..to).map(|block| open_run(block, block + 1, protect, why, now)).sum();
        }
        if matches!(why, Why::Fault | Why::Writes) {
            // Still read-only by our hand: cold again (a fault there tries
            // again, or fails as it would have).
            if let Some(state) = TABLE.get(from) {
                state.store(COLD | protect, Ordering::SeqCst);
            }
            return 0;
        }
        // (The memory changed: whatever is there now is not ours to keep.)
    }
    let n = to - from;
    COUNT.fetch_sub(n, Ordering::SeqCst);
    if protect & PAGE_WRITECOMBINE != 0 {
        COUNT_WC.fetch_sub(n, Ordering::Relaxed);
    }
    add(
        match why {
            Why::Fault => S_FAULTS,
            Why::Writes => S_WRITES,
            Why::Changed => S_CHANGED,
            Why::Undone => S_UNDONE,
            Why::Off => S_OFF,
        },
        n as u64,
    );
    n
}

/// Every cold block opened (the switch went off).
fn open_all() {
    let _held = lock();
    for piece in 0..PIECES {
        if TABLE.piece(piece).is_some() {
            open_held(piece * PIECE_BLOCKS, (piece + 1) * PIECE_BLOCKS, Why::Off);
        }
    }
}

/// The blocks of title memory `[at, at + len)` quiet for no frame (none goes
/// cold while the write it is told of goes on: one more second at least),
/// and the cold ones opened.
fn touch(at: usize, len: usize, why: Why) {
    if len == 0 || !USED.load(Ordering::Acquire) {
        return;
    }
    let (first, last) = (at / PAGE, at.saturating_add(len).div_ceil(PAGE));
    let now = frame();
    let mut cold = false;
    each(first, last, |_, state| {
        // By a change of the state itself: a claim of it ([`cool_run`])
        // comes before (then it is seen cold here, and opened under the
        // lock) or fails.
        let mut s = state.load(Ordering::SeqCst);
        loop {
            if is_cold(s) {
                cold = true;
                return;
            }
            let next = hot(was_cold(s), now, 0);
            if next == s {
                return;
            }
            match state.compare_exchange_weak(s, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return,
                Err(seen) => s = seen,
            }
        }
    });
    if cold {
        let _held = lock();
        open_held(first, last, why);
    }
}

/// The kernel, or we, are about to write title memory `[at, at + len)`
/// (`super::kernel_writing`, `super::writing`): its cold blocks opened first
/// (a write of the kernel's into a read-only page fails, it does not fault).
pub(super) fn kernel_writes(at: usize, len: usize) {
    touch(at, len, Why::Writes);
}

/// Since the last line: blocks of renderer port 1's twin made read-only for
/// being quiet (`MUD_TWIN_COLD`) that an asynchronous call's `OVERLAPPED` lay
/// in, opened at the call (`super::kernel_will_complete`; a fix of
/// 2026-12-11, counted to see whether it ever happens).
static COMPLETES: AtomicU64 = AtomicU64::new(0);

/// The kernel will write title memory `[at, at + len)` when an asynchronous
/// call is done (`super::kernel_will_complete`), and `twin` of the twin's
/// quiet blocks there were opened: counted, and A2's opened as for a write.
pub(super) fn kernel_completes(at: usize, len: usize, twin: usize) {
    if twin != 0 {
        COMPLETES.fetch_add(twin as u64, Ordering::Relaxed);
    }
    touch(at, len, Why::Writes);
}

/// What title memory `[at, at + len)` is changes (freed or decommitted,
/// committed again, mapped, unmapped; `len` 0: the whole allocation at `at`):
/// its cold blocks opened, their protection given back if it is still ours.
pub(super) fn forget(at: usize, len: usize) {
    if !USED.load(Ordering::Acquire) {
        return;
    }
    let len = if len == 0 { super::allocation_end(at, at).saturating_sub(at) } else { len };
    touch(at, len, Why::Changed);
}

/// From the write fault handler (`super::install`): a write at `at` faulted.
/// Whether it was into a cold block, now open, and the write may be made
/// again (also when another thread opened it a moment before).
pub(super) fn fault(at: usize) -> bool {
    if !ANY_COLD.load(Ordering::Acquire) {
        return false;
    }
    let block = at / PAGE;
    let Some(state) = TABLE.get(block) else {
        return false;
    };
    if !was_cold(state.load(Ordering::SeqCst)) {
        return false;
    }
    let began = std::time::Instant::now();
    let held = lock();
    if !is_cold(state.load(Ordering::SeqCst)) {
        drop(held);
        // Opened by another thread after this one faulted: made again. (Not
        // ours otherwise: the fault goes on to the other handlers.)
        let again = writable_now(at);
        if again {
            add(S_FAULT_FOUND_OPEN, 1);
        }
        return again;
    }
    let opened = open_held(block, block + 1, Why::Fault) == 1;
    drop(held);
    if opened {
        add(S_FAULT_NS, began.elapsed().as_nanos() as u64);
    }
    opened
}

/// A2's part of the asking line (W7, `super::ask_paths_tick`): the twin's
/// quiet blocks opened for an asynchronous call's `OVERLAPPED` (always), and
/// A2's own counts once it made a block cold or walked in part.
pub(super) fn line(frames: f64) -> String {
    let completes = format!(
        "; the twin's quiet blocks (MUD_TWIN_COLD) an asynchronous call's OVERLAPPED lay in, opened at the call: {:.2} a frame",
        COMPLETES.swap(0, Ordering::Relaxed) as f64 / frames
    );
    let s: [f64; 16] = std::array::from_fn(|i| STATS[i].swap(0, Ordering::Relaxed) as f64);
    if !ANY_COLD.load(Ordering::Relaxed) && s[S_ASKINGS] == 0.0 {
        return completes;
    }
    let cold = COUNT.load(Ordering::Relaxed);
    completes
        + &format!(
        "; quiet blocks the kernel is not asked about, read-only (MUD_ASK_COLD): {cold} cold now ({} MB, {} write-combined), per frame \
         {:.1} askings walked in part, {:.1} MB not walked, in {:.1} runs, {:.1} resets of the pages found after an asking of several runs, \
         {:.2} askings of several runs refused; {:.1} blocks made read-only, {:.2} faults opening one ({:.2} µs each in our handler, {:.2} found opened by \
         another), {:.2} opened for the kernel's or our writes, {:.2} as title memory changed, {:.2} after a failed asking, {:.2} as the \
         switch went off; {:.2} protections refused, {:.2} found changed by another hand, {:.2} blocks unfit",
        (cold * PAGE) >> 20,
        COUNT_WC.load(Ordering::Relaxed),
        s[S_ASKINGS] / frames,
        s[S_SKIPPED_KIB] / 1024.0 / frames,
        s[S_RUNS] / frames,
        s[S_RESETS] / frames,
        s[S_FAILED] / frames,
        s[S_COOLED] / frames,
        s[S_FAULTS] / frames,
        s[S_FAULT_NS] / 1000.0 / s[S_FAULTS].max(1.0),
        s[S_FAULT_FOUND_OPEN] / frames,
        s[S_WRITES] / frames,
        s[S_CHANGED] / frames,
        s[S_UNDONE] / frames,
        s[S_OFF] / frames,
        s[S_REFUSED] / frames,
        s[S_NOT_OURS] / frames,
        s[S_UNFIT] / frames,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};

    const MEM_WRITE_WATCH: u32 = 0x20_0000;

    /// This thread's test switches, as they are by default again when
    /// dropped (also when the test fails).
    struct Switched;

    impl Switched {
        fn on(after: u32) -> Switched {
            AFTER_IN_TEST.set(Some(after));
            FRAME_IN_TEST.set(Some(1));
            Switched
        }
    }

    impl Drop for Switched {
        fn drop(&mut self) {
            AFTER_IN_TEST.set(None);
            FRAME_IN_TEST.set(None);
        }
    }

    fn next_frame() {
        FRAME_IN_TEST.set(Some(FRAME_IN_TEST.get().unwrap_or(1) + 1));
    }

    /// A write-watched allocation of `blocks` blocks (`protect`: read-write,
    /// write-combined too if asked), freed when dropped, its blocks forgotten.
    struct Memory {
        start: usize,
        blocks: usize,
    }

    impl Memory {
        fn new(blocks: usize, protect: u32) -> Option<Memory> {
            // SAFETY: a fresh allocation of ours.
            let start = unsafe { VirtualAlloc(std::ptr::null(), blocks * PAGE, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, protect) } as usize;
            (start != 0).then_some(Memory { start, blocks })
        }

        fn first(&self) -> usize {
            self.start / PAGE
        }

        fn last(&self) -> usize {
            self.first() + self.blocks
        }

        fn protection(&self, block: usize) -> u32 {
            query(self.start + block * PAGE).map_or(0, |info| info.Protect)
        }

        fn state(&self, block: usize) -> u32 {
            TABLE.get(self.first() + block).map_or(0, |s| s.load(Ordering::SeqCst))
        }

        fn write(&self, block: usize, part: usize) {
            // SAFETY: committed memory of ours (read-only by our hand when
            // cold: the fault handler opens it).
            unsafe { ((self.start + block * PAGE + part * KERNEL_PAGE + 8) as *mut u8).write_volatile(7) };
        }

        /// A submission's asking of all of it: the blocks and parts named.
        fn ask(&self) -> Vec<(usize, u16)> {
            self.ask_of(0, self.blocks).expect("asked")
        }

        fn ask_of(&self, from: usize, to: usize) -> Option<Vec<(usize, u16)>> {
            let first = self.first();
            let answer = crate::watch::kernel_written_of(first + from, first + to, true);
            answer.map(|pages| pages.into_iter().map(|(page, parts)| (page - first, parts)).collect())
        }
    }

    impl Drop for Memory {
        fn drop(&mut self) {
            forget(self.start, self.blocks * PAGE);
            // SAFETY: our allocation.
            unsafe { VirtualFree(self.start as *mut _, 0, MEM_RELEASE) };
        }
    }

    /// `MUD_ASK_COLD`: off unless asked; `1` the default number of frames;
    /// another number that many, 2 at least; not a number off.
    #[test]
    fn the_switch_is_off_unless_asked() {
        assert_eq!(after_of(None), 0);
        assert_eq!(after_of(Some("0")), 0);
        assert_eq!(after_of(Some("soon")), 0);
        assert_eq!(after_of(Some(" 1 ")), AFTER);
        assert_eq!(after_of(Some("1")), AFTER);
        assert_eq!(after_of(Some("2")), 2);
        assert_eq!(after_of(Some("120")), 120);
    }

    /// A block's state: quiet frames and the frame in it; cold with its
    /// protection; settling walked as hot; the protection made read-only
    /// keeps its modifiers.
    #[test]
    fn states_hold_what_they_are_given() {
        let s = hot(false, 0x1_2345, 7);
        assert!(!is_cold(s) && !was_cold(s) && !skipped(s));
        assert_eq!(quiet(s), 7);
        assert_eq!(frame_bits(s), 0x1_2345 & FRAME_MASK);
        assert_eq!(quiet(hot(true, 3, 1 << 20)), QUIET_MOST);
        assert!(was_cold(hot(true, 3, 0)) && !is_cold(hot(true, 3, 0)));
        let protect = PAGE_READWRITE | PAGE_WRITECOMBINE;
        assert!(is_cold(COLD | protect) && skipped(COLD | protect) && (COLD | protect) & PROTECT_MASK == protect);
        assert!(is_cold(COLD | SETTLING | protect) && !skipped(COLD | SETTLING | protect));
        assert_eq!(cold_protect(protect), PAGE_READONLY | PAGE_WRITECOMBINE);
        assert_eq!(cold_protect(PAGE_READWRITE), PAGE_READONLY);
        assert_eq!(cold_protect(PAGE_READWRITE | PAGE_NOCACHE), PAGE_READONLY | PAGE_NOCACHE);
    }

    /// Several runs: walked without resetting, then the pages found reset;
    /// a run refused fails the asking and resets nothing; no run, nothing
    /// asked. One run asked as before.
    #[test]
    fn several_runs_reset_only_when_all_are_answered() {
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |a: usize, b: usize, defer: bool| {
            asked.borrow_mut().push((a, b, defer));
            (a != 99).then(Vec::new)
        };
        assert_eq!(walk_runs(&[], ask), Some(Vec::new()));
        assert!(asked.borrow().is_empty());
        assert_eq!(walk_runs(&[(1, 4)], ask), Some(Vec::new()));
        assert_eq!(asked.take(), vec![(1, 4, false)]);
        assert_eq!(walk_runs(&[(1, 4), (30, 40)], ask), Some(Vec::new()));
        assert_eq!(asked.take(), vec![(1, 4, true), (30, 40, true)]);
        assert_eq!(walk_runs(&[(1, 4), (99, 120), (130, 140)], ask), None);
        assert_eq!(asked.take(), vec![(1, 4, true), (99, 120, true)]);
    }

    /// Quiet blocks go read-only and out of the walk; a write into one
    /// faults and opens it, and the next asking names its page; a write of
    /// the kernel's opens one first; what changes title memory forgets them.
    #[test]
    fn quiet_blocks_go_cold_and_a_write_opens_them() {
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let memory = Memory::new(64, PAGE_READWRITE).expect("an allocation");
        memory.write(3, 0);
        let found = memory.ask();
        assert_eq!(found, vec![(3, 1)], "nothing cold yet: all of it asked");
        // A second asking in the same frame counts for nothing.
        assert_eq!(memory.ask(), Vec::new());
        // Quiet in two frames' askings: the third asking makes them cold
        // (and walks them once more, after their protection).
        next_frame();
        memory.write(3, 1);
        assert_eq!(memory.ask(), vec![(3, 1 << 1)]);
        assert_eq!(memory.protection(10), PAGE_READWRITE, "not yet");
        next_frame();
        memory.write(3, 2);
        assert_eq!(memory.ask(), vec![(3, 1 << 2)]);
        assert_eq!(memory.protection(10), PAGE_READONLY);
        assert_eq!(memory.protection(3), PAGE_READWRITE);
        assert!(skipped(memory.state(10)));
        // Out of the walk: asked about all of it, only block 3 is walked
        // (a write into block 3's neighbours is impossible unseen: they fault).
        let first = memory.first();
        let walk = plan(first, memory.last(), false);
        assert_eq!(walk.runs(), Some(&[(first + 3, first + 4)][..]));
        // A write into a cold block: it faults and is opened, and the next
        // asking walks it and names its page.
        memory.write(40, 5);
        assert_eq!(memory.protection(40), PAGE_READWRITE);
        assert!(!is_cold(memory.state(40)) && was_cold(memory.state(40)));
        next_frame();
        let found = memory.ask();
        assert!(found.contains(&(40, 1 << 5)), "{found:?}");
        // All of a range cold: answered with nothing written, no call.
        assert_eq!(memory.ask_of(10, 20), Some(Vec::new()));
        // The kernel's write: opened before it.
        assert_eq!(memory.protection(50), PAGE_READONLY);
        drop(crate::watch::kernel_writing(memory.start + 50 * PAGE + 100, 16));
        assert_eq!(memory.protection(50), PAGE_READWRITE);
        assert!(!is_cold(memory.state(50)));
        // Our own write told: opened too.
        crate::watch::writing(memory.start + 51 * PAGE, 8);
        assert_eq!(memory.protection(51), PAGE_READWRITE);
        // Title memory changed: every block there opened.
        forget(memory.start + 20 * PAGE, 10 * PAGE);
        assert!((20..30).all(|b| memory.protection(b) == PAGE_READWRITE && !is_cold(memory.state(b))));
        assert_eq!(memory.protection(31), PAGE_READONLY);
        // The whole allocation (a length of 0).
        forget(memory.start, 0);
        assert!((0..64).all(|b| memory.protection(b) == PAGE_READWRITE && !is_cold(memory.state(b))));
    }

    /// Write-combined memory: made read-only write-combined, and given back
    /// exactly read-write write-combined (by a fault, a kernel write, a
    /// change). If the system refuses the protection, nothing goes cold and
    /// nothing changes.
    #[test]
    fn write_combined_memory_gets_its_protection_back_exactly() {
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let protect = PAGE_READWRITE | PAGE_WRITECOMBINE;
        let Some(memory) = Memory::new(16, protect) else {
            eprintln!("no write-watched write-combined memory here: nothing to test");
            return;
        };
        for _ in 0..4 {
            next_frame();
            memory.write(0, 0);
            memory.ask();
        }
        let cold: Vec<usize> = (1..16).filter(|&b| is_cold(memory.state(b))).collect();
        for b in 0..16 {
            let p = memory.protection(b);
            assert!(p == protect || p == (PAGE_READONLY | PAGE_WRITECOMBINE), "block {b}: {p:#x}");
            assert_eq!(p == protect, !cold.contains(&b), "block {b}: {p:#x}");
        }
        if cold.is_empty() {
            eprintln!("write-combined memory was not made read-only here (refused): left as it was");
            return;
        }
        let b = cold[0];
        memory.write(b, 2);
        assert_eq!(memory.protection(b), protect);
        if let Some(&c) = cold.get(1) {
            drop(crate::watch::kernel_writing(memory.start + c * PAGE, 8));
            assert_eq!(memory.protection(c), protect);
        }
        forget(memory.start, 16 * PAGE);
        assert!((0..16).all(|b| memory.protection(b) == protect));
    }

    /// An asking of several runs that the kernel refuses (one runs past the
    /// allocation) resets nothing: the pages written are named by the next
    /// asking. Answered, the pages found are reset.
    #[test]
    fn a_refused_asking_of_several_runs_loses_nothing() {
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let memory = Memory::new(32, PAGE_READWRITE).expect("an allocation");
        // Blocks 0-3 and 24-31 written every frame, 4-23 quiet (a gap of 20
        // cold blocks: two runs).
        for _ in 0..4 {
            next_frame();
            for b in (0..4).chain(24..32) {
                memory.write(b, 0);
            }
            memory.ask();
        }
        assert!((4..24).all(|b| skipped(memory.state(b))), "quiet blocks cold");
        let first = memory.first();
        assert_eq!(plan(first, memory.last(), false).runs(), Some(&[(first, first + 4), (first + 24, first + 32)][..]));
        memory.write(1, 4);
        memory.write(30, 6);
        // Past the end: the second run is refused, the asking fails.
        assert_eq!(memory.ask_of(0, 40), None);
        // Nothing was reset: both are named.
        next_frame();
        let found = memory.ask();
        assert!(found.contains(&(1, 1 << 4)) && found.contains(&(30, 1 << 6)), "{found:?}");
        // Answered: reset, not named again.
        next_frame();
        let found = memory.ask();
        assert!(!found.iter().any(|&(b, parts)| (b == 1 && parts & (1 << 4) != 0) || (b == 30 && parts & (1 << 6) != 0)), "{found:?}");
    }

    /// The kernel's write into a cold block fails unless told first (the
    /// risk named in the module's notes); told (`kernel_writing`, as the
    /// HLE's `ReadFile` does), it lands, and the next asking names it.
    #[test]
    fn a_file_read_into_a_cold_block_lands_when_told() {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32", kind = "raw-dylib")]
        unsafe extern "system" {
            /// `(file, buffer, length, read out, overlapped)`: nonzero when done.
            fn ReadFile(file: *mut std::ffi::c_void, buffer: *mut u8, len: u32, read: *mut u32, overlapped: *mut std::ffi::c_void) -> i32;
        }
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let memory = Memory::new(8, PAGE_READWRITE).expect("an allocation");
        for _ in 0..4 {
            next_frame();
            memory.write(0, 0);
            memory.ask();
        }
        assert_eq!(memory.protection(5), PAGE_READONLY);
        let path = std::env::temp_dir().join(format!("mudskipper-a2-{}.bin", std::process::id()));
        std::fs::write(&path, [0x5au8; 4096]).unwrap();
        let read = |at: usize| {
            let file = std::fs::File::open(&path).unwrap();
            let mut n = 0u32;
            // SAFETY: a file of ours read into memory of ours.
            let done = unsafe { ReadFile(file.as_raw_handle(), at as *mut u8, 4096, &mut n, std::ptr::null_mut()) };
            done != 0 && n == 4096
        };
        let at = memory.start + 5 * PAGE + KERNEL_PAGE;
        assert!(!read(at), "the kernel wrote a read-only page");
        let told = crate::watch::kernel_writing(at, 4096);
        assert!(read(at));
        drop(told);
        // SAFETY: memory of ours, just read into.
        assert_eq!(unsafe { (at as *const u8).read_volatile() }, 0x5a);
        next_frame();
        assert!(memory.ask().contains(&(5, 1 << 1)));
        let _ = std::fs::remove_file(&path);
    }

    /// A commit over a cold block (the write-combined heap's, `xmem::wcdemand`)
    /// told first: the block opened with its protection, and what the title
    /// writes there is named.
    #[test]
    fn a_commit_told_first_leaves_no_block_cold() {
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let memory = Memory::new(8, PAGE_READWRITE).expect("an allocation");
        for _ in 0..4 {
            next_frame();
            memory.write(0, 0);
            memory.ask();
        }
        assert!(skipped(memory.state(6)));
        crate::watch::title_memory_recommitting(memory.start + 6 * PAGE, PAGE);
        // SAFETY: pages of our allocation, committed again.
        assert!(!unsafe { VirtualAlloc((memory.start + 6 * PAGE) as *const _, PAGE, MEM_COMMIT, PAGE_READWRITE) }.is_null());
        assert!(!is_cold(memory.state(6)));
        memory.write(6, 9);
        next_frame();
        assert!(memory.ask().contains(&(6, 1 << 9)));
    }

    /// A thread writing as askings go on: a few blocks often, others now and
    /// then (cold by then, most of them). No 4 KiB page written is left
    /// unnamed.
    #[test]
    fn no_write_is_lost_while_blocks_go_cold() {
        use std::sync::Arc;
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        const BLOCKS: usize = 128;
        const PARTS: usize = PAGE / KERNEL_PAGE;
        let memory = Memory::new(BLOCKS, PAGE_READWRITE).expect("an allocation");
        let start = memory.start;
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut written = vec![0u16; BLOCKS];
                let mut x = 0x9e37_79b9_7f4a_7c15u64;
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) || n < 20_000 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let block = if x.is_multiple_of(8) { (x >> 8) as usize % BLOCKS } else { (x >> 8) as usize % 4 };
                    let part = (x >> 32) as usize % PARTS;
                    // SAFETY: committed memory of ours (read-only by our hand
                    // when cold: the fault handler opens it).
                    unsafe { ((start + block * PAGE + part * KERNEL_PAGE) as *mut u64).write_volatile(n) };
                    written[block] |= 1 << part;
                    n += 1;
                    if n.is_multiple_of(64) {
                        std::thread::yield_now();
                    }
                }
                written
            })
        };
        let mut found = vec![0u16; BLOCKS];
        let mut note = |named: Vec<(usize, u16)>| named.into_iter().for_each(|(block, parts)| found[block] |= parts);
        let began = std::time::Instant::now();
        let mut askings = 0;
        while began.elapsed() < std::time::Duration::from_millis(300) || askings < 200 {
            next_frame();
            note(memory.ask());
            askings += 1;
        }
        stop.store(true, Ordering::Relaxed);
        let written = writer.join().unwrap();
        // The last asking after the last write.
        next_frame();
        note(memory.ask());
        let missed: Vec<(usize, u16)> =
            written.iter().zip(&found).enumerate().filter(|(_, (w, f))| **w & !**f != 0).map(|(b, (w, f))| (b, w & !f)).collect();
        assert!(missed.is_empty(), "pages written and never named: {missed:?}");
        assert!((4..BLOCKS).any(|b| was_cold(memory.state(b))), "blocks went cold");
    }

    /// An asking that makes blocks cold and is then refused (a run across
    /// two reservations, `ask_run`'s first try) opens them again still
    /// quiet: the asking of its half that the kernel answers makes them cold.
    #[test]
    fn blocks_opened_after_a_refused_asking_go_cold_at_the_next() {
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        let _on = Switched::on(2);
        let memory = Memory::new(16, PAGE_READWRITE).expect("an allocation");
        for _ in 0..2 {
            next_frame();
            memory.write(0, 0);
            memory.ask();
        }
        assert!((1..16).all(|b| quiet(memory.state(b)) >= 2 && !is_cold(memory.state(b))));
        // Past the end: made cold, refused, opened again.
        next_frame();
        assert_eq!(memory.ask_of(0, 24), None);
        assert!((1..16).all(|b| memory.protection(b) == PAGE_READWRITE && !is_cold(memory.state(b))));
        assert!((1..16).all(|b| quiet(memory.state(b)) >= 2), "still quiet");
        // The half the kernel answers: cold now.
        memory.ask_of(0, 16).expect("asked");
        assert!((1..16).all(|b| memory.protection(b) == PAGE_READONLY && skipped(memory.state(b))));
    }
}
