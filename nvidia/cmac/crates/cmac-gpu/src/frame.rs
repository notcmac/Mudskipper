//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! 2026-12-22, as vodka v0.9.0's `frame.rs` has it (skuza-oss/vodka, e71f45a,
//! GPL-3.0-or-later): each kind of event has its own place on the clock, and a
//! blocking wait that comes late starts its kind's clock again from there, so
//! no short frame follows a long one ([`Clock::plan_with_rebase`],
//! `CMAC_FLIP_REBASE`); a request for the interval the clock has already does
//! not start it again (`CMAC_FRAME_CLOCK_KEEP`); and the blocking flip can be
//! held a little for even frames ([`framepace`], `CMAC_FRAME_PACING`) or for
//! whole refreshes of the screen ([`hold_to_vblanks`], `CMAC_VSYNC_CAPS`).
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

mod framepace;

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// The blocking flip before a present, the one wait that may be held longer
/// than the title's own. Later kinds share its place on the clock.
const FLIP: u32 = 2;
const EVENT_KINDS: usize = 3;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// One kind of event's place on the clock.
#[derive(Clone, Copy)]
struct Clock {
    start: Instant,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

struct Timer {
    /// Another one at every restart: a wait begun before it leaves the new
    /// clocks alone.
    generation: u64,
    /// The interval the clock ticks at: the title's ([`Timer::asked`]),
    /// or the cap's where one above the display's rate is chosen ([`cap`]),
    /// stretched by frame generation ([`shown_each`], 2026-12-08).
    interval: Duration,
    /// The interval the title asked for.
    asked: Duration,
    /// The frames shown to each of the title's when the interval was set
    /// (1: no frame generation); a change sets it again (2026-12-08).
    shown: u32,
    clocks: [Clock; EVENT_KINDS],
    /// The flip's own interval: the screen's where the cap divides its rate
    /// ([`hold_to_vblanks`]).
    flip_interval: Duration,
    /// Smooth frame pacing's controller. A restart drops the old history; a
    /// flip still waiting on that cap can finish without publishing its
    /// release into the new controller.
    pacer: Option<Arc<Mutex<framepace::Pacer>>>,
}

impl Timer {
    fn new(start: Instant, interval: Duration, asked: Duration, shown: u32, first: u64) -> Self {
        Self {
            generation: 0,
            interval,
            asked,
            shown,
            clocks: [Clock { start, first }; EVENT_KINDS],
            flip_interval: interval,
            pacer: None,
        }
    }

    /// The interval of `kind`, with the flip's held to the screen's (`hold_ns`, 0: not held).
    fn event_interval(&mut self, kind: u32, last: u64, hold_ns: u64) -> Duration {
        if kind != FLIP {
            return self.interval;
        }
        let period = if hold_ns == 0 { self.interval } else { self.interval.min(Duration::from_nanos(hold_ns)) };
        if period != self.flip_interval {
            // Keep the last tick's time fixed. Repricing an entire session at the
            // new period could otherwise add seconds to the next wait on release.
            let c = &mut self.clocks[FLIP as usize];
            if let Ok(ticks) = u32::try_from(last.saturating_sub(c.first))
                && let Some(span) = self.flip_interval.checked_mul(ticks)
                && let Some(at) = c.start.checked_add(span)
            {
                c.start = at;
                c.first = c.first.max(last);
            }
            self.flip_interval = period;
        }
        period
    }

    fn flip_pacer(&mut self, kind: u32, plan: &Plan, pacing: Pacing, generating: bool) -> Option<Arc<Mutex<framepace::Pacer>>> {
        // Generation owns presentation pacing. Discard the old controller
        // even on a poll, without disturbing any in-flight wait or native tick.
        if kind == FLIP && generating {
            self.pacer = None;
            return None;
        }
        if kind != FLIP || plan.poll || plan.hr != S_OK {
            return None;
        }
        if !pacing.adaptive {
            self.pacer = None;
            return None;
        }
        Some(Arc::clone(self.pacer.get_or_insert_with(Default::default)))
    }
}

/// The clock, and per event kind (origin, vblank, flip and later kinds) the
/// last tick a wait for it ended on.
struct FrameClock {
    timer: Option<Timer>,
    last: [u64; EVENT_KINDS],
}

impl FrameClock {
    fn generation(&self) -> Option<u64> {
        self.timer.as_ref().map(|t| t.generation)
    }

    /// A new interval starts from now, after the last tick handed out (a
    /// changed interval on the old start would put the next tick far off).
    fn restart(&mut self, interval: Duration, asked: Duration, shown: u32) {
        let first = self.last.iter().copied().max().unwrap_or(0);
        let mut timer = Timer::new(Instant::now(), interval, asked, shown, first);
        timer.generation = self.generation().map_or(0, |old| old.wrapping_add(1));
        self.timer = Some(timer);
    }

    /// The title asks for `asked`, or its cap or frame generation changed:
    /// the interval that makes. The clock starts again only where that is
    /// another one than it has (vodka v0.9.0; `CMAC_FRAME_CLOCK_KEEP`).
    fn ask(&mut self, asked: Duration, keep: bool) -> Duration {
        let shown = shown_each();
        let interval = effective(asked, shown);
        // (Said when frame generation stretches it, 2026-12-08.)
        if shown > 1 && interval != effective(asked, 1) && self.timer.as_ref().is_none_or(|t| t.interval != interval) {
            tracing::info!(
                ?interval,
                shown,
                "frame interval: the cap counts the frames shown, so the title's are held to it over {shown}"
            );
        }
        match &mut self.timer {
            Some(timer) if keep && timer.interval == interval => (timer.asked, timer.shown) = (asked, shown),
            _ => self.restart(interval, asked, shown),
        }
        interval
    }

    /// The timer as things stand at `now`: made at the first wait, and asked
    /// again where frame generation was switched on, off or to another count
    /// (2026-12-08, the cap counts the frames shown).
    fn timer_at(&mut self, now: Instant) -> &mut Timer {
        let shown = shown_each();
        if let Some(asked) = self.timer.as_ref().filter(|t| t.shown != shown).map(|t| t.asked) {
            self.ask(asked, clock_keep());
        }
        self.timer.get_or_insert_with(|| Timer::new(now, effective(SIXTIETH, shown), SIXTIETH, shown, 0))
    }

    fn publish_holding(&self, owner: &Arc<Mutex<framepace::Pacer>>, holding: bool) {
        if let Some(current) = self.timer.as_ref().and_then(|t| t.pacer.as_ref())
            && Arc::ptr_eq(current, owner)
        {
            framepace::ADAPTIVE_HOLDING.store(holding, Ordering::Relaxed);
        }
    }

    /// A wait that began at `arrival` ended on its tick.
    fn complete(&mut self, index: usize, generation: u64, plan: &Plan, arrival: Instant) {
        let Some(timer) = &mut self.timer else { return };
        if timer.generation != generation {
            return;
        }
        timer.clocks[index].finish_hold(plan, arrival);
        self.last[index] = self.last[index].max(plan.tick);
    }
}

fn off(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// `CMAC_FLIP_REBASE` (on; `0` keeps the fixed grid): vodka's
/// `LARP_FLIP_REBASE`, 2026-12-22. The name was in this engine's lists since
/// vodka 0.8.1, but nothing read it.
fn flip_rebase() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let on = !off(std::env::var("CMAC_FLIP_REBASE").ok().as_deref());
        tracing::info!(on, "frame pacing (CMAC_FLIP_REBASE): after a late frame the next tick is a full interval away");
        on
    })
}

/// `CMAC_FRAME_CLOCK_KEEP` (on; `0`: the clock starts again at every request
/// of the title, as before 2026-12-22).
fn clock_keep() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let on = !off(std::env::var("CMAC_FRAME_CLOCK_KEEP").ok().as_deref());
        tracing::info!(on, "frame pacing (CMAC_FRAME_CLOCK_KEEP): the clock starts again only where the interval changed");
        on
    })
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

/// What the waits go by.
#[derive(Clone, Copy)]
struct Pacing {
    rebase: bool,
    catch_up: bool,
    adaptive: bool,
}

/// One wait as the clock has it.
#[derive(Debug)]
struct Plan {
    tick: u64,
    /// Its time is up before the clock's next tick can come.
    poll: bool,
    hr: HRESULT,
    /// When it ends, from the clock's start (an instant of its own: the work
    /// before the sleep does not move it), and how long that is.
    target: Duration,
    planned: Duration,
    /// The part of it added by smooth frame pacing.
    extra: Duration,
}

impl Plan {
    /// The microseconds the clock itself held the title of a wait that
    /// `blocked` and ended `late`, and those smooth frame pacing did. Reflex
    /// takes the first for a frame cap (`crate::reflex::frame_load`). Of a
    /// held wait only what lies before the clock's own deadline counts: the
    /// thread may be woken late, and that belongs to the hold.
    fn wait_parts_us(&self, blocked: Duration, late: Duration) -> (u64, u64) {
        let native = if self.extra.is_zero() {
            blocked
        } else {
            blocked.saturating_sub(late).saturating_sub(self.extra)
        };
        let native = native.as_micros() as u64;
        (native, (blocked.as_micros() as u64).saturating_sub(native))
    }

    /// The controller's say on this flip. The arrival and the release are
    /// private to it: never a wait for another caller, nor the clock's lock
    /// over a sleep, a Reflex call or a log line.
    fn sample<'a>(
        &mut self,
        pacer: Option<&'a Mutex<framepace::Pacer>>,
        now: Instant,
        interval_us: u32,
        limit: Duration,
    ) -> Option<std::sync::MutexGuard<'a, framepace::Pacer>> {
        let mut pacer = pacer?.try_lock().ok()?;
        if let Some(hold) = pacer.arrived(now, interval_us) {
            self.hold(hold, limit);
        }
        Some(pacer)
    }

    /// The clock has already chosen the tick, the result and any new start.
    /// Only a wait that succeeds is made longer, up to the title's own
    /// time-out. The target stays relative to the clock's start from before.
    fn hold(&mut self, requested: Duration, limit: Duration) {
        let extra = requested.min(limit).saturating_sub(self.planned);
        if let Some(target) = self.target.checked_add(extra) {
            self.target = target;
            self.planned += extra;
            self.extra += extra;
        }
    }
}

/// The next tick after `elapsed` and after `last`, the last one a wait for
/// this kind ended on (an event happens once per tick: a wait woken a little
/// early must not let the next one end on the same tick), within `limit`.
///
/// A blocking wait for an event that has happened since the last wait for it
/// ended (a frame took longer than a tick) ends at once, on the tick that
/// passed: sleeping on to the next one cost 17 ms of every 730 ms frame (one
/// run: "2.0 frame waits sleeping 16.8 ms"). Polls (a time-out shorter than a
/// tick) take it only with `CMAC_FRAME_CATCH_UP=1` ([`catch_up`], 2026-12-20).
fn plan(elapsed: Duration, interval: Duration, first: u64, last: u64, limit: Duration, pacing: Pacing) -> Option<Plan> {
    let period = interval.as_nanos().max(1);
    let after = last.checked_add(1)?;
    let next = first.checked_add(u64::try_from(elapsed.as_nanos() / period).ok()?)?.checked_add(1)?.max(after);
    let at = u128::from(next - first).checked_mul(period)?;
    let remaining = at.saturating_sub(elapsed.as_nanos());
    let (tick, hr, planned) = if next > after && (pacing.catch_up || limit.as_nanos() >= remaining) {
        (next - 1, S_OK, Duration::ZERO)
    } else if remaining > limit.as_nanos() {
        (next, TIMEOUT, limit)
    } else {
        (next, S_OK, Duration::from_nanos(u64::try_from(remaining).ok()?))
    };
    Some(Plan { tick, poll: limit < interval, hr, target: elapsed.checked_add(planned)?, planned, extra: Duration::ZERO })
}

impl Clock {
    /// Move only this wait's new start to the held deadline. A concurrent
    /// wait may already have started the same event's clock again.
    fn finish_hold(&mut self, plan: &Plan, arrival: Instant) {
        if !plan.extra.is_zero()
            && self.first == plan.tick
            && self.start == arrival
            && let Some(release) = arrival.checked_add(plan.extra)
        {
            self.start = release;
        }
    }

    /// Adapted from `recompdev/tequila` cbae3eddce (GPL-3.0). A late frame
    /// returns immediately, then the next tick is a full interval away.
    fn plan_with_rebase(&mut self, now: Instant, interval: Duration, last: u64, limit: Duration, pacing: Pacing) -> Plan {
        let elapsed = now.saturating_duration_since(self.start);
        let Some(p) = plan(elapsed, interval, self.first, last, limit, pacing) else {
            return Plan {
                tick: last,
                poll: limit < interval,
                hr: TIMEOUT,
                target: elapsed,
                planned: Duration::ZERO,
                extra: Duration::ZERO,
            };
        };
        // Only the missed-tick branch succeeds with zero wait.
        if pacing.rebase && !p.poll && p.hr == S_OK && p.planned.is_zero() {
            self.start = now;
            self.first = p.tick;
        }
        p
    }
}

static CLOCK: Mutex<FrameClock> = Mutex::new(FrameClock { timer: None, last: [0; EVENT_KINDS] });
static FRAME: AtomicU64 = AtomicU64::new(0);
/// The interval at the last wait in microseconds, 0 before the first.
static INTERVAL_US: AtomicU32 = AtomicU32::new(0);
/// The flip's interval while vertical sync holds a cap for whole refreshes
/// ([`hold_to_vblanks`]), 0 for none. Apart from [`Timer::interval`], which
/// others go by.
static VBLANK_HOLD_NS: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, FrameClock> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Changes the clock, and says so to those who go by it if it started again.
/// Repeated requests for the same interval keep the hold and its controller.
fn change_clock<T>(change: impl FnOnce(&mut FrameClock) -> T) -> T {
    let mut clock = clock();
    let before = clock.generation();
    let result = change(&mut clock);
    said_restart(before, &clock);
    result
}

fn said_restart(before: Option<u64>, clock: &FrameClock) {
    if before != clock.generation() {
        framepace::ADAPTIVE_HOLDING.store(false, Ordering::Relaxed);
        hold_to_vblanks(None);
    }
}

/// The flip's interval while presents are held for whole refreshes of the
/// screen (`crate::host`'s vertical sync at a cap that divides its rate).
pub(crate) fn hold_to_vblanks(hold: Option<Duration>) {
    let ns = hold.map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    VBLANK_HOLD_NS.store(ns, Ordering::Relaxed);
}

/// Smooth frame pacing holds the title's flips now.
pub(crate) fn adaptive_holding() -> bool {
    framepace::ADAPTIVE_HOLDING.load(Ordering::Relaxed)
}

/// Whether frame generation paces the presents, also before its first frame,
/// in a menu that has none and while one is passed over: the first generated
/// present can itself depend on a flip that is not held.
///
/// `generating`: frames are generated now, whatever the settings say (vodka
/// v0.9.0 has a third input of the same kind, its `OBSERVED.generating()`).
/// Added in review, 2026-12-22: no hold of ours may stand under a present
/// that is generated for, also where `layer_effective` should miss a case.
fn generation_owns_flip(layer_effective: bool, xess_presents: bool, generating: bool) -> bool {
    layer_effective || xess_presents || generating
}

/// [`generation_owns_flip`] as things stand.
pub(crate) fn generation_paces() -> bool {
    generation_owns_flip(
        crate::dlssfg::generator_effective(),
        crate::xefg::presents(),
        crate::slfg::generated_each() != 0 || crate::dlssfg::generated_each() != 0,
    )
}

/// The interval at the last wait in microseconds, 0 before the first.
pub(crate) fn interval_us() -> u32 {
    INTERVAL_US.load(Ordering::Relaxed)
}

/// Turns smooth frame pacing on or off while the title runs (the settings
/// menu's row). The next blocking flip drops the learned pace when off, and
/// learns afresh once on.
pub fn set_frame_pacing(on: bool) {
    framepace::set(on);
}

/// Whether the next blocking flip may be paced adaptively.
pub fn frame_pacing() -> bool {
    framepace::enabled()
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
    change_clock(|c| {
        if CAP.swap(fps, Ordering::Relaxed) == fps {
            return;
        }
        if let Some(asked) = c.timer.as_ref().map(|c| c.asked) {
            tracing::info!(fps, "frame interval: the title's new cap");
            c.ask(asked, clock_keep());
        }
    });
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
    change_clock(|c| c.ask(interval, clock_keep()));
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

/// Frames shown to each of the title's now: 1, or 2 to 6 while frame
/// generation makes 1 to 5 between them (DLSS-G through Streamline, or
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
        change_clock(|c| {
            let asked = c.timer.as_ref().map_or(SIXTIETH, |t| t.asked);
            c.ask(asked, clock_keep())
        });
    }
}

/// The title's frames a second at the cap that holds now, frame generation counted in; none
/// without a cap (2026-12-22, for F3's "limited by": two atomics and [`shown_each`]).
pub(crate) fn cap_rendered() -> Option<f32> {
    if CAP_US.load(Ordering::Relaxed) == UNCAPPED {
        return None;
    }
    let rate = match CAP_RATE.load(Ordering::Relaxed) {
        0 => u64::from(CAP.load(Ordering::Relaxed)),
        rate => rate,
    };
    (rate > 0).then(|| rate as f32 / shown_each() as f32)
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
///
/// And, while another window is in front, no shorter than the background cap's ([`held_back`]).
fn effective(asked: Duration, shown: u32) -> Duration {
    let interval = effective_for(
        paced(asked, CAP.load(Ordering::Relaxed)),
        CAP_US.load(Ordering::Relaxed),
        CAP_RATE.load(Ordering::Relaxed),
        shown,
    );
    held_back(interval, IN_FRONT.load(Ordering::Relaxed), background())
}

// The frame-rate cap while another window is in front (`CMAC_UNFOCUSED_FPS`, the "Background frame
// rate" row of F1 and the launcher; off unless set, read once). From LARP More Better v0.8.1
// (82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/frame.rs` (`LARP_UNFOCUSED_FPS`,
// `parse_unfocused_fps`, `interval_for_focus`) and `host.rs`' `WM_ACTIVATE`, ported 2026-12-22.
// There the engine's own default is off too; its launcher and menu set 30.

/// Whether the game's window is in front, as its activation messages last said (true until one
/// says otherwise, so a start whose messages are missed is never held back).
static IN_FRONT: AtomicBool = AtomicBool::new(true);

/// `CMAC_UNFOCUSED_FPS`: 1 to 1000 frames a second; unset, blank, `0`, `off`, `false`, `no` or
/// anything else: no cap.
fn parse_background(value: Option<&str>) -> Option<Duration> {
    let fps = value?.trim().parse::<u64>().ok().filter(|v| (1..=1000).contains(v))?;
    Some(Duration::from_micros((1_000_000 + fps / 2) / fps))
}

fn background() -> Option<Duration> {
    static CAP: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let cap = parse_background(std::env::var("CMAC_UNFOCUSED_FPS").ok().as_deref());
        if let Some(interval) = cap {
            tracing::info!(?interval, "frame interval: capped while another window is in front (CMAC_UNFOCUSED_FPS)");
        }
        cap
    })
}

/// `interval`, no shorter than the background cap's while the window is not in front.
fn held_back(interval: Duration, in_front: bool, background: Option<Duration>) -> Duration {
    match background {
        Some(cap) if !in_front => interval.max(cap),
        _ => interval,
    }
}

/// The game's window came to the front or left it (`crate::host::alt_enter`'s `WM_ACTIVATE`): with
/// a background cap the interval is set again from now.
pub(crate) fn window_in_front(front: bool) {
    if IN_FRONT.swap(front, Ordering::Relaxed) == front || background().is_none() {
        return;
    }
    // (Merged 2026-12-22 with vodka v0.9.0's frame clock: asked again as a changed cap is, `cap` above. The interval
    // differs with the window in front and behind it, so the clock starts again there; nothing while it has no timer.)
    change_clock(|c| {
        if let Some(asked) = c.timer.as_ref().map(|t| t.asked) {
            c.ask(asked, clock_keep());
        }
    });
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

/// The frame time aimed at: the clock's interval, none where the cap is
/// "uncapped". Added 2026-12-07 for the pace of the compile in play
/// (`crate::pipeline::play_compile`, the master plan's S2.3).
pub(crate) fn target() -> Option<Duration> {
    // (The clock's interval read here: upstream's merge dropped our
    // `clock_interval`; R5-3, 2026-12-07.)
    if CAP_US.load(Ordering::Relaxed) == UNCAPPED {
        return None;
    }
    clock().timer.as_ref().map(|t| t.interval)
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

/// Sleeps to `deadline` ([`pace_sleep`]): how long that blocked, and how late
/// it ended. (vodka 0.8.1, 0e53bc9: the deadline is absolute, so the time
/// spent before the sleep comes off it, and what blocked is measured.)
fn wait_for_deadline(deadline: Instant) -> (Duration, Duration) {
    let began = Instant::now();
    pace_sleep(deadline.saturating_duration_since(began));
    let end = Instant::now();
    (end.saturating_duration_since(began), end.saturating_duration_since(deadline))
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
    let limit = Duration::from_millis(u64::from(timeout_ms));
    let pacing = Pacing {
        rebase: flip_rebase(),
        catch_up: catch_up(),
        // (Not with the even pacing of presents, `CMAC_PACE_EVEN`, a trial of
        // its own: one of the two at a time.)
        adaptive: kind == FLIP && framepace::enabled() && !crate::pace::on(),
    };
    let index = (kind as usize).min(EVENT_KINDS - 1);
    // Held back though the window is in front again (its message was missed): not any more. (More Better's check,
    // at the head of the wait since the merge with vodka v0.9.0's clock, 2026-12-22: before the clock's lock,
    // which `window_in_front` takes.)
    if background().is_some() && !IN_FRONT.load(Ordering::Relaxed) && crate::host::shown_window_in_front() {
        window_in_front(true);
    }
    let (start, interval, generation, mut plan, now, pacer) = {
        let mut clock = clock();
        let now = Instant::now();
        let previous = clock.last[index];
        let before = clock.generation();
        clock.timer_at(now);
        if before.is_some() {
            said_restart(before, &clock);
        }
        let timer = clock.timer_at(now);
        let generating = kind == FLIP && generation_paces();
        let hold_ns =
            if kind == FLIP && !generating && !adaptive_holding() { VBLANK_HOLD_NS.load(Ordering::Relaxed) } else { 0 };
        let period = timer.event_interval(kind, previous, hold_ns);
        let c = &mut timer.clocks[index];
        let start = c.start;
        let plan = c.plan_with_rebase(now, period, previous, limit, pacing);
        let pacer = timer.flip_pacer(kind, &plan, pacing, generating);
        if kind == FLIP && timer.pacer.is_none() {
            framepace::ADAPTIVE_HOLDING.store(false, Ordering::Relaxed);
        }
        (start, timer.interval, timer.generation, plan, now, pacer)
    };
    let interval_us = interval.as_micros().min(u128::from(u32::MAX)) as u32;
    INTERVAL_US.store(interval_us, Ordering::Relaxed);
    let sample = plan.sample(pacer.as_deref(), now, interval_us, limit);
    // Ownership is checked only on transitions. A restart or frame generation
    // may have retired this controller since the clock's lock was let go.
    if let (Some(sample), Some(owner)) = (&sample, &pacer)
        && sample.holding() != adaptive_holding()
    {
        clock().publish_holding(owner, sample.holding());
    }
    let mut hr = plan.hr;
    let _timed = crate::framewaits::call(if plan.poll {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // (On the high-resolution timer, [`pace_sleep`]: from larpcity/larp
    // 6f93247b, ported 2026-12-10; `CMAC_FRAME_TIMER=0` sleeps as before.)
    let (blocked, late) = if plan.planned.is_zero() {
        (Duration::ZERO, Duration::ZERO)
    } else if let Some(deadline) = start.checked_add(plan.target) {
        // The frame's submission ends before a wait of ours, not after it
        // (`CMAC_REFLEX_TIGHT_PRESENT`, on unless `0`).
        if !origin && !plan.poll {
            crate::reflex::submit_end_before_pace();
        }
        wait_for_deadline(deadline)
    } else {
        hr = TIMEOUT;
        (Duration::ZERO, Duration::ZERO)
    };
    if hr == S_OK {
        if let Some(mut pacer) = sample {
            pacer.released(Instant::now());
        }
        clock().complete(index, generation, &plan, now);
    }
    // What the wait really blocked, counted after it (vodka 0.8.1, 0e53bc9).
    let wait_us = blocked.as_micros() as u64;
    crate::framewaits::slept(wait_us);
    // The hitch line (`CMAC_HITCH_MS`; vodka 360e65a, 2026-12-11): the
    // clock's part and smooth frame pacing's apart (2026-12-22).
    let (native_us, paced_us) = plan.wait_parts_us(blocked, late);
    crate::host::note_hitch_us(crate::host::HITCH_FRAME_WAIT, native_us);
    crate::host::note_smooth_us(paced_us);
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
        crate::resource::reap_placed_tick();
        if crate::resource::idle_low() {
            crate::resource::residency_tick();
        }
        crate::cardmem::pressure_tick(frame);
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
        tick = plan.tick,
        planned_us = plan.planned.as_micros() as u64,
        wait_us,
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
mod clock_tests;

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

    /// The background cap (2026-12-22, LARP More Better v0.8.1's): none unless a rate is given, and
    /// then only while the window is not in front and never faster than the interval it holds back.
    #[test]
    fn the_background_cap_holds_only_a_window_that_is_not_in_front() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("false"), Some("1001"), Some("-5"), Some("fast")] {
            assert_eq!(parse_background(off), None, "{off:?}");
        }
        let thirty = parse_background(Some(" 30 "));
        assert_eq!(thirty, Some(Duration::from_micros(33_333)));
        assert_eq!(parse_background(Some("60")), Some(Duration::from_micros(16_667)));
        let fast = Duration::from_micros(6_944);
        assert_eq!(held_back(fast, true, thirty), fast);
        assert_eq!(held_back(fast, false, thirty), Duration::from_micros(33_333));
        assert_eq!(held_back(fast, false, None), fast);
        // Uncapped (a tick every microsecond) is held back too; a longer interval is kept.
        assert_eq!(held_back(Duration::from_micros(UNCAPPED), false, thirty), Duration::from_micros(33_333));
        assert_eq!(held_back(Duration::from_micros(66_666), false, thirty), Duration::from_micros(66_666));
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
        let _one = clock_tests::one_at_a_time();
        let interval = || clock().timer.as_ref().map(|c| c.interval);
        // A cap seen before the clock is made by a wait.
        set_cap(40);
        clock().timer_at(Instant::now());
        assert_eq!(interval(), Some(Duration::from_millis(25)));
        // The title asking for another interval does not undo it.
        set_interval(std::ptr::null_mut(), std::ptr::null_mut(), 33_333, 0, 0);
        assert_eq!(interval(), Some(Duration::from_millis(25)));
        // The cap taken away: the title's last interval again.
        set_cap(0);
        assert_eq!(interval(), Some(Duration::from_micros(33_333)));
        clock().timer = None;
    }
}
