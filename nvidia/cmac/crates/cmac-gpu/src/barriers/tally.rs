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
//! and `rt_build_barriers` (932) events carry them.
//!
//! Lane idle2-rtbar (2026-12-23, M-RT1 and the barrier counter patch of the idle-2 plan), AMD cards
//! alone where they need the list's marks (`super::held::track`):
//! - the ray-tracing build calls by what is behind them on their list: the builds of another call
//!   with nothing between (adjacent), of those the ones that could be joined (bottom levels alone, no
//!   decode, no compacted size, no layer scratch, the barriers global, and no range met), and what
//!   kept the others apart (the first command after the call before, by kind, `held::By`); the calls
//!   that build bottom and top levels together; the title's build, rehydrate and copy calls; a line
//!   `ray tracing calls over` (info) and the black box's `rt_join` (950) and `rt_join_why` (951);
//! - the layer's and the title's `Barrier` calls, and of them those with no command since the one
//!   before (back to back; a legacy `ResourceBarrier` through the list counts as a command); the
//!   title's legacy barrier calls, their transitions, those of 2 or more, the split halves dropped;
//!   the copies on the card with nothing but waits between them (pairs, of them those that touch
//!   none of one another's bytes, the runs of 2 or more and the longest); a line `barrier calls ours
//!   over` (info) and the black box's `barrier_runs` (952). What the plan weighs them against: at least 30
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
// Lane idle2-rtbar.
const RT_ADJACENT: usize = SITES + 12;
const RT_JOINABLE: usize = SITES + 13;
const RT_JOINED: usize = SITES + 14;
const RT_MIXED: usize = SITES + 15;
const RT_FRESH: usize = SITES + 16;
/// What ended the tail of the call before, by `held::By` (1..=6).
const RT_BY: usize = SITES + 17;
/// Why an adjacent call was not joinable, by [`RtWhy`].
const RT_WHY: usize = RT_BY + super::held::BY_KINDS;
const RT_TAIL_RECORDED: usize = RT_WHY + RT_WHYS;
const RT_TITLE_BUILDS: usize = RT_TAIL_RECORDED + 1;
const RT_TITLE_REHYDRATES: usize = RT_TAIL_RECORDED + 2;
const RT_TITLE_COPIES: usize = RT_TAIL_RECORDED + 3;
const BARRIER_CALLS: usize = RT_TAIL_RECORDED + 4;
const BACK_TO_BACK: usize = RT_TAIL_RECORDED + 5;
const LEGACY_CALLS: usize = RT_TAIL_RECORDED + 6;
const LEGACY_TRANSITIONS: usize = RT_TAIL_RECORDED + 7;
const LEGACY_MULTI: usize = RT_TAIL_RECORDED + 8;
const LEGACY_BEGIN_ONLY: usize = RT_TAIL_RECORDED + 9;
const COPIES_ALONE: usize = RT_TAIL_RECORDED + 10;
const COPY_PAIRS: usize = RT_TAIL_RECORDED + 11;
const COPY_PAIRS_FREE: usize = RT_TAIL_RECORDED + 12;
const COPY_RUNS: usize = RT_TAIL_RECORDED + 13;
/// The longest run of the window (a maximum, not a sum).
const COPY_LONGEST: usize = RT_TAIL_RECORDED + 14;
const COPY_DROPPED: usize = RT_TAIL_RECORDED + 15;
const SLOTS: usize = RT_TAIL_RECORDED + 16;

/// Why an adjacent ray-tracing call could not be joined to the one before (the first that holds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RtWhy {
    /// It builds a top level (its instance pass, and the bottom levels it reads).
    Top = 0,
    /// It decodes packed indices or quantised positions first (a pass with its own barrier).
    Decode = 1,
    /// A structure asks for its compacted size (the post-build buffer's transitions).
    Post = 2,
    /// A rehydrate, or builds with the layer's scratch.
    Scratch = 3,
    /// A structure, scratch or pool range meets one the calls before it wrote, or a range one of them
    /// reads or writes meets what the other writes (vertices and indices too).
    Overlap = 4,
    /// Its barriers are not the one global barrier (`CMAC_RT_SCOPED_BARRIERS`), or too many ranges.
    Shape = 5,
}
const RT_WHYS: usize = 6;

static COUNT: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

/// The slots, for the shards' fit (sc-barriers-10).
#[cfg(test)]
pub(crate) const SLOTS_USED: usize = SLOTS;
const _: () = assert!(SLOTS <= crate::amd_speed::barrier_tally::shards::TALLY_SLOTS);

fn add(slot: usize, n: u64) {
    if n != 0 {
        // (sc-barriers-10, `CMAC_AMD_COUNTER_SHARDS` on an AMD card: this thread's shard, summed at
        // the window; off, the plain shared add of before.)
        crate::amd_speed::barrier_tally::shards::tally(&COUNT[slot], slot, n);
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

/// A ray-tracing build call (AMD cards alone): what it found behind it (`entry`), whether it builds
/// bottom and top levels together (`mixed`), for an adjacent one why it could not be joined (`why`,
/// `None`: joinable), and whether it was joined (`CMAC_AMD_RT_JOIN_CALLS`).
pub(crate) fn rt_entry(entry: super::held::RtEntry, mixed: bool, why: Option<RtWhy>, joined: bool) {
    use super::held::RtEntry;
    match entry {
        RtEntry::Fresh => add(RT_FRESH, 1),
        RtEntry::Broken(by) => add(RT_BY + by as usize - 1, 1),
        RtEntry::Adjacent => {
            add(RT_ADJACENT, 1);
            match why {
                None => add(RT_JOINABLE, 1),
                Some(why) => add(RT_WHY + why as usize, 1),
            }
        }
    }
    add(RT_MIXED, u64::from(mixed));
    add(RT_JOINED, u64::from(joined));
}

/// A held ray-tracing barrier was recorded ahead of the command that came next.
pub(crate) fn rt_tail_recorded() {
    add(RT_TAIL_RECORDED, 1);
}

/// The title's ray-tracing calls by kind (`crate::rt`: build, rehydrate, copy).
pub(crate) fn rt_title_call(build: bool, rehydrate: bool) {
    add(
        match (build, rehydrate) {
            (_, true) => RT_TITLE_REHYDRATES,
            (true, false) => RT_TITLE_BUILDS,
            (false, false) => RT_TITLE_COPIES,
        },
        1,
    );
}

/// A counted barrier call is recorded, `back` right after another with no command between.
pub(crate) fn barrier_call(back: bool) {
    add(BARRIER_CALLS, 1);
    add(BACK_TO_BACK, u64::from(back));
}

/// A legacy barrier call of the title's: its texture transitions, and its split first halves
/// (dropped).
pub(crate) fn legacy(transitions: u64, begin_only: u64) {
    add(LEGACY_CALLS, 1);
    add(LEGACY_TRANSITIONS, transitions);
    add(LEGACY_MULTI, u64::from(transitions >= 2));
    add(LEGACY_BEGIN_ONLY, begin_only);
}

/// A copy on the card that follows none (the first of a possible run).
pub(crate) fn copy_alone() {
    add(COPIES_ALONE, 1);
}

/// A copy on the card that follows another with nothing but waits between; `free`: it touches no
/// byte of the run's since its last wait (no wait needed between).
pub(crate) fn copy_pair(free: bool) {
    add(COPY_PAIRS, 1);
    add(COPY_PAIRS_FREE, u64::from(free));
}

/// A run of `len` (2 or more) copies ended.
pub(crate) fn copy_run(len: u64) {
    add(COPY_RUNS, 1);
    COUNT[COPY_LONGEST].fetch_max(len, Relaxed);
}

/// `CMAC_AMD_COPY_RUNS` left both waits between two copies out.
pub(crate) fn copy_pair_dropped() {
    add(COPY_DROPPED, 1);
}

/// One window's counts, a frame ×10 (rounded); `frames` the window's frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) x10: [u64; SLOTS],
    pub(crate) frames: u64,
}

impl Window {
    fn of(counts: [u64; SLOTS], frames: u64) -> Window {
        let f = frames.max(1);
        let mut x10 = counts.map(|n| (n * 10 + f / 2) / f);
        // (The longest run is the window's, not a frame's.)
        x10[COPY_LONGEST] = counts[COPY_LONGEST] * 10;
        Window { x10, frames }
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

    /// Lane idle2-rtbar: the ray-tracing calls' line (M-RT1).
    pub(crate) fn rt_line(&self) -> String {
        let by: Vec<String> = ["command", "barrier", "title barrier", "title dispatch", "copy wait", "own uploads"]
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{:.1} {n}", self.a_frame(RT_BY + i)))
            .collect();
        let why: Vec<String> = ["top level", "decode", "compacted size", "layer scratch", "ranges met", "barrier shape"]
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{:.1} {n}", self.a_frame(RT_WHY + i)))
            .collect();
        format!(
            "ray tracing calls over {} frames, a frame: the title's {:.1} build, {:.1} rehydrate, {:.1} copy calls; \
             build calls {:.1}: {:.1} first on their list, {:.1} right behind another's builds (of them {:.1} \
             joinable, {:.1} joined, CMAC_AMD_RT_JOIN_CALLS; not joinable: {}), parted from the one before by {}; \
             {:.1} build bottom and top levels together; {:.1} held barriers recorded at the next command",
            self.frames,
            self.a_frame(RT_TITLE_BUILDS),
            self.a_frame(RT_TITLE_REHYDRATES),
            self.a_frame(RT_TITLE_COPIES),
            self.a_frame(RT_CALLS),
            self.a_frame(RT_FRESH),
            self.a_frame(RT_ADJACENT),
            self.a_frame(RT_JOINABLE),
            self.a_frame(RT_JOINED),
            why.join(", "),
            by.join(", "),
            self.a_frame(RT_MIXED),
            self.a_frame(RT_TAIL_RECORDED),
        )
    }

    /// Lane idle2-rtbar: the barrier calls' line (the counter patch).
    pub(crate) fn calls_line(&self) -> String {
        format!(
            "barrier calls ours over {} frames, a frame: {:.1} Barrier calls (ours and the title's), {:.1} of them \
             right after another with no command between; the title's legacy barrier calls {:.1} with {:.1} \
             transitions, {:.1} of them with 2 or more, {:.1} split first halves dropped; copies on the card {:.1} \
             alone, {:.1} right after another (waits between only), {:.1} of those touching no byte of the run's \
             (no wait needed), {:.1} runs of 2 or more, the longest {:.0}; {:.1} pairs of waits left out \
             (CMAC_AMD_COPY_RUNS)",
            self.frames,
            self.a_frame(BARRIER_CALLS),
            self.a_frame(BACK_TO_BACK),
            self.a_frame(LEGACY_CALLS),
            self.a_frame(LEGACY_TRANSITIONS),
            self.a_frame(LEGACY_MULTI),
            self.a_frame(LEGACY_BEGIN_ONLY),
            self.a_frame(COPIES_ALONE),
            self.a_frame(COPY_PAIRS),
            self.a_frame(COPY_PAIRS_FREE),
            self.a_frame(COPY_RUNS),
            self.a_frame(COPY_LONGEST),
            self.a_frame(COPY_DROPPED),
        )
    }

    /// Lane idle2-rtbar: the black box's `rt_join` (950), `rt_join_why` (951) and `barrier_runs`
    /// (952) payloads: a frame ×10, four to a word (16 bits each, highest first) or two (32 bits);
    /// `switches` (bit 0 `CMAC_AMD_RT_JOIN_CALLS`, bit 1 `CMAC_RT_SCOPED` in force, bit 2
    /// `CMAC_AMD_COPY_RUNS`) in the high 32 bits of the frames' word.
    pub(crate) fn lane_events(&self, switches: u64) -> [[u64; 4]; 3] {
        let x = &self.x10;
        let w16 = |v: u64| v.min(0xFFFF);
        let four = |a: usize, b: usize, c: usize, d: usize| {
            (w16(x[a]) << 48) | (w16(x[b]) << 32) | (w16(x[c]) << 16) | w16(x[d])
        };
        let two = |hi: usize, lo: usize| {
            (x[hi].min(u64::from(u32::MAX)) << 32) | x[lo].min(u64::from(u32::MAX))
        };
        let frames = (switches << 32) | self.frames.min(u64::from(u32::MAX));
        [
            [
                four(RT_ADJACENT, RT_JOINABLE, RT_JOINED, RT_MIXED),
                four(RT_BY, RT_BY + 1, RT_BY + 2, RT_BY + 3),
                four(RT_BY + 4, RT_BY + 5, RT_FRESH, RT_TAIL_RECORDED),
                frames,
            ],
            [
                four(RT_WHY, RT_WHY + 1, RT_WHY + 2, RT_WHY + 3),
                four(RT_WHY + 4, RT_WHY + 5, RT_CALLS, RT_TITLE_BUILDS),
                four(RT_TITLE_REHYDRATES, RT_TITLE_COPIES, RT_FOLDED, RT_BUILDS),
                frames,
            ],
            [
                two(BARRIER_CALLS, BACK_TO_BACK),
                four(LEGACY_CALLS, LEGACY_TRANSITIONS, LEGACY_MULTI, LEGACY_BEGIN_ONLY),
                four(COPIES_ALONE, COPY_PAIRS, COPY_PAIRS_FREE, COPY_RUNS),
                (w16(x[COPY_LONGEST]) << 48) | (w16(x[COPY_DROPPED]) << 32) | self.frames.min(u64::from(u32::MAX)),
            ],
        ]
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
    let mut counts = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    // (sc-barriers-10: what the shards counted since the last window; nothing while none was made.)
    crate::amd_speed::barrier_tally::shards::take_tally(&mut counts);
    if frames == 0 {
        return;
    }
    let window = Window::of(counts, frames);
    tracing::info!("{}", window.line());
    // (sc-barriers-15, the AMD speed plan's W0 counters: nothing unless they are on.)
    crate::amd_speed::barrier_tally::window(frames);
    // (Lane idle2-rtbar: counted on AMD cards; on another the marks are not kept.)
    if super::held::track() {
        tracing::info!("{}", window.rt_line());
        tracing::info!("{}", window.calls_line());
    }
    if mudskipper_blackbox::running() {
        crate::blackbox::note_our_barriers(window.events());
        if super::held::track() {
            let switches = u64::from(crate::rt::join_calls())
                | u64::from(crate::rev4::scoped_rt()) << 1
                | u64::from(super::held::runs()) << 2;
            crate::blackbox::note_rt_join(window.lane_events(switches));
        }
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
