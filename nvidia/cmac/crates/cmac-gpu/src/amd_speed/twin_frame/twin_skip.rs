//! p04-a1 of the AMD speed plan: the copy into a depth texture's colour twin (`twin_in`) left out
//! where nothing uses the texture before it leaves unordered access again, `CMAC_AMD_TWIN_IN_SKIP`
//! (off by default; on only on an AMD card, vendor 0x1002, [`super::super::Switch`]).
//!
//! Today [read in code]: a title barrier that takes a depth texture into unordered access records,
//! right behind it, the copy of the texture into its twin (`crate::host`'s `twin_in`), and the barrier
//! that takes it out records the copy back and, for a texture with a stencil plane, the pass that
//! draws the depth plane's twin into the plane (`twin_out`). In phase 1 that is three stretches a
//! frame of about 37 us each at Normal [measured, p04-traffic-data]. A window in which no command
//! uses the texture (no unordered access through the twin, no read, no copy, no target bind) moves
//! the same bytes in and back out again.
//!
//! With the switch on, the copy in is not recorded at the barrier but held for the list
//! ([`defer`]); it is recorded later, at the first of:
//! - a use of the depth texture on the list (`HostList::uses`, before anything of the use is
//!   recorded, [`at_use`]);
//! - any other title barrier call on the list (enhanced or console, [`at_barrier`]);
//! - a copy out of the twin with another range ([`at_out`]);
//! - the list's close (`HostList::prepare_close`, first thing, [`at_close`]).
//!
//! Each of these points sits before anything that could read or write the depth texture or its twin,
//! and the depth texture stays in the common layout the barrier left it in, so the copy recorded late
//! moves the same bytes as the copy recorded at the barrier. When the copy out of the same twin and
//! range comes first, still held, nothing used the texture in the window: both copies (and the plane
//! pass) are left out ([`at_out`] answers skip). The depth texture then keeps the bytes it holds,
//! which is what the copy back would have given it, under the layer's own shortcut for the depth
//! plane (the plane's twin is never refreshed by a copy in; `crate::host`'s `record_twin_copy`).
//!
//! Not held (recorded at the barrier as today): a twin no shader can reach (`crate::twingate`, it is
//! not copied anyway), a depth texture in the alias pool's heap (an aliasing barrier can hand its
//! memory on), a second copy in of a twin already held on the list, and more than [`MOST`] held at
//! once.
//!
//! Counted ([`window`]): the line `twin_in skipped N ...` (tag TWINSKIP) and the black box's
//! [`EVENT`] every 5 s window with anything held. Off (unset, or any other card, NVIDIA's included)
//! [`defer`] answers false at its first load, nothing is ever held, and every `at_*` returns at one
//! atomic load with nothing: the recorded commands are today's.

// (The entries are called once the registry applies the hook requests, exec/hooks/twin-frame.md
// p04-a1; drop this line then.)
#![allow(dead_code)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::resource::{HostTexture, Twin};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_TWIN_IN_SKIP";

static SKIP: super::super::Switch = super::super::Switch::new(SWITCH);

/// The black box's `amd.twin_in_skipped` (924, the lane's overflow), one a 5 s window with anything
/// held: `aux` 0; words: pack32(windows skipped, copies in held); pack32(copied late at a use, at a
/// title barrier); pack32(at the close, at a copy out of another range); pack32(dropped at a reset,
/// the window's frames).
pub(crate) const EVENT: u16 = 924;

/// Copies in held at once, over every list; more are recorded at their barrier.
pub(crate) const MOST: usize = 8;

/// Whether the switch is on (asked and an AMD card). One atomic load once the host device is made.
#[inline]
pub(crate) fn on() -> bool {
    SKIP.on()
}

/// Whether a copy in is held: the switch `on`, a twin a shader can reach (`idle` false), a depth
/// texture outside the alias pool, none of the twin held on the list yet, and room. Pure.
pub(crate) const fn hold(on: bool, idle: bool, pooled: bool, held_already: bool, room: bool) -> bool {
    on && !idle && !pooled && !held_already && room
}

/// What a copy out finds ([`Book::out`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Out<P> {
    /// Nothing held of the twin on the list: the copy out as today.
    Copy,
    /// The copy in of the same range is still held: neither is recorded.
    Skip,
    /// A copy in of another range is held: recorded first, then the copy out as today.
    CopyAfter(P),
}

/// A held copy in.
#[derive(Debug)]
struct Held<P> {
    list: usize,
    depth: usize,
    twin: usize,
    sub: [u32; 6],
    payload: P,
}

/// The held copies in, over every list (`P` the copy's textures; `()` in the tests).
#[derive(Debug)]
pub(crate) struct Book<P> {
    held: Vec<Held<P>>,
}

impl<P> Book<P> {
    pub(crate) const fn new() -> Self {
        Book { held: Vec::new() }
    }

    pub(crate) fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether a copy in of `twin` is held on `list`.
    pub(crate) fn holds(&self, list: usize, twin: usize) -> bool {
        self.held.iter().any(|h| h.list == list && h.twin == twin)
    }

    /// Holds a copy in (the caller asked [`hold`]).
    pub(crate) fn put(&mut self, list: usize, depth: usize, twin: usize, sub: [u32; 6], payload: P) {
        self.held.push(Held { list, depth, twin, sub, payload });
    }

    fn take_where(&mut self, mut pick: impl FnMut(&Held<P>) -> bool) -> Vec<P> {
        let mut taken = Vec::new();
        let mut i = 0;
        while i < self.held.len() {
            if pick(&self.held[i]) {
                taken.push(self.held.remove(i).payload);
            } else {
                i += 1;
            }
        }
        taken
    }

    /// A use of depth texture `depth` on `list`: its held copies in, to record now.
    pub(crate) fn used(&mut self, list: usize, depth: usize) -> Vec<P> {
        self.take_where(|h| h.list == list && h.depth == depth)
    }

    /// A title barrier call, or the close: every copy in held on `list`, to record now.
    pub(crate) fn all(&mut self, list: usize) -> Vec<P> {
        self.take_where(|h| h.list == list)
    }

    /// A copy out of `twin`'s range `sub` on `list`.
    pub(crate) fn out(&mut self, list: usize, twin: usize, sub: [u32; 6]) -> Out<P> {
        let Some(at) = self.held.iter().position(|h| h.list == list && h.twin == twin) else {
            return Out::Copy;
        };
        let h = self.held.remove(at);
        if h.sub == sub { Out::Skip } else { Out::CopyAfter(h.payload) }
    }

    /// The depth textures held, for the quick look.
    fn depths(&self) -> impl Iterator<Item = usize> + '_ {
        self.held.iter().map(|h| h.depth)
    }
}

/// A held copy in's textures and range, for the caller to record ([`crate::host`]'s `twin_copy`).
pub(crate) struct Due {
    pub(crate) depth: std::sync::Arc<HostTexture>,
    pub(crate) twin: std::sync::Arc<Twin>,
    pub(crate) sub: [u32; 6],
}

static BOOK: Mutex<Book<Due>> = Mutex::new(Book::new());

/// Copies in held now (0 whenever the switch is off: the `at_*` quick way out).
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// The held depth textures (0 for a free slot): a use of another returns without the lock.
static DEPTHS: [AtomicUsize; MOST] = [const { AtomicUsize::new(0) }; MOST];

static HELD: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static AT_USE: AtomicU64 = AtomicU64::new(0);
static AT_BARRIER: AtomicU64 = AtomicU64::new(0);
static AT_CLOSE: AtomicU64 = AtomicU64::new(0);
static AT_OTHER: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn book() -> std::sync::MutexGuard<'static, Book<Due>> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

/// After a change of the book (its lock held): the count and the quick look's slots.
fn mirror(book: &Book<Due>) {
    let mut depths = book.depths();
    for slot in &DEPTHS {
        slot.store(depths.next().unwrap_or(0), Relaxed);
    }
    COUNT.store(book.len(), Relaxed);
}

fn key<T>(arc: &std::sync::Arc<T>) -> usize {
    std::sync::Arc::as_ptr(arc) as usize
}

/// `crate::host`'s `twin_in` (hook request), first thing: whether the copy in of `sub` of `depth`
/// into `twin` on list `list` is held (true: record nothing now). Off it answers false at once.
pub(crate) fn defer(list: usize, depth: &std::sync::Arc<HostTexture>, twin: &std::sync::Arc<Twin>, sub: [u32; 6]) -> bool {
    if !on() {
        return false;
    }
    let mut book = book();
    let twin_key = key(twin);
    if !hold(true, crate::twingate::idle(twin), depth.pooled(), book.holds(list, twin_key), book.len() < MOST) {
        return false;
    }
    book.put(list, windows::core::Interface::as_raw(&depth.texture) as usize, twin_key, sub, Due { depth: depth.clone(), twin: twin.clone(), sub });
    mirror(&book);
    HELD.fetch_add(1, Relaxed);
    true
}

/// The held copies in of the depth texture `depth` (its host texture's raw pointer) on `list`, to
/// record now, for a use of no known state ([`at_use_as`] with none). One load with none held.
#[inline]
pub(crate) fn at_use(list: usize, depth: usize) -> Vec<Due> {
    at_use_as(list, depth, 0)
}

/// `crate::host`'s `HostList::uses` (hook request), first thing: the held copies in of the depth
/// texture `depth` (its host texture's raw pointer) on `list`, for a use asking legacy state
/// `wanted`, to record now. With p09-a4(ii) on (`super::shadow_skip`), an armed depth copy
/// dispatch's unordered access keeps aside the copy it overwrites, and a read of the texture gives
/// it back. One load with none held and none armed.
#[inline]
pub(crate) fn at_use_as(list: usize, depth: usize, wanted: u32) -> Vec<Due> {
    let mut due = super::shadow_skip::read(list, depth, wanted);
    if COUNT.load(Relaxed) == 0 || !DEPTHS.iter().any(|d| d.load(Relaxed) == depth) {
        return due;
    }
    let mut book = book();
    let held = book.used(list, depth);
    mirror(&book);
    drop(book);
    let now = super::shadow_skip::sort(list, depth, wanted, held);
    AT_USE.fetch_add(now.len() as u64, Relaxed);
    due.extend(now);
    due
}

/// A title barrier call on `list` (`crate::barriers`'s `title_groups` after its copies out, and
/// `crate::list`'s console `barrier`; hook requests): every held copy in of the list, to record now,
/// ahead of the call's barriers. One load with none held.
#[inline]
pub(crate) fn at_barrier(list: usize) -> Vec<Due> {
    if COUNT.load(Relaxed) == 0 {
        return Vec::new();
    }
    let mut book = book();
    let due = book.all(list);
    mirror(&book);
    AT_BARRIER.fetch_add(due.len() as u64, Relaxed);
    due
}

/// `crate::host`'s `HostList::prepare_close` (hook request), first thing: every held copy in of the
/// list, to record now. One load with none held.
#[inline]
pub(crate) fn at_close(list: usize) -> Vec<Due> {
    if COUNT.load(Relaxed) == 0 {
        return Vec::new();
    }
    let mut book = book();
    let due = book.all(list);
    mirror(&book);
    AT_CLOSE.fetch_add(due.len() as u64, Relaxed);
    due
}

/// `crate::host`'s `HostList::open` (hook request): a list opened again holds nothing; any copy in
/// still held there (none should be: the close records them) is dropped and counted.
#[inline]
pub(crate) fn at_open(list: usize) {
    if COUNT.load(Relaxed) == 0 {
        return;
    }
    let mut book = book();
    let dropped = book.all(list);
    mirror(&book);
    DROPPED.fetch_add(dropped.len() as u64, Relaxed);
}

/// `crate::host`'s `twin_out` (hook request), first thing: true when the copy out of `sub` of
/// `twin` on `list` and its held copy in are both left out (record nothing, return). Else `Some`
/// held copy in of another range, to record before the copy out. One load with none held.
#[inline]
pub(crate) fn at_out(list: usize, twin: &std::sync::Arc<Twin>, sub: [u32; 6]) -> (bool, Option<Due>) {
    if COUNT.load(Relaxed) == 0 {
        return (false, None);
    }
    let mut book = book();
    let out = book.out(list, key(twin), sub);
    mirror(&book);
    match out {
        Out::Copy => (false, None),
        Out::Skip => {
            SKIPPED.fetch_add(1, Relaxed);
            (true, None)
        }
        Out::CopyAfter(due) => {
            AT_OTHER.fetch_add(1, Relaxed);
            (false, Some(due))
        }
    }
}

/// A title present (through `rt_post_frame`): counted while the switch is on.
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The window's counts, taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub held: u64,
    pub skipped: u64,
    pub at_use: u64,
    pub at_barrier: u64,
    pub at_close: u64,
    pub at_other: u64,
    pub dropped: u64,
    pub frames: u64,
}

/// The line (tag TWINSKIP).
pub(crate) fn line(c: &Counts) -> String {
    let f = c.frames.max(1) as f64;
    format!(
        "twin_in skipped {} (p04-a1, CMAC_AMD_TWIN_IN_SKIP) over {} frames ({:.2} a frame): of {} copies into depth twins \
         held, windows with no use of the depth texture {} (copy in, copy out and plane pass left out); copied late at a \
         use {}, at a title barrier {}, at the list's close {}, at a copy out of another range {}; dropped at a list \
         reset {} (should be 0)",
        c.skipped,
        c.frames,
        c.skipped as f64 / f,
        c.held,
        c.skipped,
        c.at_use,
        c.at_barrier,
        c.at_close,
        c.at_other,
        c.dropped,
    )
}

/// The event's words.
pub(crate) fn words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::pack32;
    [
        pack32(c.skipped, c.held),
        pack32(c.at_use, c.at_barrier),
        pack32(c.at_close, c.at_other),
        pack32(c.dropped, c.frames),
    ]
}

/// Every second (through `rt_post_window`): every 5 s with anything held, the line and the event.
/// Off it returns at once.
pub(crate) fn window() {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let c = Counts {
        held: HELD.swap(0, Relaxed),
        skipped: SKIPPED.swap(0, Relaxed),
        at_use: AT_USE.swap(0, Relaxed),
        at_barrier: AT_BARRIER.swap(0, Relaxed),
        at_close: AT_CLOSE.swap(0, Relaxed),
        at_other: AT_OTHER.swap(0, Relaxed),
        dropped: DROPPED.swap(0, Relaxed),
        frames: FRAMES.swap(0, Relaxed),
    };
    if c.held == 0 && c.dropped == 0 {
        return;
    }
    crate::overlay::record::logged("TWINSKIP", line(&c));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT, 0, words(&c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: [u32; 6] = crate::barriers::WHOLE;
    const MIP1: [u32; 6] = [1, 1, 0, 1, 0, 1];

    #[test]
    fn off_or_another_card_nothing_is_held_and_every_point_returns_nothing() {
        // (CMAC_AMD_TWIN_IN_SKIP is never set in the tests: off on either card.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                assert_eq!(COUNT.load(Relaxed), 0);
                assert!(at_use(1, 2).is_empty());
                assert!(at_barrier(1).is_empty());
                assert!(at_close(1).is_empty());
                at_open(1);
                frame();
                assert_eq!(FRAMES.load(Relaxed), 0);
            });
        }
        // The switch's rule: on only when asked on an AMD card.
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!crate::amd_speed::on_for(false, true));
        for (idle, pooled, already, room) in [(false, false, false, true), (true, true, true, false)] {
            assert!(!hold(false, idle, pooled, already, room), "off holds nothing");
        }
    }

    #[test]
    fn only_a_reachable_unpooled_twin_not_held_yet_with_room_is_held() {
        assert!(hold(true, false, false, false, true));
        assert!(!hold(true, true, false, false, true), "a twin no shader reaches is not copied anyway");
        assert!(!hold(true, false, true, false, true), "an alias pool member's memory may be handed on");
        assert!(!hold(true, false, false, true, true), "one held copy in a twin a list");
        assert!(!hold(true, false, false, false, false), "no room");
    }

    #[test]
    fn a_window_with_no_use_skips_both_copies() {
        let mut b = Book::new();
        b.put(10, 100, 1000, WHOLE, ());
        assert!(b.holds(10, 1000));
        assert_eq!(b.out(10, 1000, WHOLE), Out::Skip);
        assert_eq!(b.len(), 0);
    }

    #[test]
    fn a_use_of_the_depth_texture_on_the_list_records_the_copy_in_and_the_copy_out_is_today_s() {
        let mut b = Book::new();
        b.put(10, 100, 1000, WHOLE, 'a');
        b.put(10, 200, 2000, WHOLE, 'b');
        assert!(b.used(10, 300).is_empty(), "another texture's use");
        assert!(b.used(11, 100).is_empty(), "another list's use");
        assert_eq!(b.used(10, 100), vec!['a']);
        assert_eq!(b.out(10, 1000, WHOLE), Out::Copy);
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn a_barrier_or_the_close_records_every_copy_in_of_its_list_alone() {
        let mut b = Book::new();
        b.put(10, 100, 1000, WHOLE, 1);
        b.put(11, 200, 2000, WHOLE, 2);
        b.put(10, 300, 3000, MIP1, 3);
        assert_eq!(b.all(10), vec![1, 3]);
        assert_eq!(b.len(), 1);
        assert_eq!(b.all(11), vec![2]);
        assert_eq!(b.len(), 0);
    }

    #[test]
    fn a_copy_out_of_another_range_records_the_held_copy_in_first() {
        let mut b = Book::new();
        b.put(10, 100, 1000, MIP1, 7);
        assert_eq!(b.out(10, 1000, WHOLE), Out::CopyAfter(7));
        assert_eq!(b.len(), 0);
        // On another list the twin's copy out finds nothing held there.
        b.put(10, 100, 1000, WHOLE, 8);
        assert_eq!(b.out(11, 1000, WHOLE), Out::Copy);
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn the_line_and_words_say_the_counts() {
        let c = Counts { held: 9, skipped: 3, at_use: 4, at_barrier: 1, at_close: 1, at_other: 0, dropped: 0, frames: 300 };
        let l = line(&c);
        assert!(l.starts_with("twin_in skipped 3 (p04-a1, CMAC_AMD_TWIN_IN_SKIP) over 300 frames (0.01 a frame)"), "{l}");
        assert!(l.contains("of 9 copies into depth twins held"), "{l}");
        let w = words(&c);
        assert_eq!(w[0], crate::cutdiag::pack32(3, 9));
        assert_eq!(w[3], crate::cutdiag::pack32(0, 300));
        assert!(super::super::super::plan_code(EVENT));
    }
}
