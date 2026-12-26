//! sc-gpu-15 of the AMD speed plan: the dead post-build slots of the RT build calls left out,
//! `CMAC_AMD_RT_SKIP_DEAD_POST` (off by default; on only on an AMD card, vendor 0x1002,
//! [`super::super::Switch`]).
//!
//! Today [read in code, `crate::rt::record_jobs`]: every job built with ALLOW_COMPACTION takes a
//! qword of its call's post-build buffer, and the card writes the structure's compacted size there.
//! Kind (1) of [`super::PostSlots`] is a slot of an update (flags 0x20) of a compaction copy's
//! result, or of a clone or an update of one (`Structure::of_compaction`), that the title asks no
//! size of (`job.posts` empty). Its readers:
//! - `give_sizes`: only the jobs with a title ask (none of kind (1));
//! - `Structure::resized`: only the debug count C_UPDATE_RESIZED;
//! - `prebuilt_compactable`: never an updatable structure (all of these are);
//! - `Structure::compacted_size`, through `crate::rt::copied`, when the title makes a COMPACT copy
//!   of the updated structure or of a clone of it. This one is detected ([`reader`]).
//!
//! C1 [measured, W0 flights, RTPOST lines]: kind (1) is 22.5 slots a frame on s2 (windows up to
//! 42.9), 13.9 on F, 4.2 on s3; the calls whose every slot is kind (1), 1.8-3.1 a frame on s2.
//!
//! With the switch on, a bottom level's kind (1) slot is not given ([`dead`]): the structure gets
//! no `updated` slot, is put with `compactable` false (so a later COMPACT copy is a clone at its
//! size, today's C_COMPACT_UNFLAGGED path, the same contents) and with `post_skipped` set. The
//! call's post-build buffer is made at its first job that still takes a slot; a call whose every
//! slot is dead makes none, and takes today's no-post barrier path. Top levels keep their slots (a
//! top level whose clone does not fit is refused, where a bottom level's goes to a slab): they are
//! counted ([`Tally::top_kept`]), so a later round can widen the scope.
//!
//! Fallbacks, counted: a COMPACT copy of a structure whose slot was skipped ([`reader`]): the copy
//! is a clone, and the skip is off for the rest of the run (latched, warned once, the event at
//! once). A job seen dead before the map's write lock whose structure, under the lock, is no
//! longer of a compaction (a recheck miss, [`Tally::miss`]): it still gets no slot and is put
//! with `compactable` false and `post_skipped` set, so any reader of it is the one above.
//!
//! Counted ([`window`]): the line `RT dead post slots skipped ...` (tag RTSKIP) and the black
//! box's [`EVENT`] every 5 s window with a call counted or a fallback. Off (unset, or any other
//! card, NVIDIA's included) [`on`] answers false at its first loads, `dead` is false for every
//! job, no structure is ever `post_skipped`, and nothing is counted: the recorded commands are
//! today's.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_RT_SKIP_DEAD_POST";

static SKIP: super::super::Switch = super::super::Switch::new(SWITCH);

/// The black box's `amd.rt_post_skip` (929, the lane's overflow), one a 5 s window with a call
/// counted or a fallback, and once at the latch: `aux` 1 once latched off, else 0; words: the slots
/// skipped; pack32(calls with a skip, of them calls left with no post-build buffer);
/// pack16(readers, recheck misses, top-level kind (1) slots kept, 0); the window's frames.
pub(crate) const EVENT: u16 = 929;

/// The skip's latch: set at the first [`reader`], for the rest of the run.
pub(crate) struct Latch {
    latched: AtomicBool,
    readers: AtomicU64,
}

impl Latch {
    pub(crate) const fn new() -> Self {
        Latch { latched: AtomicBool::new(false), readers: AtomicU64::new(0) }
    }

    pub(crate) fn latched(&self) -> bool {
        self.latched.load(Relaxed)
    }

    /// A reader of a skipped slot: counted, and latched. True the first time.
    pub(crate) fn read(&self) -> bool {
        self.readers.fetch_add(1, Relaxed);
        !self.latched.swap(true, Relaxed)
    }

    /// The readers since the last take.
    pub(crate) fn take_readers(&self) -> u64 {
        self.readers.swap(0, Relaxed)
    }
}

static LATCH: Latch = Latch::new();

/// Whether the skip is on: the switch (asked and an AMD card) and not latched off by a reader.
/// Off: the switch's cached loads, nothing else.
#[inline]
pub(crate) fn on() -> bool {
    SKIP.on() && !LATCH.latched()
}

/// Kind (1): an update with ALLOW_COMPACTION of a compaction result (or a clone or an update of
/// one), not a rehydrate, the title asking no size. Pure.
pub(crate) const fn kind1(updating: bool, compactable: bool, rehydrate: bool, asked: bool, of_compaction: bool) -> bool {
    updating && compactable && !rehydrate && !asked && of_compaction
}

/// Whether a job's slot is left out: the skip `on` and a bottom level's kind (1). Pure.
pub(crate) const fn dead(
    on: bool,
    updating: bool,
    compactable: bool,
    top: bool,
    rehydrate: bool,
    asked: bool,
    of_compaction: bool,
) -> bool {
    on && !top && kind1(updating, compactable, rehydrate, asked, of_compaction)
}

/// Whether a job takes a slot (and is put `compactable`): built with ALLOW_COMPACTION and not
/// [`dead`]. Off (`dead` false) it is `compactable`, today's rule. Pure.
pub(crate) const fn takes_slot(compactable: bool, dead: bool) -> bool {
    compactable && !dead
}

/// One job's counts, under the map's lock: `dead` as decided before the lock, the structure's
/// level, and whether it is kind (1) as the lock shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub skipped: bool,
    /// Dead before the lock and not a bottom level's kind (1) under it, or the other way round.
    pub miss: bool,
    /// A top level's kind (1) slot, kept.
    pub top_kept: bool,
}

/// [`Tally`] of one job. Pure.
pub(crate) const fn tally(dead: bool, top: bool, kind1_now: bool) -> Tally {
    Tally { skipped: dead, miss: dead != (kind1_now && !top), top_kept: top && kind1_now }
}

static SKIPPED: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static TOP_KEPT: AtomicU64 = AtomicU64::new(0);
static CALLS: AtomicU64 = AtomicU64::new(0);
static NO_POST: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// The skipped slots for the RTPOST line (counted while `CMAC_AMD_W0_COUNTERS` is on alone).
static W0_SKIPPED: super::super::w0::Counter = super::super::w0::Counter::new();

/// `crate::rt::record_jobs`, each job under the map's lock, the skip on: its counts.
pub(crate) fn job(t: Tally) {
    if t.skipped {
        SKIPPED.fetch_add(1, Relaxed);
        W0_SKIPPED.add(1);
    }
    if t.miss {
        MISSES.fetch_add(1, Relaxed);
    }
    if t.top_kept {
        TOP_KEPT.fetch_add(1, Relaxed);
    }
}

/// `crate::rt::record_jobs`, each call's builds made, the skip on: `skipped` slots left out in it,
/// and whether it was left with no post-build buffer.
pub(crate) fn call(skipped: u32, no_post: bool) {
    if skipped == 0 {
        return;
    }
    CALLS.fetch_add(1, Relaxed);
    NO_POST.fetch_add(u64::from(no_post), Relaxed);
}

/// The skipped slots since the RTPOST line before (`super::rt_post_report`): 0 whenever the skip
/// or `CMAC_AMD_W0_COUNTERS` is off.
pub(crate) fn take_skipped_for_w0() -> u64 {
    W0_SKIPPED.take()
}

/// `crate::rt::copied`: a COMPACT copy of a structure whose newest update's slot was skipped. The
/// copy is made a clone (by the caller); counted, and the skip is latched off for the run, said
/// once in the log and in the black box at once.
pub(crate) fn reader() {
    if !LATCH.read() {
        return;
    }
    tracing::warn!(
        "{SWITCH}: a compaction copy of a structure whose compacted-size slot was skipped; made as a clone, and the \
         skip is off for the rest of the run"
    );
    crate::overlay::record::logged(
        "RTSKIP",
        "RT dead post slots (sc-gpu-15, CMAC_AMD_RT_SKIP_DEAD_POST): a reader of a skipped slot (a compaction copy); \
         made as a clone, the skip latched off for the run"
            .to_owned(),
    );
    if mudskipper_blackbox::running() {
        let c = Counts {
            skipped: SKIPPED.load(Relaxed),
            calls: CALLS.load(Relaxed),
            no_post: NO_POST.load(Relaxed),
            top_kept: TOP_KEPT.load(Relaxed),
            readers: 1,
            misses: MISSES.load(Relaxed),
            frames: FRAMES.load(Relaxed),
            latched: true,
        };
        super::super::event(EVENT, 1, words(&c));
    }
}

/// A title present (through `rt_post_frame`): counted while the switch is on (latched or not).
pub(crate) fn frame() {
    if SKIP.on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The window's counts, taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub skipped: u64,
    pub calls: u64,
    pub no_post: u64,
    pub top_kept: u64,
    pub readers: u64,
    pub misses: u64,
    pub frames: u64,
    pub latched: bool,
}

/// The line (tag RTSKIP).
pub(crate) fn line(c: &Counts) -> String {
    let f = c.frames.max(1) as f64;
    format!(
        "RT dead post slots skipped (sc-gpu-15, CMAC_AMD_RT_SKIP_DEAD_POST): skipped {} slots in {} calls ({} left with \
         no post-build buffer), top-level kind (1) kept {}; fallbacks: readers {} (a compaction copy of a skipped \
         structure: off for the run), recheck misses {}; over {} frames, a frame: skipped {:.2}, calls with no buffer \
         {:.2}; the skip {}",
        c.skipped,
        c.calls,
        c.no_post,
        c.top_kept,
        c.readers,
        c.misses,
        c.frames,
        c.skipped as f64 / f,
        c.no_post as f64 / f,
        if c.latched { "latched off for the run" } else { "on" },
    )
}

/// The event's words.
pub(crate) fn words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [c.skipped, pack32(c.calls, c.no_post), pack16([c.readers, c.misses, c.top_kept, 0]), c.frames]
}

/// Every second (through `rt_post_window`): every 5 s with a call counted or a fallback, the line
/// and the event. Off it returns at once.
pub(crate) fn window() {
    if !SKIP.on() {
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
        skipped: SKIPPED.swap(0, Relaxed),
        calls: CALLS.swap(0, Relaxed),
        no_post: NO_POST.swap(0, Relaxed),
        top_kept: TOP_KEPT.swap(0, Relaxed),
        readers: LATCH.take_readers(),
        misses: MISSES.swap(0, Relaxed),
        frames: FRAMES.swap(0, Relaxed),
        latched: LATCH.latched(),
    };
    if c.skipped == 0 && c.calls == 0 && c.top_kept == 0 && c.readers == 0 && c.misses == 0 {
        return;
    }
    crate::overlay::record::logged("RTSKIP", line(&c));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT, u16::from(c.latched), words(&c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_only_for_a_bottom_level_kind_1_with_the_skip_on() {
        for bits in 0u32..128 {
            let b = |i: u32| bits >> i & 1 != 0;
            let (on, updating, compactable, top, rehydrate, asked, of_c) = (b(0), b(1), b(2), b(3), b(4), b(5), b(6));
            let want = on && updating && compactable && !top && !rehydrate && !asked && of_c;
            assert_eq!(dead(on, updating, compactable, top, rehydrate, asked, of_c), want, "bits {bits:07b}");
            assert_eq!(kind1(updating, compactable, rehydrate, asked, of_c), updating && compactable && !rehydrate && !asked && of_c);
        }
    }

    #[test]
    fn off_or_another_card_every_slot_is_still_given() {
        // (CMAC_AMD_RT_SKIP_DEAD_POST is never set in the tests: off on either card; NVIDIA's off
        // whatever it is.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                for bits in 0u32..64 {
                    let b = |i: u32| bits >> i & 1 != 0;
                    let compactable = b(1);
                    let d = dead(on(), b(0), compactable, b(2), b(3), b(4), b(5));
                    assert!(!d);
                    assert_eq!(takes_slot(compactable, d), compactable, "today's rule");
                }
                frame();
                window();
                assert_eq!(take_skipped_for_w0(), 0);
            });
        }
        assert_eq!(FRAMES.load(Relaxed), 0);
        assert!(!crate::amd_speed::on_for(true, false), "never on another card");
        assert!(!crate::amd_speed::on_for(false, true), "never on unasked");
    }

    #[test]
    fn a_dead_job_takes_no_slot_and_is_not_compactable() {
        assert!(!takes_slot(true, true));
        assert!(takes_slot(true, false));
        assert!(!takes_slot(false, false));
    }

    #[test]
    fn the_tally_counts_skips_misses_and_kept_top_levels() {
        assert_eq!(tally(true, false, true), Tally { skipped: true, miss: false, top_kept: false });
        // Dead before the lock, no longer of a compaction under it: still skipped, a miss.
        assert_eq!(tally(true, false, false), Tally { skipped: true, miss: true, top_kept: false });
        // Not dead before, of a compaction under it: kept, a miss.
        assert_eq!(tally(false, false, true), Tally { skipped: false, miss: true, top_kept: false });
        // A top level's kind (1): kept and counted, no miss.
        assert_eq!(tally(false, true, true), Tally { skipped: false, miss: false, top_kept: true });
        assert_eq!(tally(false, true, false), Tally::default());
        assert_eq!(tally(false, false, false), Tally::default());
    }

    #[test]
    fn a_reader_latches_the_skip_off_once() {
        let l = Latch::new();
        assert!(!l.latched());
        assert!(l.read(), "the first reader latches");
        assert!(l.latched());
        assert!(!l.read(), "said once");
        assert!(!l.read());
        assert_eq!(l.take_readers(), 3);
        assert_eq!(l.take_readers(), 0);
        assert!(l.latched(), "for the run");
    }

    #[test]
    fn the_line_and_words_say_the_counts() {
        let c = Counts { skipped: 6750, calls: 700, no_post: 650, top_kept: 3, readers: 0, misses: 0, frames: 300, latched: false };
        let l = line(&c);
        assert!(
            l.starts_with(
                "RT dead post slots skipped (sc-gpu-15, CMAC_AMD_RT_SKIP_DEAD_POST): skipped 6750 slots in 700 calls (650 left \
                 with no post-build buffer), top-level kind (1) kept 3;"
            ),
            "{l}"
        );
        assert!(l.contains("over 300 frames, a frame: skipped 22.50, calls with no buffer 2.17; the skip on"), "{l}");
        let w = words(&c);
        assert_eq!(w, [6750, crate::cutdiag::pack32(700, 650), crate::cutdiag::pack16([0, 0, 3, 0]), 300]);
        let latched = Counts { readers: 1, latched: true, ..c };
        assert!(line(&latched).ends_with("the skip latched off for the run"));
        assert!(super::super::super::plan_code(EVENT));
    }
}
