//! Mud-Vision's side of presenting: [`Side`], [`tick`], the waitable wait, present stats (interfaces §1.9, L16).
//!
//! Under Mud-Vision every present comes from the pacer thread ([`tick`]), never from the submit thread:
//! - At the title's present ([`Side::at_title_present`]) N is named in the frame ring and marked to show; the
//!   pacer shows it at once (`PresentingMv::show_kept`), with no hold. N's display time anchors the spacing
//!   clock's grid (`clock::plan`).
//! - Each planned slide is recorded and shown at its record point (target − `clock::lead`), so it reaches the
//!   screen near its target. Its fraction `a` is the one for its display time (recomputed when the pacer is
//!   late), so uneven spacing only changes hold times, not where things are.
//! - N+1 early ([`Side::catch_up`]): the slides of N not yet shown are let go; lists already sent stay.
//! - N+1 late: one more slide on the grid at a time (`clock::late_slide`, `CMAC_AMD_MUDVISION_LATE`).
//! - Before each Present the pacer waits on the swap chain's frame-latency waitable object, 2 ms at most
//!   (a timeout is counted, black box 1019, and the present goes ahead: never a hang).
//!
//! The slide itself is recorded by `dlssfg`'s `show(Shown::Slide(k))` in its own list, through
//! [`record_slide`], which reads the slide [`tick`] chose (fraction, motion source).
//!
//! Every path returns at once unless `mudvision::on()`; with every switch off nothing here runs.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use super::clock::{self, Display, FrameTimes, Plan};
use super::frame::{self, FrameId, Sent};
use super::gates::{self, Gate, GateInputs};
use super::{PresentingMv, SlideSources, events, switches};
use crate::host::Host;

// The states `dlssfg`'s pictures (kept, generated[k]) and its HUD-less copy are in while a slide records.
use crate::dlssfg::{SLIDE_HUDLESS_STATE as HUDLESS_REST, SLIDE_KEPT_STATE as PICTURE_REST};

/// The longest the pacer waits on the frame-latency waitable object before a Present.
const WAITABLE_MS: u32 = 2;
/// Closer than this to a record point, the pacer waits it out itself (`clock::wait_until`) instead of
/// sleeping on its condition variable, whose wake is coarser.
const SPIN_WITHIN: Duration = Duration::from_millis(1);
/// How much before a record point a condition-variable sleep ends (its wake can be late).
const WAKE_EARLY: Duration = Duration::from_micros(750);
/// The pacer's sleep when nothing of Mud-Vision's is due (a title present wakes it sooner).
const IDLE: Duration = Duration::from_millis(2);
/// Late slides after the plan, at most, per real frame (`clock::late_slide` also stops past 2 sim steps).
const MOST_LATE: u8 = 4;
/// A pacer present slower than this is counted as blocked (1009; the `mudvision_blocking` detector's rule).
const BLOCKED: Duration = Duration::from_millis(2);
/// The title's interval: EMA weight and bounds (as GDFG's own pacing, `gdfg_side`).
const FOLLOW: f64 = 0.2;
const INTERVAL_MIN: Duration = Duration::from_millis(4);
const INTERVAL_MAX: Duration = Duration::from_millis(200);
/// The black-box window.
const SAY_EVERY: Duration = Duration::from_secs(5);

/// A slide of this N: when it should reach the screen, its fraction, and its motion source.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Planned {
    target: Instant,
    a: f32,
    uses_next: bool,
}

/// This N's slides in order and how far the pacer got (pure; tested).
#[derive(Clone, Debug, Default, PartialEq)]
struct Sched {
    slides: Vec<Planned>,
    next: usize,
    /// Slides of this N shown (planned and late).
    shown: usize,
    late: u8,
}

impl Sched {
    fn from_plan(p: &Plan) -> Self {
        let slides = p
            .targets
            .iter()
            .zip(&p.fractions)
            .zip(&p.uses_next_motion)
            .map(|((&target, &a), &uses_next)| Planned { target, a, uses_next })
            .collect();
        Self { slides, ..Self::default() }
    }

    fn upcoming(&self) -> Option<Planned> {
        self.slides.get(self.next).copied()
    }

    /// Lets go of every slide not yet shown; how many that was.
    fn drop_rest(&mut self) -> u32 {
        let left = self.slides.len().saturating_sub(self.next);
        self.next = self.slides.len();
        left as u32
    }

    /// Slides whose record point already passed while the one after them is also due are let go, so a late
    /// pacer shows the newest due one (as `dlssfg`'s `take_due`); how many were let go.
    fn skip_stale(&mut self, now: Instant, lead: Duration) -> u32 {
        let mut skipped = 0;
        while let Some(after) = self.slides.get(self.next + 1) {
            if after.target.checked_sub(lead).is_some_and(|at| at <= now) {
                self.next += 1;
                skipped += 1;
            } else {
                break;
            }
        }
        skipped
    }

    fn shown_one(&mut self) {
        self.next += 1;
        self.shown += 1;
    }

    fn push_late(&mut self, target: Instant, a: f32) {
        self.slides.push(Planned { target, a, uses_next: true });
        self.late += 1;
    }
}

/// What the pacer does about the next record point (pure; tested).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Sleep this long on the pacer's condition variable, then look again.
    Sleep(Duration),
    /// Wait it out here (at most [`SPIN_WITHIN`]), then record and show.
    WaitThenShow(Instant),
    /// Record and show now.
    ShowNow,
}

fn step_for(now: Instant, record_at: Instant) -> Step {
    match record_at.checked_duration_since(now) {
        None => Step::ShowNow,
        Some(d) if d.is_zero() => Step::ShowNow,
        Some(d) if d <= SPIN_WITHIN => Step::WaitThenShow(record_at),
        Some(d) => Step::Sleep(d - WAKE_EARLY),
    }
}

/// The fraction for a slide that reaches the screen at `display_at`: the sim time since N's display over the
/// title's sim step, capped as gap frames are (`gapframe::MOST_AHEAD`) (pure; tested).
fn fraction(display_at: Instant, shown_n: Instant, sim_step: Duration) -> f32 {
    if sim_step.is_zero() {
        return 0.0;
    }
    let a = display_at.saturating_duration_since(shown_n).as_secs_f32() / sim_step.as_secs_f32();
    a.clamp(0.0, 1.0 + crate::gdfg::gapframe::MOST_AHEAD)
}

/// Which of `dlssfg`'s `generated[k]` a slide is written into: the cap many exist (R4), late slides reuse
/// them in turn (lists on one queue run in order, so the earlier use is done) (pure; tested).
fn slide_index(shown: usize, cap: u8) -> u8 {
    (shown % usize::from(cap.max(1))) as u8
}

fn ema(old: Option<Duration>, sample: Duration) -> Duration {
    let sample = sample.clamp(INTERVAL_MIN, INTERVAL_MAX);
    match old {
        None => sample,
        Some(old) => Duration::from_secs_f64(old.as_secs_f64() * (1.0 - FOLLOW) + sample.as_secs_f64() * FOLLOW),
    }
}

/// The outcome of the wait on the frame-latency waitable object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waited {
    /// Signalled (or no object: nothing to wait on).
    Ready,
    /// Not signalled within [`WAITABLE_MS`]: counted, the present goes ahead.
    TimedOut,
    /// The wait failed: counted with the timeouts, the present goes ahead.
    Failed,
}

fn waited_from(status: windows::Win32::Foundation::WAIT_EVENT) -> Waited {
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    if status == WAIT_OBJECT_0 {
        Waited::Ready
    } else if status == WAIT_TIMEOUT {
        Waited::TimedOut
    } else {
        Waited::Failed
    }
}

/// Waits on the swap chain's frame-latency waitable object, at most [`WAITABLE_MS`].
fn wait_waitable(object: Option<HANDLE>) -> Waited {
    let Some(object) = object.filter(|h| !h.is_invalid()) else { return Waited::Ready };
    // SAFETY: the swap chain's own waitable object, closed only when its presenter is dropped (host.rs).
    let status = unsafe { windows::Win32::System::Threading::WaitForSingleObject(object, WAITABLE_MS) };
    waited_from(status)
}

/// The swap chain's frame-latency waitable object (`Host::frame_latency_waitable`, §1.8): only valid until the
/// chain is made again, so it is always waited on with a timeout.
fn waitable(host: &Host) -> Option<HANDLE> {
    host.frame_latency_waitable()
}

/// The present queue waits on the GPU for N+1's phase-82 copy (`ready`, a signal already sent) before the
/// slide's list. False: no such wait could be queued, so the slide must not read N+1's motion.
// (`PresentQueue::wait_other` keeps the order rule: a value is waited for only once its `Signal` returned.
// On the graphics queue, with no present queue of ours, no wait is queued and the slide takes N's own motion.)
fn gpu_wait_for(p: &impl PresentingMv, host: &Host, ready: Sent) -> bool {
    p.present_queue().is_some_and(|q| q.wait_other(host.queue_fence(ready.queue), ready.value).is_ok())
}

/// The display as the spacing clock needs it; refresh and tearing read once, VSync as it stands.
fn display() -> Display {
    static READ: std::sync::OnceLock<(f32, bool)> = std::sync::OnceLock::new();
    let &(refresh_hz, tearing) = READ.get_or_init(|| {
        let refresh = crate::hwinfo::detect().display.map_or(0, |d| d.refresh_hz) as f32;
        (refresh, tearing_supported())
    });
    let vsync = crate::host::vsync_requested();
    // (VRR is not readable through DXGI; the tearing support stands in for it, interfaces §1.11.)
    Display { refresh_hz, vrr: tearing && !vsync, vsync, tearing: tearing && !vsync }
}

/// `DXGI_FEATURE_PRESENT_ALLOW_TEARING`, less `CMAC_NO_TEARING` (as the swap chain is made, host.rs).
fn tearing_supported() -> bool {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_FEATURE_PRESENT_ALLOW_TEARING, IDXGIFactory2,
        IDXGIFactory5,
    };
    use windows::core::Interface;
    let off = std::env::var("CMAC_NO_TEARING")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
    if off {
        return false;
    }
    let mut allowed = windows::core::BOOL(0);
    // SAFETY: a plain factory and a feature query into a local.
    let asked = unsafe {
        CreateDXGIFactory2::<IDXGIFactory2>(DXGI_CREATE_FACTORY_FLAGS(0)).and_then(|f| f.cast::<IDXGIFactory5>()).and_then(
            |f| {
                f.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    std::ptr::from_mut(&mut allowed).cast(),
                    std::mem::size_of::<windows::core::BOOL>() as u32,
                )
            },
        )
    };
    asked.is_ok() && allowed.as_bool()
}

/// The 5 s window's counts and samples (pure; tested).
#[derive(Clone, Debug, Default)]
struct Window {
    /// Title frames.
    frames: u64,
    shown: u64,
    dropped_early: u64,
    added_late: u64,
    skipped_gate: u64,
    present_us: Vec<u32>,
    blocked: u64,
    step_err_us: Vec<u32>,
    content_err_us: Vec<u32>,
    hold_max_us: u32,
    waitable_timeouts: u64,
}

/// The lines of one window: 1006, 1009, 1010 and 1019's `p`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lines {
    slides: [u64; 4],
    present: [u64; 4],
    spacing: [u64; 4],
    guard: [u64; 4],
}

impl Window {
    /// One of our presents: how long the call took, and the gap since the one before.
    fn present(&mut self, took: Duration, hold: Option<Duration>) {
        self.present_us.push(micros(took));
        if took > BLOCKED {
            self.blocked += 1;
        }
        if let Some(hold) = hold {
            self.hold_max_us = self.hold_max_us.max(micros(hold));
        }
    }

    /// A slide shown: its step against the planned step, and its record time against its record point.
    fn slide(&mut self, step_err: Option<Duration>, content_err: Duration) {
        self.shown += 1;
        if let Some(e) = step_err {
            self.step_err_us.push(micros(e));
        }
        self.content_err_us.push(micros(content_err));
    }

    /// The window's lines, and a fresh window; none when no title frame was seen.
    fn take(&mut self, cfg: &switches::Config) -> Option<Lines> {
        let mut w = std::mem::take(self);
        if w.frames == 0 {
            return None;
        }
        let present_p99 = events::percentiles(&mut w.present_us)[3];
        let step_p99 = events::percentiles(&mut w.step_err_us)[3];
        let content_p99 = events::percentiles(&mut w.content_err_us)[3];
        Some(Lines {
            slides: [w.shown, w.dropped_early, w.added_late, w.skipped_gate],
            present: [u64::from(present_p99), w.blocked, u64::from(cfg.buffers), u64::from(cfg.latency)],
            spacing: [u64::from(step_p99), u64::from(content_p99), u64::from(w.hold_max_us), w.frames],
            guard: [0, w.waitable_timeouts, 0, 0],
        })
    }
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

fn abs_diff(a: Instant, b: Instant) -> Duration {
    if a >= b { a - b } else { b - a }
}

/// This N, as the pacer works through it.
struct Frame {
    n: FrameId,
    /// N's GDFG stash id (for the cut pass and the stash read).
    stash_game: u64,
    /// N's own picture still to show.
    kept_pending: bool,
    /// Known once N is shown.
    times: Option<FrameTimes>,
    sched: Sched,
}

#[derive(Default)]
struct State {
    frame: Option<Frame>,
    interval: Option<Duration>,
    last_title: Option<Instant>,
    /// Our last present (CPU, entered) and, for a slide, its planned step to the next.
    last_present: Option<Instant>,
    last_slide: Option<(Instant, Instant)>,
    window: Window,
    said: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut held = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(held.get_or_insert_with(State::default))
}

/// The slide [`tick`] is showing now, for [`record_slide`] (in `dlssfg`'s list, under its `show`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Current {
    n: FrameId,
    a: f32,
    /// N+1's motion is ready and the present queue waits for it.
    uses_next: bool,
    index: u8,
    /// The shadow maps' copy is ready and the present queue waits for it (M3).
    shadow_waited: bool,
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

fn set_current(c: Option<Current>) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = c;
}

fn current() -> Option<Current> {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Plan of this N's slides, stats, waitable (L16). Held by `dlssfg`'s `Presenting`; inert until the first
/// title present under Mud-Vision. Its state lives in this module (the pacer's [`tick`] reaches it without
/// `Presenting`'s fields); dropping the side (a chain remade, the generator changed) starts it anew.
#[derive(Default)]
pub(crate) struct Side {
    live: bool,
}

impl Drop for Side {
    fn drop(&mut self) {
        if self.live {
            *STATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
            set_current(None);
        }
    }
}

impl Side {
    /// The title presented N (`dlssfg::present`, after `catch_up`): N is named in the frame ring and shown by
    /// the pacer at once ([`tick`]); its slides are planned once it is shown.
    pub(crate) fn at_title_present(&mut self, host: &Host, p: &mut impl PresentingMv) {
        if !switches::on() {
            return;
        }
        let _ = host;
        self.live = true;
        let now = Instant::now();
        // (Counted in the ring by [`title_presented`], at the title's present, before this.)
        let n = frame::ring().last();
        let stash_game = p.sources().map_or(0, |s| s.stash_game);
        state(|s| {
            if let Some(old) = s.frame.as_mut() {
                // (`catch_up` let these go already; a present without it lets them go here.)
                s.window.dropped_early += u64::from(old.sched.drop_rest());
            }
            if let Some(last) = s.last_title {
                s.interval = Some(ema(s.interval, now - last));
            }
            s.last_title = Some(now);
            s.window.frames += 1;
            s.frame =
                Some(Frame { n, stash_game, kept_pending: true, times: None, sched: Sched::default() });
        });
    }

    /// N+1 is here: the slides of N not yet presented are let go (`mudvision_slides.dropped_early`); the
    /// slides' lists already sent stay, nothing waits.
    pub(crate) fn catch_up(&mut self) {
        if !switches::on() || !self.live {
            return;
        }
        state(|s| {
            if let Some(f) = s.frame.as_mut() {
                s.window.dropped_early += u64::from(f.sched.drop_rest());
            }
        });
        set_current(None);
    }
}

/// At every title present (`Host::present`, before frame generation sees it), while Mud-Vision or one of its
/// measuring switches (STAMPS, PROBE, CAMLEAD) is on: the frame ring counts N, the stamps take N's End and
/// resolve, the camera lead pairs N's End with N+1's read, the probe gets its GbufEnd references and the
/// present queue, the memory guard says its state. With every switch off it returns at once.
pub(crate) fn title_presented(host: &Host, queue: Option<&std::sync::Arc<crate::present_queue::PresentQueue>>) {
    let mv = switches::on();
    if !mv && !switches::measuring() && !switches::config().master {
        return;
    }
    // (Without thin lists no phase edge is ever seen: no G-buffer end, so no N+1 motion. Off for the run.)
    if mv && !crate::list::thin_on() {
        switches::turn_off(super::OffReason::NotThin);
        return;
    }
    let cfg = switches::config();
    if let Some(q) = queue {
        super::probe::use_present_queue(q);
    }
    super::stamps::at_present(host);
    if mv || cfg.camlead {
        let n = frame::ring().presented(Instant::now());
        // The stamps count presents their own way: N is their frame `recording() - 1` (just moved on).
        if let Some((f, ticks)) = super::stamps::last_end() {
            let id = end_frame_id(n, super::stamps::recording(), f);
            if let Some(id) = id {
                super::camera::card_end(id, crate::queues::GRAPHICS, ticks);
            }
        }
        super::camera::at_present(host, n);
        if mv {
            super::reflect::frame_done(n);
        }
    }
    if cfg.probe != switches::ProbeOn::Off {
        let ends = super::stamps::take_gbuf_ends();
        if !ends.is_empty()
            && let Some(cal) = super::camera::calibrate(host, crate::queues::GRAPHICS)
        {
            for ticks in ends {
                super::probe::gbuf_end_seen(cal.qpc_of(ticks));
            }
        }
    }
    if cfg.master {
        super::memory::say_state();
    }
}

/// The ring's id of the stamps' frame `stamped`, with N (just presented) being their frame `recording − 1`
/// (pure; tested). None for a frame before the first.
fn end_frame_id(n: FrameId, recording: u64, stamped: u64) -> Option<FrameId> {
    let id = i128::from(n.0) - (i128::from(recording) - 1) + i128::from(stamped);
    (id > 0).then(|| FrameId(id as u64))
}

/// Our present through `show`: the waitable wait first, then the call, timed.
fn timed_present(
    host: &Host,
    show: impl FnOnce() -> Option<(Instant, i32)>,
) -> Option<(Instant, i32, Duration)> {
    let waited = wait_waitable(waitable(host));
    if waited != Waited::Ready {
        state(|s| s.window.waitable_timeouts += 1);
    }
    let start = Instant::now();
    let shown = show()?;
    Some((shown.0, shown.1, start.elapsed()))
}

/// The gates for N's slides.
fn gate_for(p: &impl PresentingMv, n: FrameId, stash_game: u64, interval: Duration, refresh: f32) -> Gate {
    let cfg = switches::config();
    let ring_camera = frame::ring().get(n).is_some_and(|f| f.camera.is_some());
    let inputs = GateInputs {
        cut_pass_says_cut: gates::cut_of(stash_game),
        jump: super::camera::jump(n),
        // (GDFG prepared N, so the title's upscaler had inputs: not a menu, map or loading screen.)
        velocity_seen: stash_game != 0 || ring_camera,
        sim_step_us: super::simstep::step_of(n).map(micros),
        real_interval: interval,
        refresh,
        // (A chain being remade drops `Presenting`, and this side with it.)
        remaking: false,
        focused: p.focused(),
        memory_ok: super::memory::allowed(),
        picture: p.sources().is_some(),
    };
    let gate = gates::slides_allowed(&inputs, cfg);
    gates::count(gate);
    gate
}

/// N was shown at `shown_n`: plan its slides (or count them gated).
fn plan_slides(p: &impl PresentingMv, shown_n: Instant) {
    let Some((n, stash_game, interval)) =
        state(|s| s.frame.as_ref().map(|f| (f.n, f.stash_game, s.interval)))
    else {
        return;
    };
    let Some(interval) = interval else { return };
    let d = display();
    let sim_step = super::simstep::step_of(n).unwrap_or(interval);
    let next = FrameId(n.0 + 1);
    let motion_ready_at = if super::inputs::next_motion(next).is_some() {
        Some(Instant::now())
    } else {
        super::stamps::last_gbuf_end_us().map(|us| shown_n + Duration::from_micros(u64::from(us)))
    };
    let times = FrameTimes { shown_n, sim_step, real_interval_ema: interval, motion_ready_at };
    let gate = gate_for(p, n, stash_game, interval, d.refresh_hz);
    let cap = switches::slide_cap(crate::dlssfg::asked());
    let plan = if gate == Gate::Open && cap > 0 { Some(clock::plan(&times, &d, cap)) } else { None };
    if let Some(f) = frame::ring().get_mut(n) {
        f.presented_at = Some(shown_n);
        f.shown_at = Some(shown_n);
    }
    state(|s| {
        let Some(f) = s.frame.as_mut().filter(|f| f.n == n) else { return };
        f.times = Some(times);
        match plan {
            Some(plan) => f.sched = Sched::from_plan(&plan),
            None => s.window.skipped_gate += u64::from(cap.max(1)),
        }
    });
}

/// The record lead: slide card cost p99 + queue start p99 (the probe's; not known here yet) + margin.
fn lead() -> Duration {
    let cost_p99 = super::slide::cost_window().map_or(0, |c| c[1]);
    clock::lead(cost_p99, 0)
}

/// The pacer's turn. Asks clock.rs for the next target; when a slide's record point (target − lead) has
/// come and gates::slides_allowed holds: picks slide 1 (slide1.rs) or a slide with N+1's motion
/// (inputs::next_motion ready), records and shows it at its target. Waits on the waitable object (timeout
/// 2 ms, counted) before each Present. Returns the time to sleep. None: not Mud-Vision.
pub(crate) fn tick(p: &mut impl PresentingMv, host: &Host) -> Option<std::time::Duration> {
    if !switches::on() {
        return None;
    }
    say();
    // (A capture's frames whose lists have run are written: `CMAC_AMD_MUDVISION_CAPTURE`.)
    super::capture::poll();
    // N's own picture first, at once.
    if state(|s| s.frame.as_mut().is_some_and(|f| std::mem::take(&mut f.kept_pending))) {
        if let Some((entered, _hr, took)) = timed_present(host, || p.show_kept(host)) {
            state(|s| {
                let hold = s.last_present.map(|l| entered.saturating_duration_since(l));
                s.window.present(took, hold);
                s.last_present = Some(entered);
                s.last_slide = None;
            });
            plan_slides(p, entered);
        }
        return Some(Duration::ZERO);
    }
    let lead = lead();
    let now = Instant::now();
    let cfg = switches::config();
    // The next slide of N, if any is due.
    let chosen = state(|s| {
        let f = s.frame.as_mut()?;
        let times = f.times?;
        s.window.dropped_early += u64::from(f.sched.skip_stale(now, lead));
        if f.sched.upcoming().is_none() && cfg.late && f.sched.late < MOST_LATE {
            let d = display();
            if let Some((target, a)) = clock::late_slide(&times, &d, now, f.sched.shown) {
                f.sched.push_late(target, a);
                s.window.added_late += 1;
            }
        }
        let slide = f.sched.upcoming()?;
        Some((f.n, times, slide, f.sched.shown))
    });
    let Some((n, times, slide, shown)) = chosen else { return Some(IDLE) };
    let record_at = slide.target.checked_sub(lead).unwrap_or(slide.target);
    match step_for(now, record_at) {
        Step::Sleep(d) => return Some(d),
        Step::WaitThenShow(at) => clock::wait_until(at),
        Step::ShowNow => {}
    }
    // The fraction for when this slide now reaches the screen (later than planned if the pacer is late).
    let started = Instant::now();
    let display_at = (started + lead).max(slide.target);
    let a = if display_at > slide.target { fraction(display_at, times.shown_n, times.sim_step) } else { slide.a };
    let next = FrameId(n.0 + 1);
    let uses_next = slide.uses_next
        && super::inputs::next_motion(next).is_some_and(|m| gpu_wait_for(p, host, m.ready));
    let cap = switches::slide_cap(crate::dlssfg::asked());
    let index = slide_index(shown, cap);
    let shadow_waited =
        cfg.shadow && uses_next && super::shadow::maps_for(n).is_some_and(|m| gpu_wait_for(p, host, m.ready));
    set_current(Some(Current { n, a, uses_next, index, shadow_waited }));
    // (`dlssfg` records what is staged in the list that shows the slide, into `generated[index]`.)
    crate::dlssfg::stage_slide(crate::dlssfg::SlideStage {
        record: Some(Box::new(move |list, src| record_slide(list, src, index))),
        after: None,
    });
    let shown_now = timed_present(host, || p.show_slide(host, index));
    set_current(None);
    if cfg.capture != 0 && shown_now.is_some() {
        // (The slide's list has been sent with our fence's last value behind it: a capture in it can be read.)
        let (fence, value) = p.our_fence();
        super::capture::sent(fence, value);
    }
    state(|s| {
        if let Some(f) = s.frame.as_mut().filter(|f| f.n == n) {
            f.sched.shown_one();
        }
        let Some((entered, _hr, took)) = shown_now else { return };
        let hold = s.last_present.map(|l| entered.saturating_duration_since(l));
        s.window.present(took, hold);
        // Step error: the gap since the last slide against the planned gap between their targets.
        let step_err = s.last_slide.map(|(at, target)| {
            let planned = slide.target.saturating_duration_since(target);
            let actual = entered.saturating_duration_since(at);
            if actual > planned { actual - planned } else { planned - actual }
        });
        s.window.slide(step_err, abs_diff(started, record_at));
        s.last_present = Some(entered);
        s.last_slide = Some((entered, slide.target));
    });
    Some(Duration::ZERO)
}

/// Inside `dlssfg`'s `show(Shown::Slide(k))` list (present queue), before its copy-to-back: writes the slide
/// [`tick`] chose into `src.out` (`generated[k]`). N+1's motion when it is ready (the present queue already
/// waits for it), else slide 1's path along N's own motion. False: not made; the caller shows N's kept
/// picture instead (counted by the slide lanes).
pub(crate) fn record_slide(list: &ID3D12GraphicsCommandList, src: &SlideSources, k: u8) -> bool {
    if !switches::on() {
        return false;
    }
    let Some(c) = current().filter(|c| c.index == k) else { return false };
    if !c.uses_next {
        return super::slide1::record(list, c.n, src, c.a);
    }
    let Some(next) = super::inputs::next_motion(FrameId(c.n.0 + 1)) else {
        return super::slide1::record(list, c.n, src, c.a);
    };
    // (N's stash is readable only inside `with_stash`, which puts it back after: the slide is recorded there.)
    let read = |s: &crate::gdfg::StashRead| {
        let copy = crate::gdfg::StashRead { tex: s.tex.clone(), share: s.share, near_larger: s.near_larger, log_depth: s.log_depth };
        record_next(list, src, c, &next, Some(copy))
    };
    match crate::gdfg::with_stash(list, src.stash_game, read) {
        Some(made) => made,
        None => record_next(list, src, c, &next, None),
    }
}

/// [`record_slide`] with N+1's motion: the slide pass (`slide::record`) with what the switches add, and the
/// capture of its inputs (`CMAC_AMD_MUDVISION_CAPTURE`).
fn record_next(
    list: &ID3D12GraphicsCommandList,
    src: &SlideSources,
    c: Current,
    next: &super::inputs::NextMotion,
    stash: Option<crate::gdfg::StashRead>,
) -> bool {
    let cfg = switches::config();
    // (Only where the present queue waits for the maps' copy: `tick`.)
    let shadow = if c.shadow_waited { super::shadow::maps_for(c.n) } else { None };
    let surfaces = if cfg.fill { super::fill::surfaces_for(c.n) } else { None };
    let reflect = if cfg.reflect { super::reflect::layer_for(c.n) } else { None };
    let rot = if cfg.input_cam { input_turn(c.n, c.a, src.size) } else { None };
    let hudless = match src.hudless {
        Some(h) => (h, HUDLESS_REST),
        None => (src.kept, PICTURE_REST),
    };
    let stash_tex = stash.as_ref().map(|s| s.tex.clone());
    let inputs = super::slide::SlideInputs {
        list,
        n_hudless: hudless,
        n_final: (src.kept, PICTURE_REST),
        n_stash: stash,
        next: Some(next),
        out: (src.out, crate::dlssfg::SLIDE_OUT_STATE),
        a: c.a,
        mode: 0,
        cam_override: None,
        extra: super::slide::Extra {
            shadow,
            surfaces: surfaces.as_ref().map(|[a, b]| [a, b]),
            reflect: reflect.as_ref(),
            rot,
        },
    };
    let made = super::slide::record(&inputs);
    if made
        && super::capture::wanted()
        && let Some(constants) = super::slide::last_constants()
        && let Some(host) = crate::host::host()
    {
        use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE as READ;
        let sources = super::capture::Sources {
            n_hudless: Some(hudless),
            n_final: Some((src.kept, PICTURE_REST)),
            n_stash: stash_tex.as_ref().map(|t| (t, READ)),
            next_motion: Some((&next.motion, READ)),
            next_depth: Some((&next.depth, READ)),
        };
        let slide = super::capture::Slide { k: c.index, a: c.a, mode: 0, constants: &constants };
        super::capture::record(&host.device, list, c.n, &sources, &slide);
    }
    made
}

/// M4: the turn the mouse made since N+1's camera read, eased toward N+1 by `a`, as the shader's uv offset
/// (`inputcam`); noted as applied for 1015's snap-back. None: no turn, or N's camera (its projection) unknown.
fn input_turn(n: FrameId, a: f32, size: [u32; 2]) -> Option<[f32; 2]> {
    use super::inputcam;
    let scale = frame::ring().get(n).and_then(|f| f.camera).map(|c| c.scale)?;
    let rot = inputcam::rotation_for(Instant::now())?;
    let uv = inputcam::uv_offset(inputcam::blend_to_next(rot, a), scale);
    inputcam::note_applied(uv, [size[0] as f32, size[1] as f32]);
    Some(uv)
}

/// Every 5 s: 1006 mudvision_slides, 1009 mudvision_present, 1010 mudvision_spacing (and 1019's waitable
/// timeouts). Called on each pacer turn; says nothing between windows or when no title frame was seen.
pub(crate) fn say() {
    if !switches::on() {
        return;
    }
    let now = Instant::now();
    let lines = state(|s| {
        let started = *s.said.get_or_insert(now);
        if now.duration_since(started) < SAY_EVERY {
            return None;
        }
        s.said = Some(now);
        s.window.take(switches::config())
    });
    let Some(l) = lines else { return };
    events::emit(events::SLIDES, 0, l.slides);
    events::emit(events::PRESENT, 0, l.present);
    events::emit(events::SPACING, 0, l.spacing);
    // 1007: the slides' card time (`slide::cost_window`); aux 1 = the present queue (where every slide is
    // recorded; QUEUE=compute|graphics are not built), no queue wait measured here (0).
    if let Some([p50, p99]) = super::slide::cost_window() {
        events::emit(events::QUEUE, 1, [0, u64::from(p50), u64::from(p99), l.spacing[3]]);
    }
    if l.guard.iter().any(|&v| v != 0) {
        events::emit(events::GUARD, 0, l.guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn plan_of(start: Instant, steps_ms: &[u64]) -> Plan {
        Plan {
            targets: steps_ms.iter().map(|&m| start + ms(m)).collect(),
            fractions: steps_ms.iter().map(|&m| m as f32 / 16.0).collect(),
            uses_next_motion: steps_ms.iter().map(|&m| m >= 8).collect(),
        }
    }

    /// A plan becomes shows, each at its record point, in order.
    #[test]
    fn plan_becomes_shows_in_order() {
        let t0 = Instant::now();
        let lead = ms(1);
        let mut s = Sched::from_plan(&plan_of(t0, &[4, 8, 12]));
        assert_eq!(s.slides.len(), 3);
        assert_eq!(s.slides[1], Planned { target: t0 + ms(8), a: 0.5, uses_next: true });
        let mut shown = Vec::new();
        // The pacer looks every 0.25 ms from N's display.
        let mut now = t0;
        while let Some(next) = s.upcoming() {
            s.skip_stale(now, lead);
            let next = s.upcoming().unwrap_or(next);
            match step_for(now, next.target - lead) {
                Step::Sleep(d) => assert!(d > Duration::ZERO && d < ms(12)),
                Step::WaitThenShow(at) => {
                    assert!(at >= now && at - now <= SPIN_WITHIN);
                    shown.push((at, slide_index(s.shown, 3)));
                    s.shown_one();
                }
                Step::ShowNow => {
                    shown.push((now, slide_index(s.shown, 3)));
                    s.shown_one();
                }
            }
            now += Duration::from_micros(250);
        }
        assert_eq!(shown.iter().map(|&(_, k)| k).collect::<Vec<_>>(), [0, 1, 2]);
        for (i, &(at, _)) in shown.iter().enumerate() {
            assert_eq!(at, t0 + ms(4 * (i as u64 + 1)) - lead, "slide {i} at its record point");
        }
        assert_eq!(s.shown, 3);
    }

    #[test]
    fn step_far_sleeps_near_waits_past_shows() {
        let t0 = Instant::now();
        assert_eq!(step_for(t0, t0 + ms(5)), Step::Sleep(ms(5) - WAKE_EARLY));
        assert_eq!(step_for(t0, t0 + Duration::from_micros(600)), Step::WaitThenShow(t0 + Duration::from_micros(600)));
        assert_eq!(step_for(t0, t0), Step::ShowNow);
        assert_eq!(step_for(t0 + ms(1), t0), Step::ShowNow);
    }

    /// N+1 early: what was not shown is let go and counted, once.
    #[test]
    fn drop_early_lets_the_rest_go() {
        let t0 = Instant::now();
        let mut s = Sched::from_plan(&plan_of(t0, &[4, 8, 12]));
        s.shown_one();
        assert_eq!(s.drop_rest(), 2);
        assert_eq!(s.upcoming(), None);
        assert_eq!(s.drop_rest(), 0, "nothing left the second time");
        assert_eq!(s.shown, 1);
    }

    /// A late pacer shows the newest due slide, not each passed one.
    #[test]
    fn stale_slides_are_skipped_for_the_newest_due() {
        let t0 = Instant::now();
        let mut s = Sched::from_plan(&plan_of(t0, &[4, 8, 12]));
        assert_eq!(s.skip_stale(t0 + ms(10), ms(1)), 1, "4 ms and 8 ms both due: 4 ms let go");
        assert_eq!(s.upcoming().map(|p| p.target), Some(t0 + ms(8)));
        assert_eq!(s.skip_stale(t0 + ms(10), ms(1)), 0, "12 ms not due yet");
    }

    #[test]
    fn late_slides_append_and_count() {
        let t0 = Instant::now();
        let mut s = Sched::from_plan(&plan_of(t0, &[8]));
        s.shown_one();
        assert_eq!(s.upcoming(), None);
        s.push_late(t0 + ms(16), 1.0);
        assert_eq!(s.upcoming().map(|p| (p.target, p.a)), Some((t0 + ms(16), 1.0)));
        assert_eq!(s.late, 1);
    }

    #[test]
    fn fraction_is_display_time_over_sim_step_capped() {
        let t0 = Instant::now();
        assert!((fraction(t0 + ms(8), t0, ms(16)) - 0.5).abs() < 1e-6);
        assert_eq!(fraction(t0, t0 + ms(1), ms(16)), 0.0, "before N's display");
        let most = 1.0 + crate::gdfg::gapframe::MOST_AHEAD;
        assert_eq!(fraction(t0 + ms(100), t0, ms(16)), most);
        assert_eq!(fraction(t0 + ms(8), t0, Duration::ZERO), 0.0, "paused");
    }

    #[test]
    fn slide_index_stays_within_the_cap() {
        assert_eq!((0..7).map(|i| slide_index(i, 3)).collect::<Vec<_>>(), [0, 1, 2, 0, 1, 2, 0]);
        assert_eq!(slide_index(5, 0), 0, "a zero cap reads as one picture");
    }

    #[test]
    fn interval_follows_and_is_bounded() {
        assert_eq!(ema(None, ms(16)), ms(16));
        assert_eq!(ema(None, ms(1)), INTERVAL_MIN);
        assert_eq!(ema(None, ms(900)), INTERVAL_MAX);
        let e = ema(Some(ms(10)), ms(20));
        assert!((e.as_secs_f64() - 0.012).abs() < 1e-9);
    }

    /// The waitable wait: a timeout or failure is counted and never blocks; no object is ready at once.
    #[test]
    fn waitable_timeout_path() {
        use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
        assert_eq!(waited_from(WAIT_OBJECT_0), Waited::Ready);
        assert_eq!(waited_from(WAIT_TIMEOUT), Waited::TimedOut);
        assert_eq!(waited_from(WAIT_FAILED), Waited::Failed);
        assert_eq!(waited_from(WAIT_ABANDONED), Waited::Failed);
        assert_eq!(wait_waitable(None), Waited::Ready);
        // A real event never set: the wait gives up after about WAITABLE_MS.
        // SAFETY: a fresh unnamed manual-reset event, closed below.
        let event = unsafe { windows::Win32::System::Threading::CreateEventW(None, true, false, None) }.expect("event");
        let start = Instant::now();
        assert_eq!(wait_waitable(Some(event)), Waited::TimedOut);
        assert!(start.elapsed() < Duration::from_millis(500), "bounded");
        // SAFETY: set, then waited on: signalled.
        unsafe { windows::Win32::System::Threading::SetEvent(event) }.expect("set");
        assert_eq!(wait_waitable(Some(event)), Waited::Ready);
        // SAFETY: ours.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    }

    #[test]
    fn window_lines() {
        let cfg = switches::config_for(|_| None, false);
        let mut w = Window::default();
        assert_eq!(w.take(&cfg), None, "no title frame: nothing said");
        w.frames = 3;
        w.present(Duration::from_micros(300), None);
        w.present(Duration::from_micros(2500), Some(ms(7)));
        w.slide(Some(Duration::from_micros(200)), Duration::from_micros(50));
        w.slide(None, Duration::from_micros(90));
        w.dropped_early = 2;
        w.added_late = 1;
        w.skipped_gate = 4;
        w.waitable_timeouts = 5;
        let l = w.take(&cfg).expect("lines");
        assert_eq!(l.slides, [2, 2, 1, 4]);
        assert_eq!(l.present, [2500, 1, u64::from(cfg.buffers), u64::from(cfg.latency)]);
        assert_eq!(l.spacing, [200, 90, 7000, 3]);
        assert_eq!(l.guard, [0, 5, 0, 0]);
        assert_eq!(w.frames, 0, "a fresh window");
        assert_eq!(w.take(&cfg), None);
    }

    /// Off: nothing runs, nothing is recorded.
    #[test]
    fn off_is_inert() {
        assert!(!switches::on());
        let mut side = Side::default();
        side.catch_up();
        assert!(!side.live);
        say();
        assert_eq!(current(), None);
        // (Every switch off: the title-present hook has nothing to do, and the ring is not moved.)
        let before = frame::ring().last();
        assert!(!switches::measuring() && !switches::config().master);
        assert_eq!(frame::ring().last(), before);
    }

    #[test]
    fn the_stamps_end_frame_maps_onto_the_rings_ids() {
        // N = 10 just presented; the stamps moved on to their frame 5, so N is their 4.
        assert_eq!(end_frame_id(FrameId(10), 5, 4), Some(FrameId(10)));
        assert_eq!(end_frame_id(FrameId(10), 5, 2), Some(FrameId(8)));
        // Before the ring's first frame: none.
        assert_eq!(end_frame_id(FrameId(1), 10, 2), None);
    }
}
