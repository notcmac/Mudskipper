//! The performance panel, in a corner of the output: the title's frame rate and frame time over
//! the last second (with the rate frame generation presents at, while it runs, in brackets after
//! the title's) and a graph of the last frames' times, the same pair for the slowest hundredth and
//! thousandth of the last minute's frames and for its longest frame, how busy the card is and what
//! a frame copies, the process's and the card's memory (the card's as use / budget, one bar; its
//! pools no longer, 2026-12-08), and the host pipelines made and being made. F9 (`cmac_hle`'s gameinput)
//! goes through its sizes: small (one line painted by [`super::painted`]: the rate, the frame time
//! and the 1 % low), medium (this panel, as text) and off. Shown from the start with
//! `CMAC_PERF_OVERLAY` (`mini`, or `1` or `medium`, or `large`). The settings menu, in the middle, shows
//! beside it.
//!
//! 2026-12-22: the medium panel and the FPS counter are painted as a card (`super::card`) from
//! the same figures, handed over as numbers (the sampler's `Sampler::card`): the rate with the
//! rate shown after an arrow, tags of what runs, the last frames' times as a line, the card's and
//! the engine's time a frame and the 1 % low, the card's memory as a bar, how frame generation
//! stands, and under a rule everything else this panel showed. The panel as text described
//! above is still made (`Sampler::panel`) and shown where no thread can paint the card.
//!
//! The same figures are kept while the settings menu's performance page
//! shows (`super::perfpage`, [`keep_sampling`]), and read by it
//! ([`figures`]); the corner's panel is made only while F9 shows it.
//!
//! Hidden, a present reads two atomics here and, since 2026-12-22, a third that says whether the
//! frame before was counted, so that a wait is never taken for a frame (and, at most every 50 ms, F9: [`poll_key`]). Shown, each of the title's frames at the host's present
//! notes its time ([`frame`]) in the one record every view reads (`super::stats`: the small
//! panel's too since 2026-12-22), and four times a second the panel is made anew from counts kept
//! elsewhere: atomics, the frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The panel's size: off, small, medium or large.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Off = 0,
    Small = 1,
    Medium = 2,
    /// After the medium one since 2026-12-22 (`super::card::Large`).
    Large = 3,
}

impl Size {
    pub fn of(n: u32) -> Size {
        match n % 4 {
            1 => Size::Small,
            2 => Size::Medium,
            3 => Size::Large,
            _ => Size::Off,
        }
    }
}

/// Presses of F9 so far (the size is this modulo 4, [`Size::of`]), with the environment's start
/// size; [`UNREAD`] until the environment was read.
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
const UNREAD: u32 = u32::MAX;

/// [`TOGGLES`], read from the environment the first time.
fn toggles() -> u32 {
    let t = TOGGLES.load(Ordering::Acquire);
    if t != UNREAD {
        return t;
    }
    let start = match std::env::var("CMAC_PERF_OVERLAY").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "" | "0" | "off" => Size::Off,
        "mini" | "small" => Size::Small,
        "large" => Size::Large,
        _ => Size::Medium,
    };
    let _ = TOGGLES.compare_exchange(UNREAD, start as u32, Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Mudskipper's FPS counter on cmac (`CMAC_FPS_COUNTER=1`, off; 2026-12-07,
/// plan UI-8, the twin of `MUD_FPS_COUNTER`): while the panel is hidden,
/// the corner shows its first line alone, the rate and the frame time.
fn counter() -> bool {
    // 2026-12-22: an atomic that [`set_counter`] changes, so that the settings menu's row can
    // work at once. It was a `OnceLock`, read from the environment once for the run, so the row
    // did nothing until the next start.
    counter_in(&COUNTER, || std::env::var("CMAC_FPS_COUNTER").is_ok_and(|v| v.trim() == "1"))
}

/// Whether the FPS counter is on: 0 off, 1 on, [`UNREAD`] until the environment was read.
static COUNTER: AtomicU32 = AtomicU32::new(UNREAD);

/// What `slot` says of the FPS counter, set from the environment's word (`start`) the first time.
fn counter_in(slot: &AtomicU32, start: impl FnOnce() -> bool) -> bool {
    match slot.load(Ordering::Relaxed) {
        UNREAD => {
            let _ = slot.compare_exchange(UNREAD, u32::from(start()), Ordering::Relaxed, Ordering::Relaxed);
            slot.load(Ordering::Relaxed) == 1
        }
        on => on == 1,
    }
}

/// Shows the FPS counter, or not, from now on (the settings menu's row, 2026-12-22): at the
/// next present, with no restart.
pub fn set_counter(on: bool) {
    // Under the sampler's lock, as a change of the panel's size: a counter being made as it is
    // switched off is not shown after.
    let _sampler = sampler::lock();
    COUNTER.store(u32::from(on), Ordering::Relaxed);
    if !on && size() == Size::Off {
        super::hide_corner();
    }
}

/// The menu's row switches the counter on and off at once, and the environment's word holds only
/// until then (it was read once for the run).
#[cfg(test)]
#[test]
fn the_counter_follows_the_menu_at_once() {
    let slot = AtomicU32::new(UNREAD);
    assert!(!counter_in(&slot, || false));
    // (The environment is asked once.)
    assert!(!counter_in(&slot, || true));
    slot.store(u32::from(true), Ordering::Relaxed);
    assert!(counter_in(&slot, || false));
    slot.store(u32::from(false), Ordering::Relaxed);
    assert!(!counter_in(&slot, || true));
    // A start with `CMAC_FPS_COUNTER=1`: on until the menu says otherwise.
    let slot = AtomicU32::new(UNREAD);
    assert!(counter_in(&slot, || true));
    assert!(counter_in(&slot, || false));
}

/// The panel's size now.
pub fn size() -> Size {
    Size::of(toggles())
}

/// Whether F9 is held, as last seen.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// F9 seen held or not (by the title's input or by [`poll_key`]): a press shows the next size.
pub fn key(held: bool) {
    if HELD.swap(held, Ordering::AcqRel) != held && held {
        toggle();
    }
}

/// F9 read while the game's window has the focus, at most every [`POLL_EVERY_MS`]: the title does not
/// poll its input at every moment (at the start, while it loads), and a press then was lost. (A
/// press is held for longer than that, and the queries are system calls: not made at each present.)
fn poll_key() {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1;
    let last = LAST.load(Ordering::Relaxed);
    if last != 0 && now - last < POLL_EVERY_MS {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: plain queries of the foreground window and the key's state.
    let ours = unsafe {
        let window = GetForegroundWindow();
        !window.is_invalid() && GetWindowThreadProcessId(window, Some(&mut pid)) != 0 && pid == std::process::id()
    };
    if ours {
        // F9 or F3, as the title's input reports it (`cmac_hle`'s gameinput:
        // F3 is Mudskipper's own key for the panel). This read F9 alone, so
        // while F3 was held it said "not held" and the title's next report
        // counted the same press again: F3 showed the panel and took it
        // away at once (2026-12-11, the user: "the f3 is still buggy, like i
        // click and it pops in the out").
        // SAFETY: as above.
        let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
        key(down(0x78) || down(0x72));
    }
}

/// The time between two readings of F9 by [`poll_key`].
const POLL_EVERY_MS: u64 = 50;

/// The next size: small, medium, large, off, and small again.
pub fn toggle() {
    toggles();
    // Under the sampler's lock, so that a panel being made as it is hidden
    // is not shown after.
    let _sampler = sampler::lock();
    let now = Size::of(TOGGLES.fetch_add(1, Ordering::AcqRel).wrapping_add(1));
    if now == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(now);
}

/// Shows the panel at `size` from now on (the settings menu): as F9 would after enough presses.
pub fn set_size(size: Size) {
    let t = toggles();
    let _sampler = sampler::lock();
    let ahead = (size as u32 + 4 - t % 4) % 4;
    if ahead == 0 {
        return;
    }
    TOGGLES.store(t + ahead, Ordering::Release);
    if size == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(size);
}

// (The panel's sessions, a count of three presses each that started its history anew, went on
// 2026-12-22: the history starts anew when the frames were not counted for a while or a pause
// lies between two, `sampler::count`, and not from size to size.)

/// Frame generation now: frames shown for each of the title's (0: off), its name, whether it is
/// AMD's (one added to each), and whether the rate shown is the title's times that count: so with
/// XeSS's swap chain, which presents the generated frames itself, so that [`presents`] counts only
/// the title's. (So with DLSS-G through Streamline too until 2026-12-22: its frames are counted
/// since, [`presented_more`], and the rate shown is measured.)
pub(super) fn generation() -> (u32, &'static str, bool, bool) {
    // Intel's XeSS frame generation (`crate::xefg`): its swap chain presents the generated
    // frames itself, as Streamline's does. (From larp-amd e1a7de8 and d4dbf22, 2026-12-10.)
    if crate::xefg::presents() {
        let n = crate::xefg::status().map_or(0, |(_, shown)| shown);
        return if n > 1 { (n, "XeSS", false, true) } else { (0, "", false, true) };
    }
    if crate::slfg::live() {
        // 2026-12-22: the count DLSS-G was set to, steady while it is on, and a measured rate
        // (the last value, [`shown_fg_fps`]). It was what DLSS-G said of the last present alone
        // (`crate::slfg::shown_per_frame`: 1 at a frame it made none for) times the title's
        // rate, so the rate shown read double the title's whatever was really shown.
        let n = crate::slfg::generated_each();
        return if n > 0 { (n + 1, "DLSS", false, false) } else { (0, "", false, false) };
    }
    match crate::dlssfg::running() {
        Some(g) => (
            crate::dlssfg::generated_each() + 1,
            g.name(),
            matches!(g, crate::dlssfg::Generator::Fsr | crate::dlssfg::Generator::Ditto),
            false,
        ),
        None => (0, "", false, false),
    }
}

/// Frames shown for each of the title's while frame generation makes some, else 1 or 0
/// (for the log's line the launcher's last-session card reads; 2026-12-21).
pub(crate) fn shown_each() -> u32 {
    // (2026-12-22: through Streamline still what DLSS-G said of the last present, as this line
    // had it; [`generation`] gives the count it was set to since. The log's line is `host`'s.)
    if !crate::xefg::presents() && crate::slfg::live() {
        let n = crate::slfg::shown_per_frame();
        return if n > 1 { n } else { 0 };
    }
    generation().0
}

/// The rate frames are shown at while frame generation makes some, from [`generation`]'s
/// frames shown for each of the title's (`each`) and whether XeSS's swap chain
/// presents them (`streamline`): there our presents count the title's frames only, so the
/// title's rate (`title_fps`) times `each`; with ours, our presents count every frame shown, so
/// their rate (`presents_fps`). `None` while none is generated. From MiniXS (Androtim/MiniXS,
/// GPL-3.0-or-later) c057e8c's `compute_shown_fg_fps` (v2.1.3-rc.1), 2026-12-11: the F1
/// performance page and the recording's line gave the shown rate for our own frame generation
/// only, so with DLSS-G through Streamline or XeSS's they showed none; the F9 panel had it
/// already and is unchanged.
///
/// 2026-12-22: DLSS-G through Streamline is measured as ours is ([`presented_more`]; it was
/// the title's rate times the last frame's count), and a measured rate under
/// [`FG_PAUSED_BELOW`] times the title's is none: frame generation stands aside then, and the
/// rate shown is the title's own.
pub(super) fn shown_fg_fps(title_fps: f64, presents_fps: Option<f64>, each: u32, streamline: bool) -> Option<f64> {
    if each <= 1 {
        return None;
    }
    if streamline {
        return Some(title_fps * f64::from(each));
    }
    presents_fps.filter(|&shown| title_fps > 0.0 && shown >= FG_PAUSED_BELOW * title_fps)
}

/// The frames shown for each of the title's under which frame generation counts as paused:
/// DLSS-G can stand aside frame by frame (no inputs, no camera, a plain frame) while its count
/// stays set, and the swap chain then shows the title's own frames alone. Real ratios are 2 or
/// more; a second it paused for part of still shows its share.
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 2c10381's `FG_PAUSED_BELOW`, which adapted it
/// from recompdev/tequila v0.3.0 (49973e7, GPL-3.0); ported 2026-12-22.
pub(super) const FG_PAUSED_BELOW: f64 = 1.1;
/// The log's "shown with frame generation" rate (lane gdfgfix, 2026-12-22): with our own generators'
/// presents (MVFG, GDFG), what our presents counted since the last line, not the title's rate times the
/// frames each should show (the first GDFG run's line said 62 a second while 30 were shown); with FSR's,
/// DittoSR's, Streamline's or XeSS's swap chains, the title's rate times `each` as before.
pub(crate) fn shown_rate_for_line(title_fps: f64, each: u32) -> f64 {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    let now = (std::time::Instant::now(), presents());
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    let (_, _, amd, streamline) = generation();
    let measured = last.and_then(|(at, n)| {
        let seconds = now.0.duration_since(at).as_secs_f64();
        (seconds > 0.5).then(|| now.1.saturating_sub(n) as f64 / seconds)
    });
    match measured {
        Some(rate) if !amd && !streamline => rate,
        _ => title_fps * f64::from(each),
    }
}

/// Until when (`crate::host::now_ms`) the figures are kept for the
/// performance page; 0: never asked.
static PAGE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// How long one ask of the page keeps them (it asks at each drawing).
const PAGE_KEEPS_MS: u64 = 3000;

/// The settings menu's performance page shows: the figures are kept for a
/// few seconds from now, F9's panel shown or not.
pub(crate) fn keep_sampling() {
    PAGE_UNTIL.store(crate::host::now_ms() + PAGE_KEEPS_MS, Ordering::Relaxed);
}

/// The frame rate as a menu's header shows it ([`live`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Live {
    /// The title's own frames a second over the last one, and a frame's mean time (ms).
    pub fps: f32,
    pub frame_ms: f32,
    /// The rate shown while frame generation makes frames, measured ([`shown_fg_fps`]).
    pub shown: Option<f32>,
    /// The middle one of the last frames' times (ms).
    pub median_ms: f32,
}

/// The frame rate now, for the F1 menu's header (2026-12-22), and the figures kept for it a few
/// seconds more, F3's panel shown or not. None until a frame was counted.
pub fn live() -> Option<Live> {
    keep_sampling();
    sampler::live()
}

/// Whether the performance page asked for the figures lately.
fn page_wants() -> bool {
    let until = PAGE_UNTIL.load(Ordering::Relaxed);
    until != 0 && crate::host::now_ms() < until
}

/// The frame line's figures of its last second, if there was one: the
/// card's busy share (%) and the MB of title memory a frame copied.
pub(crate) fn card_second() -> Option<(f32, f32)> {
    let [busy, copied] = [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
    (!busy.is_nan()).then_some((busy, copied))
}

/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them; since 2026-12-22 the frames Streamline's
/// DLSS-G shows beyond ours too, [`presented_more`]).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Swap chain presents so far (`super::record`).
pub(crate) fn presents() -> u64 {
    PRESENTS.load(Ordering::Relaxed)
}

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// Frames shown by a present beyond the one it was given: those Streamline's frame generation
/// adds to it (`crate::slfg::after_present`), so that the count is of every frame shown there
/// too and the rate shown is measured, not the title's rate times a count. One atomic add at a
/// present DLSS-G generated for, none otherwise. From vodka (skuza-oss/vodka, GPL-3.0-or-later)
/// 2c10381's `presented_more`, ported 2026-12-22.
pub(crate) fn presented_more(n: u64) {
    if n != 0 {
        PRESENTS.fetch_add(n, Ordering::Relaxed);
    }
}

// (2026-12-11, round 3 upstream sync: upstream #5120, liam-mcelhaney122,
// cb8246a6, adds a test-only `presents`; this tree's `presents` above is
// the same reader in every build, so the copy is not taken.)

/// The frame line's figures of its last second, as f32 bits (NaN before
/// the first): the card's busy share in percent (NaN too while it is not
/// known), and the megabytes of title memory a frame copied.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static COPIED: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figures of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: Option<f64>, copied_mb: f64) {
    BUSY.store(
        (busy_percent.unwrap_or(f64::NAN) as f32).to_bits(),
        Ordering::Relaxed,
    );
    COPIED.store((copied_mb as f32).to_bits(), Ordering::Relaxed);
}

pub(crate) use sampler::{Figures, figures, frame, rate_and_time};

/// Frame times (ms) for the 1% low, 0.1% low, and longest frame. Both F9
/// panels use the mean duration of the slowest fraction of title frames.
pub(super) fn frame_lows(times: impl ExactSizeIterator<Item = f32>) -> Option<[f32; 3]> {
    if times.len() < 100 {
        return None;
    }
    slowest(times)
}

/// [`frame_lows`] of any number of frames (none: `None`), for the recording (`super::record`),
/// whose seconds and parts are not held to 100 frames. 2026-12-22: the one meaning of "1% low"
/// for the panels and the recording, which took the 99th percentile's frame until then, so the
/// same frames read differently on F3 and in the file.
pub(super) fn slowest(times: impl ExactSizeIterator<Item = f32>) -> Option<[f32; 3]> {
    let count = times.len();
    if count == 0 {
        return None;
    }
    let mut samples: Vec<_> = times.collect();
    let one = count.div_ceil(100);
    let tenth = count.div_ceil(1000);
    let descending = |a: &f32, b: &f32| b.total_cmp(a);
    samples.select_nth_unstable_by(one - 1, descending);
    let tail = &mut samples[..one];
    tail.sort_unstable_by(descending);
    Some([tail.iter().sum::<f32>() / one as f32, tail[..tenth].iter().sum::<f32>() / tenth as f32, tail[0]])
}

/// The bars of a graph of frame times, in their order: each's height (255 the longest of them,
/// and at least 33.3 ms, a frame at 30 fps) and its colour; one more than half again as long as
/// the median is a hitch. The medium panel's bar graph, a bar a frame, as the grid still draws it
/// where the card cannot be painted; and since 2026-12-22 the card's bars of the last minute, one
/// a second by its slowest frame (`super::card`).
pub(super) fn bars(times: impl Iterator<Item = f32> + Clone) -> Vec<(u8, super::Tone)> {
    let mut sorted: Vec<f32> = times.clone().collect();
    sorted.sort_by(f32::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let top = sorted.last().copied().unwrap_or(0.0).max(1000.0 / 30.0);
    times
        .map(|ms| {
            let tone = if ms > 1.5 * median { super::Tone::Fixed } else { super::Tone::Value };
            ((ms / top * 255.0).clamp(0.0, 255.0) as u8, tone)
        })
        .collect()
}

/// The bars are as the panel made them: as high as their share of the longest frame (of 33.3 ms
/// where none is longer), and a frame over half again the median in the hitch's colour.
#[cfg(test)]
#[test]
fn the_bars_are_shares_of_the_longest_and_mark_hitches() {
    use super::Tone;
    assert!(bars(std::iter::empty()).is_empty());
    // Frames of 10 ms: under the 33.3 ms the graph's top is at least.
    let even = bars([10.0f32; 4].into_iter());
    assert_eq!(even, vec![(76, Tone::Value); 4]);
    // One of 100 ms among them: it is the top, and a hitch.
    let hitch = bars([10.0f32, 10.0, 100.0, 10.0, 16.0].into_iter());
    assert_eq!(hitch, [(25, Tone::Value), (25, Tone::Value), (255, Tone::Fixed), (25, Tone::Value), (40, Tone::Fixed)]);
}

#[cfg(test)]
#[test]
fn frame_lows_match_the_sorted_tail_across_cutoffs_and_ties() {
    for n in [0usize, 99, 100, 101, 200, 999, 1000, 1001, 3600] {
        let mut times: Vec<_> = (0..n).map(|i| (i * 37 % 53 + 5) as f32).collect();
        let got = frame_lows(times.iter().copied());
        if n < 100 {
            assert_eq!(got, None);
            continue;
        }
        times.sort_by(|a, b| b.total_cmp(a));
        let mean = |k: usize| times[..k].iter().sum::<f32>() / k as f32;
        assert_eq!(got, Some([mean(n.div_ceil(100)), mean(n.div_ceil(1000)), times[0]]));
    }
}

/// MiniXS c057e8c's `shown_fg_fps_covers_streamline_xess_and_dlssfg` (v2.1.3-rc.1), on this
/// tree's [`generation`] counts (frames shown for each of the title's, ours one more than those
/// generated), 2026-12-11.
#[cfg(test)]
#[test]
fn shown_fg_fps_covers_streamline_xess_and_ours() {
    // Frame generation off, or nothing generated: none shown.
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 0, false), None);
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 1, false), None);
    assert_eq!(shown_fg_fps(30.0, None, 1, true), None);
    // XeSS's swap chain (and DLSS-G through Streamline until 2026-12-22), 2x and 4x: the title's
    // rate times them.
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 2, true), Some(60.0));
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 4, true), Some(120.0));
    assert_eq!(shown_fg_fps(28.0, None, 2, true), Some(56.0));
    // Ours: our presents count every frame shown.
    assert_eq!(shown_fg_fps(30.0, Some(60.0), 2, false), Some(60.0));
    assert_eq!(shown_fg_fps(30.0, None, 2, false), None);
}

/// 2026-12-22: a measured rate (ours, and DLSS-G's through Streamline since then) that is the
/// title's own is frame generation paused, and none is shown; a rate between is shown as it is,
/// not rounded up to the count set.
#[cfg(test)]
#[test]
fn a_measured_rate_at_the_titles_own_is_frame_generation_paused() {
    assert_eq!(shown_fg_fps(60.0, Some(60.0), 2, false), None);
    assert_eq!(shown_fg_fps(60.0, Some(65.0), 2, false), None);
    assert_eq!(shown_fg_fps(60.0, Some(67.0), 2, false), Some(67.0));
    assert_eq!(shown_fg_fps(60.0, Some(90.0), 2, false), Some(90.0));
    assert_eq!(shown_fg_fps(60.0, Some(119.0), 2, false), Some(119.0));
    // (No rate of the title's yet: nothing to hold the presents' against.)
    assert_eq!(shown_fg_fps(0.0, Some(120.0), 2, false), None);
}

/// 2026-12-22: the recording's seconds and parts hold fewer than 100 frames at times; their lows
/// are the same sums as the panels' ([`frame_lows`], which waits for 100).
#[cfg(test)]
#[test]
fn slowest_gives_the_lows_of_any_number_of_frames() {
    assert_eq!(slowest(Vec::<f32>::new().into_iter()), None);
    assert_eq!(slowest([10.0f32].into_iter()), Some([10.0, 10.0, 10.0]));
    // Under 100 frames the slowest hundredth is one frame, the longest.
    let times: Vec<f32> = (0..50).map(|i| 10.0 + i as f32).collect();
    assert_eq!(frame_lows(times.iter().copied()), None);
    assert_eq!(slowest(times.iter().copied()), Some([59.0, 59.0, 59.0]));
    // From 100 frames on they are the panels'.
    let times: Vec<f32> = (0..250).map(|i| (i * 37 % 53 + 5) as f32).collect();
    assert_eq!(slowest(times.iter().copied()), frame_lows(times.iter().copied()));
}

mod sampler {
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::card::{self, Card};
    use super::super::stats::Record;
    use super::super::{Band, Panel, Row, Span, Tile, Tone};
    use super::{BUSY, COPIED, Ordering, Size, TOGGLES, page_wants, toggles};

    /// The panel's width in characters with English labels: its values are
    /// laid against it, and [`Panel::fit`] widens the panel when a
    /// translated label needs more. The graph has a bar for each three
    /// pixels of the width before scaling ([`graph`] frames).
    const COLUMNS: u16 = 30;
    /// The frames the graph has bars for at a panel `columns` wide.
    fn graph(columns: u16) -> usize {
        usize::from(columns) * 4
    }
    /// How often the panel is made anew.
    const REFRESH: Duration = Duration::from_millis(250);
    /// The frames the rate and the time are of: the last second's.
    const RATE_OVER_MS: f32 = 1000.0;
    // (The frames the lows and the longest frame are of, the last minute's, are the record's
    // since 2026-12-22: `super::super::stats`.)
    /// The samples of the presents' count the presented rate is over: those of the last
    /// second, whatever the view's refresh (2026-12-22; it was the last five, which are two
    /// seconds of them at the small panel's two refreshes a second).
    const PRESENTS_OVER: Duration = Duration::from_secs(1);

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The frames, for every view: the small panel's too since 2026-12-22 (`painted` kept
        /// a minute of its own). It was the last frame's moment, a minute of times and their
        /// sum here, started anew with each session of the panel.
        record: Record,
        /// The last frames' times, milliseconds, oldest first.
        times: VecDeque<f32>,
        /// When the corner was last made anew, and the size it was made for.
        refreshed: Option<(Instant, Size)>,
        /// The presents' count at the last refreshes, oldest first.
        presents: VecDeque<(Instant, u64)>,
        /// The widest the panel was made while it shows: it does not
        /// narrow again as a row comes and goes or a figure loses a digit,
        /// which would move every value at the refresh.
        columns: u16,
        /// The submitting thread's and the card's clocks and the draws at
        /// the frame before (`crate::host::frame_clocks`,
        /// `crate::draw::drawn`), and each of the last frames' card time,
        /// submitting thread's time (ms) and draws, beside [`Sampler::times`];
        /// and, since 2026-12-22, the part of the submitting thread's time
        /// that is preparing alone (the card's "CPU", [`Sampler::card`]).
        clocks: Option<([u64; 3], u64)>,
        steps: VecDeque<[f32; 4]>,
        /// The slowest frame (ms) of each second of frames gone by, oldest first, at most
        /// `card::SECONDS` of them, and of the second being counted its frames' time so far
        /// and its slowest (2026-12-22, the card's bars of the last minute).
        seconds: VecDeque<f32>,
        second: (f32, f32),
    }

    /// What the performance page shows of the frames ([`figures`]).
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(crate) struct Figures {
        /// The last second's frames: rate, mean time (ms), and the rate
        /// presented while frame generation runs.
        pub(crate) fps: f32,
        pub(crate) frame_ms: f32,
        pub(crate) shown_fps: Option<f64>,
        /// The last minute's slowest hundredth and thousandth (mean ms) and
        /// longest frame ([`super::frame_lows`]).
        pub(crate) lows: Option<[f32; 3]>,
        /// The graph's frames: how many, shortest, median and longest (ms).
        pub(crate) history: (usize, [f32; 3]),
        /// The last second's means a frame: the card's time (the frame less
        /// the card's idle with nothing of ours queued), the submitting
        /// thread's (preparing and waiting for the card), the draws.
        pub(crate) card_ms: f32,
        pub(crate) submit_ms: f32,
        pub(crate) draws: f32,
    }

    /// The figures as they stand, while they are kept (F9's panel shows,
    /// or the page asked lately) and a frame has been timed.
    pub(crate) fn figures() -> Option<Figures> {
        lock().as_ref().and_then(Sampler::figures)
    }

    /// [`super::live`]'s figures: the last second's alone, so that the lock is held for no more
    /// than a sum.
    pub(super) fn live() -> Option<super::Live> {
        let held = lock();
        let s = held.as_ref()?;
        let (n, sum) = s.record.last_frames(RATE_OVER_MS);
        if n == 0 {
            return None;
        }
        let presented = presents_rate(&s.presents);
        let mut times: Vec<f32> = s.times.iter().copied().collect();
        drop(held);
        let fps = n as f32 * 1000.0 / sum;
        let (each, _, _, streamline) = super::generation();
        let shown = super::shown_fg_fps(f64::from(fps), presented, each, streamline).map(|v| v as f32);
        times.sort_by(f32::total_cmp);
        let median_ms = times.get(times.len() / 2).copied().unwrap_or(sum / n as f32);
        Some(super::Live { fps, frame_ms: sum / n as f32, shown, median_ms })
    }

    /// The change of a counter that starts again from 0 at the frame line.
    fn since(now: u64, before: u64) -> u64 {
        if now >= before { now - before } else { now }
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the present before counted its frame here: not while nothing shows. The first
    /// frame counted after that starts the record anew ([`count`]), so the wait is not taken for
    /// a frame (2026-12-22).
    static COUNTING: AtomicBool = AtomicBool::new(false);

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        super::poll_key();
        let size = Size::of(toggles());
        // (The FPS counter and the settings menu's performance page keep the
        // sampler going too; ours, 2026-12-07, UI-8, kept in the R5-3 merge.)
        if size == Size::Off && !page_wants() && !super::counter() {
            // (One more atomic read at a hidden present, 2026-12-22; written once as the
            // counting stops.)
            if COUNTING.load(Ordering::Relaxed) {
                COUNTING.store(false, Ordering::Relaxed);
            }
            return;
        }
        // (2026-12-22: the small panel's frames are counted here too, under this one lock as
        // they were under `painted`'s. It kept a record of its own, so the average and the
        // lows began again at each press of F3, and this one took the whole time the small
        // panel showed for one frame when it was fed again.)
        let mut held = lock();
        let size = Size::of(TOGGLES.load(Ordering::Acquire));
        if size == Size::Off && !page_wants() && !super::counter() {
            COUNTING.store(false, Ordering::Relaxed);
            return;
        }
        let now = Instant::now();
        // (Read, and written only at the first frame counted again: no locked instruction at
        // each present.)
        let resumed = !COUNTING.load(Ordering::Relaxed);
        if resumed {
            COUNTING.store(true, Ordering::Relaxed);
        }
        let s = count(&mut held, now, resumed, (crate::host::frame_clocks(), crate::draw::drawn()));
        // The corner is made anew four times a second, the small panel painted twice; and at
        // once when the size changed, from the frames counted for the size before.
        let every = if size == Size::Small { super::super::painted::EVERY } else { REFRESH };
        if s.refreshed.is_some_and(|(at, made_for)| made_for == size && now.duration_since(at) < every) {
            return;
        }
        let (n, sum) = s.record.last_frames(RATE_OVER_MS);
        // (The small panel shows a rate, and one over a few milliseconds is not one.)
        if size == Size::Small && sum < super::super::painted::MIN_RATE_MS {
            return;
        }
        s.refreshed = Some((now, size));
        note_presents(&mut s.presents, now, super::presents());
        match size {
            // 2026-12-22: the card, painted from the figures on the panels' thread; the grid's
            // panel as before only where there is no such thread.
            Size::Medium | Size::Large => {
                let mut card = s.card(false);
                if size == Size::Large {
                    card.times = s.record.newest(card::LINE_FRAMES_LARGE);
                    card.large = Some(s.large(&card));
                }
                if super::super::show_card_in_corner(card).is_err() {
                    let panel = s.panel().fit(s.columns);
                    s.columns = panel.columns;
                    super::super::show_in_corner(panel);
                }
            }
            Size::Small => {
                let fps = f64::from(n as f32 * 1000.0 / sum);
                let (each, _, _, multiplied) = super::generation();
                let shown = super::shown_fg_fps(fps, presents_rate(&s.presents), each, multiplied);
                super::super::painted::show(fps, s.record.lows(), shown);
            }
            Size::Off if super::counter() => {
                if super::super::show_card_in_corner(s.card(true)).is_err() {
                    super::super::show_in_corner(s.counter());
                }
            }
            Size::Off => {}
        }
    }

    /// Counts the frame that ends at `now` in `held`'s record, which is started anew first
    /// (and then holds no frame yet) when there is none, when the frames were not counted for a
    /// while before this one (`resumed`), or when a pause lies before it
    /// (`super::super::stats::PAUSE`: a load, the window left). 2026-12-22: it was started anew
    /// with the panel's session alone, so one that was not fed for a while (the menu's page
    /// closed, the small panel shown) took the wait for one giant frame: the rate fell to
    /// about 0 for a second, and the average, the lows and the longest frame were wrong for a
    /// minute. `clocks`: `crate::host::frame_clocks` and `crate::draw::drawn` now.
    fn count(held: &mut Option<Sampler>, now: Instant, resumed: bool, clocks: ([u64; 3], u64)) -> &mut Sampler {
        let anew = held.as_ref().is_none_or(|s| resumed || s.record.paused(now));
        if anew {
            // (As wide as it was made through a pause while it shows: it does not narrow.)
            let columns = held.as_ref().filter(|_| !resumed).map_or(COLUMNS, |s| s.columns);
            #[cfg(not(test))]
            super::super::stats::newest::begin();
            *held = Some(Sampler {
                record: Record::new(now),
                times: VecDeque::with_capacity(graph(COLUMNS) + 1),
                refreshed: None,
                presents: VecDeque::with_capacity(8),
                clocks: None,
                steps: VecDeque::with_capacity(graph(COLUMNS) + 1),
                seconds: VecDeque::with_capacity(super::super::card::SECONDS + 1),
                second: (0.0, 0.0),
                columns,
            });
        }
        let s = held.as_mut().expect("made above");
        let before = s.clocks.replace(clocks);
        if !anew {
            let ms = s.record.frame(now);
            // (For the lines drawn at each present; a test's frames are not the engine's.)
            #[cfg(not(test))]
            super::super::stats::newest::push(ms, now);
            s.times.push_back(ms);
            while s.times.len() > graph(s.columns) {
                s.times.pop_front();
            }
            // The second being counted: closed once its frames make one up (two adds and a
            // compare a frame).
            s.second = (s.second.0 + ms, s.second.1.max(ms));
            if s.second.0 >= SECOND_MS {
                s.seconds.push_back(s.second.1);
                if s.seconds.len() > super::super::card::SECONDS {
                    s.seconds.pop_front();
                }
                s.second = (0.0, 0.0);
            }
            if let Some((was, drawn)) = before {
                let [prepared, waited, idle] = [0, 1, 2].map(|i| since(clocks.0[i], was[i]) as f32 / 1000.0);
                let draws = clocks.1.saturating_sub(drawn) as f32;
                s.steps.push_back([(ms - idle).clamp(0.0, ms), prepared + waited, draws, prepared]);
                if s.steps.len() > graph(COLUMNS) {
                    s.steps.pop_front();
                }
            }
        }
        s
    }

    /// The frames' time that makes one of the card's seconds ([`Sampler::seconds`]).
    const SECOND_MS: f32 = 1000.0;

    /// Notes the count of presents at a refresh, and keeps the samples the presented rate is
    /// over: back to the newest that is [`PRESENTS_OVER`] old (all of them, before one is).
    fn note_presents(presents: &mut VecDeque<(Instant, u64)>, now: Instant, count: u64) {
        presents.push_back((now, count));
        while presents.len() > 2 && now.saturating_duration_since(presents[1].0) >= PRESENTS_OVER {
            presents.pop_front();
        }
    }

    fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
        Span {
            column,
            text: text.into(),
            tone,
        }
    }

    /// A span that ends at the panel's right edge.
    fn right(text: impl Into<String>, tone: Tone) -> Span {
        let text = text.into();
        span(COLUMNS.saturating_sub(cmac_core::i18n::display_width(&text) as u16), text, tone)
    }

    /// A thin line across between the panel's sections (2026-12-08,
    /// Mudskipper's look).
    fn rule() -> Row {
        Row { band: Band::Rule, spans: Vec::new() }
    }

    /// The title band's note: what upscales and, while frames are made
    /// between the title's, how many are shown for each ("DLSS · 2x").
    /// 2026-12-08, Mudskipper's look. 2026-12-22: while frame generation is set and stands
    /// aside (`paused`: under `super::FG_PAUSED_BELOW` shown for each of the title's frames),
    /// the count is followed by the word for it ("DLSS · 2x paused"), and no rate shown is given.
    fn title_note(each: u32, paused: bool) -> String {
        let upscaler = match crate::dlss::upscaler() {
            crate::dlss::DLSS => "DLSS",
            crate::dlss::FSR => "FSR",
            _ => "",
        };
        let made = if paused { format!("{each}x {}", cmac_core::i18n::text("perf.fg_paused")) } else { format!("{each}x") };
        match (upscaler, each > 1) {
            ("", false) => String::new(),
            ("", true) => made,
            (u, false) => u.to_owned(),
            (u, true) => format!("{u} \u{b7} {made}"),
        }
    }

    /// A row of a label at the left and its value at the right.
    fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
        Row {
            band: Band::Plain,
            spans: vec![span(0, label, Tone::Dim), right(value, tone)],
        }
    }

    /// A frame time alone: "7.2 ms", with a decimal under 100 ms (2026-12-08, the tiles' notes
    /// and the longest frame in Mudskipper's look).
    fn time(ms: f32) -> String {
        if ms < 99.95 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
    }

    /// A tile of the last minute's frames: the rate a frame time of `ms` makes, large, and the
    /// time under it; "-" before enough frames were counted (2026-12-08).
    fn tile(key: &str, ms: Option<f32>, tone: Tone) -> Tile {
        let label = cmac_core::i18n::text(key).to_owned();
        match ms {
            Some(ms) => Tile { label, value: format!("{:.0}", 1000.0 / ms.max(0.001)), note: format!("fps \u{b7} {}", time(ms)), tone },
            None => Tile { label, value: "-".to_owned(), note: String::new(), tone: Tone::Dim },
        }
    }

    /// A frame time as the rate it makes and itself, in the columns every
    /// such row shares: "<rate> fps  <time> ms", the time with a decimal
    /// under 100 ms.
    pub(crate) fn rate_and_time(ms: f32) -> String {
        let time = if ms < 99.95 { format!("{ms:.1}") } else { format!("{ms:.0}") };
        format!("{:>3.0} fps {time:>6} ms", 1000.0 / ms.max(0.001))
    }

    fn gb(bytes: u64) -> f64 {
        bytes as f64 / f64::from(1u32 << 30)
    }

    /// The rate frame generation presents at, in the head.
    const GENERATED: [u8; 3] = [132, 204, 148];

    // (The card's memory by the layer's pools, a row and a bar for each, and their colours were
    // taken out on 2026-12-08, the user's word: the VRAM row alone, see Sampler::panel.)

    /// The rate of our presents over the last samples of their count.
    /// (It was `shown_rate`, which gave it only while our own frame generation
    /// generated; [`super::shown_fg_fps`] decides that now, MiniXS c057e8c,
    /// 2026-12-11.)
    fn presents_rate(presents: &VecDeque<(Instant, u64)>) -> Option<f64> {
        match (presents.front(), presents.back()) {
            (Some(&(t0, c0)), Some(&(t1, c1))) if t1 > t0 => Some((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64()),
            _ => None,
        }
    }

    fn memory_usage_text(used: u64, total: u64) -> String {
        format!("{:.1} / {:.1} GB", gb(used), gb(total))
    }

    /// Available and total physical RAM, sampled only when the F9 panel refreshes.
    fn physical_memory() -> Option<(u64, u64)> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

        // SAFETY: MEMORYSTATUSEX is plain data filled by the Win32 call.
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: dwLength is initialized to the exact structure size.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
        ok.then_some((status.ullAvailPhys, status.ullTotalPhys))
    }

    impl Sampler {
        /// The page's figures ([`Figures`]); none before a frame was timed.
        fn figures(&self) -> Option<Figures> {
            // (2026-12-22: the last second of the record's frames. It was of the graph's 120
            // frames at most, less than a second above 120 frames a second.)
            let (n, sum) = self.record.last_frames(RATE_OVER_MS);
            if n == 0 {
                return None;
            }
            let (counted, steps) = self.steps_of(n);
            let mean = |v: f32| if counted > 0 { v / counted as f32 } else { 0.0 };
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let history = (sorted.len(), [sorted[0], sorted[sorted.len() / 2], sorted[sorted.len() - 1]]);
            // (Upstream's `frame_lows` since the R5-3 merge, 2026-12-07.)
            let lows = self.record.lows();
            let fps = n as f32 * 1000.0 / sum;
            // The rate shown with frame generation, Streamline's DLSS-G and XeSS's among it
            // (MiniXS c057e8c, 2026-12-11; ours only before).
            let (each, _, _, streamline) = super::generation();
            Some(Figures {
                fps,
                frame_ms: sum / n as f32,
                shown_fps: super::shown_fg_fps(f64::from(fps), presents_rate(&self.presents), each, streamline),
                lows,
                history,
                card_ms: mean(steps[0]),
                submit_ms: mean(steps[1]),
                draws: mean(steps[2]),
            })
        }

        /// The sums of the newest `n` frames' steps ([`Sampler::steps`]) and how many there
        /// were to sum (fewer than `n` while the clocks were read for fewer).
        fn steps_of(&self, n: usize) -> (usize, [f32; 4]) {
            let mut steps = [0.0f32; 4];
            let counted = self.steps.len().min(n);
            for s in self.steps.iter().rev().take(counted) {
                for (to, v) in steps.iter_mut().zip(s) {
                    *to += v;
                }
            }
            (counted, steps)
        }

        /// The figures F3's card is painted from (`super::super::card`, 2026-12-22): the
        /// medium panel's, as numbers; `counter`: those of its first line alone, for the FPS
        /// counter. Made at the present, so nothing is put into words here (the painting
        /// thread does that): the counts are copied and the same queries made as for the
        /// panel before ([`Sampler::panel`], still made where the card cannot be painted).
        fn card(&self, counter: bool) -> Card {
            let (n, sum) = self.record.last_frames(RATE_OVER_MS);
            let rate = (n > 0).then(|| (n as f32 * 1000.0 / sum, sum / n as f32));
            let (each, name, _, multiplied) = super::generation();
            // The rate shown by the one rule of the panel, the page and the recording
            // (`super::shown_fg_fps`): counted from the presents, never the title's rate times
            // the count set, except with XeSS's swap chain, whose presents are not ours to
            // count (the card marks that rate "~").
            let presented = presents_rate(&self.presents);
            let shown = rate.and_then(|(fps, _)| super::shown_fg_fps(f64::from(fps), presented, each, multiplied));
            // How it stands, by what is counted: set with a rate of presents known and none
            // shown is the panel's "paused"; asked for (`crate::dlssfg::asked`, or XeSS's swap
            // chain made) with no generator set is "on, not running".
            let asked = crate::dlssfg::asked() > 0 || crate::xefg::presents();
            let making = card::making(asked, each, rate.is_some() && presented.is_some(), shown.is_some());
            let head = Card {
                counter,
                rate,
                shown: shown.map(|shown| shown as f32),
                shown_estimated: multiplied && shown.is_some(),
                generation: card::Generation { each, name, making },
                ..Card::default()
            };
            if counter {
                return head;
            }
            let (counted, steps) = self.steps_of(n);
            let mean = |v: f32| (counted > 0).then(|| v / counted as f32);
            // The card's last second, from the frame line (NaN: not known).
            let [busy, copied] = [&BUSY, &COPIED].map(|v| Some(f32::from_bits(v.load(Ordering::Relaxed))).filter(|v| !v.is_nan()));
            let [made, loaded, being_made, waiting] = crate::pipeline::host_counts();
            Card {
                run: card::Run {
                    upscaler: crate::dlss::upscaler(),
                    // Ray Reconstruction took the last upscaling DLSS made (`crate::rr::took`),
                    // and can still: not merely asked for.
                    rr: crate::dlss::dlss_upscaling() && crate::rr::ready() && crate::rr::switching(false),
                    // Host ray tracing was set up in this run: the title asked for ray tracing
                    // structures (its builder's hooks set it up at the first ask, `crate::rt`)
                    // and it is not switched off (`CMAC_RT`). Once set up it stays so for the
                    // run: it is not a count of the rays a frame traces.
                    rt: crate::rt::hardware(),
                    hdr: crate::hdr::hdr_active(),
                },
                times: self.record.newest(card::LINE_FRAMES),
                // "GPU": the mean, over the last second's frames, of the frame's time less the
                // time the card had nothing of ours queued on either host queue. Known only
                // while the card's clock watches both queues (the frame line then gives the
                // busy share): without it the idle time stays 0 and this would be the frame
                // time itself, a guess, so none is given.
                gpu_ms: mean(steps[0]).filter(|_| busy.is_some()),
                // "Engine CPU": the mean, over the last second's frames, of the time the
                // engine's submitting thread spent preparing a frame's submissions before they
                // were sent to the card (`crate::host::frame_clocks`' first clock: the title's
                // memory copied, textures detiled). It is the engine's own work on that one
                // thread. It is not the game's threads' time, not the engine's other threads'
                // (recording, translating shaders), and not the wait for the card, which the
                // menu's page adds to it as "Submitting per frame". None before the clocks
                // were read twice, and none where they read 0.
                cpu_ms: mean(steps[3]).filter(|&ms| ms > 0.0),
                lows: self.record.lows(),
                average: self.record.average(),
                // What the game uses of the card's own memory, and what Windows gives it.
                // (Asked of the host that is there: none is made for it.)
                vram: crate::host::host_if_initialized().and_then(|h| h.video_memory_groups()).map(|g| (g[0][1], g[0][0])),
                seconds: self.seconds.iter().copied().collect(),
                busy,
                copied_mb: copied,
                ram: physical_memory().map(|(available, total)| (total.saturating_sub(available), total)),
                commit: crate::host::private_bytes(),
                pipelines: made + loaded,
                compiling: (waiting > 0).then(|| (being_made, waiting.saturating_sub(being_made))),
                ..head
            }
        }

        /// What the large panel shows beside `card`'s figures (2026-12-22): made at the present
        /// too, four times a second, from atomics and one pass over the last minute's times.
        fn large(&self, card: &Card) -> card::Large {
            let cap = crate::frame::cap_rendered();
            let output = super::super::specs::output_size();
            let rendered = output.map(|[w, h]| {
                if crate::dlss::upscaler() == crate::dlss::OWN {
                    return [w, h];
                }
                let (w, h) = crate::dlss::render_size(w as i32, h as i32);
                [w.max(0) as u32, h.max(0) as u32]
            });
            card::Large {
                limit: card::limit(card.rate, cap, card.busy, card.gpu_ms, card.cpu_ms),
                cap,
                spread: self.record.spread(card::SPREAD, card::SPREAD_TOP, card::AT_60_AND_30),
                // (Asked by the painting thread: the first ask reads the registry and the
                // firmware's tables, nothing for a present.)
                names: None,
                output,
                rendered,
            }
        }

        /// The FPS counter: the panel's rate line alone (2026-12-07, UI-8;
        /// the head, not the first row, since the panel has Mudskipper's
        /// title band above it, 2026-12-08). (The grid's, since 2026-12-22
        /// only where the card's first line cannot be painted.)
        fn counter(&self) -> Panel {
            let rows = self.panel().rows.into_iter().filter(|r| r.band == Band::Head).take(1).collect();
            Panel { columns: COLUMNS, rows }
        }

        fn panel(&self) -> Panel {
            // The title's frames: the last second's rate, large, and its
            // frame time; after the rate, in brackets, what the swap chain
            // was given while frame generation runs.
            let (n, sum) = self.record.last_frames(RATE_OVER_MS);
            let (each, _, _, streamline) = super::generation();
            // 2026-12-22: the one rule of the page and the recording (`super::shown_fg_fps`):
            // measured from the presents' count, DLSS-G's through Streamline too, and none while
            // frame generation is paused. It was the title's rate times what DLSS-G said of the
            // last present there, and with ours the presents' rate even while none was made.
            let presented = presents_rate(&self.presents);
            let shown = if n > 0 { super::shown_fg_fps(f64::from(n as f32 * 1000.0 / sum), presented, each, streamline) } else { None };
            // Set, with a rate of presents known, and none shown: it stands aside.
            let paused = each > 1 && n > 0 && presented.is_some() && shown.is_none();
            // Mudskipper's look (2026-12-08, the user: "the f3 menu ... looks
            // to similar to cmac, make it looks like mudskipper ... show the
            // same relative data just in a cleaner nicer mudskipper fashion"):
            // a title band with the name in rose and what upscales and makes
            // frames at the right, the rate with "FPS" in rose as
            // Mudskipper's HUD has it, rules between the sections, and the
            // last minute's average beside its lows.
            let mut rows = vec![Row { band: Band::Title, spans: vec![span(0, "MUDSKIPPER", Tone::Value), right(title_note(each, paused), Tone::Dim)] }];
            let mut head = Vec::new();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Heading));
                if let Some(shown) = shown {
                    let shown = format!("({shown:.0})");
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "FPS", Tone::Value));
                head.push(right(format!("{:.1} ms", sum / n as f32), Tone::Heading));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "FPS", Tone::Value));
            }
            rows.push(Row { band: Band::Head, spans: head });
            // The frames' times, a bar each, the top of the graph the
            // longest (at least 33.3 ms, a frame at 30 fps); one more than
            // half again as long as the median is a hitch. (`super::bars`
            // since 2026-12-22: the card's bars of the last minute are made
            // by the same rule.)
            rows.push(Row {
                band: Band::Bars(super::bars(self.times.iter().copied())),
                spans: Vec::new(),
            });
            // The last minute's frames: its average and the slowest hundredth and thousandth of
            // them (each the mean of those frames' times, at least one frame) side by side, a
            // tile each with the rate large and the time under it, then its longest frame
            // (2026-12-08, the user: the F3 menu "too similar to cmac make more mudskipper"; they
            // were a row each, under a rule).
            let (lows, average) = (self.record.lows(), self.record.average());
            rows.push(Row {
                band: Band::Tiles(vec![
                    tile("perf.average", average, Tone::Heading),
                    tile("perf.1pct_low", lows.map(|l| l[0]), Tone::Value),
                    tile("perf.01pct_low", lows.map(|l| l[1]), Tone::Value),
                ]),
                spans: Vec::new(),
            });
            rows.push(line(cmac_core::i18n::text("perf.longest"), lows.map_or_else(|| "-".to_owned(), |l| time(l[2])), Tone::Dim));
            rows.push(rule());
            // The card's last second, from the frame line.
            let [busy, copied] =
                [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
            if !copied.is_nan() {
                let busy = if busy.is_nan() {
                    "-".to_owned()
                } else {
                    format!("{busy:.0}%")
                };
                rows.push(line(
                    "GPU",
                    format!("{busy}  {copied:.0} MB/frame"),
                    Tone::Value,
                ));
            }
            // System physical RAM (used / installed), separate from the
            // process's committed private memory below.
            if let Some((available, total)) = physical_memory() {
                let used = total.saturating_sub(available);
                rows.push(line(
                    "RAM",
                    memory_usage_text(used, total),
                    Tone::Value,
                ));
            }
            // Memory: the process's committed private memory, labelled
            // Commit, not RAM: it counts pages committed whether in the PC's
            // physical memory or not, so it reads above the resident figure
            // (`crate::host::private_bytes`: one counter, no walk of the
            // working set on the present thread); the card's own memory in
            // use (below).
            rows.push(line("Commit", format!("{:.1} GB", gb(crate::host::private_bytes())), Tone::Value));
            // The card's memory: what the game uses of what Windows gives it, and one bar of
            // that (2026-12-08, the user: "get rid of alias pool shared down, named by no pool,
            // texture object, heaps free spcae, fed graphics headp, streamed textures, smaller
            // ones ... you can just show me how much vram im using no need to break it down").
            // It was used / the layer's target / the budget, a row and a bar for each of the
            // layer's pools under it, and the PC's memory shared with the card.
            if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
                let (budget, used) = (g[0][0], g[0][1]);
                let colour = if used > budget { Tone::Fixed } else { Tone::Value };
                rows.push(line("VRAM", format!("{:.1} / {:.1} GB", gb(used), gb(budget)), colour));
                let share = (u128::from(used.min(budget)) * u128::from(u16::MAX) / u128::from(budget.max(1))) as u16;
                rows.push(Row {
                    band: Band::Meter { parts: vec![(share, super::super::tone(colour))], mark: None, thick: 3 },
                    spans: Vec::new(),
                });
            }
            // Host pipelines made and loaded so far; and, while any is being
            // made, those being made now and those queued behind them (the
            // queue's count holds both).
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            rows.push(line(cmac_core::i18n::text("perf.pipelines"), format!("{}", made + loaded), Tone::Value));
            if waiting > 0 {
                let queued = waiting.saturating_sub(making);
                rows.push(line(
                    cmac_core::i18n::text("perf.compiling"),
                    cmac_core::i18n::format("perf.compiling_detail", &[&making, &queued]),
                    Tone::Fixed,
                ));
            }
            Panel { columns: COLUMNS, rows }
        }
    }

    #[cfg(test)]
    mod tests {
        use std::collections::VecDeque;
        use std::time::{Duration, Instant};

        use super::{PRESENTS_OVER, Sampler, count, memory_usage_text, note_presents, physical_memory, presents_rate};

        /// Counts `frames` presents `ms` apart in `held`, the first `ms` after `start`, as the
        /// present does while any view shows; when the last was.
        fn feed(held: &mut Option<Sampler>, start: Instant, frames: u32, ms: u64) -> Instant {
            let mut at = start;
            for _ in 0..frames {
                at += Duration::from_millis(ms);
                count(held, at, false, ([0; 3], 0));
            }
            at
        }

        /// 2026-12-22, the false giant frame: two frames 120 s apart are a pause between two
        /// records, not a frame of two minutes that holds the rate at 0 for a second and the
        /// average, the lows and the longest frame wrong for a minute.
        #[test]
        fn a_wait_between_two_frames_starts_the_record_anew() {
            let mut held = None;
            // (The first present starts the record; 200 frames of 20 ms follow.)
            let end = feed(&mut held, Instant::now(), 201, 20);
            let before = held.as_ref().and_then(Sampler::figures).expect("frames were timed");
            assert!((before.fps - 50.0).abs() < 0.1, "{}", before.fps);
            assert!(before.lows.expect("200 frames")[2] < 20.5);
            let later = end + Duration::from_secs(120);
            count(&mut held, later, false, ([0; 3], 0));
            assert_eq!(held.as_ref().and_then(Sampler::figures), None, "the wait was counted as a frame");
            feed(&mut held, later, 200, 20);
            let after = held.as_ref().and_then(Sampler::figures).expect("frames were timed");
            assert!((after.fps - 50.0).abs() < 0.1, "{}", after.fps);
            assert!(after.lows.expect("200 frames")[2] < 20.5 && after.history.1[2] < 20.5);
        }

        /// Off > page > Off > page: while nothing shows no frame is counted, and the first one
        /// counted again starts the record anew, however short the wait was (2026-12-22: the
        /// menu's page, opened again, counted the time it was closed as one frame).
        #[test]
        fn frames_not_counted_for_a_while_start_the_record_anew() {
            let mut held = None;
            let mut end = feed(&mut held, Instant::now(), 201, 20);
            for _ in 0..2 {
                // Closed for a second and a half (under the pause's two seconds), then shown.
                let again = end + Duration::from_millis(1500);
                count(&mut held, again, true, ([0; 3], 0));
                assert_eq!(held.as_ref().and_then(Sampler::figures), None, "the wait was counted as a frame");
                end = feed(&mut held, again, 200, 20);
                let figures = held.as_ref().and_then(Sampler::figures).expect("frames were timed");
                assert!(figures.lows.expect("200 frames")[2] < 20.5);
            }
            // (The same wait while the frames are counted is a slow frame, and stays one.)
            count(&mut held, end + Duration::from_millis(1500), false, ([0; 3], 0));
            let figures = held.as_ref().and_then(Sampler::figures).expect("frames were timed");
            assert!(figures.lows.expect("201 frames")[2] > 1499.0);
        }

        /// Small > Medium: one record for both sizes (2026-12-22: the small panel kept its own,
        /// and the medium one's, left alone meanwhile, was old when the medium panel showed
        /// again: its history began again or took the whole wait for a frame).
        #[test]
        fn the_record_goes_on_from_the_small_panel_to_the_medium_one() {
            let mut held = None;
            // The small panel shows for three seconds, then the medium one for three.
            let end = feed(&mut held, Instant::now(), 151, 20);
            let end = feed(&mut held, end, 150, 20);
            let s = held.as_ref().expect("made");
            assert_eq!(s.record.last_frames(f32::MAX).0, 300, "the history began again at the change of size");
            assert!(s.record.lows().expect("300 frames")[2] < 20.5);
            // An old sampler (its last frame half a minute ago) does not make a frame of the wait.
            count(&mut held, end + Duration::from_secs(30), false, ([0; 3], 0));
            assert_eq!(held.as_ref().and_then(Sampler::figures), None, "the wait was counted as a frame");
        }

        /// 2026-12-22, the card's bars of the last minute: each second of frames gone by leaves
        /// its slowest frame, the newest last, and a minute of them is kept.
        #[test]
        fn each_second_gone_by_leaves_its_slowest_frame() {
            let mut held = None;
            // (The first present starts the record.) Two seconds and a half of frames of 10 ms.
            let end = feed(&mut held, Instant::now(), 250, 10);
            let s = held.as_ref().expect("made");
            assert_eq!(s.seconds.len(), 2, "{:?}", s.seconds);
            assert!(s.seconds.iter().all(|&ms| (ms - 10.0).abs() < 0.01), "{:?}", s.seconds);
            // A frame of 50 ms in the third second is that second's bar.
            let end = feed(&mut held, end, 1, 50);
            let end = feed(&mut held, end, 100, 10);
            let s = held.as_ref().expect("made");
            assert_eq!(s.seconds.len(), 3, "{:?}", s.seconds);
            assert!((s.seconds[2] - 50.0).abs() < 0.01, "{:?}", s.seconds);
            // Seventy seconds more, of frames of 20 ms: the last minute's are kept.
            let end = feed(&mut held, end, 70 * 50, 20);
            let s = held.as_ref().expect("made");
            assert_eq!(s.seconds.len(), super::super::super::card::SECONDS);
            assert!(s.seconds.iter().all(|&ms| (ms - 20.0).abs() < 0.01), "{:?}", s.seconds);
            // A pause starts the record anew, and the seconds with it.
            count(&mut held, end + Duration::from_secs(120), false, ([0; 3], 0));
            assert!(held.as_ref().expect("made").seconds.is_empty());
        }

        /// 2026-12-22: the card is made of the sampler's own figures. Its rate is the last
        /// second's, its line the newest frames, and its "engine CPU" the submitting thread's
        /// preparing alone, without the wait for the card the menu's page adds to it.
        #[test]
        fn the_card_is_made_of_the_samplers_figures() {
            let mut held = None;
            let mut at = Instant::now();
            // Frames of 20 ms; in each the submitting thread prepared for 3 ms and waited for
            // 5, and the card had nothing queued for 4.
            for i in 0..301u64 {
                at += Duration::from_millis(20);
                count(&mut held, at, false, ([i * 3000, i * 5000, i * 4000], i * 100));
            }
            let s = held.as_ref().expect("made");
            let card = s.card(false);
            let (fps, ms) = card.rate.expect("frames were timed");
            assert!((fps - 50.0).abs() < 0.1 && (ms - 20.0).abs() < 0.05, "{fps} {ms}");
            assert_eq!(card.times.len(), super::super::super::card::LINE_FRAMES);
            assert!(card.times.iter().all(|&ms| (ms - 20.0).abs() < 0.01));
            assert!(card.cpu_ms.is_some_and(|ms| (ms - 3.0).abs() < 0.01), "{:?}", card.cpu_ms);
            assert!(s.figures().is_some_and(|f| (f.submit_ms - 8.0).abs() < 0.01 && (f.card_ms - 16.0).abs() < 0.01));
            assert_eq!(card.seconds, s.seconds.iter().copied().collect::<Vec<_>>());
            assert!(card.lows.is_some() && card.average.is_some_and(|ms| (ms - 20.0).abs() < 0.05));
            assert!(!card.counter && card.commit > 0);
            // The counter's: the first line's figures alone.
            let counter = s.card(true);
            assert!(counter.counter && counter.rate == card.rate && counter.shown == card.shown);
            assert!(counter.times.is_empty() && counter.vram.is_none() && counter.commit == 0);
            // Before a frame was timed there is no rate, and nothing is made up for one.
            let mut fresh = None;
            count(&mut fresh, Instant::now(), false, ([0; 3], 0));
            let none = fresh.as_ref().expect("made").card(false);
            assert_eq!((none.rate, none.shown, none.cpu_ms, none.gpu_ms, none.lows), (None, None, None, None, None));
        }

        /// The rate shown over a second of the title's frames at 60 a second with DLSS-G set to
        /// 2x through Streamline, which says it presented `said(i)` frames at the i-th (`None`:
        /// switched off, it is not asked): counted as the present counts them
        /// (`super::super::presented`, then `presented_more`) and sampled four times a second.
        fn shown_with(said: impl Fn(u32) -> Option<u32>) -> Option<f64> {
            let start = Instant::now();
            let (mut presents, mut samples) = (0u64, VecDeque::new());
            note_presents(&mut samples, start, presents);
            for i in 0..60u32 {
                presents += 1 + said(i).map_or(0, |n| crate::slfg::shown_more(true, n));
                if (i + 1) % 15 == 0 {
                    note_presents(&mut samples, start + Duration::from_millis(u64::from(i + 1) * 1000 / 60), presents);
                }
            }
            super::super::shown_fg_fps(60.0, presents_rate(&samples), 2, false)
        }

        /// 2026-12-22: the rate shown with DLSS-G through Streamline is counted. It was the
        /// title's rate times what DLSS-G said of the last present alone: 120 here whenever
        /// that said 2, whatever the frames before it had been.
        #[test]
        fn the_rate_shown_through_streamline_is_counted_not_multiplied() {
            let near = |got: Option<f64>, want: f64| got.is_some_and(|g| (g - want).abs() < 0.01);
            // A generated frame to each of the title's.
            assert!(near(shown_with(|_| Some(2)), 120.0));
            // Set, and none generated (it stands aside): paused, no rate shown.
            assert_eq!(shown_with(|_| Some(1)), None);
            // To every other frame only.
            assert!(near(shown_with(|i| Some(1 + i % 2)), 90.0));
            // One frame it made none for, or says it presented nothing at.
            assert!(near(shown_with(|i| Some(if i == 30 { 1 } else { 2 })), 119.0));
            assert!(near(shown_with(|i| Some(if i == 30 { 0 } else { 2 })), 119.0));
            // Switched off half-way through the second (the pause menu): what was shown in it.
            assert!(near(shown_with(|i| (i < 30).then_some(2)), 90.0));
        }

        /// The presented rate is over a second of samples at the medium panel's refresh and at
        /// the small one's (2026-12-22: it was over the last five, two seconds at the small's).
        #[test]
        fn the_presents_samples_span_a_second_at_either_refresh() {
            for every in [250u64, 500] {
                let start = Instant::now();
                let mut samples = VecDeque::new();
                for i in 0..20u64 {
                    // (120 presents a second.)
                    note_presents(&mut samples, start + Duration::from_millis(i * every), i * every * 120 / 1000);
                }
                let (first, last) = (samples.front().expect("kept").0, samples.back().expect("kept").0);
                assert_eq!(last.duration_since(first), PRESENTS_OVER, "{every} ms");
                assert!(presents_rate(&samples).is_some_and(|rate| (rate - 120.0).abs() < 0.01), "{every} ms");
            }
        }

        #[test]
        fn memory_usage_text_shows_used_and_total_in_gib() {
            const GIB: u64 = 1 << 30;
            assert_eq!(memory_usage_text(8 * GIB, 32 * GIB), "8.0 / 32.0 GB");
        }

        #[test]
        fn physical_memory_reports_sane_totals() {
            let (available, total) =
                physical_memory().expect("GlobalMemoryStatusEx should report physical memory");
            assert!(total > 0);
            assert!(available <= total);
        }
    }
}
