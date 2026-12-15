//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
//!
//! `MUD_FRAME_INTERVAL_MS=<ms>` ticks at that interval whatever the
//! title sets (16.667: 60 a second; 0: no wait at all, every wait ends at
//! once); unset, the title's interval as before. The loader gives the title
//! the matching frame rate too (`mudskipper_loader::frame_rate`), as the title
//! would otherwise keep to its 30 with a limiter of its own.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// Flip after the card (`MUD_FLIP_ON_CARD`, on by default since 2026-12-15).
#[cfg(windows)]
pub(crate) mod flip;

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// The flip event: the title waits for it, with an earlier frame's token,
/// before each present.
#[cfg(windows)]
const FLIP_EVENT: u32 = 2;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// `MUD_FRAME_INTERVAL_MS`: the interval asked for in place of the
/// title's (zero: no wait). Read once; the overlay's menu changes it after
/// ([`ours`], [`interval_changed`]).
pub(crate) fn asked() -> Option<Duration> {
    static ASKED: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let spec = std::env::var("MUD_FRAME_INTERVAL_MS").ok()?;
        let ms = parse_ms(&spec);
        match ms {
            Some(d) => tracing::info!(interval = ?d, "frame interval of ours in place of the title's (MUD_FRAME_INTERVAL_MS)"),
            None => tracing::warn!(spec, "MUD_FRAME_INTERVAL_MS: expected milliseconds from 0 to 1000; the title's interval kept"),
        }
        ms
    })
}

/// `16.667` → 16,667 us; 0 → zero; negative, more than a second or not a
/// number → `None`.
fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    let asked_by_title = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    TITLE_INTERVAL_US.store(asked_by_title.as_micros() as u64, Ordering::Relaxed);
    let interval = ours().unwrap_or(asked_by_title);
    tracing::info!(?interval, title = ?asked_by_title, "frame interval");
    restart(interval);
    S_OK
}

/// The interval the title set last (us; 0: none yet).
static TITLE_INTERVAL_US: AtomicU64 = AtomicU64::new(0);

/// Our interval in place of the title's, as the menu has it now
/// (`crate::live::FRAME_INTERVAL_*`, from `MUD_FRAME_INTERVAL_MS`).
fn ours() -> Option<Duration> {
    if !crate::live::FRAME_INTERVAL_SET.get() {
        return None;
    }
    let ms = f64::from(crate::live::FRAME_INTERVAL_MS.get());
    (ms.is_finite() && (0.0..=1000.0).contains(&ms)).then(|| Duration::from_nanos((ms * 1e6).round() as u64))
}

/// A new interval from now, after the last tick handed out.
fn restart(interval: Duration) {
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
}

/// The menu changed our interval: the clock ticks at it (or at the title's
/// again) from now.
pub(crate) fn interval_changed() {
    let title = match TITLE_INTERVAL_US.load(Ordering::Relaxed) {
        0 => SIXTIETH,
        us => Duration::from_micros(us),
    };
    let interval = ours().unwrap_or(title);
    tracing::info!(?interval, ?title, "frame interval (the overlay's menu)");
    restart(interval);
    // (The title's own rate is 30.)
    let ms = ours().map_or(1000.0 / 30.0, |d| d.as_secs_f64() * 1000.0);
    crate::overlay::frame_interval(ms);
    if crate::live::FRAME_INTERVAL_SET.get() {
        crate::overlay::save("frame_interval_ms", &format!("{:.3}", crate::live::FRAME_INTERVAL_MS.get()));
    }
}

/// The interval the clock ticks at now, and the title's (`None`: not set yet).
pub(crate) fn intervals() -> (Option<Duration>, Option<Duration>) {
    let now = clock().as_ref().map(|c| c.interval);
    let title = match TITLE_INTERVAL_US.load(Ordering::Relaxed) {
        0 => None,
        us => Some(Duration::from_micros(us)),
    };
    (now, title)
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub(crate) fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// For tests of what is done once a frame.
#[cfg(test)]
pub(crate) fn test_advance() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: ours().unwrap_or(SIXTIETH),
        first: 0,
    });
    if c.interval.is_zero() {
        // No wait: every wait ends at once, on a tick of its own.
        let tick = last(kind).load(Ordering::Relaxed) + 1;
        return (tick, Duration::ZERO);
    }
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let origin = kind == ORIGIN;
    // (The game's thread that waits for the frame's origin, for the F2
    // recording's frame lines: `crate::threadcpu`, 2026-12-13.)
    #[cfg(windows)]
    if origin {
        crate::threadcpu::waits_here();
    }
    // A change of the title's settings the overlay's menu asked for may be
    // taken here, on the title's thread (one load while none waits).
    #[cfg(windows)]
    crate::overlay::feed::title_thread_point();
    // Flip after the card (`MUD_FLIP_ON_CARD`; one load when off): the flip
    // of the frame whose token the title passes waits for our card to have
    // run that frame's present first, and then for the clock as before.
    #[cfg(windows)]
    if kind == FLIP_EVENT {
        flip::before_flip(token, timeout_ms);
    }
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // Timed as a poll when its time is up before the clock's next tick can
    // come, else as a blocking wait (MUD_FRAME_WAITS, R2-B1, 2026-12-06).
    let _timed = crate::framewaits::call(if limit < intervals().0.unwrap_or(SIXTIETH) {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (run 58: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // `MUD_LATE_WAITS=1` sleeps to the next tick, as before.
    static SLEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*SLEEP.get_or_init(|| std::env::var_os("MUD_LATE_WAITS").is_some_and(|v| v == "1"))
        && limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    let _called = crate::timeline::span("the title's frame wait");
    // (MUD_FRAME_WAITS, R2-B1, 2026-12-06.)
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    // A blocking wait after the title's input read: one `MUD_INPUT_LATE`
    // may move before it (`crate::lowlag`; one load when off).
    #[cfg(windows)]
    if !origin {
        crate::lowlag::title_waited(wait.min(limit).as_micros() as u64);
    }
    // (On a high-resolution timer with a spin at its end with
    // `MUD_FRAME_TIMER=1`, [`pace_sleep`]; 2026-12-13.)
    let hr = if wait > limit {
        pace_sleep(limit);
        TIMEOUT
    } else {
        if !wait.is_zero() {
            pace_sleep(wait);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        pace::begun();
        recent::begun();
        // The frame's submission begins (MUD_REFLEX, U8, 2026-12-07; one
        // load when off).
        #[cfg(windows)]
        crate::reflex::submit_begin();
        // (The latency's times, MUD_LATENCY; one load when off.)
        #[cfg(windows)]
        crate::latency::submit_begin();
        // (`MUD_HEAP_PREWARM`: the heap's buffer views made ready while the
        // title loads; nothing once the world has begun.)
        #[cfg(windows)]
        crate::draw::heap_prewarm_tick(frame);
        // (`MUD_SET_HOUR`: the time of day asked for once in the world.)
        #[cfg(windows)]
        crate::overlay::feed::set_hour_tick();
        // (The launch's times, until the world's first frame; one load after.)
        #[cfg(windows)]
        crate::launch::frame_begun();
        // (Diagnostics, `MUD_SLOT_STALE`: the title's records against the
        // host slots, about once a second.)
        #[cfg(all(windows, feature = "diagnostics"))]
        crate::descriptor::host::slot_watch_tick();
        // (`MUD_SLOT_CAUSES`, `MUD_DEFAULT_SLOTS`, `MUD_LEVEL_VIEW_SWAP`,
        // `MUD_LEVEL_SWAP_HOLD`: their looks and lines; a load each when off.)
        #[cfg(windows)]
        crate::descriptor::host::slot_causes::level_tick();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::debug!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait"
    );
    hr
}

// The frame wait on a high-resolution waitable timer with a short spin at
// its end (2026-12-13; ported from the CMAC Engine's frame clock,
// nvidia/cmac/crates/cmac-gpu/src/frame.rs `pace_sleep`, `CMAC_FRAME_TIMER`
// and `CMAC_FRAME_SPIN_US`, itself from larpcity/larp 6f93247b and vodka
// f57e5a4). The system's wake from a sleep comes 0.5-1.5 ms late now and
// then, which shows as uneven frame starts; the spin ends the wait on
// time. Here off by default (`MUD_FRAME_TIMER=1` on) until an A/B, and the
// spin 500 us by default (`MUD_FRAME_SPIN_US`; cmac's is 1.5 ms): the
// spin costs a core for its length at every paced wait.

/// `MUD_FRAME_SPIN_US` by default (2026-12-13).
#[cfg_attr(not(windows), allow(dead_code))]
const SPIN_DEFAULT_US: u64 = 500;

/// `MUD_FRAME_SPIN_US`'s spin from its value: 0 to 5000 us (unset or not a
/// number: [`SPIN_DEFAULT_US`]). Pure.
#[cfg_attr(not(windows), allow(dead_code))]
fn spin_for(value: Option<&str>) -> Duration {
    let us = value.and_then(|v| v.trim().parse::<u64>().ok()).map_or(SPIN_DEFAULT_US, |us| us.min(5000));
    Duration::from_micros(us)
}

/// The spin, read once ([`spin_for`]).
#[cfg_attr(not(windows), allow(dead_code))]
fn spin() -> Duration {
    static SPIN: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *SPIN.get_or_init(|| spin_for(std::env::var("MUD_FRAME_SPIN_US").ok().as_deref()))
}

/// A wait of `wait` from `now` with a spin of `spin` at its end: the
/// timer's part (none when the spin covers it all) and the moment the wait
/// ends. Pure.
#[cfg_attr(not(windows), allow(dead_code))]
fn split_wait(now: Instant, wait: Duration, spin: Duration) -> Option<(Option<Duration>, Instant)> {
    let target = now.checked_add(wait)?;
    let timer = wait.checked_sub(spin).filter(|d| !d.is_zero());
    Some((timer, target))
}

/// Whether the frame wait takes the timer and the spin (`MUD_FRAME_TIMER=1`,
/// off by default; `MUD_AB` can name it), said once.
#[cfg_attr(not(windows), allow(dead_code))]
fn timer_on() -> bool {
    #[cfg(windows)]
    let on = crate::chosen!("MUD_FRAME_TIMER");
    #[cfg(not(windows))]
    let on = false;
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            on,
            spin_us = spin().as_micros() as u64,
            "frame waits: a high-resolution timer and a spin at the end (MUD_FRAME_TIMER=1; MUD_FRAME_SPIN_US sets the spin)"
        );
    });
    on
}

#[cfg(windows)]
mod timer {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS,
        WaitForSingleObject,
    };

    /// A high-resolution waitable timer of one thread's.
    struct Timer(HANDLE);

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: our own handle.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Timer {
        fn new() -> Option<Timer> {
            // SAFETY: an unnamed timer of default security.
            let handle = unsafe {
                CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
            };
            (!handle.is_null()).then_some(Timer(handle))
        }

        #[cfg(test)]
        fn raw(&self) -> usize {
            self.0 as usize
        }

        /// Waits `d`; false if the timer could not be armed or waited on.
        fn wait(&self, d: Duration) -> bool {
            let due = -((d.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
            // SAFETY: our timer; a relative due time in 100 ns units.
            if unsafe { SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) } == 0 {
                return false;
            }
            // SAFETY: our timer, armed above.
            unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
        }
    }

    thread_local! {
        /// The thread's timer (`None` inside: the system refused one).
        static TIMER: RefCell<Option<Option<Timer>>> = const { RefCell::new(None) };
    }

    #[cfg(test)]
    pub(super) fn handle() -> Option<usize> {
        TIMER.with(|t| t.borrow().as_ref().and_then(|t| t.as_ref().map(Timer::raw)))
    }

    /// Waits `wait`: the timer for all but the spin, then the spin; a plain
    /// sleep for what is left if the timer fails.
    pub(super) fn sleep_then_spin(wait: Duration, spin: Duration) {
        let Some((timer, target)) = super::split_wait(Instant::now(), wait, spin) else {
            std::thread::sleep(wait);
            return;
        };
        let done = TIMER
            .try_with(|t| {
                let mut t = t.borrow_mut();
                let Some(timer_of_thread) = t.get_or_insert_with(Timer::new).as_ref() else {
                    return false;
                };
                if let Some(d) = timer
                    && !timer_of_thread.wait(d)
                {
                    return false;
                }
                while Instant::now() < target {
                    std::hint::spin_loop();
                }
                true
            })
            .unwrap_or(false);
        if !done {
            let left = target.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                std::thread::sleep(left);
            }
        }
    }
}

/// The frame wait's sleep: as before (`std::thread::sleep`), or with
/// `MUD_FRAME_TIMER=1` the timer then the spin ([`timer`]).
fn pace_sleep(wait: Duration) {
    #[cfg(windows)]
    if timer_on() {
        if !wait.is_zero() {
            timer::sleep_then_spin(wait, spin());
        }
        return;
    }
    std::thread::sleep(wait);
}

/// The time between frame beginnings lately, smoothed, for whoever paces
/// work of its own by the frames (2026-12-06, the master plan's S2.3:
/// compiling pipelines in play pauses while the frames run over their
/// target, `crate::pipeline::play_compile`). Two atomics a frame.
pub(crate) mod recent {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    /// When the last frame began, in microseconds since [`epoch`].
    static LAST_US: AtomicU64 = AtomicU64::new(0);
    /// The smoothed time between beginnings, microseconds (0: none yet).
    static SMOOTH_US: AtomicU64 = AtomicU64::new(0);

    fn epoch() -> Instant {
        static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *EPOCH.get_or_init(Instant::now)
    }

    /// `smooth` moved an eighth of the way to `sample` (the first sample
    /// taken as it is; a gap of over a second, a pause or a load, left out).
    pub(super) fn next(smooth: u64, sample: u64) -> u64 {
        if sample > 1_000_000 {
            smooth
        } else if smooth == 0 {
            sample
        } else {
            (smooth * 7 + sample) / 8
        }
    }

    pub(super) fn begun() {
        let now = epoch().elapsed().as_micros() as u64 + 1;
        let last = LAST_US.swap(now, Ordering::Relaxed);
        if last != 0 {
            let smooth = SMOOTH_US.load(Ordering::Relaxed);
            SMOOTH_US.store(next(smooth, now.saturating_sub(last)), Ordering::Relaxed);
        }
    }

    /// The smoothed time between frame beginnings, in milliseconds; `None`
    /// before two frames.
    pub(crate) fn ms() -> Option<f64> {
        match SMOOTH_US.load(Ordering::Relaxed) {
            0 => None,
            us => Some(us as f64 / 1e3),
        }
    }
}

/// How even the frames are (`MUD_TIMER_LOG=1`): the times between frame
/// beginnings, logged every 5 s by bands, with the pairs of a short frame
/// next to a long one (a 16/33 alternation shows as many of them).
mod pace {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Upper edges of the bands, in milliseconds (the last band is open).
    const BANDS: [f64; 6] = [12.0, 20.0, 28.0, 38.0, 55.0, 70.0];

    struct Stats {
        since: Instant,
        last: Option<Instant>,
        last_ms: f64,
        bands: [u32; 7],
        sum_ms: f64,
        max_ms: f64,
        n: u32,
        alternations: u32,
    }

    static STATS: Mutex<Option<Stats>> = Mutex::new(None);

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("MUD_TIMER_LOG").is_ok_and(|v| v.trim() == "1"))
    }

    pub(super) fn begun() {
        if !on() {
            return;
        }
        let now = Instant::now();
        let mut stats = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let s = stats.get_or_insert_with(|| Stats {
            since: now,
            last: None,
            last_ms: 0.0,
            bands: [0; 7],
            sum_ms: 0.0,
            max_ms: 0.0,
            n: 0,
            alternations: 0,
        });
        if let Some(last) = s.last.replace(now) {
            let ms = (now - last).as_secs_f64() * 1e3;
            let band = BANDS.iter().position(|&edge| ms < edge).unwrap_or(BANDS.len());
            s.bands[band] += 1;
            s.sum_ms += ms;
            s.max_ms = s.max_ms.max(ms);
            if s.n > 0 && (ms < 20.0 && s.last_ms > 28.0 || ms > 28.0 && s.last_ms < 20.0) {
                s.alternations += 1;
            }
            s.last_ms = ms;
            s.n += 1;
        }
        if now - s.since >= Duration::from_secs(5) && s.n > 0 {
            tracing::info!(
                frames = s.n,
                mean_ms = format_args!("{:.2}", s.sum_ms / f64::from(s.n)),
                max_ms = format_args!("{:.1}", s.max_ms),
                bands = ?s.bands,
                alternations = s.alternations,
                "frame pacing: times between frame beginnings (bands <12, <20, <28, <38, <55, <70, more ms)"
            );
            s.since = now;
            s.bands = [0; 7];
            s.sum_ms = 0.0;
            s.max_ms = 0.0;
            s.n = 0;
            s.alternations = 0;
        }
    }
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_FRAME_SPIN_US` (2026-12-13; cmac's `CMAC_FRAME_SPIN_US` test's port).
    #[test]
    fn the_spin_is_500_us_unless_set() {
        let us = Duration::from_micros;
        assert_eq!(spin_for(None), us(500));
        assert_eq!(spin_for(Some("")), us(500));
        assert_eq!(spin_for(Some("fast")), us(500));
        assert_eq!(spin_for(Some(" 1500 ")), us(1500));
        assert_eq!(spin_for(Some("0")), Duration::ZERO);
        assert_eq!(spin_for(Some("90000")), us(5000));
    }

    /// The timer's part leaves the spin at the end (cmac's
    /// `split_wait_reserves_the_spin_finish`, ported 2026-12-13).
    #[test]
    fn the_wait_leaves_the_spin_at_its_end() {
        let now = Instant::now();
        let spin = Duration::from_micros(500);
        let (timer, target) = split_wait(now, Duration::from_micros(16_667), spin).unwrap();
        assert_eq!(timer, Some(Duration::from_micros(16_167)));
        assert_eq!(target.duration_since(now), Duration::from_micros(16_667));
        // A wait shorter than the spin is all spin.
        let (timer, target) = split_wait(now, Duration::from_micros(300), spin).unwrap();
        assert_eq!(timer, None);
        assert_eq!(target.duration_since(now), Duration::from_micros(300));
    }

    /// The timer and spin wait at least as asked and keep one timer a
    /// thread (2026-12-13).
    #[cfg(windows)]
    #[test]
    fn the_timer_waits_long_enough_and_is_kept() {
        let began = Instant::now();
        timer::sleep_then_spin(Duration::from_millis(2), Duration::from_micros(500));
        assert!(began.elapsed() >= Duration::from_millis(2));
        let first = timer::handle();
        assert!(first.is_some());
        let began = Instant::now();
        timer::sleep_then_spin(Duration::from_millis(3), Duration::from_micros(500));
        assert!(began.elapsed() >= Duration::from_millis(3));
        assert_eq!(timer::handle(), first);
    }

    #[test]
    fn the_switch_reads_milliseconds() {
        assert_eq!(parse_ms("16.667"), Some(Duration::from_micros(16_667)));
        assert_eq!(parse_ms(" 8.333 "), Some(Duration::from_micros(8_333)));
        assert_eq!(parse_ms("0"), Some(Duration::ZERO));
        assert_eq!(parse_ms("-1"), None);
        assert_eq!(parse_ms("1001"), None);
        assert_eq!(parse_ms("NaN"), None);
        assert_eq!(parse_ms("fast"), None);
    }

    #[test]
    fn waits_end_on_ticks_and_count_frames() {
        let null = std::ptr::null();
        assert_eq!(set_interval(null, null, 2_000, 1, 0), S_OK);
        let mut first = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut first), S_OK);
        let before = Instant::now();
        let mut second = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut second), S_OK);
        assert!(second > first);
        // At the tick, not at the time-out (a busy PC may wake it late).
        assert!(before.elapsed() <= Duration::from_millis(500));
        assert_eq!(wait(null, 0, 0, std::ptr::null(), 0, &mut second), TIMEOUT);
        // Tokens count frames, a frame started early on a time-out too.
        let mut early = 0;
        let flags = TOKEN_ON_TIMEOUT;
        assert_eq!(
            wait(null, 0, 0, std::ptr::null(), flags, &mut early),
            TIMEOUT
        );
        let mut next = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut next), S_OK);
        assert!(early == second + 1 && next == early + 1);
        assert!(LAST[0].load(Ordering::Relaxed) >= 2);

        // The title's loop (the clock is global, so in the same test): an
        // origin poll that times out (and starts the frame), then a
        // blocking flip wait. Each flip takes its own tick.
        const FLIP: u32 = 2;
        // (The ticks are far apart, and it may take a few tries: a busy PC
        // wakes a wait tens of milliseconds late at times.)
        assert_eq!(set_interval(null, null, 60_000, 3, 0), S_OK);
        let mut token = 0;
        let mut four = || -> Vec<u64> {
            (0..4)
                .map(|_| {
                    let _ = wait(null, 0, 0, std::ptr::null(), TOKEN_ON_TIMEOUT, &mut token);
                    assert_eq!(
                        wait(null, FLIP, u32::MAX, std::ptr::null(), 0, &mut token),
                        S_OK
                    );
                    LAST[2].load(Ordering::Relaxed)
                })
                .collect()
        };
        let mut flips = four();
        for _ in 0..10 {
            if flips.windows(2).all(|w| w[1] == w[0] + 1) {
                break;
            }
            flips = four();
        }
        assert!(flips.windows(2).all(|w| w[1] == w[0] + 1), "{flips:?}");
        // Even when a flip wait begins on the tick another just ended on.
        let (tick, _) = next_tick(FLIP);
        assert!(tick > flips[3]);
    }
}
