//! 2026-12-30. Where a frame's time goes on the title's own threads (`CMAC_STAGE_TIMES=1`, off
//! unless set): the game tick on its main thread, the recording on its render thread, how long
//! each of the two stood for the other, and how fast a woken job worker runs. A line every 5 s.
//!
//! The other measurements begin at the title's submissions; what makes the title late with them is
//! in none. The two threads meet once a frame, where the main thread flips the frame heaps with the
//! render thread idle: whichever comes there second is the longer chain.
//!
//! Off, each hook is one test of a value read once. On, the two threads take one lock of their own
//! a handful of times a frame, and a wake of a job worker reads the clock twice.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// The switch.
const SWITCH: &str = "CMAC_STAGE_TIMES";

const US: u64 = 1_000;
const MS: u64 = 1_000 * US;
/// A line so often.
const WINDOW: u64 = 5_000 * MS;
/// Ticks further apart than this are no frames after one another (loading, a pause).
pub const APART: u64 = 500 * MS;
/// The render thread stood for the tick if it was done so long before the flip; a flip that
/// follows its end closer was waiting for it.
pub const STOOD: u64 = 300 * US;
/// A woken worker that runs so much later had no processor.
const LATE: u64 = 100 * US;

/// Whether the stages are timed, read once.
#[inline]
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on(SWITCH);
        if on {
            tracing::info!("the title's stages are timed, a line every 5 s ({SWITCH})");
        }
        on
    })
}

/// Nanoseconds since the first call, never 0.
pub fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}

/// The sums of a window, in nanoseconds.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Sums {
    frames: u64,
    period: u64,
    /// Our own wait before the tick, the tick, its part up to the flip, the time between two.
    ours: u64,
    tick: u64,
    longest: u64,
    built: u64,
    between: u64,
    /// The render thread recording, idle before the flip and behind it.
    render: u64,
    before: u64,
    behind: u64,
    /// Frames in which the render thread stood for the tick, and the tick for it.
    tick_late: u64,
    render_late: u64,
}

/// The moments of the frame under way; 0: not yet.
#[derive(Default)]
struct Stages {
    window: u64,
    asked: u64,
    began: u64,
    flipped: u64,
    ended: u64,
    render_began: u64,
    /// When the render thread was done with a frame that no flip has followed yet.
    render_ended: u64,
    sums: Sums,
}

impl Stages {
    const NEW: Stages = Stages {
        window: 0,
        asked: 0,
        began: 0,
        flipped: 0,
        ended: 0,
        render_began: 0,
        render_ended: 0,
        sums: Sums {
            frames: 0,
            period: 0,
            ours: 0,
            tick: 0,
            longest: 0,
            built: 0,
            between: 0,
            render: 0,
            before: 0,
            behind: 0,
            tick_late: 0,
            render_late: 0,
        },
    };

    /// The main thread is about to tick, ahead of our waits. What a window's end leaves to say.
    fn asked(&mut self, now: u64) -> Option<(Sums, u64)> {
        let since = now.saturating_sub(self.asked);
        if self.asked != 0 && since < APART {
            self.sums.frames += 1;
            self.sums.period += since;
            if self.ended != 0 {
                self.sums.between += now.saturating_sub(self.ended);
            }
        }
        (self.asked, self.began, self.flipped, self.ended) = (now, 0, 0, 0);
        if self.window == 0 {
            self.window = now;
        }
        let window = now - self.window;
        if window < WINDOW {
            return None;
        }
        self.window = now;
        let sums = std::mem::take(&mut self.sums);
        (sums.frames != 0).then_some((sums, window))
    }

    /// Our waits are over: the title's tick begins.
    fn began(&mut self, now: u64) {
        self.began = now;
        self.sums.ours += now.saturating_sub(self.asked);
    }

    /// The main thread flips the frame heaps, the render thread idle.
    fn flipped(&mut self, now: u64) {
        if self.began == 0 || self.flipped != 0 {
            return;
        }
        self.flipped = now;
        self.sums.built += now.saturating_sub(self.began);
        let done = std::mem::take(&mut self.render_ended);
        if done != 0 {
            let stood = now.saturating_sub(done);
            self.sums.before += stood;
            if stood >= STOOD {
                self.sums.tick_late += 1;
            } else {
                self.sums.render_late += 1;
            }
        }
    }

    /// The tick has returned.
    fn ended(&mut self, now: u64) {
        if self.began == 0 {
            return;
        }
        let tick = now.saturating_sub(self.began);
        self.sums.tick += tick;
        self.sums.longest = self.sums.longest.max(tick);
        self.ended = now;
    }

    /// The render thread begins to record a frame.
    fn render_began(&mut self, now: u64) {
        self.render_began = now;
        if self.flipped != 0 {
            self.sums.behind += now.saturating_sub(self.flipped);
        }
    }

    /// And is done with it.
    fn render_ended(&mut self, now: u64) {
        let began = std::mem::take(&mut self.render_began);
        if began != 0 {
            self.sums.render += now.saturating_sub(began);
            self.render_ended = now;
        }
    }
}

/// The wakes of the job workers: all of them, those through the kernel, and for these how long
/// until the worker ran: all, and those later than [`LATE`].
struct Wakes {
    all: AtomicU64,
    kernel: AtomicU64,
    ran: AtomicU64,
    ran_ns: AtomicU64,
    late: AtomicU64,
    late_ns: AtomicU64,
}

static WAKES: Wakes = Wakes {
    all: AtomicU64::new(0),
    kernel: AtomicU64::new(0),
    ran: AtomicU64::new(0),
    ran_ns: AtomicU64::new(0),
    late: AtomicU64::new(0),
    late_ns: AtomicU64::new(0),
};

/// A job worker was claimed by a wake; `kernel`: it slept, and the kernel had to wake it.
#[inline]
pub fn woken(kernel: bool) {
    if on() {
        WAKES.all.fetch_add(1, Relaxed);
        WAKES.kernel.fetch_add(u64::from(kernel), Relaxed);
    }
}

/// A job worker runs, `ns` nanoseconds after the kernel was asked to wake it.
pub fn ran(ns: u64) {
    WAKES.ran.fetch_add(1, Relaxed);
    WAKES.ran_ns.fetch_add(ns, Relaxed);
    if ns >= LATE {
        WAKES.late.fetch_add(1, Relaxed);
        WAKES.late_ns.fetch_add(ns, Relaxed);
    }
}

impl Wakes {
    fn take(&self) -> [u64; 6] {
        [&self.all, &self.kernel, &self.ran, &self.ran_ns, &self.late, &self.late_ns].map(|n| n.swap(0, Relaxed))
    }
}

fn words(s: &Sums, window: u64, wakes: [u64; 6]) -> String {
    let frames = s.frames as f64;
    let ms = |ns: u64| ns as f64 / MS as f64 / frames;
    let a_frame = |n: u64| n as f64 / frames;
    let [all, kernel, ran, ran_ns, late, late_ns] = wakes;
    format!(
        "the title's stages ({SWITCH}), last {:.1} s, a frame over {} frames: {:.2} ms from tick to tick: our wait \
         before it {:.2}, the tick {:.2} (up to the flip of the frame heaps {:.2}; the longest {:.2}), between two \
         ticks {:.2}; the render thread recorded for {:.2} and stood {:.2} before the flip and {:.2} behind it; it \
         stood for the tick in {} frames, the tick for it in {}; job workers: {:.0} wakes, {:.0} of them by the \
         kernel, the worker running {:.1} us after it, {:.1} of them {} us or later ({:.2} ms together)",
        window as f64 / 1e9,
        s.frames,
        ms(s.period),
        ms(s.ours),
        ms(s.tick),
        ms(s.built),
        s.longest as f64 / MS as f64,
        ms(s.between),
        ms(s.render),
        ms(s.before),
        ms(s.behind),
        s.tick_late,
        s.render_late,
        a_frame(all),
        a_frame(kernel),
        ran_ns as f64 / US as f64 / ran.max(1) as f64,
        a_frame(late),
        LATE / US,
        ms(late_ns),
    )
}

fn with<R>(f: impl FnOnce(&mut Stages, u64) -> R) -> Option<R> {
    static STAGES: Mutex<Stages> = Mutex::new(Stages::NEW);
    on().then(|| f(&mut STAGES.lock().unwrap_or_else(PoisonError::into_inner), now()))
}

/// The main thread is about to run a game tick, ahead of our own waits.
#[inline]
pub fn tick_asked() {
    if let Some((sums, window)) = with(Stages::asked).flatten() {
        tracing::info!("{}", words(&sums, window, WAKES.take()));
    }
}

/// Those waits are over.
#[inline]
pub fn tick_began() {
    with(Stages::began);
}

/// The main thread flips the frame heaps.
#[inline]
pub fn flipped() {
    with(Stages::flipped);
}

/// The tick has returned.
#[inline]
pub fn tick_ended() {
    with(Stages::ended);
}

/// The render thread begins to record a frame's phases.
#[inline]
pub fn render_began() {
    with(Stages::render_began);
}

/// It is done with them.
#[inline]
pub fn render_ended() {
    with(Stages::render_ended);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of 14 ms from `at`: 1 ms of our wait, a tick of 12 with the flip 2 before its end.
    /// The render thread records `render` ms, from 1 behind the flip on.
    fn frame(s: &mut Stages, at: u64, render: u64) {
        assert_eq!(s.asked(at * MS), None);
        s.began((at + 1) * MS);
        s.flipped((at + 11) * MS);
        s.render_began((at + 12) * MS);
        s.ended((at + 13) * MS);
        s.render_ended((at + 12 + render) * MS);
    }

    #[test]
    fn a_frame_is_split_and_the_longer_chain_named() {
        let mut s = Stages::NEW;
        for i in 0..11 {
            frame(&mut s, 1 + 14 * i, 8);
        }
        let sums = s.sums;
        // (The first tick has none before it, and the first flip no recording.)
        assert_eq!((sums.frames, sums.period / MS, sums.between / MS), (10, 140, 10));
        assert_eq!((sums.ours / MS, sums.tick / MS, sums.built / MS, sums.longest / MS), (11, 132, 110, 12));
        assert_eq!((sums.render / MS, sums.before / MS, sums.behind / MS), (88, 50, 11));
        assert_eq!((sums.tick_late, sums.render_late), (10, 0));

        // The render thread needs the whole of it: the flip follows its end at once.
        let mut s = Stages::NEW;
        for i in 0..11 {
            frame(&mut s, 1 + 14 * i, 13);
        }
        assert_eq!((s.sums.tick_late, s.sums.render_late), (0, 10));
    }

    #[test]
    fn the_window_ends_in_a_line_and_a_pause_is_no_frame() {
        let mut s = Stages::NEW;
        frame(&mut s, 1, 8);
        // Loading: 4 s without a tick.
        frame(&mut s, 4001, 8);
        assert_eq!(s.sums.frames, 0);
        frame(&mut s, 4015, 8);
        let (sums, window) = s.asked(5001 * MS).unwrap();
        assert_eq!((sums.frames, window), (1, 5000 * MS));
        assert_eq!(s.sums, Sums::default());
        let line = words(&sums, window, [790, 612, 612, 612 * 5 * US, 9, 9 * 250 * US]);
        assert!(line.contains("14.00 ms from tick to tick") && line.contains("790 wakes, 612 of them"), "{line}");
        assert!(line.contains("running 5.0 us after it, 9.0 of them 100 us or later (2.25 ms together)"), "{line}");
        // Nothing to say of a window without a frame.
        assert_eq!(s.asked(20_000 * MS), None);
    }

    /// A flip outside a tick, a second one in it, and an end without a beginning count nothing.
    #[test]
    fn stray_calls_count_nothing() {
        let mut s = Stages::NEW;
        s.flipped(MS);
        s.ended(2 * MS);
        s.render_ended(3 * MS);
        assert_eq!(s.sums, Sums::default());
        s.asked(4 * MS);
        s.began(4 * MS);
        s.flipped(6 * MS);
        s.flipped(9 * MS);
        assert_eq!(s.sums.built, 2 * MS);
    }
}
