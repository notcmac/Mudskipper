//! The performance panel, in a corner of the output: the title's frame rate and frame time over
//! the last second (with the rate frame generation presents at, while it runs, in brackets after
//! the title's) and a graph of the last frames' times, the same pair for the slowest hundredth and
//! thousandth of the last minute's frames and for its longest frame, how busy the card is and what
//! a frame copies, the process's and the card's memory (the card's as use / budget, one bar; its
//! pools no longer, 2026-12-08), and the host pipelines made and being made. F9 (`cmac_hle`'s gameinput)
//! goes through its sizes: small (one line painted by [`super::painted`]: the rate, the frame time
//! and the 1 % low), medium (this panel, as text) and off. Shown from the start with
//! `CMAC_PERF_OVERLAY` (`mini`, or `1` or `medium`). The settings menu, in the middle, shows
//! beside it.
//!
//! The same figures are kept while the settings menu's performance page
//! shows (`super::perfpage`, [`keep_sampling`]), and read by it
//! ([`figures`]); the corner's panel is made only while F9 shows it.
//!
//! Hidden, a present reads two atomics here (and, at most every 50 ms, F9: [`poll_key`]). Shown, each of the title's frames at the host's present
//! notes its time ([`frame`]), and four times a second the panel is made anew from counts kept
//! elsewhere: atomics, the frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The panel's size: off, small or medium.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Off = 0,
    Small = 1,
    Medium = 2,
}

impl Size {
    pub fn of(n: u32) -> Size {
        match n % 3 {
            1 => Size::Small,
            2 => Size::Medium,
            _ => Size::Off,
        }
    }
}

/// Presses of F9 so far (the size is this modulo 3, [`Size::of`]), with the environment's start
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
        _ => Size::Medium,
    };
    let _ = TOGGLES.compare_exchange(UNREAD, start as u32, Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Mudskipper's FPS counter on cmac (`CMAC_FPS_COUNTER=1`, off; 2026-12-07,
/// plan UI-8, the twin of `MUD_FPS_COUNTER`): while the panel is hidden,
/// the corner shows its first line alone, the rate and the frame time.
fn counter() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_FPS_COUNTER").is_ok_and(|v| v.trim() == "1"))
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

/// The next size: small, medium, off, and small again.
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
    let ahead = (size as u32 + 3 - t % 3) % 3;
    if ahead == 0 {
        return;
    }
    TOGGLES.store(t + ahead, Ordering::Release);
    if size == Size::Off {
        super::hide_corner();
    }
    super::painted::sized(size);
}

/// Sessions of the panel so far: one more each time it shows after being off, so that its history
/// starts anew then but not from size to size.
fn session(t: u32) -> u32 {
    // Each round of three presses is one session; the start size counts as the first round's.
    t / 3
}

/// Frame generation now: frames shown for each of the title's (0: off), its name, whether it is
/// AMD's (one added to each), and whether Streamline presents the generated frames (our presents
/// then count only the title's).
pub(super) fn generation() -> (u32, &'static str, bool, bool) {
    // Intel's XeSS frame generation (`crate::xefg`): its swap chain presents the generated
    // frames itself, as Streamline's does. (From larp-amd e1a7de8 and d4dbf22, 2026-12-10.)
    if crate::xefg::presents() {
        let n = crate::xefg::status().map_or(0, |(_, shown)| shown);
        return if n > 1 { (n, "XeSS", false, true) } else { (0, "", false, true) };
    }
    if crate::slfg::live() {
        let n = crate::slfg::shown_per_frame();
        return if n > 1 { (n, "DLSS", false, true) } else { (0, "", false, true) };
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
    generation().0
}

/// The rate frames are shown at while frame generation makes some, from [`generation`]'s
/// frames shown for each of the title's (`each`) and whether Streamline's or XeSS's swap chain
/// presents them (`streamline`): there our presents count the title's frames only, so the
/// title's rate (`title_fps`) times `each`; with ours, our presents count every frame shown, so
/// their rate (`presents_fps`). `None` while none is generated. From MiniXS (Androtim/MiniXS,
/// GPL-3.0-or-later) c057e8c's `compute_shown_fg_fps` (v2.1.3-rc.1), 2026-12-11: the F1
/// performance page and the recording's line gave the shown rate for our own frame generation
/// only, so with DLSS-G through Streamline or XeSS's they showed none; the F9 panel had it
/// already and is unchanged.
pub(super) fn shown_fg_fps(title_fps: f64, presents_fps: Option<f64>, each: u32, streamline: bool) -> Option<f64> {
    if each <= 1 {
        return None;
    }
    if streamline { Some(title_fps * f64::from(each)) } else { presents_fps }
}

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
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Swap chain presents so far (`super::record`).
pub(crate) fn presents() -> u64 {
    PRESENTS.load(Ordering::Relaxed)
}

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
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
    let count = times.len();
    if count < 100 {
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
    // DLSS-G through Streamline (or XeSS's swap chain), 2x and 4x: the title's rate times them.
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 2, true), Some(60.0));
    assert_eq!(shown_fg_fps(30.0, Some(30.0), 4, true), Some(120.0));
    assert_eq!(shown_fg_fps(28.0, None, 2, true), Some(56.0));
    // Ours: our presents count every frame shown.
    assert_eq!(shown_fg_fps(30.0, Some(60.0), 2, false), Some(60.0));
    assert_eq!(shown_fg_fps(30.0, None, 2, false), None);
}

mod sampler {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::{Band, Panel, Row, Span, Tile, Tone};
    use super::{BUSY, COPIED, Ordering, PRESENTS, Size, TOGGLES, page_wants, session, toggles};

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
    /// The frames the lows and the longest frame are of: the last minute's.
    const LOWS_OVER_MS: f32 = 60_000.0;
    /// The samples of the presents' count the presented rate is over (the
    /// last second's, at [`REFRESH`]).
    const PRESENT_SAMPLES: usize = 5;

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The [`session`] it was started in: shown again, it starts anew.
        session: u32,
        last: Instant,
        /// The last frames' times, milliseconds, oldest first.
        times: VecDeque<f32>,
        /// The times of the last [`LOWS_OVER_MS`] of frames, oldest first,
        /// and their sum.
        minute: VecDeque<f32>,
        minute_ms: f32,
        refreshed: Option<Instant>,
        /// The presents' count at the last refreshes, oldest first.
        presents: VecDeque<(Instant, u64)>,
        /// The widest the panel was made while it shows: it does not
        /// narrow again as a row comes and goes or a figure loses a digit,
        /// which would move every value at the refresh.
        columns: u16,
        /// The submitting thread's and the card's clocks and the draws at
        /// the frame before (`crate::host::frame_clocks`,
        /// `crate::draw::drawn`), and each of the last frames' card time,
        /// submitting thread's time (ms) and draws, beside [`Sampler::times`].
        clocks: Option<([u64; 3], u64)>,
        steps: VecDeque<[f32; 3]>,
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

    /// The change of a counter that starts again from 0 at the frame line.
    fn since(now: u64, before: u64) -> u64 {
        if now >= before { now - before } else { now }
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        super::poll_key();
        let size = Size::of(toggles());
        // (The FPS counter and the settings menu's performance page keep the
        // sampler going too; ours, 2026-12-07, UI-8, kept in the R5-3 merge.)
        if size == Size::Off && !page_wants() && !super::counter() {
            return;
        }
        if size == Size::Small {
            // (The small panel is painted: its record is `painted`'s.)
            super::super::painted::frame(PRESENTS.load(Ordering::Relaxed));
            return;
        }
        let mut held = lock();
        let t = TOGGLES.load(Ordering::Acquire);
        let shown = Size::of(t) == Size::Medium;
        if !shown && !page_wants() && !super::counter() {
            return;
        }
        let now = Instant::now();
        if held.as_ref().is_none_or(|s| s.session != session(t)) {
            *held = Some(Sampler {
                session: session(t),
                last: now,
                times: VecDeque::with_capacity(graph(COLUMNS) + 1),
                minute: VecDeque::new(),
                minute_ms: 0.0,
                refreshed: None,
                presents: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                clocks: None,
                steps: VecDeque::with_capacity(graph(COLUMNS) + 1),
                columns: COLUMNS,
            });
        }
        let s = held.as_mut().expect("made above");
        let clocks = (crate::host::frame_clocks(), crate::draw::drawn());
        let before = s.clocks.replace(clocks);
        if s.refreshed.is_some() {
            let ms = now.duration_since(s.last).as_secs_f32() * 1000.0;
            s.times.push_back(ms);
            while s.times.len() > graph(s.columns) {
                s.times.pop_front();
            }
            if let Some((was, drawn)) = before {
                let [prepared, waited, idle] = [0, 1, 2].map(|i| since(clocks.0[i], was[i]) as f32 / 1000.0);
                let draws = clocks.1.saturating_sub(drawn) as f32;
                s.steps.push_back([(ms - idle).clamp(0.0, ms), prepared + waited, draws]);
                if s.steps.len() > graph(COLUMNS) {
                    s.steps.pop_front();
                }
            }
            s.minute.push_back(ms);
            s.minute_ms += ms;
            while s.minute.len() > 1 && s.minute_ms - s.minute[0] >= LOWS_OVER_MS {
                s.minute_ms -= s.minute.pop_front().unwrap_or(0.0);
            }
        }
        s.last = now;
        if s.refreshed.is_some_and(|at| now.duration_since(at) < REFRESH) {
            return;
        }
        s.refreshed = Some(now);
        s.presents.push_back((now, PRESENTS.load(Ordering::Relaxed)));
        if s.presents.len() > PRESENT_SAMPLES {
            s.presents.pop_front();
        }
        if shown {
            let panel = s.panel().fit(s.columns);
            s.columns = panel.columns;
            super::super::show_in_corner(panel);
        } else if super::counter() {
            super::super::show_in_corner(s.counter());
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
    /// 2026-12-08, Mudskipper's look.
    fn title_note(each: u32) -> String {
        let upscaler = match crate::dlss::upscaler() {
            crate::dlss::DLSS => "DLSS",
            crate::dlss::FSR => "FSR",
            _ => "",
        };
        match (upscaler, each > 1) {
            ("", false) => String::new(),
            ("", true) => format!("{each}x"),
            (u, false) => u.to_owned(),
            (u, true) => format!("{u} \u{b7} {each}x"),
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
            let (mut n, mut sum) = (0usize, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            if n == 0 {
                return None;
            }
            let mut steps = [0.0f32; 3];
            let counted = self.steps.len().min(n);
            for s in self.steps.iter().rev().take(counted) {
                for (to, v) in steps.iter_mut().zip(s) {
                    *to += v;
                }
            }
            let mean = |v: f32| if counted > 0 { v / counted as f32 } else { 0.0 };
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let history = (sorted.len(), [sorted[0], sorted[sorted.len() / 2], sorted[sorted.len() - 1]]);
            // (Upstream's `frame_lows` since the R5-3 merge, 2026-12-07.)
            let lows = super::frame_lows(self.minute.iter().copied());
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

        /// The FPS counter: the panel's rate line alone (2026-12-07, UI-8;
        /// the head, not the first row, since the panel has Mudskipper's
        /// title band above it, 2026-12-08).
        fn counter(&self) -> Panel {
            let rows = self.panel().rows.into_iter().filter(|r| r.band == Band::Head).take(1).collect();
            Panel { columns: COLUMNS, rows }
        }

        fn panel(&self) -> Panel {
            // The title's frames: the last second's rate, large, and its
            // frame time; after the rate, in brackets, what the swap chain
            // was given while frame generation runs.
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let (each, _, _, streamline) = super::generation();
            let shown = if streamline {
                // (Streamline presents the generated frames itself: the title's rate times them.)
                (each > 1 && n > 0).then(|| f64::from(n) * 1000.0 / f64::from(sum) * f64::from(each))
            } else {
                match (self.presents.front(), self.presents.back()) {
                    (Some(&(t0, c0)), Some(&(t1, c1))) if each > 0 && t1 > t0 => {
                        Some((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64())
                    }
                    _ => None,
                }
            };
            let longest = self.times.iter().copied().fold(0.0f32, f32::max);
            // Mudskipper's look (2026-12-08, the user: "the f3 menu ... looks
            // to similar to cmac, make it looks like mudskipper ... show the
            // same relative data just in a cleaner nicer mudskipper fashion"):
            // a title band with the name in rose and what upscales and makes
            // frames at the right, the rate with "FPS" in rose as
            // Mudskipper's HUD has it, rules between the sections, and the
            // last minute's average beside its lows.
            let mut rows = vec![Row { band: Band::Title, spans: vec![span(0, "MUDSKIPPER", Tone::Value), right(title_note(each), Tone::Dim)] }];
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
            // half again as long as the median is a hitch.
            let mut sorted: Vec<f32> = self.times.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            let top = longest.max(1000.0 / 30.0);
            let bars = self
                .times
                .iter()
                .map(|&ms| {
                    let tone = if ms > 1.5 * median { Tone::Fixed } else { Tone::Value };
                    ((ms / top * 255.0).clamp(0.0, 255.0) as u8, tone)
                })
                .collect();
            rows.push(Row {
                band: Band::Bars(bars),
                spans: Vec::new(),
            });
            // The last minute's frames: its average and the slowest hundredth and thousandth of
            // them (each the mean of those frames' times, at least one frame) side by side, a
            // tile each with the rate large and the time under it, then its longest frame
            // (2026-12-08, the user: the F3 menu "too similar to cmac make more mudskipper"; they
            // were a row each, under a rule).
            let lows = super::frame_lows(self.minute.iter().copied());
            let average = (!self.minute.is_empty()).then(|| self.minute_ms / self.minute.len() as f32);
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
        use super::{memory_usage_text, physical_memory};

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
