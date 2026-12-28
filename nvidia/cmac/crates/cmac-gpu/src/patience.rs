//! The count of time by which the title gives up waiting for a buffer (`apps/cmac` `title_guards::patience`, 2026-12-27).
//!
//! It goes on by a thirtieth of a second's step at a time and never by more than one step a frame.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

/// The console's frame.
const STEP: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// Where our count is (0: the title reads its own).
static OURS: AtomicUsize = AtomicUsize::new(0);

/// How far the time has come since the last step.
struct Clock {
    last: Option<Instant>,
    part: Duration,
}

impl Clock {
    /// Whether the count goes on by one with a frame at `now`.
    fn steps(&mut self, now: Instant) -> bool {
        let took = self.last.replace(now).map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        // (A long frame was one frame to the title, and is one step.)
        self.part += took.min(STEP);
        let on = self.part >= STEP;
        if on {
            self.part -= STEP;
        }
        on
    }
}

/// The title reads the count at `ours` from now on: four zeroed bytes of ours, there for good.
pub fn placed(ours: usize) {
    OURS.store(ours, Release);
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock { last: None, part: Duration::ZERO });

/// Once a frame, as it begins.
pub(crate) fn frame() {
    let ours = OURS.load(Acquire);
    if ours != 0 && CLOCK.lock().unwrap_or_else(|e| e.into_inner()).steps(Instant::now()) {
        // SAFETY: four bytes of ours at an address of four's multiple, there as long as the program is.
        unsafe { &*(ours as *const AtomicU32) }.fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many frames, and how long, until a wait for `frames` is over at so many a second.
    fn gives_up(per_second: u32, frames: u32) -> (u32, Duration) {
        let begun = Instant::now();
        let mut clock = Clock { last: Some(begun), part: Duration::ZERO };
        let (mut count, mut now) = (0, begun);
        for n in 1.. {
            now += Duration::from_secs(1) / per_second;
            count += u32::from(clock.steps(now));
            if count > frames {
                return (n, now - begun);
            }
        }
        unreachable!()
    }

    #[test]
    fn a_save_waits_as_long_at_every_frame_rate() {
        let console = Duration::from_millis(3300);
        for per_second in [30, 47, 60, 90, 120, 144, 240, 500] {
            let (frames, took) = gives_up(per_second, 100);
            assert!(took >= console && took < Duration::from_millis(3500), "{per_second}: {took:?}");
            assert!(frames > 100, "{per_second}: {frames}");
        }
        // Slower than the console, and it is a hundred frames as ever.
        assert_eq!(gives_up(20, 100).0, 101);
    }

    #[test]
    fn a_long_frame_is_one_step_and_the_first_is_none() {
        let begun = Instant::now();
        let mut clock = Clock { last: None, part: Duration::ZERO };
        assert!(!clock.steps(begun));
        assert!(clock.steps(begun + Duration::from_secs(9)));
        assert!(!clock.steps(begun + Duration::from_secs(9)), "nothing of the nine seconds is kept");
    }
}
