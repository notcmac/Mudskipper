//! The performance panel, in the output's top left corner, in Mudskipper's
//! look (`super::glass`, as Mudskipper's F3 HUD): the rate shown over the
//! last second, large (with frame generation, the title's own beneath it),
//! the frame time, the last minute's slowest hundredth and longest frame, a
//! graph of the last ten seconds' frame times, how busy the card is, its
//! memory, and the host pipelines being made. Toggled with F3 or F9
//! (`larp_hle`'s gameinput), shown from the start with
//! `LARP_PERF_OVERLAY=1`. The settings menu, in the middle, shows beside it.
//!
//! Hidden, a present reads one atomic here. Shown, each of the title's
//! frames at the host's present notes its time ([`frame`]), and four times a
//! second the panel is made anew from counts kept elsewhere: atomics, the
//! frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Toggles of the panel so far, odd while it shows; [`UNREAD`] until the
/// environment was read.
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
const UNREAD: u32 = u32::MAX;

/// [`TOGGLES`], read from the environment the first time.
fn toggles() -> u32 {
    let t = TOGGLES.load(Ordering::Acquire);
    if t != UNREAD {
        return t;
    }
    let on = std::env::var("LARP_PERF_OVERLAY").is_ok_and(|v| !matches!(v.trim(), "" | "0"));
    let _ = TOGGLES.compare_exchange(UNREAD, u32::from(on), Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Who else wants the numbers while the panel may be hidden (bits): the
/// settings menu's Performance tab, the F2 recording (`super::record`) and
/// the F5 specs (`super::specs`). With none and the panel hidden, a present
/// reads two atomics here.
static WANTED: AtomicU32 = AtomicU32::new(0);
/// The settings menu's Performance tab shows.
pub const FOR_MENU: u32 = 1;
pub(crate) const FOR_RECORDING: u32 = 2;
pub(crate) const FOR_SPECS: u32 = 4;

/// `who` wants the numbers kept (`on`) or no longer.
pub fn want(who: u32, on: bool) {
    if on {
        WANTED.fetch_or(who, Ordering::AcqRel);
    } else if WANTED.fetch_and(!who, Ordering::AcqRel) & !who == 0 && !shown() {
        // Nobody counts any more: what was counted goes stale.
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Whether the panel shows (F3 / F9).
pub fn shown() -> bool {
    toggles() % 2 == 1
}

/// What the panel shows, as numbers: for the settings menu's Performance
/// tab, the F2 recording and the F5 specs. Times in milliseconds, sizes in
/// GB; none where not known yet.
#[derive(Clone, Debug, Default)]
pub struct Numbers {
    /// The title's frames over the last second: frames a second and the
    /// mean frame time.
    pub fps: Option<f32>,
    pub frame_ms: Option<f32>,
    /// What the swap chain was given a second while frame generation runs.
    pub shown_fps: Option<f32>,
    /// The last minute's slowest hundredth and thousandth of frames (each
    /// their mean time), and its longest frame.
    pub low_1_ms: Option<f32>,
    pub low_01_ms: Option<f32>,
    pub longest_ms: Option<f32>,
    /// The card's busy share in percent and the MB a frame copied, of the
    /// last second.
    pub gpu_busy: Option<f32>,
    pub copied_mb: Option<f32>,
    /// The process's private memory in the PC's memory.
    pub ram_gb: f64,
    /// The card's memory: in use, the layer's target, the budget.
    pub vram_gb: Option<[f64; 3]>,
    /// The PC's memory the card uses, and its budget (once used).
    pub shared_gb: Option<[f64; 2]>,
    /// Host pipelines made and loaded so far; being made; queued behind.
    pub pipelines: u64,
    pub making: u64,
    pub queued: u64,
    /// The frame-rate cap the title holds (1000: none; 0: not known).
    pub frame_cap: u32,
}

/// The numbers as last counted (four times a second while anyone wants
/// them), if any.
pub fn latest() -> Option<Numbers> {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

static LATEST: std::sync::Mutex<Option<Numbers>> = std::sync::Mutex::new(None);

/// Shows the panel if it is hidden, hides it if it shows.
pub fn toggle() {
    toggles();
    // Under the sampler's lock, so that a panel being made as it is hidden
    // is not shown after.
    let _sampler = sampler::lock();
    if TOGGLES.fetch_add(1, Ordering::AcqRel).wrapping_add(1) % 2 == 0 {
        super::hide_corner();
    }
}

/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// The frame line's figures of its last second, as f32 bits (NaN before
/// the first): the card's busy share in percent, and the megabytes of title
/// memory a frame copied.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static COPIED: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figures of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: f64, copied_mb: f64) {
    BUSY.store((busy_percent as f32).to_bits(), Ordering::Relaxed);
    COPIED.store((copied_mb as f32).to_bits(), Ordering::Relaxed);
}

pub(crate) use sampler::frame;

mod sampler {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::{BUSY, COPIED, LATEST, Numbers, Ordering, PRESENTS, TOGGLES, WANTED, toggles};

    /// The last frames kept for the rate (at least a second's).
    const GRAPH: usize = 1000;
    /// How often the panel is made anew.
    const REFRESH: Duration = Duration::from_millis(250);
    /// The frames the rate and the time are of: the last second's.
    const RATE_OVER_MS: f32 = 1000.0;
    /// The frames the lows and the longest frame are of: the last minute's.
    const LOWS_OVER_MS: f32 = 60_000.0;
    /// The lows have a figure from this many frames on.
    const LOWS_LEAST: usize = 100;
    /// The samples of the presents' count the presented rate is over (the
    /// last second's, at [`REFRESH`]).
    const PRESENT_SAMPLES: usize = 5;

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The [`TOGGLES`] it was started at: shown again, it starts anew.
        toggles: u32,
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
        /// The frames of the graph's seconds (`glass::GRAPH_SECONDS`): when
        /// each ended and its time.
        graph: VecDeque<(Instant, f32)>,
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        if toggles() % 2 == 0 && WANTED.load(Ordering::Acquire) == 0 {
            return;
        }
        let mut held = lock();
        let t = TOGGLES.load(Ordering::Acquire);
        let panel_on = t % 2 == 1;
        if !panel_on && WANTED.load(Ordering::Acquire) == 0 {
            *held = None;
            return;
        }
        let now = Instant::now();
        if held.as_ref().is_none_or(|s| s.toggles != t) {
            *held = Some(Sampler {
                toggles: t,
                last: now,
                times: VecDeque::with_capacity(GRAPH + 1),
                minute: VecDeque::new(),
                minute_ms: 0.0,
                refreshed: None,
                presents: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                graph: VecDeque::new(),
            });
        }
        let s = held.as_mut().expect("made above");
        if s.refreshed.is_some() {
            let ms = now.duration_since(s.last).as_secs_f32() * 1000.0;
            s.times.push_back(ms);
            if s.times.len() > GRAPH {
                s.times.pop_front();
            }
            s.minute.push_back(ms);
            s.minute_ms += ms;
            while s.minute.len() > 1 && s.minute_ms - s.minute[0] >= LOWS_OVER_MS {
                s.minute_ms -= s.minute.pop_front().unwrap_or(0.0);
            }
            super::super::record::frame(ms);
            s.graph.push_back((now, ms));
            while s.graph.front().is_some_and(|f| now.duration_since(f.0).as_secs_f32() > super::super::glass::GRAPH_SECONDS) {
                s.graph.pop_front();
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
        let numbers = s.numbers();
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(numbers.clone());
        super::super::record::refreshed(&numbers);
        super::super::specs::refreshed(&numbers);
        if panel_on {
            // Mudskipper's look (`glass`): the graph's frames as seconds ago
            // and times, oldest first.
            let frames = s.graph.iter().map(|&(at, ms)| (now.duration_since(at).as_secs_f32(), ms)).collect();
            super::super::show_painted_in_corner(super::super::glass::hud(numbers, frames));
        }
    }

    fn gb(bytes: u64) -> f64 {
        bytes as f64 / f64::from(1u32 << 30)
    }

    impl Sampler {
        /// The panel's figures as numbers ([`Numbers`]).
        fn numbers(&self) -> Numbers {
            let each = crate::dlssfg::generated_each();
            let shown_fps = match (self.presents.front(), self.presents.back()) {
                (Some(&(t0, c0)), Some(&(t1, c1))) if each > 0 && t1 > t0 => {
                    Some(((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64()) as f32)
                }
                _ => None,
            };
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let mut slowest: Vec<f32> = self.minute.iter().copied().collect();
            slowest.sort_by(|a, b| b.total_cmp(a));
            let low = |share: f32| {
                let k = ((slowest.len() as f32 * share).ceil() as usize).max(1);
                slowest[..k].iter().sum::<f32>() / k as f32
            };
            let enough = slowest.len() >= LOWS_LEAST;
            let [busy, copied] = [&BUSY, &COPIED].map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
            let groups = crate::host::host().and_then(|h| h.video_memory_groups());
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            Numbers {
                fps: (n > 0).then(|| n as f32 * 1000.0 / sum),
                frame_ms: (n > 0).then(|| sum / n as f32),
                shown_fps,
                low_1_ms: enough.then(|| low(0.01)),
                low_01_ms: enough.then(|| low(0.001)),
                longest_ms: enough.then(|| slowest[0]),
                gpu_busy: (!busy.is_nan()).then_some(busy),
                copied_mb: (!copied.is_nan()).then_some(copied),
                ram_gb: gb(crate::host::private_resident()),
                vram_gb: groups.map(|g| {
                    let target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
                    [gb(g[0][1]), gb(target), gb(g[0][0])]
                }),
                shared_gb: groups.filter(|g| g[1][1] >= 1 << 29).map(|g| [gb(g[1][1]), gb(g[1][0])]),
                pipelines: made + loaded,
                making: if waiting > 0 { making } else { 0 },
                queued: waiting.saturating_sub(making),
                frame_cap: crate::frame::rate_cap(),
            }
        }
    }
}
