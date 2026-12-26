//! p09-a4(ii) of the AMD speed plan: the copy into a shadow depth texture's colour twin (`twin_in`)
//! left out where the depth copy program ec982aaadc623a49 overwrites the whole twin right after it,
//! `CMAC_AMD_SHADOW_TWIN_SKIP` (off by default; on only on an AMD card, vendor 0x1002,
//! [`super::super::Switch`]). It works on top of p04-a1's held copy in ([`super::twin_skip`]) and
//! needs `CMAC_AMD_TWIN_IN_SKIP` on as well; alone it does nothing (said once).
//!
//! Today [read in code]: a title barrier takes a shadow depth texture into unordered access, the
//! layer copies the texture into its colour twin (`crate::host`'s `twin_in`), then the depth copy
//! program writes the twin through its one unordered view, and the barrier out copies the twin back
//! (`twin_out`). With p04-a1 on, the copy in is held until the first use of the depth texture on the
//! list, which is that dispatch's bind.
//!
//! The offline proof [read in code: the program's translation, dumped with `dxc -dumpbin`]: the
//! program has one block and no branch, no discard and no early return; its thread groups are
//! 16x16x1, and each thread stores four texels, at x = 2 (16 gx + tx) + {0, 1} and
//! y = 2 (16 gy + ty) + {0, 1}, slice gz + a word of the title's constants, every channel. So a
//! dispatch of GX x GY groups writes every texel of [0, 32 GX) x [0, 32 GY) of the slice it names.
//! Where the twin has one level and one slice, and the grid reaches its width and height, every
//! byte the copy in gave the twin is written again before anything reads it: the copy is dead.
//!
//! With the switch on, at that dispatch ([`arm`], before its bind) the held copy in of the texture
//! it takes as its unordered destination is not recorded at the use ([`sort`]) but kept aside; after
//! the bind ([`bound`]) it is dropped. Recorded as today instead (every case counted):
//! - the dispatch also reads the texture (a shader read or any use but unordered access, [`read`]):
//!   recorded at that use, before anything of it, as p04-a1 does;
//! - the bind failed (the dispatch is dropped, so nothing overwrites the twin);
//! - the grid does not reach the width or the height, the twin has more than one level, slice or
//!   sample, the depth texture has a stencil plane (its twin is the stencil's, and the depth plane
//!   goes through a pass), or the held range is a part of the texture;
//! - a program other than ec982aaadc623a49 is bound, a translation with another group size, the
//!   console dispatch counted in another way, a raw or checked sibling (`crate::rrraw`, B3's check),
//!   or depth reads held over the list (`CMAC_DEPTH_READ_STICKY`, which could hide a read of the
//!   texture from the bind): not armed at all.
//!
//! What is not proved [read in code]: the slice the program writes is the title's constant word
//! plus gz; with one slice, any other word puts every store outside the texture, a dispatch that
//! writes nothing, which a title has no reason to issue. The flight's twin checksums
//! (`CMAC_CUT_DIAG`) and picdiff are the check for it.
//!
//! Counted ([`window`]): the line `shadow twin_in skipped N ...` (tag SHADOWSKIP) and the black
//! box's [`EVENT`] every 5 s window with a dispatch armed. Off (unset, or any other card, NVIDIA's
//! included) [`arm`] answers false at its first load, nothing is ever kept aside, [`bound`] and
//! [`sort`] return what they are given at one load: the recorded commands are today's.

// (The entries are called once the registry applies the hook requests, exec/hooks/twin-frame.md
// p09-a4(ii); drop this line then.)
#![allow(dead_code)]

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::twin_skip::Due;

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_SHADOW_TWIN_SKIP";

static SKIP: super::super::Switch = super::super::Switch::new(SWITCH);

/// The black box's `amd.shadow_twin_in_skipped` (925, the lane's overflow), one a 5 s window with a
/// dispatch armed: `aux` 0; words: pack32(copies in left out, dispatches armed); pack32(recorded:
/// the dispatch also read the texture, its bind failed); pack32(grid short, not one level, slice
/// and sample); pack16(a stencil plane, a part held, 0, the window's frames).
pub(crate) const EVENT: u16 = 925;

/// The program (`super::census::DEPTH_COPY`).
pub(crate) const PROGRAM: &str = super::census::DEPTH_COPY;

/// Its thread-group size, as the proof read it.
pub(crate) const THREADS: [u32; 3] = [16, 16, 1];

/// The texels a thread writes in x, y and z (2x2 of one slice), as the proof read it.
pub(crate) const FOOTPRINT: [u32; 3] = [2, 2, 1];

/// Unordered access (`D3D12_RESOURCE_STATE_UNORDERED_ACCESS`), the use the program makes of its
/// destination.
const UNORDERED_ACCESS: u32 = 0x8;

/// Whether the switch is on (asked and an AMD card) and p04-a1's hold with it. One atomic load
/// once the host device is made, while unset.
#[inline]
pub(crate) fn on() -> bool {
    SKIP.on() && super::twin_skip::on()
}

/// Whether the switch alone is on (asked and an AMD card): the draw path's cheap test before it
/// works out [`arm`]'s arguments (audit P3), so `arm` can still warn when p04-a1 is missing.
#[inline]
pub(crate) fn asked_on() -> bool {
    SKIP.on()
}

/// Whether a dispatch is armed: the program that runs today and the one bound are the depth copy
/// (`today`, `bound`), with the proof's group size (`threads`), the console dispatch counted in
/// groups or threads alike (`plain`: no raw or checked sibling), and depth reads not held over the
/// list (`sticky` false). Pure.
pub(crate) fn armed_for(today: Option<&str>, bound: Option<&str>, threads: Option<[u32; 3]>, plain: bool, sticky: bool) -> bool {
    let is = |h: Option<&str>| h.is_some_and(|h| h.eq_ignore_ascii_case(PROGRAM));
    plain && !sticky && is(today) && is(bound) && threads == Some(THREADS)
}

/// The texels a grid of `groups` writes in x, y and z (groups x [`THREADS`] x [`FOOTPRINT`]). Pure.
pub(crate) fn texels(groups: [u32; 3]) -> [u64; 3] {
    std::array::from_fn(|d| u64::from(groups[d]) * u64::from(THREADS[d]) * u64::from(FOOTPRINT[d]))
}

/// What a held copy in is to the armed dispatch ([`fit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    /// The dispatch writes every byte the copy gives the twin: left out.
    Whole,
    /// The grid does not reach the twin's width or height.
    Short,
    /// The twin has more than one level, slice or sample.
    Shape,
    /// The depth texture has a stencil plane.
    Stencil,
    /// A part of the texture is held, not all of it.
    Part,
}

/// The twin's shape, for [`fit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub width: u64,
    pub height: u32,
    pub levels: u16,
    pub slices: u16,
    pub samples: u32,
}

/// Whether the armed dispatch of `texels` (x, y, z) overwrites the copy in of range `sub` into a
/// twin of `shape`; `stencil` when the depth texture has a stencil plane. Pure.
pub(crate) fn fit(texels: [u64; 3], shape: Shape, stencil: bool, sub: [u32; 6]) -> Fit {
    if stencil {
        Fit::Stencil
    } else if sub != crate::barriers::WHOLE {
        Fit::Part
    } else if shape.levels != 1 || shape.slices != 1 || shape.samples != 1 {
        Fit::Shape
    } else if texels[0] < shape.width || texels[1] < u64::from(shape.height) || texels[2] < 1 {
        Fit::Short
    } else {
        Fit::Whole
    }
}

/// Whether a use asks unordered access alone (the program's use of its destination). Pure.
pub(crate) const fn unordered_alone(wanted: u32) -> bool {
    wanted == UNORDERED_ACCESS
}

/// An armed dispatch's copies in kept aside (`P` the copy; `()` or a letter in the tests).
#[derive(Debug)]
pub(crate) struct Armed<P> {
    list: usize,
    texels: [u64; 3],
    aside: Vec<(usize, P)>,
}

impl<P> Armed<P> {
    pub(crate) const fn new(list: usize, texels: [u64; 3]) -> Self {
        Armed { list, texels, aside: Vec::new() }
    }

    /// A use of depth texture `depth` on `list` asking `wanted`, its held copies in `held` with
    /// what each is to the dispatch (`fit` of its texels): those to record now. A copy in the
    /// dispatch overwrites, met at its unordered access on the armed list, is kept aside.
    pub(crate) fn sort(&mut self, list: usize, depth: usize, wanted: u32, held: Vec<P>, mut fit: impl FnMut(&P, [u64; 3]) -> Fit, mut counted: impl FnMut(Fit)) -> Vec<P> {
        if list != self.list || !unordered_alone(wanted) {
            return held;
        }
        let mut now = Vec::new();
        for p in held {
            let f = fit(&p, self.texels);
            counted(f);
            if f == Fit::Whole {
                self.aside.push((depth, p));
            } else {
                now.push(p);
            }
        }
        now
    }

    /// A use of `depth` on `list` asking `wanted`: a read (anything but unordered access alone)
    /// of a texture kept aside gives its copies in back, to record now, before the read.
    pub(crate) fn read(&mut self, list: usize, depth: usize, wanted: u32) -> Vec<P> {
        if list != self.list || unordered_alone(wanted) || self.aside.is_empty() {
            return Vec::new();
        }
        let mut back = Vec::new();
        let mut i = 0;
        while i < self.aside.len() {
            if self.aside[i].0 == depth {
                back.push(self.aside.remove(i).1);
            } else {
                i += 1;
            }
        }
        back
    }

    /// The bind's end: `ok`, the copies kept aside are dropped (their number); else given back.
    pub(crate) fn end(self, ok: bool) -> Result<usize, Vec<P>> {
        if ok { Ok(self.aside.len()) } else { Err(self.aside.into_iter().map(|(_, p)| p).collect()) }
    }
}

thread_local! {
    /// The dispatch being bound on this thread, armed ([`arm`] .. [`bound`]).
    static ARMED: RefCell<Option<Armed<Due>>> = const { RefCell::new(None) };
}

/// Threads with a dispatch armed: 0 whenever the switch is off (the quick way out of [`sort`]
/// and [`read`]).
static ARMING: AtomicUsize = AtomicUsize::new(0);

static ARMS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static READ: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static SHORT: AtomicU64 = AtomicU64::new(0);
static SHAPE: AtomicU64 = AtomicU64::new(0);
static STENCIL: AtomicU64 = AtomicU64::new(0);
static PART: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// `crate::draw`'s dispatch, right before its bind (hook request): whether the dispatch is armed
/// (then [`bound`] must follow the bind). `list` the host list's pointer, `today` and `bound_hash`
/// the program running today and the one bound, `threads` the bound translation's group size,
/// `plain` no raw or checked sibling, `sticky` depth reads held over the list, `groups` the
/// dispatch's groups. Off: one load, false.
#[inline]
pub(crate) fn arm(list: usize, today: Option<&str>, bound_hash: Option<&str>, threads: Option<[u32; 3]>, plain: bool, sticky: bool, groups: [u32; 3]) -> bool {
    if !SKIP.on() {
        return false;
    }
    if !super::twin_skip::on() {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                "{SWITCH} (p09-a4(ii)) is set without CMAC_AMD_TWIN_IN_SKIP (p04-a1), whose held copy in it works on: it does nothing"
            );
        }
        return false;
    }
    if !armed_for(today, bound_hash, threads, plain, sticky) {
        return false;
    }
    let stale = ARMED.with_borrow_mut(|a| a.replace(Armed::new(list, texels(groups))));
    if stale.is_none() {
        ARMING.fetch_add(1, Relaxed);
    }
    ARMS.fetch_add(1, Relaxed);
    true
}

/// The armed dispatch's twin shape, read from the twin's colour texture.
fn fit_of(due: &Due, texels: [u64; 3]) -> Fit {
    // SAFETY: a plain query of a live texture (the held copy keeps it alive).
    let d = unsafe { due.twin.colour.texture.GetDesc() };
    let shape = Shape { width: d.Width, height: d.Height, levels: d.MipLevels, slices: d.DepthOrArraySize, samples: d.SampleDesc.Count };
    fit(texels, shape, due.twin.through.is_some(), due.sub)
}

fn count(f: Fit) {
    match f {
        Fit::Whole => {}
        Fit::Short => {
            SHORT.fetch_add(1, Relaxed);
        }
        Fit::Shape => {
            SHAPE.fetch_add(1, Relaxed);
        }
        Fit::Stencil => {
            STENCIL.fetch_add(1, Relaxed);
        }
        Fit::Part => {
            PART.fetch_add(1, Relaxed);
        }
    }
}

/// p04-a1's `at_use`, the held copies in of `depth` taken for a use on `list` asking `wanted`:
/// those to record now (a copy the armed dispatch overwrites is kept aside). Off or not armed on
/// this thread: one load, `held` as it was.
#[inline]
pub(crate) fn sort(list: usize, depth: usize, wanted: u32, held: Vec<Due>) -> Vec<Due> {
    if held.is_empty() || ARMING.load(Relaxed) == 0 {
        return held;
    }
    ARMED.with_borrow_mut(|a| match a {
        Some(a) => a.sort(list, depth, wanted, held, fit_of, count),
        None => held,
    })
}

/// p04-a1's `at_use`, first: a read of a texture kept aside on `list` gives its copies in back,
/// to record now, before the read. Off or not armed on this thread: one load, none.
#[inline]
pub(crate) fn read(list: usize, depth: usize, wanted: u32) -> Vec<Due> {
    if ARMING.load(Relaxed) == 0 {
        return Vec::new();
    }
    let back = ARMED.with_borrow_mut(|a| a.as_mut().map(|a| a.read(list, depth, wanted)).unwrap_or_default());
    READ.fetch_add(back.len() as u64, Relaxed);
    back
}

/// `crate::draw`'s dispatch, right after its bind (hook request): `armed` what [`arm`] answered,
/// `ok` the bind's answer. Bound, the copies kept aside are left out (counted); the bind failed,
/// they are given back, to record now. Not armed: nothing, at once.
#[inline]
pub(crate) fn bound(armed: bool, ok: bool) -> Vec<Due> {
    if !armed {
        return Vec::new();
    }
    let Some(a) = ARMED.with_borrow_mut(Option::take) else { return Vec::new() };
    ARMING.fetch_sub(1, Relaxed);
    match a.end(ok) {
        Ok(n) => {
            SKIPPED.fetch_add(n as u64, Relaxed);
            Vec::new()
        }
        Err(back) => {
            FAILED.fetch_add(back.len() as u64, Relaxed);
            back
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
    pub arms: u64,
    pub skipped: u64,
    pub read: u64,
    pub failed: u64,
    pub short: u64,
    pub shape: u64,
    pub stencil: u64,
    pub part: u64,
    pub frames: u64,
}

/// The line (tag SHADOWSKIP).
pub(crate) fn line(c: &Counts) -> String {
    let f = c.frames.max(1) as f64;
    format!(
        "shadow twin_in skipped {} (p09-a4(ii), CMAC_AMD_SHADOW_TWIN_SKIP) over {} frames ({:.2} a frame): dispatches of \
         {PROGRAM} armed {}, held copies in its whole grid (2x2 texels a thread) overwrites left out {}; recorded as before: \
         the dispatch also read the texture {}, its bind failed {}, grid short of the twin {}, twin not one level, slice and \
         sample {}, a stencil plane {}, a part of the texture held {}",
        c.skipped,
        c.frames,
        c.skipped as f64 / f,
        c.arms,
        c.skipped,
        c.read,
        c.failed,
        c.short,
        c.shape,
        c.stencil,
        c.part,
    )
}

/// The event's words.
pub(crate) fn words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [pack32(c.skipped, c.arms), pack32(c.read, c.failed), pack32(c.short, c.shape), pack16([c.stencil, c.part, 0, c.frames])]
}

/// Every second (through `rt_post_window`): every 5 s with a dispatch armed, the line and the
/// event. Off it returns at once.
pub(crate) fn window() {
    if !on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let c = Counts {
        arms: ARMS.swap(0, Relaxed),
        skipped: SKIPPED.swap(0, Relaxed),
        read: READ.swap(0, Relaxed),
        failed: FAILED.swap(0, Relaxed),
        short: SHORT.swap(0, Relaxed),
        shape: SHAPE.swap(0, Relaxed),
        stencil: STENCIL.swap(0, Relaxed),
        part: PART.swap(0, Relaxed),
        frames: FRAMES.swap(0, Relaxed),
    };
    if c.arms == 0 {
        return;
    }
    crate::overlay::record::logged("SHADOWSKIP", line(&c));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT, 0, words(&c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: [u32; 6] = crate::barriers::WHOLE;
    const HASH: Option<&str> = Some("ec982aaadc623a49");
    const ONE: Shape = Shape { width: 1024, height: 1024, levels: 1, slices: 1, samples: 1 };

    #[test]
    fn off_or_another_card_nothing_is_armed_and_every_point_gives_back_what_it_got() {
        // (CMAC_AMD_SHADOW_TWIN_SKIP and CMAC_AMD_TWIN_IN_SKIP are never set in the tests: off on
        // either card.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                assert!(!arm(1, HASH, HASH, Some(THREADS), true, false, [32, 32, 1]), "off arms nothing");
                assert_eq!(ARMING.load(Relaxed), 0);
                assert!(ARMED.with_borrow(Option::is_none));
                assert!(bound(false, true).is_empty());
                assert!(bound(false, false).is_empty());
                assert!(read(1, 2, 0x40).is_empty());
                assert!(sort(1, 2, UNORDERED_ACCESS, Vec::new()).is_empty());
                // p04-a1's at_use, the call the hook makes, is as before: nothing held, nothing.
                assert!(super::super::twin_skip::at_use_as(1, 2, UNORDERED_ACCESS).is_empty());
                frame();
                assert_eq!(FRAMES.load(Relaxed), 0);
                assert_eq!(ARMS.load(Relaxed), 0);
            });
        }
        assert!(!crate::amd_speed::on_for(true, false), "never on another card");
    }

    #[test]
    fn only_the_depth_copy_as_proved_is_armed() {
        assert!(armed_for(HASH, HASH, Some(THREADS), true, false));
        assert!(armed_for(Some("EC982AAADC623A49"), HASH, Some(THREADS), true, false));
        assert!(!armed_for(Some("53bf43a0abccda0e"), HASH, Some(THREADS), true, false), "another program today");
        assert!(!armed_for(HASH, Some("53bf43a0abccda0e"), Some(THREADS), true, false), "another program bound");
        assert!(!armed_for(HASH, None, Some(THREADS), true, false));
        assert!(!armed_for(HASH, HASH, Some([8, 8, 1]), true, false), "another group size");
        assert!(!armed_for(HASH, HASH, None, true, false));
        assert!(!armed_for(HASH, HASH, Some(THREADS), false, false), "a raw or checked sibling");
        assert!(!armed_for(HASH, HASH, Some(THREADS), true, true), "depth reads held over the list");
    }

    #[test]
    fn a_thread_writes_two_by_two_texels() {
        assert_eq!(texels([32, 32, 1]), [1024, 1024, 1]);
        assert_eq!(texels([4, 2, 1]), [128, 64, 1]);
        assert_eq!(texels([0, 32, 1]), [0, 1024, 1]);
    }

    #[test]
    fn only_a_whole_grid_over_one_level_and_slice_with_no_stencil_left_out() {
        assert_eq!(fit(texels([32, 32, 1]), ONE, false, WHOLE), Fit::Whole);
        assert_eq!(fit(texels([33, 32, 1]), Shape { width: 1050, ..ONE }, false, WHOLE), Fit::Whole);
        assert_eq!(fit(texels([31, 32, 1]), ONE, false, WHOLE), Fit::Short);
        assert_eq!(fit(texels([32, 31, 1]), ONE, false, WHOLE), Fit::Short);
        assert_eq!(fit(texels([32, 32, 0]), ONE, false, WHOLE), Fit::Short);
        // (A grid counted in threads alone, as the census once did, would call 16 groups short of 512.)
        assert_eq!(fit(texels([16, 16, 1]), Shape { width: 512, height: 512, ..ONE }, false, WHOLE), Fit::Whole);
        assert_eq!(fit(texels([32, 32, 1]), Shape { levels: 2, ..ONE }, false, WHOLE), Fit::Shape);
        assert_eq!(fit(texels([32, 32, 6]), Shape { slices: 6, ..ONE }, false, WHOLE), Fit::Shape);
        assert_eq!(fit(texels([32, 32, 1]), Shape { samples: 4, ..ONE }, false, WHOLE), Fit::Shape);
        assert_eq!(fit(texels([32, 32, 1]), ONE, true, WHOLE), Fit::Stencil);
        assert_eq!(fit(texels([32, 32, 1]), ONE, false, [0, 1, 0, 1, 0, 1]), Fit::Part);
    }

    fn whole(_: &char, t: [u64; 3]) -> Fit {
        fit(t, ONE, false, WHOLE)
    }

    #[test]
    fn the_destination_s_copy_is_kept_aside_and_dropped_after_the_bind() {
        let mut a = Armed::new(10, texels([32, 32, 1]));
        let mut seen = Vec::new();
        let now = a.sort(10, 100, UNORDERED_ACCESS, vec!['a'], whole, |f| seen.push(f));
        assert!(now.is_empty());
        assert_eq!(seen, [Fit::Whole]);
        assert!(a.read(10, 200, 0x40).is_empty(), "a read of another texture");
        assert_eq!(a.end(true), Ok(1));
    }

    #[test]
    fn a_read_of_the_texture_or_a_failed_bind_records_it_as_before() {
        let mut a = Armed::new(10, texels([32, 32, 1]));
        assert!(a.sort(10, 100, UNORDERED_ACCESS, vec!['a'], whole, |_| ()).is_empty());
        assert!(a.read(10, 100, UNORDERED_ACCESS).is_empty(), "unordered access alone is the dispatch's own use");
        assert!(a.read(11, 100, 0x40).is_empty(), "another list");
        assert_eq!(a.read(10, 100, 0x40 | 0x80), vec!['a']);
        assert_eq!(a.end(true), Ok(0));
        let mut b = Armed::new(10, texels([32, 32, 1]));
        assert!(b.sort(10, 100, UNORDERED_ACCESS, vec!['b'], whole, |_| ()).is_empty());
        assert_eq!(b.end(false), Err(vec!['b']));
    }

    #[test]
    fn any_other_use_list_or_fit_records_it_at_the_use() {
        let mut a = Armed::new(10, texels([32, 32, 1]));
        assert_eq!(a.sort(10, 100, 0x40, vec!['r'], whole, |_| ()), vec!['r'], "a read first");
        assert_eq!(a.sort(10, 100, UNORDERED_ACCESS | 0x40, vec!['m'], whole, |_| ()), vec!['m']);
        assert_eq!(a.sort(11, 100, UNORDERED_ACCESS, vec!['l'], whole, |_| ()), vec!['l'], "another list");
        let short = |_: &char, t: [u64; 3]| fit(t, Shape { width: 2048, ..ONE }, false, WHOLE);
        let mut seen = Vec::new();
        assert_eq!(a.sort(10, 100, UNORDERED_ACCESS, vec!['s'], short, |f| seen.push(f)), vec!['s']);
        assert_eq!(seen, [Fit::Short]);
        assert_eq!(a.end(true), Ok(0));
    }

    #[test]
    fn the_line_and_words_say_the_counts() {
        let c = Counts { arms: 40, skipped: 30, read: 1, failed: 0, short: 2, shape: 3, stencil: 4, part: 0, frames: 300 };
        let l = line(&c);
        assert!(l.starts_with("shadow twin_in skipped 30 (p09-a4(ii), CMAC_AMD_SHADOW_TWIN_SKIP) over 300 frames (0.10 a frame)"), "{l}");
        assert!(l.contains("dispatches of ec982aaadc623a49 armed 40"), "{l}");
        assert!(l.contains("a stencil plane 4"), "{l}");
        let w = words(&c);
        assert_eq!(w[0], crate::cutdiag::pack32(30, 40));
        assert_eq!(w[2], crate::cutdiag::pack32(2, 3));
        assert_eq!(w[3], crate::cutdiag::pack16([4, 0, 0, 300]));
        assert!(super::super::super::plan_code(EVENT));
        assert_ne!(EVENT, super::super::twin_skip::EVENT);
        assert_ne!(EVENT, super::super::clear_hint::HINT_EVENT);
    }
}
