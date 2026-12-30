//! Waits for the card that say when they are long and, when asked, end the
//! run with the reason in place of standing for good (`CMAC_CARD_WAIT`).
//!
//! - unset, `0`, `off`: off, the waits are as they were. Another port's default is the
//!   watchdog; here it is asked for, because its bound ends a run that today goes on once
//!   the card answers, and that cannot be judged without the title.
//! - `report`: the wait is as before, and one that took a second or more is
//!   said when it ends.
//! - `1`, `on`, `watchdog`: the wait is made a second at a time. After each
//!   second that runs out a removed device ends the run with that reason;
//!   after five what the card holds is listed (a diagnostics build); after
//!   `CMAC_CARD_WAIT_BOUND_S` of them (30; `0`: no bound) the run ends with
//!   what was waited for.
//!
//! Ours on top (2026-12-10): the bound and the five seconds count the
//! one-second waits that ran out, not the clock. A PC that slept in the
//! middle of a wait is then one second nearer the bound, not past it.
//!
//! And the wait in which nothing of ours runs on the card ([`super::Host::while_idle`]).

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};

impl super::Host {
    /// Runs `f` while the graphics, the compute and the copy queue run nothing and nothing is sent to
    /// them: under the submission lock and the graphics queue's. `None` where they were not
    /// done within `most`, or the device is lost. Not from inside a submission. `fences`: one a queue,
    /// for this alone; `value`: the last signalled on them.
    pub(crate) fn while_idle<R>(
        &self,
        fences: &[ID3D12Fence; 3],
        value: &mut u64,
        most: Duration,
        f: impl FnOnce() -> R,
    ) -> Option<R> {
        let _submitted = self.submitted.lock().unwrap_or_else(|e| e.into_inner());
        let _graphics = self.graphics_queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        *value += 1;
        for (queue, fence) in self.queues.iter().chain([&self.copy_queue]).zip(fences) {
            // SAFETY: our queues and fences of ours, at a value no signal had before.
            unsafe { queue.Signal(fence, *value) }.ok()?;
        }
        let until = Instant::now() + most;
        // SAFETY: plain queries. (A lost device answers with the largest value.)
        while !fences.iter().all(|fence| unsafe { fence.GetCompletedValue() } >= *value) {
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        // SAFETY: a plain query.
        unsafe { self.device.GetDeviceRemovedReason() }.ok()?;
        Some(f())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Off,
    Report,
    Watchdog,
}

/// What `CMAC_CARD_WAIT` asks for (trimmed, any case).
fn mode_of(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("report") => Mode::Report,
        Some("1" | "on" | "watchdog") => Mode::Watchdog,
        _ => Mode::Off,
    }
}

pub(super) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_CARD_WAIT").ok().as_deref());
        if mode != Mode::Off {
            tracing::info!(?mode, bound_s = bound(), "card waits: watched (CMAC_CARD_WAIT)");
        }
        mode
    })
}

/// What `CMAC_CARD_WAIT_BOUND_S` asks for: the seconds after which a wait
/// under the watchdog ends the run (30 unless set; 0: never).
fn bound_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(30)
}

fn bound() -> u64 {
    static SECONDS: OnceLock<u64> = OnceLock::new();
    *SECONDS.get_or_init(|| bound_of(std::env::var("CMAC_CARD_WAIT_BOUND_S").ok().as_deref()))
}

/// What to do after a one-second wait ran out, the `ran_out`-th of this wait.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// Wait again.
    Again,
    /// List what the card holds, then wait again (once a wait).
    Slow,
    /// The bound is reached: the run ends.
    Bound,
}

/// The seconds that ran out after which what the card holds is listed.
const SLOW_AFTER: u64 = 5;

fn step(ran_out: u64, bound: u64) -> Step {
    if bound != 0 && ran_out >= bound {
        Step::Bound
    } else if ran_out == SLOW_AFTER {
        Step::Slow
    } else {
        Step::Again
    }
}

/// Waits for `event` (not called with the switch off). `report`: as an
/// unbounded wait, said at its end if it took a second or more. The
/// watchdog: in one-second slices, so that a removed device and a card that
/// does not answer are recognized before the title's own watchdog gives up
/// on the frame; `on_slow` is called once, after [`SLOW_AFTER`] of them.
pub(super) fn wait(event: HANDLE, what: &str, on_slow: impl FnOnce()) {
    let mode = mode();
    wait_as(mode, bound(), 1000, event, what, on_slow);
}

/// [`wait`] with the mode, the bound and a slice's milliseconds given (tests
/// use short slices).
fn wait_as(mode: Mode, bound: u64, slice_ms: u32, event: HANDLE, what: &str, on_slow: impl FnOnce()) {
    let start = Instant::now();
    let mut on_slow = Some(on_slow);
    let mut ran_out = 0u64;
    loop {
        let slice = if mode == Mode::Watchdog { slice_ms } else { INFINITE };
        // SAFETY: the caller owns this event for the duration of the wait.
        let result = unsafe { WaitForSingleObject(event, slice) };
        if result == WAIT_OBJECT_0 {
            let elapsed = start.elapsed();
            if elapsed >= Duration::from_secs(1) {
                tracing::warn!(what, ms = elapsed.as_millis() as u64, "card wait ended");
            }
            return;
        }
        if result != WAIT_TIMEOUT {
            super::fail(format_args!("card wait for {what} failed ({:#x})", result.0));
        }
        ran_out += 1;
        // SAFETY: a plain query on the live device.
        if let Some(host) = super::host()
            && unsafe { host.device.GetDeviceRemovedReason() }.is_err()
        {
            super::fail(format_args!("host GPU device removed while waiting for {what}"));
        }
        match step(ran_out, bound) {
            Step::Again => {}
            Step::Slow => {
                if let Some(on_slow) = on_slow.take() {
                    on_slow();
                }
            }
            Step::Bound => {
                let context = format!(
                    "card wait for {what} exceeded CMAC_CARD_WAIT_BOUND_S after {ran_out} s, submissions started {}, finished {}",
                    super::started(),
                    super::finished(),
                );
                crate::stall::say(&context);
                super::fail(format_args!("{context}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{CreateEventW, SetEvent};

    #[test]
    fn the_switch_is_off_unless_asked_for() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("2")] {
            assert_eq!(mode_of(off), Mode::Off, "{off:?}");
        }
        for report in ["report", " REPORT\t"] {
            assert_eq!(mode_of(Some(report)), Mode::Report, "{report:?}");
        }
        for watchdog in ["1", "on", "watchdog", " Watchdog "] {
            assert_eq!(mode_of(Some(watchdog)), Mode::Watchdog, "{watchdog:?}");
        }
    }

    #[test]
    fn the_bound_is_thirty_seconds_unless_set() {
        assert_eq!(bound_of(None), 30);
        assert_eq!(bound_of(Some("nonsense")), 30);
        assert_eq!(bound_of(Some(" 45 ")), 45);
        assert_eq!(bound_of(Some("0")), 0);
    }

    #[test]
    fn a_wait_is_listed_once_after_five_seconds_and_ends_at_the_bound() {
        let steps: Vec<Step> = (1..=30).map(|n| step(n, 30)).collect();
        assert_eq!(steps.iter().filter(|&&s| s == Step::Slow).count(), 1);
        assert_eq!(steps[4], Step::Slow);
        assert!(steps[..29].iter().all(|&s| s != Step::Bound));
        assert_eq!(steps[29], Step::Bound);
        // No bound: never ended, however long.
        assert!((1..=100_000).all(|n| step(n, 0) != Step::Bound));
        // A bound under the five seconds ends the run first.
        assert_eq!(step(3, 3), Step::Bound);
    }

    /// An event of the test's own, closed when dropped.
    struct Event(HANDLE);
    // SAFETY: an event handle may be set and waited on from any thread.
    unsafe impl Send for Event {}
    unsafe impl Sync for Event {}
    impl Drop for Event {
        fn drop(&mut self) {
            // SAFETY: the handle made in `event`.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
    fn event(set: bool) -> Event {
        // SAFETY: an unnamed auto-reset event.
        Event(unsafe { CreateEventW(None, false, set, None) }.expect("an event"))
    }

    #[test]
    fn a_wait_whose_event_is_set_ends_at_once_in_every_mode() {
        for mode in [Mode::Report, Mode::Watchdog] {
            let e = event(true);
            let mut slow = false;
            wait_as(mode, 30, 1000, e.0, "a test", || slow = true);
            assert!(!slow, "{mode:?}");
        }
    }

    #[test]
    fn the_watchdog_waits_slice_after_slice_and_says_slow_once() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let e = std::sync::Arc::new(event(false));
        let slowed = std::sync::Arc::new(AtomicBool::new(false));
        // The event is set only once the wait has said it is slow (five
        // slices ran out), however long the machine takes over a slice; the
        // bound of 100,000 slices is never reached.
        let setter = {
            let (e, slowed) = (e.clone(), slowed.clone());
            std::thread::spawn(move || {
                while !slowed.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                // SAFETY: the test's event, alive while `e` is.
                unsafe { SetEvent(e.0) }.expect("the event set");
            })
        };
        let mut slow = 0;
        wait_as(Mode::Watchdog, 100_000, 2, e.0, "a test", || {
            slow += 1;
            slowed.store(true, Ordering::Release);
        });
        setter.join().expect("the setter");
        assert_eq!(slow, 1);
    }
}
