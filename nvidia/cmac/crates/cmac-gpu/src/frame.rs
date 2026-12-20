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
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

struct Clock {
    start: Instant,
    /// The interval the clock ticks at: the title's ([`Clock::asked`]),
    /// or the cap's where one above the display's rate is chosen ([`cap`]),
    /// stretched by frame generation ([`shown_each`], 2026-12-08).
    interval: Duration,
    /// The interval the title asked for.
    asked: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
    /// The frames shown to each of the title's when the interval was set
    /// (1: no frame generation); a change sets it again (2026-12-08).
    shown: u32,
    /// 2026-12-20. Per event kind, the start and its tick after a missed
    /// blocking wait moved that kind's phase ([`flip_rebase`]); `None`
    /// follows the clock's own.
    kinds: [Option<(Instant, u64)>; 3],
}

/// 2026-12-20. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
/// d6d5bbf), itself adapted from `recompdev/tequila` cbae3eddce (GPL-3.0):
/// a blocking wait that missed its tick returns at once, then that event
/// kind's next tick is a full interval away instead of a short catch-up
/// frame. `CMAC_FLIP_REBASE=0` keeps the fixed grid.
fn parse_flip_rebase(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
    })
}

fn flip_rebase() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| parse_flip_rebase(std::env::var("CMAC_FLIP_REBASE").ok().as_deref()))
}

/// 2026-12-20. `CMAC_FRAME_CATCH_UP=1` (off by default) lets a poll whose
/// tick has passed take the latest passed tick at once, skipping any
/// backlog, as vodka 0.8.1's LARP_FRAME_CATCH_UP (skuza-oss/vodka,
/// GPL-3.0-or-later, 218c354, adapted from HombaGay420 in vodka#4108).
/// By default a missed tick still needs a time-out that reaches the next.
fn parse_catch_up(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

fn catch_up() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = parse_catch_up(std::env::var("CMAC_FRAME_CATCH_UP").ok().as_deref());
        if enabled {
            tracing::info!("frame pacing: CMAC_FRAME_CATCH_UP=1, short waits can take the latest missed tick");
        }
        enabled
    })
}

/// Whether a wait ends at once on the tick that passed: one has passed
/// since the last wait for the kind ended, and the time-out reaches the
/// next one (or catch-up is on).
fn takes_missed_tick(tick: u64, last: u64, wait: Duration, limit: Duration, catch_up: bool) -> bool {
    tick > last + 1 && (catch_up || limit >= wait)
}

/// What is left at `now` of a wait of `wait` planned at `planned_at`: the
/// deadline is absolute, so time spent before the sleep comes off it.
fn until_deadline(planned_at: Instant, wait: Duration, now: Instant) -> Duration {
    planned_at.checked_add(wait).map_or(Duration::ZERO, |deadline| deadline.saturating_duration_since(now))
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's frame-rate cap as its settings last had it, in frames a
/// second (0: none seen, or no cap). Read and written with the clock locked.
/// From upstream LarpCity #3563 (release/v1.3.1 rc.4, #3556), taken 2026-12-10
/// into this tree's clock: after a change of the cap in a run, the title goes
/// on asking for the interval it had, so the clock paces by the cap the
/// title's settings hold ([`paced`], in [`effective`]); a cap of ours above
/// 60 or uncapped ([`cap`]) still goes first.
static CAP: AtomicU32 = AtomicU32::new(0);

/// The interval to pace by: the cap's where there is one, else `asked`.
/// After a change of the cap in a run, the title goes on asking for the
/// interval it had (#3556).
fn paced(asked: Duration, cap: u32) -> Duration {
    match cap {
        0 => asked,
        fps => Duration::from_nanos(1_000_000_000 / u64::from(fps)),
    }
}

/// The title's settings are about to be applied with this cap (the block's,
/// ours or the title's). A change sets the clock's interval again from now.
pub fn set_cap(fps: u32) {
    let mut c = clock();
    if CAP.swap(fps, Ordering::Relaxed) == fps {
        return;
    }
    if let Some(asked) = c.as_ref().map(|c| c.asked) {
        tracing::info!(fps, "frame interval: the title's new cap");
        rebase(&mut c, asked);
    }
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
    let interval = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    tracing::info!(?interval, "frame interval: asked by the title");
    rebase(&mut clock(), interval);
    S_OK
}

/// The chosen cap's interval in microseconds: 0 none (the title's own
/// interval, as before), [`UNCAPPED`] for no wait at all.
static CAP_US: AtomicU64 = AtomicU64::new(0);
/// The cap's value for "uncapped": a tick every microsecond.
const UNCAPPED: u64 = 1;
/// The chosen cap as frames a second, whatever its size (0: none chosen,
/// or uncapped). Added 2026-12-08 so frame generation can count in the cap
/// at 60 and under too, where the title's own interval holds the game.
static CAP_RATE: AtomicU64 = AtomicU64::new(0);

/// Frames shown to each of the title's now: 1, or 2 to 4 while frame
/// generation makes 1 to 3 between them (DLSS-G through Streamline, or
/// ours: `crate::dlssfg`). Added 2026-12-08: the user's "if the cap is 60
/// and frame gen is on 2x then we can only get 30 real and rest fake, same
/// for 3x and 4x" is how the cap is to work, so the clock holds the
/// title's frames to the cap over this.
///
/// Only while frames are generated (2026-12-09, `dlssfg::generating_now`):
/// the map and the pause menu give the upscaler nothing, so nothing is
/// generated for them, and they render at the cap itself (60 at a cap of 60)
/// instead of at the game's share of it (30 with 2x).
fn shown_each() -> u32 {
    1 + crate::dlssfg::generating_now().max(crate::slfg::generated_each())
}

/// The frame-rate cap chosen (`frame_rate`, `CMAC_FRAME_RATE`): `None` or
/// a rate of 60 or less, the title's own interval (it makes 30, 40 and 60
/// itself); above 60, a tick at that rate; `Some(0)` (the title's "no
/// limit"), no wait. The title asks for its display's interval (a
/// sixtieth) for any rate above the display's, so without this the clock
/// held such a cap at 60. Only an interval as short as the display's is
/// replaced: a longer one the title asks for (its menus' and videos')
/// is kept.
///
/// With frame generation the cap counts the frames shown since 2026-12-08
/// ([`shown_each`]): 60 with 2x holds the title at 30, with 3x at 20, with
/// 4x at 15; uncapped stays no wait. Before, the cap held the title's own
/// frames and the generated ones came on top (60 with 2x showed 120), which
/// the user found as "the fps cap doesnt work".
pub fn cap(rate: Option<u32>) {
    let us = match rate {
        Some(0) => UNCAPPED,
        Some(r) if r > 60 => 1_000_000 / u64::from(r),
        _ => 0,
    };
    let r = u64::from(rate.unwrap_or(0));
    let us_changed = CAP_US.swap(us, Ordering::Relaxed) != us;
    if CAP_RATE.swap(r, Ordering::Relaxed) != r || us_changed {
        tracing::info!(rate = ?rate, cap_us = us, "frame interval: the frame-rate cap");
        let mut c = clock();
        let asked = c.as_ref().map_or(SIXTIETH, |c| c.asked);
        rebase(&mut c, asked);
    }
}

/// The frame-rate cap as the recording's head says it (with frame
/// generation, the frames shown and the title's: 2026-12-08).
pub(crate) fn cap_text() -> String {
    let rate = CAP_RATE.load(Ordering::Relaxed);
    let shown = shown_each();
    match CAP_US.load(Ordering::Relaxed) {
        UNCAPPED => "uncapped".to_owned(),
        _ if rate == 0 => "the game's own interval (30, 40 or 60 as chosen)".to_owned(),
        _ if shown > 1 => format!(
            "{rate} fps shown, {:.0} rendered ({shown}x frame generation)",
            rate as f64 / f64::from(shown)
        ),
        _ => format!("{rate} fps"),
    }
}

/// The interval to tick at for the title's `asked`: paced by the cap the
/// title's settings hold ([`set_cap`], upstream #3563, 2026-12-10), then ours.
fn effective(asked: Duration, shown: u32) -> Duration {
    effective_for(
        paced(asked, CAP.load(Ordering::Relaxed)),
        CAP_US.load(Ordering::Relaxed),
        CAP_RATE.load(Ordering::Relaxed),
        shown,
    )
}

/// The display's interval, with a little room for the title's rounding.
const DISPLAYS: Duration = Duration::from_micros(16_667 + 10);

fn effective_for(asked: Duration, cap_us: u64, rate: u64, shown: u32) -> Duration {
    let own = match cap_us {
        0 => asked,
        // The display's interval or shorter: the cap's.
        us if asked <= DISPLAYS => Duration::from_micros(us),
        _ => asked,
    };
    // With frame generation the cap counts the frames shown (2026-12-08):
    // the title's frames are held to the cap over the frames shown to each.
    // Only the interval the cap sets is stretched, the title's for its cap
    // (30, 40, 60) or the display's; a longer one of its own (a menu's or a
    // video's) is kept. Uncapped stays no wait.
    if cap_us == UNCAPPED || rate == 0 || shown <= 1 {
        return own;
    }
    let caps = Duration::from_micros(1_000_000 / rate);
    let the_caps = asked <= DISPLAYS || asked.abs_diff(caps) <= Duration::from_micros(200);
    if !the_caps {
        return own;
    }
    own.max(Duration::from_micros(1_000_000 * u64::from(shown) / rate))
}

/// A new interval starts from now, after the last tick handed out (a
/// changed interval on the old start would put the next tick far off).
fn rebase(clock: &mut Option<Clock>, asked: Duration) {
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    let shown = shown_each();
    let interval = effective(asked, shown);
    // (Said when frame generation stretches it, 2026-12-08.)
    if shown > 1 && interval != effective(asked, 1) {
        tracing::info!(
            ?interval,
            shown,
            "frame interval: the cap counts the frames shown, so the title's are held to it over {shown}"
        );
    }
    *clock = Some(Clock {
        start: Instant::now(),
        interval,
        asked,
        first,
        shown,
        kinds: [None; 3],
    });
}

/// The frame time aimed at: the clock's interval, none where the cap is
/// "uncapped". Added 2026-12-07 for the pace of the compile in play
/// (`crate::pipeline::play_compile`, the master plan's S2.3).
pub(crate) fn target() -> Option<Duration> {
    // (The clock's interval read here: upstream's merge dropped our
    // `clock_interval`; R5-3, 2026-12-07.)
    if CAP_US.load(Ordering::Relaxed) == UNCAPPED {
        return None;
    }
    CLOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.interval)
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
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn kind_index(kind: u32) -> usize {
    (kind as usize).min(LAST.len() - 1)
}

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[kind_index(kind)]
}

/// After a blocking wait for `kind` that missed its tick and ended at once
/// on `tick`: that kind's next tick is a full interval from now.
fn rebase_kind(kind: u32, tick: u64) {
    if let Some(c) = clock().as_mut() {
        c.kinds[kind_index(kind)] = Some((Instant::now(), tick));
    }
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration, Duration) {
    let mut clock = clock();
    // Frame generation switched on, off or to another count: the interval
    // set again from here (2026-12-08, the cap counts the frames shown).
    let shown = shown_each();
    if let Some(asked) = clock.as_ref().filter(|c| c.shown != shown).map(|c| c.asked) {
        rebase(&mut clock, asked);
    }
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: effective(SIXTIETH, shown),
        asked: SIXTIETH,
        first: 0,
        shown,
        kinds: [None; 3],
    });
    let (start, first) = c.kinds[kind_index(kind)].unwrap_or((c.start, c.first));
    let elapsed = start.elapsed().as_nanos();
    let interval = c.interval;
    let interval_ns = interval.as_nanos().max(1);
    let tick =
        (first + (elapsed / interval_ns + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - first) * interval_ns;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
        interval,
    )
}

// The frame wait's sleep on a high-resolution waitable timer with a short
// spin at its end (from larpcity/larp zeref/perf-streaming-dstorage-texevents-overlay-frame
// 6f93247b, PR #3906, open, its `frame.rs` part only, ported 2026-12-10). The PR's
// reason: `thread::sleep` wakes on the system timer's quantum, up to ~15.6 ms
// late, which jitters the frame clock. (Rust's own sleep has used a
// high-resolution waitable timer on Windows 10 1803 and later since Rust 1.75,
// so what this adds here is mostly the spin's sub-millisecond end and one timer
// per thread instead of one per sleep.) The PR has no switch (always on);
// `CMAC_FRAME_TIMER=0` is ours, to turn it off for the A/B ([`timer_on`]).

/// Spin window at the tail of a paced wait, by default: 1.5 ms (was 450 us).
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) f57e5a4, ported 2026-12-10:
/// vodka's frame wait is the same sleep-then-spin (`sleep_then_spin`, its
/// sleep `thread::sleep`, which since Rust 1.75 is a high-resolution waitable
/// timer too, as ours here). It had cut its spin margin to 250 us in a6ec222
/// and found micro-stutter at 30/40/60 FPS caps and on 8-core and larger
/// processors, the timer waking 0.5 to 1.5 ms late, and went back to
/// `SPIN_MARGIN` = 1.5 ms in 0.5.1. Our 450 us sits in the range it found to
/// stutter, so ours takes its 1.5 ms (`CMAC_FRAME_SPIN_US`, [`spin_finish`]).
/// Cost: up to 1.5 ms of one core per paced wait.
#[cfg_attr(not(windows), allow(dead_code))]
const SPIN_FINISH_DEFAULT_US: u64 = 1500;

/// `CMAC_FRAME_SPIN_US`: the spin window in microseconds, 0 to 5000 (unset or
/// not a number: [`SPIN_FINISH_DEFAULT_US`]; `450` the window before vodka's
/// lesson). The switch is ours, for an A/B (2026-12-10).
#[cfg_attr(not(windows), allow(dead_code))]
fn spin_finish_for(value: Option<&str>) -> Duration {
    let us = value.and_then(|v| v.trim().parse::<u64>().ok()).map_or(SPIN_FINISH_DEFAULT_US, |us| us.min(5000));
    Duration::from_micros(us)
}

/// The spin window, read once ([`spin_finish_for`]; 2026-12-10).
#[cfg_attr(not(windows), allow(dead_code))]
fn spin_finish() -> Duration {
    static SPIN: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *SPIN.get_or_init(|| spin_finish_for(std::env::var("CMAC_FRAME_SPIN_US").ok().as_deref()))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn split_wait(now: Instant, wait: Duration) -> Option<(Option<Duration>, Instant)> {
    split_wait_with(now, wait, spin_finish())
}

/// [`split_wait`] with the spin window `spin` (2026-12-10: the window is a
/// switch now, [`spin_finish`]).
#[cfg_attr(not(windows), allow(dead_code))]
fn split_wait_with(now: Instant, wait: Duration, spin: Duration) -> Option<(Option<Duration>, Instant)> {
    let target = now.checked_add(wait)?;
    let timer = wait.checked_sub(spin).filter(|d| !d.is_zero());
    Some((timer, target))
}

/// Whether a `CMAC_FRAME_TIMER` value leaves the timer on: all but `0`
/// (on when unset, as the PR has it with no switch; ours, 2026-12-10).
#[cfg_attr(not(windows), allow(dead_code))]
fn timer_on_for(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|v| v.to_str().map(str::trim) != Some("0"))
}

/// `CMAC_FRAME_TIMER`, read once and said once (ours, 2026-12-10).
#[cfg_attr(not(windows), allow(dead_code))]
fn timer_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = timer_on_for(std::env::var_os("CMAC_FRAME_TIMER").as_deref());
        if on {
            // (The spin's length said: 1.5 ms since vodka's lesson, `CMAC_FRAME_SPIN_US`, 2026-12-10.)
            tracing::info!(
                spin_us = spin_finish().as_micros() as u64,
                "frame waits: a high-resolution timer and a spin at the end (CMAC_FRAME_TIMER=0 turns it off, \
                 CMAC_FRAME_SPIN_US sets the spin)"
            );
        } else {
            tracing::info!("frame waits: thread sleep, as before (CMAC_FRAME_TIMER=0)");
        }
        on
    })
}

#[cfg(windows)]
mod timer {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForSingleObject,
    };

    struct WaitableTimer(HANDLE);

    impl Drop for WaitableTimer {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an exclusively owned valid timer handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    impl WaitableTimer {
        fn create() -> Option<Self> {
            // SAFETY: anonymous high-resolution waitable timer; null return is handled by caller.
            let handle = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            if handle.is_null() { None } else { Some(Self(handle)) }
        }

        #[cfg(test)]
        fn raw(&self) -> usize {
            self.0 as usize
        }

        fn wait_for(&self, duration: Duration) -> bool {
            let ticks_100ns = (duration.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64;
            let due = -ticks_100ns;
            // SAFETY: valid timer handle and non-null `due` pointer.
            let armed = unsafe { SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) } != 0;
            if !armed {
                return false;
            }
            // SAFETY: valid timer handle armed above.
            unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
        }
    }

    thread_local! {
        static TIMER: RefCell<Option<Option<WaitableTimer>>> = const { RefCell::new(None) };
    }

    #[cfg(test)]
    pub(super) fn current_handle() -> Option<usize> {
        TIMER.with(|cell| cell.borrow().as_ref().and_then(|opt| opt.as_ref().map(WaitableTimer::raw)))
    }

    pub(super) fn pace_sleep(wait: Duration) {
        if wait.is_zero() {
            return;
        }
        // (`CMAC_FRAME_TIMER=0`: the sleep as before; ours, 2026-12-10.)
        if !super::timer_on() {
            std::thread::sleep(wait);
            return;
        }
        let now = Instant::now();
        let Some((timer_wait, target)) = super::split_wait(now, wait) else {
            std::thread::sleep(wait);
            return;
        };
        let ok = TIMER
            .try_with(|cell| {
                let mut slot = cell.borrow_mut();
                let timer = slot.get_or_insert_with(WaitableTimer::create);
                let Some(timer) = timer.as_ref() else {
                    return false;
                };
                if let Some(d) = timer_wait
                    && !timer.wait_for(d)
                {
                    return false;
                }
                while Instant::now() < target {
                    std::hint::spin_loop();
                }
                true
            })
            .unwrap_or(false);
        if !ok {
            let remaining = target.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }
        }
    }
}

#[cfg(windows)]
use timer::pace_sleep;

#[cfg(not(windows))]
fn pace_sleep(wait: Duration) {
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
}

/// A wait of `wait` as the frame wait sleeps ([`pace_sleep`]: the timer, then
/// the spin to the end), for the even pacing of presents (`CMAC_PACE_EVEN`,
/// `crate::pace`, 2026-12-18; called nowhere without it).
pub(crate) fn pace(wait: Duration) {
    pace_sleep(wait);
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
    cmac_tracy::title_thread_name("title: waits for frame events");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait, interval) = next_tick(kind);
    // 2026-12-20. Where the planned wait ends, as an instant: the work
    // before the sleep (the Reflex marker, the counters) no longer moves the
    // tick later (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 0e53bc9).
    let planned_at = Instant::now();
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < interval {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // (2026-12-20: or a poll, with `CMAC_FRAME_CATCH_UP=1`, [`catch_up`].)
    if takes_missed_tick(tick, last(kind).load(Ordering::Relaxed), wait, limit, catch_up()) {
        tick -= 1;
        wait = Duration::ZERO;
        // 2026-12-20. And the next tick of this kind a full interval on
        // (vodka 0.8.1, d6d5bbf; `CMAC_FLIP_REBASE=0` keeps the grid).
        // Only after a blocking wait, as vodka 218c354 keeps it.
        if flip_rebase() && limit >= interval {
            rebase_kind(kind, tick);
        }
    }
    // 2026-12-20. End the frame's submission for Reflex before a blocking
    // pacing wait, as vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
    // d6d5bbf) and NVIDIA's SDK do.
    if !origin && limit >= interval && !wait.is_zero() {
        crate::reflex::submit_end_before_pace();
    }
    // (On the high-resolution timer, [`pace_sleep`]: from larpcity/larp
    // 6f93247b, ported 2026-12-10; `CMAC_FRAME_TIMER=0` sleeps as before.)
    let timed_out = wait > limit;
    let sleep_from = Instant::now();
    pace_sleep(until_deadline(planned_at, wait.min(limit), sleep_from));
    // What the wait really blocked, counted after it (vodka 0.8.1, 0e53bc9).
    let wait_us = sleep_from.elapsed().as_micros() as u64;
    crate::framewaits::slept(wait_us);
    // The hitch line (`CMAC_HITCH_MS`; vodka 360e65a, 2026-12-11).
    crate::host::note_hitch_us(crate::host::HITCH_FRAME_WAIT, wait_us);
    let hr = if timed_out {
        TIMEOUT
    } else {
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait_us);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        cmac_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        crate::cardmem::pressure_tick(frame);
        // The spill guard (tequila 5ec53af, 2026-12-20): always on.
        crate::cardmem::spill_tick(frame);
        crate::stall::start();
        crate::reflex::submit_begin();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #6107 (vanya890, 79ada1ffd): no statistics
// is S_FALSE, as the console's own runtime says it, not S_OK (2026-12-12).
/// Device method: no statistics are kept. The GDK reports unavailable records with S_FALSE.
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
    S_FALSE
}

#[cfg(test)]
mod cap_tests {
    use super::*;

    #[test]
    fn a_cap_above_60_replaces_only_the_displays_interval() {
        let thirtieth = Duration::from_micros(33_333);
        assert_eq!(effective_for(SIXTIETH, 0, 0, 1), SIXTIETH);
        assert_eq!(effective_for(SIXTIETH, 8_333, 120, 1), Duration::from_micros(8_333));
        assert_eq!(effective_for(Duration::from_micros(8_333), 6_944, 144, 1), Duration::from_micros(6_944));
        // The menus' and videos' longer interval is kept.
        assert_eq!(effective_for(thirtieth, 8_333, 120, 1), thirtieth);
        assert_eq!(effective_for(SIXTIETH, UNCAPPED, 0, 1), Duration::from_micros(1));
    }

    /// With frame generation the cap counts the frames shown (2026-12-08,
    /// the user: "if the cap is 60 and frame gen is on 2x then we can only
    /// get 30 real and rest fake, same for 3x and 4x").
    #[test]
    fn frame_generation_counts_in_the_cap() {
        let us = Duration::from_micros;
        // 60 (the title's own interval for its cap): 30, 20 and 15 rendered.
        assert_eq!(effective_for(SIXTIETH, 0, 60, 2), us(33_333));
        assert_eq!(effective_for(SIXTIETH, 0, 60, 3), us(50_000));
        assert_eq!(effective_for(SIXTIETH, 0, 60, 4), us(66_666));
        // 120 (ours above 60): 60 rendered with 2x.
        assert_eq!(effective_for(SIXTIETH, 8_333, 120, 2), us(16_666));
        // 30 (the title asks its thirtieth): 15 rendered with 2x.
        assert_eq!(effective_for(us(33_333), 0, 30, 2), us(66_666));
        // Uncapped stays no wait; no cap chosen stays the title's.
        assert_eq!(effective_for(SIXTIETH, UNCAPPED, 0, 4), us(1));
        assert_eq!(effective_for(SIXTIETH, 0, 0, 2), SIXTIETH);
        // A longer interval of the title's own (a menu's) is kept at 120.
        assert_eq!(effective_for(us(33_333), 8_333, 120, 2), us(33_333));
        // No frame generation: as before.
        assert_eq!(effective_for(SIXTIETH, 0, 60, 1), SIXTIETH);
    }
}

/// The frame wait's timer (from larpcity/larp 6f93247b, its tests, ported
/// 2026-12-10; the switch's test is ours).
#[cfg(test)]
mod timer_tests {
    use super::*;

    // (The window is 1.5 ms by default since vodka's lesson, f57e5a4, and a
    // switch, `CMAC_FRAME_SPIN_US`: the test takes it as an argument;
    // 2026-12-10.)
    #[test]
    fn split_wait_reserves_the_spin_finish() {
        let spin = spin_finish_for(None);
        assert_eq!(spin, Duration::from_micros(1500));
        let now = Instant::now();

        let (timer, target) = split_wait_with(now, Duration::from_micros(16_667), spin).unwrap();
        assert_eq!(timer, Some(Duration::from_micros(16_667) - spin));
        assert_eq!(target.duration_since(now), Duration::from_micros(16_667));

        let (short_timer, short_target) = split_wait_with(now, Duration::from_micros(1_200), spin).unwrap();
        assert_eq!(short_timer, None);
        assert_eq!(short_target.duration_since(now), Duration::from_micros(1_200));

        // The window before the port: a 300 us wait is all spin, a longer one sleeps first.
        let old = Duration::from_micros(450);
        assert_eq!(split_wait_with(now, Duration::from_micros(300), old).unwrap().0, None);
        assert_eq!(split_wait_with(now, Duration::from_micros(1_200), old).unwrap().0, Some(Duration::from_micros(750)));
    }

    /// `CMAC_FRAME_SPIN_US` (ours, 2026-12-10).
    #[test]
    fn the_spin_is_1500_us_unless_set() {
        let us = Duration::from_micros;
        assert_eq!(spin_finish_for(None), us(1500));
        assert_eq!(spin_finish_for(Some("")), us(1500));
        assert_eq!(spin_finish_for(Some("fast")), us(1500));
        assert_eq!(spin_finish_for(Some(" 450 ")), us(450));
        assert_eq!(spin_finish_for(Some("0")), Duration::ZERO);
        assert_eq!(spin_finish_for(Some("90000")), us(5000));
    }

    /// `CMAC_FLIP_REBASE` (vodka 0.8.1's LARP_FLIP_REBASE, 2026-12-20).
    #[test]
    fn flip_rebase_is_on_except_an_explicit_opt_out() {
        assert!(parse_flip_rebase(None));
        for value in ["1", "on", "true", "", "unknown"] {
            assert!(parse_flip_rebase(Some(value)), "{value:?}");
        }
        for value in ["0", "off", "OFF", "false", "FALSE", " off "] {
            assert!(!parse_flip_rebase(Some(value)), "{value:?}");
        }
    }

    /// `CMAC_FRAME_CATCH_UP` (vodka 0.8.1's LARP_FRAME_CATCH_UP, 218c354):
    /// only an explicit 1 lets a short poll take a passed tick.
    #[test]
    fn missed_ticks_with_short_timeouts_require_explicit_opt_in() {
        let ms = Duration::from_millis;
        for (value, enabled) in [
            (None, false),
            (Some("0"), false),
            (Some("true"), false),
            (Some(""), false),
            (Some("1"), true),
            (Some(" 1 "), true),
        ] {
            let on = parse_catch_up(value);
            assert_eq!(on, enabled, "{value:?}");
            // A poll (no time-out) after a tick passed.
            assert_eq!(takes_missed_tick(2, 0, ms(1), ms(0), on), enabled);
            // A blocking wait takes it either way; no tick passed, neither.
            assert!(takes_missed_tick(2, 0, ms(1), ms(10), on));
            assert!(!takes_missed_tick(1, 0, ms(1), ms(10), on));
            assert!(!takes_missed_tick(2, 1, ms(0), ms(0), on));
        }
    }

    /// The frame wait's deadline is absolute (vodka 0.8.1, 0e53bc9).
    #[test]
    fn deadlines_survive_work_before_the_sleep() {
        let at = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(until_deadline(at, ms(8), at), ms(8));
        assert_eq!(until_deadline(at, ms(8), at + ms(3)), ms(5));
        assert_eq!(until_deadline(at, ms(8), at + ms(9)), Duration::ZERO);
        assert_eq!(until_deadline(at, Duration::ZERO, at), Duration::ZERO);
    }

    #[test]
    fn pace_sleep_handles_zero_and_reuses_tls_timer() {
        pace_sleep(Duration::ZERO);

        let before = Instant::now();
        pace_sleep(Duration::from_millis(2));
        assert!(before.elapsed() >= Duration::from_millis(2));

        #[cfg(windows)]
        let first = timer::current_handle();

        let second_start = Instant::now();
        pace_sleep(Duration::from_millis(2));
        assert!(second_start.elapsed() >= Duration::from_millis(2));

        #[cfg(windows)]
        {
            let second = timer::current_handle();
            assert_eq!(first, second);
        }
    }

    #[test]
    fn the_timer_is_on_unless_the_switch_is_0() {
        use std::ffi::OsStr;
        assert!(timer_on_for(None), "on when unset, as the PR has it");
        assert!(timer_on_for(Some(OsStr::new("1"))));
        assert!(timer_on_for(Some(OsStr::new(""))));
        assert!(!timer_on_for(Some(OsStr::new("0"))));
        assert!(!timer_on_for(Some(OsStr::new(" 0 "))));
    }
}

// Upstream #3563's tests (release/v1.3.1 rc.4, taken 2026-12-10).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_frame_statistics_are_unavailable_and_leave_output_untouched() {
        let mut count = 1;
        let mut out = [0xa5; 64];
        let status = statistics(std::ptr::null(), 1, 0x11100, &mut count, out.as_mut_ptr());
        assert_eq!(status, S_FALSE);
        assert_eq!(count, 0);
        assert_eq!(out, [0xa5; 64]);
    }

    #[test]
    fn the_cap_paces_in_place_of_a_stale_interval() {
        let sixtieth = SIXTIETH;
        assert_eq!(paced(sixtieth, 30), Duration::from_nanos(33_333_333));
        assert_eq!(paced(sixtieth, 40), Duration::from_millis(25));
        // No cap seen: the title's own.
        assert_eq!(paced(sixtieth, 0), sixtieth);
    }

    #[test]
    fn the_clock_keeps_to_the_cap_and_to_the_title_without_one() {
        let interval = || clock().as_ref().map(|c| c.interval);
        // A cap seen before the clock is made by a wait.
        set_cap(40);
        next_tick(ORIGIN);
        assert_eq!(interval(), Some(Duration::from_millis(25)));
        // The title asking for another interval does not undo it.
        set_interval(std::ptr::null_mut(), std::ptr::null_mut(), 33_333, 0, 0);
        assert_eq!(interval(), Some(Duration::from_millis(25)));
        // The cap taken away: the title's last interval again.
        set_cap(0);
        assert_eq!(interval(), Some(Duration::from_micros(33_333)));
        *clock() = None;
    }
}
