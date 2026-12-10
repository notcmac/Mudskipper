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
use std::sync::atomic::{AtomicU64, Ordering};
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

/// The frame-rate cap chosen (`frame_rate`, `LARP_FRAME_RATE`): `None` or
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

/// The interval to tick at for the title's `asked`.
fn effective(asked: Duration, shown: u32) -> Duration {
    effective_for(
        asked,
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
    if shown > 1 && interval != effective_for(asked, CAP_US.load(Ordering::Relaxed), CAP_RATE.load(Ordering::Relaxed), 1) {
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

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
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
    });
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval;
    let interval_ns = interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval_ns + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval_ns;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
        interval,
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
    larp_tracy::title_thread_name("title: waits for frame events");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait, interval) = next_tick(kind);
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
    if limit >= wait && tick > last(kind).load(Ordering::Relaxed) + 1 {
        tick -= 1;
        wait = Duration::ZERO;
    }
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        std::thread::sleep(wait);
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        larp_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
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
