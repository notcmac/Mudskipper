//! Lane idle-barriers (2026-12-23, M4 of the idle-gap plan): the layer's own barriers counted in
//! every build, so a standing run tells whether they are worth narrowing on the card.
//!
//! - The waits around the layer's copies on the card, by where they stand ([`Site`]) and by what
//!   they wait for: every stage on one side (SYNC_ALL, a drain of the whole card), or narrower; and
//!   the pairs of them `CMAC_COPY_BATCH_BARRIERS` made one ([`Holder::copy_before`]).
//! - The title's texture entries to a shader-read layout given COPY on the host ([`super::side`]),
//!   and of them those whose sync named graphics stages alone: on those the COPY bit is the only
//!   thing that may make the barrier wait for more than the title asked (`crate::barriers` notes:
//!   the layer's own copies read such textures with no barrier of their own, so the bit stays).
//! - The ray-tracing structure build calls: builds, barrier calls and global unordered access
//!   barriers in them, and the trailing ones `CMAC_RT_BARRIER_FOLD` left out (`crate::rt`).
//!
//! The counts are relaxed atomics added once a barrier call or a wait; a line every 5 s
//! (`barriers ours:`, info) and the black box's `copy_waits_ours` (930), `read_widened_ours` (931)
//! and `rt_build_barriers` (932) events carry them. What the plan weighs them against: at least 30
//! full waits a frame, or 3 barriers a ray-tracing call, before narrowing any is worth a build.
//!
//! [`Holder::copy_before`]: super::held

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Where a wait of the layer's around a copy on the card stands (`crate::list`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    /// A copy of buffers (`copy_owned`, buffer to buffer).
    Buffers = 0,
    /// A copy from a host copy into a texture (`crate::list`, the upload of a texture's bytes).
    IntoTexture = 1,
    /// A copy of a title texture into a buffer (`wait_for_copy_dest`).
    TextureToBuffer = 2,
    /// A copy of a texture into a readback item's block (`wait_for_block`).
    ToBlock = 3,
    /// Elsewhere (`crate::barriers::wait` called by itself: between copies through a list
    /// buffer, the pass recorder's constants).
    Other = 4,
}

const SITES: usize = 5;
// Counter slots past the sites.
const FULL: usize = SITES;
const NARROW: usize = SITES + 1;
const SCOPED: usize = SITES + 2;
const PAIRED: usize = SITES + 3;
const ENTRIES: usize = SITES + 4;
const WIDENED: usize = SITES + 5;
const WIDENED_GRAPHICS: usize = SITES + 6;
const RT_CALLS: usize = SITES + 7;
const RT_BUILDS: usize = SITES + 8;
const RT_BARRIER_CALLS: usize = SITES + 9;
const RT_GLOBALS: usize = SITES + 10;
const RT_FOLDED: usize = SITES + 11;
const SLOTS: usize = SITES + 12;

static COUNT: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

fn add(slot: usize, n: u64) {
    if n != 0 {
        COUNT[slot].fetch_add(n, Relaxed);
    }
}

/// A wait around a copy at `site` is asked for.
#[inline]
pub(crate) fn site(site: Site) {
    add(site as usize, 1);
}

/// A wait of the layer's is recorded as the global barrier `global`: full when it names every
/// stage on a side.
#[inline]
pub(crate) fn recorded(global: &super::Global) {
    add(
        if (global.sync[0] | global.sync[1]) & super::SYNC_ALL != 0 {
            FULL
        } else {
            NARROW
        },
        1,
    );
}

/// A wait of the layer's is recorded as buffer barriers (`CMAC_SCOPED_BARRIERS`).
#[inline]
pub(crate) fn scoped() {
    add(SCOPED, 1);
}

/// The wait after a copy and the wait before the next were recorded as one of copies on copies.
#[inline]
pub(crate) fn paired() {
    add(PAIRED, 1);
}

/// A title barrier call's texture entries, those given COPY on the host, and of those the ones
/// whose sync named graphics stages alone.
#[inline]
pub(crate) fn texture_entries(entries: u64, widened: u64, graphics: u64) {
    add(ENTRIES, entries);
    add(WIDENED, widened);
    add(WIDENED_GRAPHICS, graphics);
}

/// One ray-tracing call's builds: `builds` built, `barrier_calls` `ResourceBarrier` calls of which
/// `globals` carried the global unordered access barrier, `folded` trailing ones left out.
pub(crate) fn rt_call(builds: u64, barrier_calls: u64, globals: u64, folded: u64) {
    add(RT_CALLS, 1);
    add(RT_BUILDS, builds);
    add(RT_BARRIER_CALLS, barrier_calls);
    add(RT_GLOBALS, globals);
    add(RT_FOLDED, folded);
}

/// One window's counts, a frame ×10 (rounded); `frames` the window's frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) x10: [u64; SLOTS],
    pub(crate) frames: u64,
}

impl Window {
    fn of(counts: [u64; SLOTS], frames: u64) -> Window {
        let f = frames.max(1);
        Window {
            x10: counts.map(|n| (n * 10 + f / 2) / f),
            frames,
        }
    }

    fn a_frame(&self, slot: usize) -> f64 {
        self.x10[slot] as f64 / 10.0
    }

    /// The log line.
    pub(crate) fn line(&self) -> String {
        let calls = self.x10[RT_CALLS].max(1) as f64;
        let per_call = |slot: usize| self.x10[slot] as f64 / calls;
        format!(
            "barriers ours over {} frames, a frame: copy waits by site {:.1} buffers, {:.1} into textures, {:.1} textures \
             to buffers, {:.1} to blocks, {:.1} else; recorded {:.1} full (every stage on a side), {:.1} narrower, {:.1} \
             as buffer barriers, {:.1} pairs made one; title texture entries {:.1}, {:.1} given COPY, {:.1} of them on \
             graphics stages alone; ray tracing {:.1} build calls, {:.1} builds, a call {:.2} barrier calls, {:.2} \
             global, {:.2} trailing left out (CMAC_RT_BARRIER_FOLD)",
            self.frames,
            self.a_frame(Site::Buffers as usize),
            self.a_frame(Site::IntoTexture as usize),
            self.a_frame(Site::TextureToBuffer as usize),
            self.a_frame(Site::ToBlock as usize),
            self.a_frame(Site::Other as usize),
            self.a_frame(FULL),
            self.a_frame(NARROW),
            self.a_frame(SCOPED),
            self.a_frame(PAIRED),
            self.a_frame(ENTRIES),
            self.a_frame(WIDENED),
            self.a_frame(WIDENED_GRAPHICS),
            self.a_frame(RT_CALLS),
            self.a_frame(RT_BUILDS),
            per_call(RT_BARRIER_CALLS),
            per_call(RT_GLOBALS),
            per_call(RT_FOLDED),
        )
    }

    /// The black box's three events' payloads (`copy_waits_ours`, `read_widened_ours`,
    /// `rt_build_barriers`): a frame ×10, two to a word (high 32 bits, low 32 bits) where four do
    /// not fit, and the window's frames.
    pub(crate) fn events(&self) -> [[u64; 4]; 3] {
        let x = &self.x10;
        let two = |hi: usize, lo: usize| {
            (x[hi].min(u64::from(u32::MAX)) << 32) | x[lo].min(u64::from(u32::MAX))
        };
        let sites = (x[Site::Buffers as usize] + x[Site::Other as usize]).min(u64::from(u32::MAX))
            << 32
            | x[Site::IntoTexture as usize].min(u64::from(u32::MAX));
        let textures = two(Site::TextureToBuffer as usize, Site::ToBlock as usize);
        [
            [two(FULL, NARROW), two(SCOPED, PAIRED), sites, textures],
            [x[ENTRIES], x[WIDENED], x[WIDENED_GRAPHICS], self.frames],
            [
                two(RT_CALLS, RT_BUILDS),
                two(RT_BARRIER_CALLS, RT_GLOBALS),
                x[RT_FOLDED],
                self.frames,
            ],
        ]
    }
}

/// Frames and counts since the last window.
static WINDOW: Mutex<(f64, Option<std::time::Instant>)> = Mutex::new((0.0, None));

/// Every second from the host's report (`frames` since the last): every 5 s, the line and the
/// black box's events.
pub(crate) fn line(frames: f64) {
    let frames = {
        let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        w.0 += frames;
        let now = std::time::Instant::now();
        match w.1 {
            None => {
                w.1 = Some(now);
                return;
            }
            Some(since) if now.duration_since(since) < std::time::Duration::from_secs(5) => return,
            Some(_) => {}
        }
        w.1 = Some(now);
        std::mem::take(&mut w.0).round() as u64
    };
    let counts = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    if frames == 0 {
        return;
    }
    let window = Window::of(counts, frames);
    tracing::info!("{}", window.line());
    if mudskipper_blackbox::running() {
        crate::blackbox::note_our_barriers(window.events());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_counts_a_frame_by_ten_and_packs_two_to_a_word() {
        let mut counts = [0u64; SLOTS];
        counts[Site::Buffers as usize] = 300;
        counts[Site::Other as usize] = 100;
        counts[Site::IntoTexture as usize] = 50;
        counts[FULL] = 400;
        counts[NARROW] = 25;
        counts[RT_CALLS] = 200;
        counts[RT_BARRIER_CALLS] = 800;
        counts[RT_GLOBALS] = 200;
        counts[RT_FOLDED] = 100;
        let w = Window::of(counts, 100);
        assert_eq!(w.x10[FULL], 40);
        let [waits, _, rt] = w.events();
        // (25 over 100 frames: 0.25 a frame, 2.5 ×10, rounded up to 3.)
        assert_eq!(waits[0], (40 << 32) | 3);
        assert_eq!(waits[2], (40 << 32) | 5);
        assert_eq!(rt[0] >> 32, 20);
        assert_eq!(rt[1], (80 << 32) | 20);
        assert_eq!(rt[3], 100);
        let line = w.line();
        assert!(line.contains("recorded 4.0 full"), "{line}");
        assert!(
            line.contains("a call 4.00 barrier calls, 1.00 global, 0.50 trailing left out"),
            "{line}"
        );
    }

    /// Only the waits around copies are counted as copy waits: the clamp's and the distant
    /// windows' are not what `CMAC_SCOPED_BARRIERS` narrows, and would push the count over the bar.
    #[test]
    fn only_the_waits_around_copies_are_copy_waits() {
        use super::super::Wait;
        for wait in [
            Wait::CopyBefore,
            Wait::CopyBetween,
            Wait::CopyAfter,
            Wait::BufferCopyBefore,
            Wait::BufferCopyAfter,
        ] {
            assert!(wait.around_copy());
        }
        assert!(!Wait::ClampAfter.around_copy());
        assert!(!Wait::WindowMask.around_copy());
    }

    /// What `side` adds is what is counted: a pixel-only shader read is given COPY, and counted as
    /// graphics alone; a compute read as widened, not graphics alone; ALL and COPY reads not at all.
    #[test]
    fn the_copy_widening_counted_is_sides() {
        use super::super::{
            ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE, SYNC_ALL, SYNC_COMPUTE_SHADING,
            SYNC_COPY, SYNC_PIXEL_SHADING, copy_widened, side,
        };
        let host = |sync| side(LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE, sync, false).2;
        let pixel = SYNC_PIXEL_SHADING;
        assert_eq!(host(pixel), pixel | SYNC_COPY);
        assert_eq!(copy_widened(pixel, host(pixel)), Some(true));
        let compute = SYNC_COMPUTE_SHADING | SYNC_PIXEL_SHADING;
        assert_eq!(copy_widened(compute, host(compute)), Some(false));
        assert_eq!(copy_widened(SYNC_ALL, host(SYNC_ALL)), None);
        assert_eq!(
            copy_widened(SYNC_COPY | pixel, host(SYNC_COPY | pixel)),
            None
        );
    }
}
