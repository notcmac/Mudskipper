//! Frame pacing: device slots 0x270-0x288 (spec: `docs/amd-engine/abi-queue.md`
//! section 5). The title sets a frame interval and waits for frame events. Ours
//! is a clock started by the interval set, ticking once per interval; the
//! token is the frame number. Each event kind happens once per tick, so two
//! waits for the same kind never end on the same tick.
//!
//! The title polls the origin with "token on time-out" (it starts its next
//! frame at once) and is paced by a blocking wait for the flip before each
//! present. Ticks are absolute (start plus whole intervals), so lateness never
//! adds up; a blocking wait for an event that already passed since the last
//! wait for that kind ends at once, on the tick that passed.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// The origin event: starts frames and hands out tokens.
pub(crate) const ORIGIN: u32 = 0;
/// The flip event: the title waits for it before each present.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const FLIP: u32 = 2;
/// Wait flag: make the frame's token even if the wait times out.
pub(crate) const TOKEN_ON_TIMEOUT: u32 = 2;
/// What an interval of 0 from the title means: 1/60 s.
const DEFAULT_INTERVAL: Duration = Duration::from_micros(16_667);

/// The clock and what waits have ended on.
#[derive(Debug)]
pub(crate) struct Pacer {
    /// Start, interval and the tick the start counts as. `None` until first use.
    clock: Option<(Instant, Duration, u64)>,
    /// Per kind (origin, vblank, flip and above): the last tick a wait ended on.
    last: [u64; 3],
    /// Frames begun: tokens handed out.
    frames: u64,
    /// Our own interval in place of the title's (`MUD_FRAME_INTERVAL_MS`); a
    /// zero interval means no waits at all.
    forced: Option<Duration>,
}

/// What a wait decided: how long to sleep, then what to answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Wait {
    pub(crate) sleep: Duration,
    pub(crate) result: HRESULT,
    /// The token to write, if any.
    pub(crate) token: Option<u64>,
}

impl Pacer {
    pub(crate) const fn new(forced: Option<Duration>) -> Self {
        Self { clock: None, last: [0; 3], frames: 0, forced }
    }

    /// `SetFrameIntervalX`: the clock restarts now, one interval to its next tick.
    pub(crate) fn set_interval(&mut self, length_us: u32, now: Instant) {
        let title = if length_us == 0 { DEFAULT_INTERVAL } else { Duration::from_micros(length_us.into()) };
        let interval = self.forced.unwrap_or(title);
        let first = self.last.iter().copied().max().unwrap_or(0);
        self.clock = Some((now, interval, first));
    }

    fn next_tick(&mut self, kind: usize, now: Instant) -> (u64, Duration) {
        let (start, interval, first) =
            *self.clock.get_or_insert((now, self.forced.unwrap_or(DEFAULT_INTERVAL), 0));
        if interval.is_zero() {
            return (self.last[kind] + 1, Duration::ZERO);
        }
        let elapsed = now.saturating_duration_since(start);
        let passed = (elapsed.as_nanos() / interval.as_nanos()) as u64;
        let tick = (first + passed + 1).max(self.last[kind] + 1);
        let at = interval.saturating_mul(u32::try_from(tick - first).unwrap_or(u32::MAX));
        (tick, at.saturating_sub(elapsed))
    }

    /// `WaitFrameEventX`: decides the wait (the caller sleeps outside the lock).
    pub(crate) fn wait(&mut self, kind: u32, timeout_ms: u32, flags: u32, now: Instant) -> Wait {
        let k = (kind as usize).min(2);
        let (mut tick, mut sleep) = self.next_tick(k, now);
        let limit = Duration::from_millis(timeout_ms.into());
        // Catch-up: an event that passed since the last wait for it ends the
        // wait at once (sleeping on to the next cost 17 ms of every frame).
        if limit >= sleep && tick > self.last[k] + 1 {
            tick -= 1;
            sleep = Duration::ZERO;
        }
        let result = if sleep > limit {
            sleep = limit;
            S_FALSE
        } else {
            self.last[k] = self.last[k].max(tick);
            S_OK
        };
        let token = (kind == ORIGIN && (result == S_OK || flags & TOKEN_ON_TIMEOUT != 0)).then(|| {
            self.frames += 1;
            self.frames
        });
        Wait { sleep, result, token }
    }
}

/// The process's pacer.
static PACER: Mutex<Pacer> = Mutex::new(Pacer::new(None));

fn pacer() -> std::sync::MutexGuard<'static, Pacer> {
    static FORCED: std::sync::Once = std::sync::Once::new();
    let mut guard = PACER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    FORCED.call_once(|| guard.forced = forced_interval());
    guard
}

/// `MUD_FRAME_INTERVAL_MS` (0..1000; 0 = no waits).
fn forced_interval() -> Option<Duration> {
    let ms: u64 = std::env::var("MUD_FRAME_INTERVAL_MS").ok()?.trim().parse().ok()?;
    (ms <= 1000).then(|| Duration::from_millis(ms))
}

/// 0x270: `(this, output, length_us, period, flags)`. The period is how many
/// intervals a frame may take to reach the display, not part of the rate.
pub(crate) extern "system" fn set_interval(_: This, _output: This, length_us: u32, _period: u32, _flags: u32) -> HRESULT {
    tracing::info!(length_us, "frame interval");
    pacer().set_interval(length_us, Instant::now());
    S_OK
}

/// 0x278: events happen at every tick; offsets are not kept.
pub(crate) extern "system" fn schedule(_: This, _kind: u32, _offset_us: u32, _list: *const u8, _flags: u32) -> HRESULT {
    S_OK
}

/// 0x280: `(this, kind, timeout_ms, list, flags, token*)`.
pub(crate) extern "system" fn wait(_: This, kind: u32, timeout_ms: u32, _list: *const u8, flags: u32, token: *mut u64) -> HRESULT {
    let decided = pacer().wait(kind, timeout_ms, flags, Instant::now());
    if !decided.sleep.is_zero() {
        std::thread::sleep(decided.sleep);
    }
    if let Some(t) = decided.token
        && !token.is_null()
    {
        // SAFETY: the title passes where its token goes.
        unsafe { token.write_unaligned(t) };
    }
    decided.result
}

/// 0x288: no statistics kept.
pub(crate) extern "system" fn statistics(_: This, _token: u64, _kinds: u32, count: *mut u32, _out: *mut u8) -> HRESULT {
    if !count.is_null() {
        // SAFETY: the title passes its count.
        unsafe { count.write_unaligned(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_origin_poll_starts_frames_at_once_with_consecutive_tokens() {
        let t0 = Instant::now();
        let mut p = Pacer::new(None);
        p.set_interval(33_333, t0);
        for n in 1..=3 {
            let w = p.wait(ORIGIN, 0, TOKEN_ON_TIMEOUT, t0);
            assert_eq!((w.result, w.token, w.sleep), (S_FALSE, Some(n), Duration::ZERO));
        }
    }

    #[test]
    fn the_flip_wait_paces_one_per_interval() {
        let t0 = Instant::now();
        let mut p = Pacer::new(None);
        p.set_interval(33_333, t0);
        let first = p.wait(FLIP, u32::MAX, 0, t0 + 5 * MS);
        assert_eq!(first.result, S_OK);
        assert!(first.sleep > 28 * MS && first.sleep < 29 * MS, "{:?}", first.sleep);
        // Right after that tick: the next flip is one interval on.
        let second = p.wait(FLIP, u32::MAX, 0, t0 + 34 * MS);
        assert!(second.sleep > 32 * MS && second.sleep < 33 * MS, "{:?}", second.sleep);
        assert_eq!(second.token, None);
    }

    #[test]
    fn a_late_flip_wait_ends_at_once_on_the_tick_that_passed() {
        let t0 = Instant::now();
        let mut p = Pacer::new(None);
        p.set_interval(10_000, t0);
        assert_eq!(p.wait(FLIP, u32::MAX, 0, t0).result, S_OK); // tick 1
        // 45 ms on: ticks 2, 3 and 4 passed; the wait ends now on tick 4.
        let late = p.wait(FLIP, u32::MAX, 0, t0 + 45 * MS);
        assert_eq!((late.result, late.sleep), (S_OK, Duration::ZERO));
        assert_eq!(p.last[2], 4);
        // The next one waits for tick 5.
        assert!(p.wait(FLIP, u32::MAX, 0, t0 + 45 * MS).sleep == 5 * MS);
    }

    #[test]
    fn a_time_out_returns_s_false_and_takes_no_tick() {
        let t0 = Instant::now();
        let mut p = Pacer::new(None);
        p.set_interval(33_333, t0);
        let w = p.wait(FLIP, 5, 0, t0);
        assert_eq!((w.result, w.sleep), (S_FALSE, 5 * MS));
        assert_eq!(p.last[2], 0);
    }

    #[test]
    fn a_zero_forced_interval_never_waits() {
        let t0 = Instant::now();
        let mut p = Pacer::new(Some(Duration::ZERO));
        p.set_interval(33_333, t0);
        for _ in 0..3 {
            let w = p.wait(FLIP, u32::MAX, 0, t0);
            assert_eq!((w.result, w.sleep), (S_OK, Duration::ZERO));
        }
    }

    #[test]
    fn a_new_interval_restarts_one_interval_from_now() {
        let t0 = Instant::now();
        let mut p = Pacer::new(None);
        p.set_interval(0, t0); // 1/60 s
        assert_eq!(p.wait(FLIP, u32::MAX, 0, t0).sleep, Duration::from_micros(16_667));
        p.set_interval(33_333, t0 + 100 * MS);
        assert_eq!(p.wait(FLIP, u32::MAX, 0, t0 + 100 * MS).sleep, Duration::from_micros(33_333));
    }
}
