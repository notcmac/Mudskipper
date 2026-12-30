//! X9 of the cut plan (2026-12-25): three small barrier cuts on AMD cards, each off unless asked,
//! each its own switch, each with the same results on the card. (The second may be tried on another
//! card too, `crate::amd_speed::NVIDIA_TRIAL`; what makes it exact names no card.)
//!
//! - `CMAC_AMD_GLOBAL_UAV_AFTER=1` (X9a, PO-K11): a title global barrier whose access before is
//!   exactly UNORDERED_ACCESS and whose access after is SHADER_RESOURCE alone, with a SyncAfter of
//!   shader stages alone, is given UNORDERED_ACCESS after too (`crate::barriers::uav_after`). PAL
//!   (AMD's driver core) adds a GL2 write-back and invalidate to every global barrier whose writer
//!   is a UAV write unless both sides are shader accesses of the unordered kind; with both sides
//!   unordered access it can keep the L2 [public doc: GPUOpen-Drivers/pal
//!   gfx9AcquireReleaseBarrier.cpp, GetGlobalCacheSyncOps]. Whether amdxc takes that path is not
//!   proven; the RGP "+wbL2" count of the on arm says.
//!   **Why exact.** Only an access *after* is added. A barrier makes the writes of its scope
//!   before available and visible to the accesses of its scope after (Microsoft's D3D12 Enhanced
//!   Barriers, "Global Barriers"); naming one more kind of access after waits for the same
//!   writes and makes them visible to more, never to fewer. No byte is written by a barrier, so
//!   nothing reads other contents than before. The pair stays one a global barrier takes (both
//!   in the unordered-access layout's accesses, `Global::global_takes`). Split halves are left
//!   alone (their two halves must name the same accesses).
//! - `CMAC_AMD_WINDOW_MASK_ONCE=1` (X9c, L-K13): the layer's own wait before an indirect draw of
//!   the distant windows' emissive mask (`crate::barriers::Wait::WindowMask`, compute writes
//!   before, the argument fetch and shader reads after) is left out where the D3D12 list holds
//!   nothing recorded since the last such draw's whole call ([`window_redundant`]).
//!   **Why exact.** The wait's sync before is COMPUTE_SHADING alone. The last window draw's
//!   wait, in the same list, already waited for every compute write recorded before it and made
//!   it visible to every argument fetch and shader read after it, the next draw's included (a
//!   barrier orders all the accesses of its scope after it, not only the next command). A second
//!   one adds an order only for compute work recorded between the two. Nothing was: every
//!   command of a host list goes through its `crate::rec::Rec` (the list's deref, its `mark`,
//!   `dispatching`), whose count of commands has not moved since the mark was taken after the
//!   last window draw's call; the self-tuning's checks, which record through the list's quiet
//!   pointer, add to the count by hand (`crate::draw` `check_begin`/`check_finish`). Barriers
//!   between (the title's) record no work and are not counted; a list's reset forgets the mark,
//!   so the first window draw of every list waits. What the wait also says to the layer (a
//!   barrier noted, so no argument sent before it is taken as sent still) is said all the same.
//! - `CMAC_AMD_HEATHAZE_UNSPLIT=1` (PO-K4): an indirect dispatch of HeatHaze's in-scattering
//!   (731a39171b568298, and its sibling 1a90e86251be0059) runs as the title made it, in one part
//!   with no clamp pass and no wait after the clamp, where the record cannot pass 65,535 groups
//!   at the render size: its bound 4 x (ceil(w/16) + 2) x ceil(h/16) ([`haze_bound`]) is at most
//!   [`HAZE_MOST`]. The size is the largest of the views the dispatch has bound (2D, one slice)
//!   and the upscaler's render size where one is known. The record is 43,992 groups in every
//!   frame read back at 2224x1248 (the bound there, stage 2's diagnostics flight), 58,320 at
//!   2560x1440; the +2 columns are measured, not read in the writer, so the margin stays and the
//!   diagnostics build's check of records executed as made (`crate::indirect::record_check`)
//!   counts any that ask more. **Why exact.** One part from group 0 runs the same groups with the
//!   same IDs as the four parts did (the three after the first were empty). The clamp's wait
//!   ordered only the clamp's write of its scratch before the fetch; with no clamp nothing writes
//!   the scratch and the fetch reads the title's own record, ordered by the title's barrier as for
//!   every dispatch executed as made.
//!
//! Counted every report (about 5 s) with any of them on: a `barrier cuts` line and the black
//! box's `barrier_cut` (983).

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// X9a's switch.
pub(crate) const UAV_AFTER: &str = "CMAC_AMD_GLOBAL_UAV_AFTER";
/// X9c's switch.
pub(crate) const WINDOW_ONCE: &str = "CMAC_AMD_WINDOW_MASK_ONCE";
/// PO-K4's switch.
pub(crate) const HAZE_UNSPLIT: &str = "CMAC_AMD_HEATHAZE_UNSPLIT";

/// The largest HeatHaze bound run in one part: 65,535 less a margin of about 8% for the measured,
/// not read, +2 columns of the bound.
pub(crate) const HAZE_MOST: u64 = 60_000;

/// HeatHaze's in-scattering programs, by hash.
const HAZE: [&str; 2] = ["1a90e86251be0059", "731a39171b568298"];

#[cold]
fn switch_on(name: &str, what: &str, amd: bool) -> bool {
    let asked = cmac_core::switch::on(name);
    // (On another card only a name of `crate::amd_speed::NVIDIA_TRIAL` typed on: X9c's, 2026-12-30.)
    let on = crate::amd_speed::on_for_name(name, std::env::var_os(name).is_some(), asked, amd);
    if on && amd {
        tracing::info!("barrier cuts: {what} ({name}, cut plan X9; AMD cards only)");
    } else if on {
        tracing::info!("barrier cuts: {what} ({name}, cut plan X9; a trial on a card that is not AMD's: on)");
    } else if asked {
        tracing::info!("barrier cuts: {name} is for AMD cards alone; off on this card");
    } else {
        tracing::info!("barrier cuts: {name} off");
    }
    on
}

/// X9a on: `CMAC_AMD_GLOBAL_UAV_AFTER=1` on an AMD card, read once.
#[inline]
pub(crate) fn uav_after_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        switch_on(
            UAV_AFTER,
            "title global barriers from unordered access to shader reads name unordered access after too",
            crate::hwinfo::amd_card(),
        )
    })
}

/// X9c on: `CMAC_AMD_WINDOW_MASK_ONCE=1` on an AMD card, or on another as a trial, read once.
#[inline]
pub(crate) fn window_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        switch_on(
            WINDOW_ONCE,
            "the distant windows' wait is left out where nothing was recorded since the last window draw",
            crate::hwinfo::amd_card(),
        )
    })
}

/// PO-K4 on: `CMAC_AMD_HEATHAZE_UNSPLIT=1` on an AMD card, read once.
#[inline]
pub(crate) fn haze_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        switch_on(
            HAZE_UNSPLIT,
            "HeatHaze's indirect dispatches run as made where the render size bounds them under 65,535 groups",
            crate::hwinfo::amd_card(),
        )
    })
}

/// No window mark in a list ([`window_redundant`]).
pub(crate) const NO_MARK: u64 = u64::MAX;

/// X9c's decision: the list's count of commands `now` against the `mark` taken after the last
/// window draw's call (none: [`NO_MARK`]). Left out only where nothing was recorded between.
#[inline]
pub(crate) fn window_redundant(now: u64, mark: u64) -> bool {
    mark != NO_MARK && now == mark
}

/// Whether `hash` is one of HeatHaze's in-scattering programs.
pub(crate) fn is_haze(hash: &str) -> bool {
    HAZE.contains(&hash)
}

/// The most groups in x HeatHaze's record asks at a render size of `w` x `h`: four 8x8 groups for
/// each 16x16 tile of a grid two tiles wider than the screen (43,992 at 2224x1248, 58,320 at
/// 2560x1440, 130,680 at 3840x2160).
pub(crate) fn haze_bound((w, h): (u32, u32)) -> u64 {
    4 * (u64::from(w.div_ceil(16)) + 2) * u64::from(h.div_ceil(16))
}

/// Why a HeatHaze dispatch kept its parts with the switch on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HazeKept {
    /// No render size known: no 2D view bound and no upscaler size.
    NoSize = 0,
    /// The bound passes [`HAZE_MOST`].
    Over = 1,
}

/// PO-K4's decision from the sizes known (the views bound, the upscaler's): the largest of each
/// side, and one part where its bound is at most [`HAZE_MOST`].
pub(crate) fn haze_one_part(sizes: impl IntoIterator<Item = (u32, u32)>) -> Result<u64, (HazeKept, u64)> {
    let largest = sizes.into_iter().fold(None, |most: Option<(u32, u32)>, (w, h)| {
        Some(most.map_or((w, h), |(mw, mh)| (mw.max(w), mh.max(h))))
    });
    let Some(size) = largest.filter(|&(w, h)| w != 0 && h != 0) else { return Err((HazeKept::NoSize, 0)) };
    let bound = haze_bound(size);
    if bound <= HAZE_MOST { Ok(bound) } else { Err((HazeKept::Over, bound)) }
}

static UAV_WIDENED: AtomicU64 = AtomicU64::new(0);
static UAV_GLOBALS: AtomicU64 = AtomicU64::new(0);
static WINDOW_SKIPPED: AtomicU64 = AtomicU64::new(0);
static WINDOW_KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static HAZE_ONE: AtomicU64 = AtomicU64::new(0);
static HAZE_KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static HAZE_LAST_BOUND: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// X9a: of a call's `globals` passed, `widened` were given unordered access after.
pub(crate) fn note_uav_after(widened: u32, globals: usize) {
    UAV_WIDENED.fetch_add(u64::from(widened), Relaxed);
    UAV_GLOBALS.fetch_add(globals as u64, Relaxed);
    if widened > 0 {
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!("barrier cuts: first title global barrier given unordered access after ({UAV_AFTER}; said once)");
        }
    }
}

/// X9c: a window draw's wait left out (`true`) or recorded; recorded for no mark in the list
/// (`first`) or for commands since.
pub(crate) fn note_window(skipped: bool, first: bool) {
    if skipped {
        if WINDOW_SKIPPED.fetch_add(1, Relaxed) == 0 {
            tracing::info!("barrier cuts: first distant window wait left out (a09dcf112c9345a7, {WINDOW_ONCE}; said once)");
        }
    } else {
        WINDOW_KEPT[usize::from(!first)].fetch_add(1, Relaxed);
    }
}

/// PO-K4: a HeatHaze dispatch of `hash` with the decision made of it.
pub(crate) fn note_haze(hash: &str, sizes: &[(u32, u32)], taken: Result<u64, (HazeKept, u64)>) {
    let bound = match taken {
        Ok(bound) => {
            HAZE_ONE.fetch_add(1, Relaxed);
            bound
        }
        Err((why, bound)) => {
            HAZE_KEPT[why as usize].fetch_add(1, Relaxed);
            bound
        }
    };
    HAZE_LAST_BOUND.store(bound, Relaxed);
    // Each program's first decision and each change of it, with what it was made of.
    static SAID: Mutex<Vec<(String, Result<u64, (HazeKept, u64)>)>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.iter().any(|(h, t)| h == hash && *t == taken) {
        return;
    }
    said.retain(|(h, _)| h != hash);
    said.push((hash.to_owned(), taken));
    let what = match taken {
        Ok(_) => "one part, as made (no clamp, no clamp wait)".to_owned(),
        Err((HazeKept::NoSize, _)) => "all parts: no render size known".to_owned(),
        Err((HazeKept::Over, _)) => format!("all parts: over {HAZE_MOST}"),
    };
    tracing::info!(program = hash, sizes = ?sizes, bound, "barrier cuts: HeatHaze dispatch: {what} ({HAZE_UNSPLIT})");
}

/// A title present.
#[inline]
pub(crate) fn frame() {
    if uav_after_on() || window_on() || haze_on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// One window's counts.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Window {
    uav_widened: u64,
    uav_globals: u64,
    window_skipped: u64,
    window_kept: [u64; 2],
    haze_one: u64,
    haze_kept: [u64; 2],
    haze_bound: u64,
    frames: u64,
}

fn on_word(on: (bool, bool, bool)) -> u64 {
    u64::from(on.0) | u64::from(on.1) << 1 | u64::from(on.2) << 2
}

fn line(w: &Window, on: (bool, bool, bool)) -> String {
    let f = w.frames.max(1) as f64;
    let s = |b: bool| if b { "on" } else { "off" };
    format!(
        "barrier cuts (X9; {UAV_AFTER} {}, {WINDOW_ONCE} {}, {HAZE_UNSPLIT} {}) over {} frames, a frame: {:.2} title \
         global barriers given unordered access after of {:.2} passed; {:.2} distant window waits left out, {:.2} kept \
         ({:.2} first in their list, {:.2} for commands since); {:.2} HeatHaze dispatches in one part, {:.2} kept in \
         parts ({:.2} no render size, {:.2} over {HAZE_MOST}), last bound {}",
        s(on.0),
        s(on.1),
        s(on.2),
        w.frames,
        w.uav_widened as f64 / f,
        w.uav_globals as f64 / f,
        w.window_skipped as f64 / f,
        w.window_kept.iter().sum::<u64>() as f64 / f,
        w.window_kept[0] as f64 / f,
        w.window_kept[1] as f64 / f,
        w.haze_one as f64 / f,
        w.haze_kept.iter().sum::<u64>() as f64 / f,
        w.haze_kept[0] as f64 / f,
        w.haze_kept[1] as f64 / f,
        w.haze_bound,
    )
}

/// The black box's `barrier_cut` (983): X9a's globals widened (high 32) and passed (low 32); X9c's
/// waits left out (high 32) and kept (low 32); PO-K4's dispatches in one part, kept for no size,
/// kept over the bound, the last bound (16 bits each, saturating); the frames (high 32) and the
/// switches (bit 0 X9a, bit 1 X9c, bit 2 PO-K4).
fn event(w: &Window, on: (bool, bool, bool)) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [
        pack32(w.uav_widened, w.uav_globals),
        pack32(w.window_skipped, w.window_kept.iter().sum()),
        pack16([w.haze_one, w.haze_kept[0], w.haze_kept[1], w.haze_bound]),
        pack32(w.frames, on_word(on)),
    ]
}

/// Every second from the host's report; every 5 s with a switch on: the line and the event.
pub(crate) fn report() {
    let on = (uav_after_on(), window_on(), haze_on());
    if !(on.0 || on.1 || on.2) {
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
    let w = Window {
        uav_widened: UAV_WIDENED.swap(0, Relaxed),
        uav_globals: UAV_GLOBALS.swap(0, Relaxed),
        window_skipped: WINDOW_SKIPPED.swap(0, Relaxed),
        window_kept: WINDOW_KEPT.each_ref().map(|k| k.swap(0, Relaxed)),
        haze_one: HAZE_ONE.swap(0, Relaxed),
        haze_kept: HAZE_KEPT.each_ref().map(|k| k.swap(0, Relaxed)),
        haze_bound: HAZE_LAST_BOUND.load(Relaxed),
        frames: FRAMES.swap(0, Relaxed),
    };
    if w.frames == 0 {
        return;
    }
    tracing::info!("{}", line(&w, on));
    if mudskipper_blackbox::running() {
        crate::blackbox::note_barrier_cut(event(&w, on));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_off_unless_asked_and_another_card_takes_the_trial_alone() {
        // SAFETY (test): this test alone sets these names, before and after it reads them.
        unsafe {
            std::env::set_var(UAV_AFTER, "1");
            std::env::set_var(WINDOW_ONCE, "1");
            std::env::set_var(HAZE_UNSPLIT, "1");
        }
        for name in [UAV_AFTER, WINDOW_ONCE, HAZE_UNSPLIT] {
            assert_eq!(switch_on(name, "", false), name == WINDOW_ONCE, "{name}");
            assert!(switch_on(name, "", true), "{name}");
        }
        unsafe {
            std::env::remove_var(UAV_AFTER);
            std::env::remove_var(WINDOW_ONCE);
            std::env::remove_var(HAZE_UNSPLIT);
        }
        for name in [UAV_AFTER, WINDOW_ONCE, HAZE_UNSPLIT] {
            assert!(!switch_on(name, "", true), "{name}: off unless asked");
            assert!(!switch_on(name, "", false), "{name}: off unless asked");
        }
    }

    #[test]
    fn a_window_wait_is_left_out_only_with_nothing_recorded_since_the_mark() {
        assert!(window_redundant(7, 7));
        assert!(!window_redundant(8, 7), "a command since");
        assert!(!window_redundant(7, NO_MARK), "no window draw in the list yet");
        assert!(!window_redundant(NO_MARK, NO_MARK));
    }

    #[test]
    fn the_haze_bound_matches_the_measured_records() {
        // Stage 2's diagnostics flight: 43,992 in every read-back at 2224x1248.
        assert_eq!(haze_bound((2224, 1248)), 43_992);
        assert_eq!(haze_bound((2560, 1440)), 58_320);
        assert_eq!(haze_bound((3840, 2160)), 130_680);
        assert_eq!(haze_bound((2960, 1664)), 77_792);
        // Not ceil(w/8) x ceil(h/8), which is 43,368 there.
        assert_ne!(haze_bound((2224, 1248)), u64::from(2224u32.div_ceil(8) * 1248u32.div_ceil(8)));
    }

    #[test]
    fn one_part_only_under_the_margin_and_only_with_a_size() {
        assert_eq!(haze_one_part([(2224, 1248)]), Ok(43_992));
        assert_eq!(haze_one_part([(2560, 1440)]), Ok(58_320));
        assert_eq!(haze_one_part([(3840, 2160)]), Err((HazeKept::Over, 130_680)));
        assert_eq!(haze_one_part([]), Err((HazeKept::NoSize, 0)));
        assert_eq!(haze_one_part([(0, 1248)]), Err((HazeKept::NoSize, 0)));
        // The largest side of each: a half-size view and a full one, or two views wide and tall.
        assert_eq!(haze_one_part([(1112, 624), (2224, 1248)]), Ok(43_992));
        assert_eq!(haze_one_part([(3840, 100), (100, 2160)]), Err((HazeKept::Over, 130_680)));
        // Just under and just over the margin.
        let under = (2560, 1472); // 4 x 162 x 92 = 59,616
        assert_eq!(haze_bound(under), 59_616);
        assert!(haze_one_part([under]).is_ok());
        let over = (2592, 1472); // 4 x 164 x 92 = 60,352
        assert_eq!(haze_one_part([over]), Err((HazeKept::Over, 60_352)));
        assert!(HAZE_MOST < 65_535);
    }

    #[test]
    fn only_heathaze_programs_are_asked() {
        assert!(is_haze("731a39171b568298"));
        assert!(is_haze("1a90e86251be0059"));
        // TrailMap (65,536 groups at any size) keeps its split.
        assert!(!is_haze("0f303afc7d91c03a"));
        assert!(!is_haze("2dc364df5d3278b8"));
    }

    #[test]
    fn the_event_packs_each_item_apart() {
        let w = Window {
            uav_widened: 30,
            uav_globals: 900,
            window_skipped: 40,
            window_kept: [5, 1],
            haze_one: 6,
            haze_kept: [0, 1],
            haze_bound: 43_992,
            frames: 120,
        };
        let e = event(&w, (true, false, true));
        assert_eq!(e[0], 30 << 32 | 900);
        assert_eq!(e[1], 40 << 32 | 6);
        assert_eq!(e[2], 6 << 48 | 1 << 16 | 43_992);
        assert_eq!(e[3], 120 << 32 | 0b101);
        // A bound over 16 bits saturates.
        let e = event(&Window { haze_bound: 130_680, ..w }, (false, false, true));
        assert_eq!(e[2] & 0xFFFF, 0xFFFF);
        assert!(line(&w, (true, true, true)).starts_with("barrier cuts (X9;"));
    }
}
