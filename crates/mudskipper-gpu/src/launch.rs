//! The launch's times in one line, from the launcher's click to the world's
//! first frame (the loading review's second part, 2026-12-12).
//!
//! The launcher names its click (`MUD_LAUNCH_AT_MS`, milliseconds since
//! 1970) and the jobs it ran before the game with their seconds
//! (`MUD_LAUNCH_STEPS`); this process notes its own steps as they come (its
//! host device ready, the title's entry, its first frame, the first frame
//! with draws, the start of the load, the world's first frame) and says them
//! all in one line once the world is drawn: `launch times: ...`. Without the
//! launcher, the times are from this process's start.
//!
//! The world's first frame is the first of three in a row of 2,000 draws or
//! more each (`MUD_SET_HOUR` tells the world by 2,000 draws a frame too,
//! `crate::overlay::feed`); the load began
//! with the first DirectStorage read after its last pause of 2 s or more
//! before it (at the start screen the reads stop until a press).
//!
//! Every time is wall-clock, in microseconds since 1970, kept in atomics:
//! the title's threads note them with no lock.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A frame of this many draws or more is the world's.
pub(crate) const WORLD_DRAWS: u64 = 2_000;
/// A pause of DirectStorage's reads this long: the load began after it.
const READ_PAUSE_US: u64 = 2_000_000;

static DEVICE: AtomicU64 = AtomicU64::new(0);
static ENTRY: AtomicU64 = AtomicU64::new(0);
static FIRST_FRAME: AtomicU64 = AtomicU64::new(0);
static FIRST_PICTURE: AtomicU64 = AtomicU64::new(0);
static WORLD: AtomicU64 = AtomicU64::new(0);
static LAST_READ: AtomicU64 = AtomicU64::new(0);
static LOAD_BEGAN: AtomicU64 = AtomicU64::new(0);
/// Draws counted at the last frame's beginning, and frames before the world.
static LAST_DRAWN: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static IN_WORLD: AtomicBool = AtomicBool::new(false);

/// Microseconds since 1970 now.
fn now_us() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64)
}

/// Notes `at` the first time only.
fn first(at: &AtomicU64) {
    let _ = at.compare_exchange(0, now_us(), Ordering::Relaxed, Ordering::Relaxed);
}

/// The host device is ready (`crate::host`).
pub(crate) fn device_ready() {
    first(&DEVICE);
}

/// The title's code is about to run (the runner, before its main thread).
pub fn title_entry() {
    first(&ENTRY);
}

/// The title's main thread was started (the runner, `thread`: its handle,
/// open while the call lasts): tracked as the game's main thread for the
/// F2 recording's frame lines (`crate::threadcpu`, 2026-12-13).
pub fn title_main_thread(thread: usize) {
    crate::threadcpu::main_thread(thread);
}

/// DirectStorage was asked for a read (`mudskipper_hle`'s dstorage): one
/// load once in the world.
pub fn read_asked() {
    if IN_WORLD.load(Ordering::Relaxed) {
        return;
    }
    let now = now_us();
    let last = LAST_READ.swap(now, Ordering::Relaxed);
    if last == 0 || now.saturating_sub(last) >= READ_PAUSE_US {
        LOAD_BEGAN.store(now, Ordering::Relaxed);
    }
}

/// Whether the world has been drawn ([`WORLD_FRAMES`] frames in a row of
/// [`WORLD_DRAWS`] or more).
pub fn in_world() -> bool {
    IN_WORLD.load(Ordering::Relaxed)
}

/// Draws in the frame that just ended (since the last call), before the
/// world; 0 once in it.
pub(crate) fn last_frame_draws() -> u64 {
    if in_world() {
        return 0;
    }
    crate::draw::drawn().saturating_sub(LAST_DRAWN.load(Ordering::Relaxed))
}

/// A frame began (`crate::frame`, once a frame on the title's thread): the
/// frame before it is looked at. One load once in the world.
pub(crate) fn frame_begun() {
    if IN_WORLD.load(Ordering::Relaxed) {
        return;
    }
    let drawn = crate::draw::drawn();
    let draws = drawn.saturating_sub(LAST_DRAWN.swap(drawn, Ordering::Relaxed));
    let frames = FRAMES.fetch_add(1, Ordering::Relaxed);
    if frames == 0 {
        first(&FIRST_FRAME);
        return;
    }
    if draws > 0 {
        first(&FIRST_PICTURE);
    }
    // (Three such frames in a row: one bake of many draws in a load is not
    // the world. Its first frame is the first of the three.)
    if draws < WORLD_DRAWS {
        STREAK.store(0, Ordering::Relaxed);
        return;
    }
    if STREAK.fetch_add(1, Ordering::Relaxed) == 0 {
        STREAK_BEGAN.store(now_us(), Ordering::Relaxed);
    }
    if STREAK.load(Ordering::Relaxed) >= WORLD_FRAMES {
        WORLD.store(STREAK_BEGAN.load(Ordering::Relaxed), Ordering::Relaxed);
        IN_WORLD.store(true, Ordering::Relaxed);
        say(frames + 1 - WORLD_FRAMES);
    }
}

/// Frames of [`WORLD_DRAWS`] in a row that tell the world.
const WORLD_FRAMES: u64 = 3;
static STREAK: AtomicU64 = AtomicU64::new(0);
static STREAK_BEGAN: AtomicU64 = AtomicU64::new(0);

/// This process's start (its creation time), in microseconds since 1970.
fn process_start_us() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: our own process and four times to fill.
    if unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) } == 0 {
        return 0;
    }
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    // (100 ns ticks since 1601.)
    (ticks / 10).saturating_sub(11_644_473_600_000_000)
}

/// The steps as `launch times: ...` says them.
pub(crate) struct Times {
    pub(crate) click_us: Option<u64>,
    pub(crate) steps: String,
    pub(crate) process_us: u64,
    pub(crate) marks: [(&'static str, u64); 6],
    pub(crate) frames: u64,
}

impl Times {
    pub(crate) fn line(&self) -> String {
        // (A click named after this process began is not this launch's.)
        let origin = self.click_us.filter(|&c| c > 0 && (c <= self.process_us || self.process_us == 0)).unwrap_or(self.process_us);
        let secs = |at: u64| at.saturating_sub(origin) as f64 / 1e6;
        let mut out = match self.click_us {
            Some(_) => format!(
                "launch times, from the launcher's click (its jobs before the game: {}): the game's process +{:.2} s",
                if self.steps.is_empty() { "none" } else { &self.steps },
                secs(self.process_us)
            ),
            None => "launch times, from the process's start (no click named: not started by the launcher)".to_owned(),
        };
        for (what, at) in self.marks {
            if at != 0 {
                out += &format!(", {what} +{:.2}", secs(at));
            }
        }
        let [.., (_, loaded), (_, world)] = self.marks;
        if world != 0 {
            if loaded != 0 && loaded < world {
                out += &format!(" (the load {:.2} s of it)", (world - loaded) as f64 / 1e6);
            }
            let before = world.saturating_sub(self.process_us) as f64 / 1e6;
            out += &format!(
                "; {} frames before the world ({:.0} a second); {before:.2} s from the process's start",
                self.frames,
                self.frames as f64 / before.max(1e-3)
            );
        }
        out
    }
}

/// Says the line once the world is drawn (`frames` before it).
fn say(frames: u64) {
    let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
    let times = Times {
        click_us: std::env::var("MUD_LAUNCH_AT_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map(|ms| ms * 1000),
        steps: std::env::var("MUD_LAUNCH_STEPS").unwrap_or_default(),
        process_us: process_start_us(),
        marks: [
            ("its host device", get(&DEVICE)),
            ("the title's entry", get(&ENTRY)),
            ("its first frame", get(&FIRST_FRAME)),
            ("its first picture", get(&FIRST_PICTURE)),
            ("the load began", get(&LOAD_BEGAN)),
            ("the world's first frame", get(&WORLD)),
        ],
        frames,
    };
    tracing::info!("{} (MUD_LAUNCH_AT_MS, crate::launch)", times.line());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(click: Option<u64>) -> Times {
        let s = 1_000_000;
        Times {
            click_us: click,
            steps: "shaders 1.2 s, warm 1.0 s".into(),
            process_us: 100 * s,
            marks: [
                ("its host device", 100 * s + s / 2),
                ("the title's entry", 101 * s),
                ("its first frame", 103 * s),
                ("its first picture", 103 * s + s / 10),
                ("the load began", 121 * s),
                ("the world's first frame", 143 * s),
            ],
            frames: 4300,
        }
    }

    #[test]
    fn the_line_counts_from_the_click_or_the_process() {
        let s = 1_000_000;
        assert_eq!(
            times(Some(97 * s)).line(),
            "launch times, from the launcher's click (its jobs before the game: shaders 1.2 s, warm 1.0 s): the game's \
             process +3.00 s, its host device +3.50, the title's entry +4.00, its first frame +6.00, its first picture \
             +6.10, the load began +24.00, the world's first frame +46.00 (the load 22.00 s of it); 4300 frames before \
             the world (100 a second); 43.00 s from the process's start"
        );
        let own = times(None).line();
        assert!(own.starts_with("launch times, from the process's start"), "{own}");
        assert!(own.contains("its host device +0.50") && own.contains("the world's first frame +43.00"), "{own}");
        // Not reached: left out.
        let mut t = times(None);
        t.marks[4].1 = 0;
        t.marks[5].1 = 0;
        assert!(!t.line().contains("the load") && !t.line().contains("frames before"), "{}", t.line());
    }

    #[test]
    fn this_process_started_before_now() {
        let start = process_start_us();
        assert!(start > 1_700_000_000_000_000 && start <= now_us(), "{start}");
    }
}
