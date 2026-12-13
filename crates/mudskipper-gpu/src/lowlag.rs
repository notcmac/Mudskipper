//! Input latency lowered without a change to what is shown (2026-12-11, the
//! speed list's frame-generation latency item). Each part is off by default
//! and measured by `MUD_LATENCY` (`crate::latency`).
//!
//! - `MUD_INPUT_LATE=1`: our own hold before the title takes its input.
//!   The title's three threads (update, render, submit) and our line run as
//!   a pipeline, and a frame waits inside it in places nothing of ours sees
//!   (L5, 2026-12-11: held before its input, a frame's simulation took 11.7
//!   ms against 18, its submission 12 against 16, our line 9.5 against 15).
//!   Whatever it waits there its input could have waited before it was read.
//!   Once a frame, before the frame's first input read (`mudskipper-hle`'s
//!   `GetCurrentReading`, after Anti-Lag 2's hold), the title's thread sleeps
//!   for a hold ([`Hold`]) found by the frame rate, which it must not lower
//!   (the user's order: speed first, then the picture, then latency): every
//!   second or so (a window of [`WINDOW`] frames) the hold grows by
//!   [`STEP_MS`] while the window's median frame time stays within
//!   [`TOLERANCE`] of the best lately seen; past it, the hold falls by two
//!   steps (by half past three times as much) and does not grow again for
//!   [`COOL_DOWN`] windows. The best follows a heavier scene up slowly
//!   ([`DRIFT`] a window). At most four fifths of the frame time, and 30 ms;
//!   none in menus and loading (frames under 8 ms). A line every 5 s.
//! - `MUD_FRAME_LATENCY=<1..3>`: the swap chain made with DXGI's frame
//!   latency waitable object, its largest latency set to that many frames,
//!   and the object waited for (at most 100 ms) once a frame before the
//!   title's first input read: the frame begins only when the swap chain can
//!   take one more. With FSR frame generation the swap chain is FFX's, which
//!   gives the object of its own; where a swap chain gives none, the log
//!   says so and nothing is waited for. (L6, 2026-12-11: FFX's object never
//!   made it wait, composed by the desktop: no change.)
//! - `MUD_INPUT_SLACK=1` ([`slack`], 2026-12-12): the hold sized by what
//!   the title waits at its presents for our line, while the line is the
//!   limit, falling at once if the line is left waiting or frames slow.

/// `MUD_INPUT_SLACK`: the hold by our line's slack.
mod slack;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, IDXGISwapChain2, IDXGISwapChain3};
use windows::core::Interface;

/// `MUD_INPUT_LATE=1`.
pub fn input_late() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_INPUT_LATE");
        if on {
            tracing::info!(
                "MUD_INPUT_LATE: the title is held before its input read, for as long as the frame rate allows (none lost)"
            );
        }
        on
    })
}

/// `MUD_FRAME_LATENCY`: the swap chain's largest frame latency, 1 to 3
/// (`None`: unset or not a number of that range).
pub(crate) fn frame_latency() -> Option<u32> {
    static N: OnceLock<Option<u32>> = OnceLock::new();
    *N.get_or_init(|| {
        let v = std::env::var("MUD_FRAME_LATENCY").ok()?;
        let n = v.trim().parse::<u32>().ok().filter(|n| (1..=3).contains(n));
        if n.is_none() {
            tracing::warn!(value = v, "MUD_FRAME_LATENCY: expected 1, 2 or 3; not used");
        }
        n
    })
}

/// The swap chain's flags: the waitable object's with [`frame_latency`]
/// (made with them and given them again when its buffers are made again).
pub(crate) fn swap_chain_flags() -> DXGI_SWAP_CHAIN_FLAG {
    if frame_latency().is_some() {
        DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT
    } else {
        DXGI_SWAP_CHAIN_FLAG(0)
    }
}

/// The swap chain's waitable object (its handle; 0: none).
static WAITABLE: AtomicUsize = AtomicUsize::new(0);

/// The swap chain was made with [`swap_chain_flags`]: its largest latency
/// set and its waitable object kept, with [`frame_latency`].
pub(crate) fn swap_chain_made(swap_chain: &IDXGISwapChain3) {
    let Some(n) = frame_latency() else { return };
    let made = swap_chain.cast::<IDXGISwapChain2>().map_err(|e| e.to_string()).and_then(|chain| {
        // SAFETY: plain calls on our live swap chain.
        unsafe {
            chain.SetMaximumFrameLatency(n).map_err(|e| format!("SetMaximumFrameLatency: {e}"))?;
            let handle = chain.GetFrameLatencyWaitableObject();
            if handle.is_invalid() || handle.0.is_null() {
                return Err("no waitable object".to_owned());
            }
            Ok(handle.0 as usize)
        }
    });
    match made {
        Ok(handle) => {
            if let Some(old) = std::num::NonZeroUsize::new(WAITABLE.swap(handle, Relaxed)) {
                // SAFETY: the object of a swap chain before this one, ours to close.
                unsafe { windows_sys::Win32::Foundation::CloseHandle(old.get() as _) };
            }
            tracing::info!(n, "MUD_FRAME_LATENCY: the swap chain's largest frame latency set, its object waited for before each frame's input");
        }
        Err(why) => tracing::warn!(n, "MUD_FRAME_LATENCY: not used ({why})"),
    }
}

/// The title's frame whose first input read has been through here.
static LAST_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Since the last line: frames held and the microseconds, waits for the swap
/// chain, their microseconds and those that timed out.
static HELD: AtomicU64 = AtomicU64::new(0);
static HELD_US: AtomicU64 = AtomicU64::new(0);
static WAITS: AtomicU64 = AtomicU64::new(0);
static WAITED_US: AtomicU64 = AtomicU64::new(0);
static TIMED_OUT: AtomicU64 = AtomicU64::new(0);

/// Just before the title takes its input (after Anti-Lag 2's hold): the
/// first time in each of the title's frames, the swap chain's waitable
/// object ([`frame_latency`]) and our hold ([`input_late`]).
pub fn before_input() {
    let late = input_late();
    let waitable = WAITABLE.load(Relaxed);
    let by_slack = slack::armed();
    if !late && waitable == 0 && !by_slack {
        return;
    }
    let frame = crate::frames_begun();
    if LAST_FRAME.swap(frame, Relaxed) == frame {
        return;
    }
    if waitable != 0 {
        let began = Instant::now();
        // SAFETY: the swap chain's object, kept open while it is ours.
        let ended = unsafe { windows_sys::Win32::System::Threading::WaitForSingleObjectEx(waitable as _, 100, 1) };
        WAITS.fetch_add(1, Relaxed);
        WAITED_US.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        if ended == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
            TIMED_OUT.fetch_add(1, Relaxed);
        }
    }
    // (`MUD_INPUT_SLACK`: the hold by our line's slack, in place of
    // `MUD_INPUT_LATE`'s while it is on.)
    if let Some(hold) = by_slack.then(slack::hold_us).flatten() {
        if hold > 0 {
            let _span = crate::timeline::span("MUD_INPUT_SLACK: the hold before the title's input");
            crate::host::multi::precise_sleep(Duration::from_micros(hold));
            slack::HELD.fetch_add(1, Relaxed);
            slack::HELD_US.fetch_add(hold, Relaxed);
        }
    } else if late {
        let hold = hold().now_us();
        if hold > 0 {
            let _span = crate::timeline::span("MUD_INPUT_LATE: the hold before the title's input");
            crate::host::multi::precise_sleep(Duration::from_micros(hold));
            HELD.fetch_add(1, Relaxed);
            HELD_US.fetch_add(hold, Relaxed);
        }
    }
}

/// The title's threads waited `us` microseconds for our line or a frame
/// event (`crate::queue`'s present, `crate::frame`'s blocking waits): said
/// in [`input_late`]'s line.
pub(crate) fn title_waited(us: u64) {
    if input_late() {
        WAITED_SINCE_LINE_US.fetch_add(us, Relaxed);
    }
}

/// Waited since the last line (us).
static WAITED_SINCE_LINE_US: AtomicU64 = AtomicU64::new(0);

/// The title presented a frame: the hold follows the frame rate
/// (`MUD_INPUT_LATE`), or our line's slack (`MUD_INPUT_SLACK`, [`slack`]).
pub(crate) fn title_presented() {
    slack::presented();
    if !input_late() {
        return;
    }
    let now = Instant::now();
    let mut h = hold();
    h.presented(now);
    h.say(now);
}

fn hold() -> std::sync::MutexGuard<'static, Hold> {
    static HOLD: Mutex<Hold> = Mutex::new(Hold::new());
    HOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Frames a window of the frame rate has.
pub(crate) const WINDOW: usize = 60;
/// The hold's step up (ms).
pub(crate) const STEP_MS: f32 = 0.5;
/// How much slower than the best a window's median frame time may be
/// before the hold falls (a share).
pub(crate) const TOLERANCE: f32 = 0.015;
/// Windows after a fall in which the hold does not grow.
pub(crate) const COOL_DOWN: u32 = 5;
/// How far the best frame time follows a heavier scene up, a window.
pub(crate) const DRIFT: f32 = 0.005;
/// Frame times under this are menus and loading (ms): no hold.
const MENUS_MS: f32 = 8.0;
/// Gaps over this between presents are left out (ms): a load or a hitch.
const GAP_MS: f32 = 250.0;

/// The hold before the input read, found by the frame rate.
#[derive(Debug)]
pub(crate) struct Hold {
    /// The hold now (ms).
    ms: f32,
    last_present: Option<Instant>,
    /// This window's frame times (ms).
    window: Vec<f32>,
    /// The best window median lately (ms), and windows left without growth.
    best: Option<f32>,
    cool_down: u32,
    /// For the line: windows grown and fallen, the last window's median,
    /// frames, the holds' sum (ms), and when the last line was.
    grown: u32,
    fallen: u32,
    median: Option<f32>,
    frames: u32,
    held: f32,
    said: Option<Instant>,
}

impl Hold {
    const fn new() -> Hold {
        Hold {
            ms: 0.0,
            last_present: None,
            window: Vec::new(),
            best: None,
            cool_down: 0,
            grown: 0,
            fallen: 0,
            median: None,
            frames: 0,
            held: 0.0,
            said: None,
        }
    }

    /// The hold now, in whole microseconds.
    fn now_us(&self) -> u64 {
        (self.ms * 1000.0) as u64
    }

    /// The title presented at `now`.
    fn presented(&mut self, now: Instant) {
        if let Some(last) = self.last_present.replace(now) {
            let ms = now.saturating_duration_since(last).as_secs_f32() * 1e3;
            if ms < GAP_MS {
                self.window.push(ms);
            }
        }
        self.frames += 1;
        self.held += self.ms;
        if self.window.len() >= WINDOW {
            self.window.sort_by(f32::total_cmp);
            let median = self.window[self.window.len() / 2];
            self.window.clear();
            self.follow(median);
        }
    }

    /// A window's median frame time `median` (ms): the hold steps.
    pub(crate) fn follow(&mut self, median: f32) {
        self.median = Some(median);
        if median < MENUS_MS {
            (self.ms, self.best, self.cool_down) = (0.0, None, 0);
            return;
        }
        let best = self.best.map_or(median, |b| (b * (1.0 + DRIFT)).min(median));
        self.best = Some(best);
        let cap = (median * 0.8).min(30.0);
        if median > best * (1.0 + 3.0 * TOLERANCE) {
            self.ms *= 0.5;
            self.cool_down = COOL_DOWN;
            self.fallen += 1;
        } else if median > best * (1.0 + TOLERANCE) {
            self.ms = (self.ms - 2.0 * STEP_MS).max(0.0);
            self.cool_down = COOL_DOWN;
            self.fallen += 1;
        } else if self.cool_down > 0 {
            self.cool_down -= 1;
        } else {
            self.ms += STEP_MS;
            self.grown += 1;
        }
        self.ms = self.ms.clamp(0.0, cap);
    }

    /// Every 5 s, the line.
    fn say(&mut self, now: Instant) {
        let said = *self.said.get_or_insert(now);
        if now.saturating_duration_since(said) < Duration::from_secs(5) {
            return;
        }
        let frames = self.frames.max(1) as f32;
        let held = HELD.swap(0, Relaxed);
        let held_us = HELD_US.swap(0, Relaxed);
        let waited = WAITED_SINCE_LINE_US.swap(0, Relaxed) as f32 / 1000.0;
        tracing::info!(
            "MUD_INPUT_LATE, the last 5 s: {} frames; held {:.2} ms a frame on average before the input read ({} holds, {:.2} ms \
             each), {:.2} now; frame time {} ms against the best {} (tolerance {:.1}%), the hold grew {} times and fell {}; the \
             title waited {:.2} ms a frame for our line and the frame events after its input read",
            self.frames,
            self.held / frames,
            held,
            held_us as f64 / 1000.0 / held.max(1) as f64,
            self.ms,
            self.median.map_or_else(|| "-".to_owned(), |m| format!("{m:.2}")),
            self.best.map_or_else(|| "-".to_owned(), |b| format!("{b:.2}")),
            TOLERANCE * 100.0,
            self.grown,
            self.fallen,
            waited / frames,
        );
        (self.frames, self.held, self.grown, self.fallen, self.said) = (0, 0.0, 0, 0, Some(now));
        say_waits();
    }
}

/// The swap chain's waits since the last line (with [`frame_latency`]).
fn say_waits() {
    let waits = WAITS.swap(0, Relaxed);
    if waits == 0 {
        return;
    }
    tracing::info!(
        "MUD_FRAME_LATENCY, the last 5 s: waited for the swap chain {waits} times, {:.2} ms each, {} timed out (100 ms)",
        WAITED_US.swap(0, Relaxed) as f64 / 1000.0 / waits as f64,
        TIMED_OUT.swap(0, Relaxed),
    );
}

/// With [`frame_latency`] alone (no [`input_late`] line): the waits' line,
/// every 5 s, from the presents.
pub(crate) fn presented() {
    if frame_latency().is_none() || input_late() {
        return;
    }
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if now.saturating_duration_since(*said.get_or_insert(now)) >= Duration::from_secs(5) {
        *said = Some(now);
        say_waits();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model of the title's pipeline: with no hold a frame takes `base`
    /// ms, and the first `slack` ms of hold are free; past them each ms of
    /// hold adds one to the frame.
    fn frame_time(base: f32, slack: f32, hold: f32) -> f32 {
        base + (hold - slack).max(0.0)
    }

    #[test]
    fn the_hold_grows_to_the_slack_and_costs_no_frame_rate() {
        let mut h = Hold::new();
        for _ in 0..400 {
            let t = frame_time(21.0, 7.0, h.ms);
            h.follow(t);
        }
        // It settles near the slack: over a run of windows the hold is most
        // of it, a window costs at most one step past it, and on average
        // under half a percent of the frame rate.
        let (mut worst, mut sum, mut held): (f32, f32, f32) = (0.0, 0.0, 0.0);
        for _ in 0..200 {
            let t = frame_time(21.0, 7.0, h.ms);
            worst = worst.max(t);
            sum += t;
            held += h.ms;
            h.follow(t);
        }
        assert!(worst <= 21.0 + STEP_MS + 0.01, "worst {worst}");
        assert!(sum / 200.0 <= 21.0 * 1.005, "mean {}", sum / 200.0);
        assert!(held / 200.0 >= 6.0, "mean hold {}", held / 200.0);
    }

    #[test]
    fn no_slack_no_hold_and_a_heavier_scene_lets_it_fall() {
        let mut h = Hold::new();
        for _ in 0..300 {
            let t = frame_time(21.0, 0.0, h.ms);
            h.follow(t);
        }
        assert!(h.ms <= 2.0 * STEP_MS, "{h:?}");
        // A hold found, then the scene gets much heavier at once: the hold
        // halves rather than being blamed slowly.
        let mut h = Hold::new();
        for _ in 0..200 {
            h.follow(frame_time(21.0, 7.0, h.ms));
        }
        let before = h.ms;
        h.follow(30.0);
        assert!(h.ms <= before * 0.5 + 1e-3, "{h:?}");
        // Menus and loading: none, and the best forgotten.
        h.follow(4.0);
        assert_eq!((h.ms, h.best), (0.0, None));
    }

    #[test]
    fn a_window_is_sixty_frames_and_gaps_are_left_out() {
        let mut h = Hold::new();
        let t0 = Instant::now();
        let mut t = t0;
        for i in 0..=WINDOW {
            // One gap of a load in the middle.
            t += Duration::from_millis(if i == 30 { 900 } else { 20 });
            h.presented(t);
        }
        // 60 frame times of 20 ms gathered (the gap left out): one window.
        assert_eq!(h.median, None);
        t += Duration::from_millis(20);
        h.presented(t);
        assert!(h.median.is_some_and(|m| (m - 20.0).abs() < 0.5), "{h:?}");
    }
}
