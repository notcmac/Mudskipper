//! Mud-Vision's side of presenting: [`Side`], [`tick`], the waitable wait, present stats.
//!
//! Under Mud-Vision every present comes from the pacer thread ([`tick`]), never from the submit thread:
//! - At the title's present ([`Side::at_title_present`]) N is named in the frame ring and marked to show; the
//!   pacer shows it at once (`PresentingMv::show_kept`), held only by the early-N+1 rule below.
//! - N's display time anchors the spacing clock's grid (`clock::plan`): first the CPU time of N's Present, then,
//!   once our fence shows N's list has run on the card, that time (the grid moves onto it while no slide of N
//!   was shown yet and only while that is before the first record point, `anchor_most`; the pacer looks every
//!   [`ANCHOR_POLL`] until then; a pending anchor never holds a slide). N's list's run on the card is measured to the
//!   end for 1023 `mudvision_anchor` (card lag, not run when N+1 came).
//! - Each planned slide is recorded and shown at its record point (target − `clock::lead`), so it reaches the
//!   screen near its target. Its fraction `a` is the one for its display time (recomputed when the pacer is
//!   late), so uneven spacing only changes hold times, not where things are.
//! - N+1's motion is used only once its copy has finished on the card (the queue fence's completed value), not
//!   when its `Signal` was sent; before that the slide takes slide 1's path along N's own motion.
//! - N+1 early ([`Side::catch_up`]): the slides of N not yet shown are let go and N is closed (no late slide,
//!   no kept picture of N after N+1); lists already sent stay. N+1's own picture goes one minimum step after
//!   the last slide on a VRR or tearing display (`clock::kept_at`).
//! - `CMAC_AMD_MUDVISION_CATCHUP` (1 under the master; GDFG's ready-first catch-up, `gdfg_side::shown_at` and its
//!   HITCH): on a VRR or tearing display N's own picture also goes no sooner than one grid step after the last
//!   picture of ours let go (the processor's grid: the last slide's or N-1's own Present; the card's grid: the last
//!   gate let go, `cardgrid::last_release`), that step shortened by the time past half a step it waited, an eighth of
//!   a step at most ([`catchup_at`]): after a hold, title frames that come bunched are spread out and come back toward
//!   their making a little each frame instead of snapping onto it. On the processor's grid a slide the pacer reaches
//!   so late that it would show over half a step after its target while another follows, or past two of the title's
//!   intervals after N, is let go ([`Sched::drop_late`]). An even timeline is unchanged (`the_catch_up_*` tests).
//! - N+1 late (past `clock::overdue_at`): one more slide on the grid at a time (`clock::late_slide`,
//!   `CMAC_AMD_MUDVISION_LATE`).
//! - Before each Present the pacer waits on the swap chain's frame-latency waitable object, 2 ms at most
//!   (a timeout is counted, black box 1019, and the present goes ahead: never a hang). That wait and the
//!   last spin to a record point are made outside `dlssfg`'s presenting lock ([`wait_outside`]), so the
//!   title's present is never held behind them. With VSync the place is waited for in full instead ([`wait_place`]).
//! - `CMAC_AMD_MUDVISION_GRID=card` (the default under the master; `cpu`: the processor's grid above): N's slides are
//!   sent at once after N, each behind a GPU wait on a gate that `cardgrid`'s thread lets go at N's run on the
//!   card + the slide's planned distance − the measured run lead, so they reach the screen spread over N's interval
//!   (on the processor's grid the card ran N ~31 ms after its Present call and every slide flipped
//!   within 4 ms after N). No stale skip, no late slide, no anchor move there; FRAC is not used. Only with our
//!   present queue and enough back buffers (`cardgrid::buffers_enough`), else the processor's grid for that N.
//! - `CMAC_AMD_MUDVISION_RING` (1 under the master, with the card grid; [`ring_on`]): the picture ring. `dlssfg` keeps 3
//!   frames' pictures ([`RING_DEPTH`]), so N's slides need not all be sent before N+1's present: each present of
//!   ours (N's own and each slide) is sent only once every gate sent before it has gone (`cardgrid::all_let_go`), just
//!   in time, so at most one present of ours waits behind a gate when DXGI takes it and the Present call does not
//!   block (with 2 or more behind a gate it blocked, holding `dlssfg`'s presenting lock, and the title's
//!   present waited behind it in over half the frames). N+1 waits in [`State::later`] until N's slides are sent;
//!   N's are let go only when their pictures are made again (N+3's present, [`ring_reused`]) or when a title
//!   present goes another way ([`Side::catch_up`] then no [`Side::at_title_present`]). The gates and their timeouts
//!   are the card grid's, unchanged; a reset lets them all go as before. Lock model: `cardgrid`'s tests.
//! - `CMAC_AMD_MUDVISION_FRAC=fence` (off by default): a slide's list and its Present are sent
//!   [`FENCE_AHEAD`] before its record point, behind a GPU wait on a CPU fence of ours; the pacer signals
//!   that fence at the record point, so the card starts the slide on time whatever the CPU's record and
//!   submit cost. The fence is always signalled: at the record point, at N+1 (catch-up), at a reset, or by a
//!   guard thread [`FRAC_TIMEOUT`] past its time (counted, 1019 `frac_timeouts`). Without a present queue of
//!   ours it falls back to record mode.
//!
//! The slide itself is recorded by `dlssfg`'s `show(Shown::Slide(k))` in its own list, through
//! [`record_slide`], which reads the slide [`tick`] chose (fraction, motion source). A slide not made (N
//! shown again in its place) is not counted as shown (1006) nor marked generated.
//!
//! Every path returns at once unless `mudvision::on()`; with every switch off nothing here runs.

use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{ID3D12Fence, ID3D12GraphicsCommandList};

use super::clock::{self, Display, FrameTimes, Plan};
use super::frame::{self, FrameId, Sent};
use super::gates::{self, Gate, GateInputs};
use super::{PresentingMv, SlideSources, events, switches};
use crate::host::Host;

// The states `dlssfg`'s pictures (kept, generated[k]) and its HUD-less copy are in while a slide records.
use crate::dlssfg::{SLIDE_HUDLESS_STATE as HUDLESS_REST, SLIDE_KEPT_STATE as PICTURE_REST};

/// The longest the pacer waits on the frame-latency waitable object before a Present.
const WAITABLE_MS: u32 = 2;
/// With VSync, the longest wait for a place in the swap chain's queue ([`wait_place`]): more than two refreshes of
/// any screen, and an end if none comes.
const PLACE_MS: u32 = 100;
/// Closer than this to a record point, the pacer waits it out itself (`clock::wait_until`, outside the
/// presenting lock) instead of sleeping on its condition variable, whose wake is coarser.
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
/// While N's own picture is not yet seen run on the card (the anchor), the pacer looks this often.
const ANCHOR_POLL: Duration = Duration::from_micros(500);
/// The anchor moves the grid only when N ran this much after its Present call.
const ANCHOR_SLACK: Duration = Duration::from_micros(300);
/// Fence mode: a slide's list and Present are sent this long before its record point.
const FENCE_AHEAD: Duration = Duration::from_millis(2);
/// Fence mode: the guard signals a slide's fence this long after its record point, if the pacer did not.
const FRAC_TIMEOUT: Duration = Duration::from_millis(2);
/// Fence mode: how often the guard thread looks.
const GUARD_EVERY: Duration = Duration::from_millis(1);
/// The picture ring's frames (`dlssfg`'s `mv_ring` plus the latest): 2 lost slides in the lock model with the card
/// 31 ms behind at 49 fps (`cardgrid`'s `the_ring_frees_the_title_and_keeps_the_spacing`), 3 none.
pub(crate) const RING_DEPTH: usize = 3;
/// The picture ring: the pacer's longest sleep while a gate is held (the card grid's thread wakes it when one goes;
/// this only bounds a wake missed between its look and its sleep).
const RING_LOOK: Duration = Duration::from_micros(500);
/// 1022 aux 3: the picture ring's line.
const PACE_RING: u16 = 3;
/// 1022 aux 4: the presentation mode and the ring's safety counts (`mudskipper-blackbox`'s `PACE_SAFETY`).
const PACE_SAFETY: u16 = 4;
/// How often the pacer reads the swap chain's presentation mode (`PresentingMv::presentation_mode`).
const MODE_EVERY: Duration = Duration::from_secs(1);
/// The catch-up (`CMAC_AMD_MUDVISION_CATCHUP`, GDFG's `gdfg_side::shown_at`): the share of a step N's own picture may
/// wait before its step is shortened (GDFG's `CMAC_GDFG_PACE_ROOM` default), and the most it is shortened, an eighth.
const CATCHUP_ROOM: f32 = 0.5;
const CATCHUP_MOST: u32 = 8;
/// GDFG's HITCH (`gdfg_side`): past this many of the title's intervals after N, no slide of N is shown.
const HITCH: u32 = 2;
/// 1022 aux 5: the catch-up's line (`mudskipper-blackbox`'s `PACE_CATCHUP`).
const PACE_CATCHUP: u16 = 5;

/// When N's own picture, ready at `ready`, goes under the catch-up (pure; tested; GDFG's `gdfg_side::shown_at` for a
/// frame's first picture): a grid step (`step`) after the last picture let go (`last`), or when ready if that is later.
/// When its turn comes more than the room (`room` of a step) after it was ready, the step is shortened by that excess,
/// an eighth of a step at most, so the pictures come back toward their making a little per frame instead of snapping
/// onto it. No last picture or no step: when ready.
fn catchup_at(ready: Instant, last: Option<Instant>, step: Option<Duration>, room: f32) -> Instant {
    let (Some(last), Some(step)) = (last, step) else { return ready };
    let due = last + step;
    let catch = due.saturating_duration_since(ready).saturating_sub(step.mul_f32(room)).min(step / CATCHUP_MOST);
    ready.max(due - catch)
}

/// The catch-up's view of the last frame shown: its grid step, whether its slides go on the card's grid, its own
/// picture's Present, and (the processor's grid) when its last picture reaches the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PaceLast {
    step: Duration,
    card: bool,
    since: Instant,
    /// The processor's grid: N's own Present (its display time, as the grid's anchor takes it), then each slide's
    /// display time (its target, or later when the pacer was late), so an even grid holds N+1 not at all.
    at: Option<Instant>,
}

/// The last picture let go before N's own and the step after it, for the catch-up (pure; tested): on the processor's
/// grid the frame before's last picture (own or slide); on the card's grid its last gate let go (`released`, known
/// once every gate has gone, which the picture ring waits for), if after that frame's own picture. None: no grid
/// before (no slide planned), or the card's gates still held or none of that frame's: no catch-up, as before.
fn catchup_last(pace: Option<PaceLast>, released: Option<Instant>) -> Option<(Instant, Duration)> {
    let p = pace?;
    let at = if p.card { released.filter(|&r| r >= p.since)? } else { p.at? };
    Some((at, p.step))
}

/// When N's own picture goes (pure; tested): `floor` (the early-N+1 rule, `clock::kept_at`); with the catch-up on, on a
/// display that shows a picture when it is presented (VRR or tearing, as `kept_at`: with VSync the flip queue paces
/// it), also no sooner than [`catchup_at`], ready at N's arrival or the last picture let go (the later; the picture
/// ring sends nothing of N before its last gate went).
fn kept_hold_to(floor: Instant, catchup: bool, d: &Display, arrived: Instant, pace: Option<PaceLast>, released: Option<Instant>) -> Instant {
    if !catchup || !(d.vrr || d.tearing) {
        return floor;
    }
    let Some((last, step)) = catchup_last(pace, released) else { return floor };
    floor.max(catchup_at(arrived.max(last), Some(last), Some(step), CATCHUP_ROOM))
}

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
    /// Slides of this N presented (planned and late; made or shown as N again).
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

    /// The catch-up's late rule (`CMAC_AMD_MUDVISION_CATCHUP`, the processor's grid; GDFG's "drop late frames" and
    /// HITCH): a slide that would reach the screen (at `now + lead` or its target, the later) more than `room` of a
    /// `step` after its target while another slide follows, or past `hitch_end` at all, is let go, so the next takes
    /// its own place on the grid instead of following a late one closely; how many were let go.
    fn drop_late(&mut self, now: Instant, lead: Duration, step: Duration, room: f32, hitch_end: Instant) -> u32 {
        let mut dropped = 0;
        while let Some(up) = self.upcoming() {
            let display = (now + lead).max(up.target);
            let more = self.next + 1 < self.slides.len();
            if (more && display > up.target + step.mul_f32(room)) || display > hitch_end {
                self.next += 1;
                dropped += 1;
            } else {
                break;
            }
        }
        dropped
    }

    /// The pacer is done with the upcoming slide; `presented`: a Present was made for it (a slide
    /// whose present failed is not counted as shown).
    fn done_one(&mut self, presented: bool) {
        self.next += 1;
        if presented {
            self.shown += 1;
        }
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
    /// Wait it out (at most [`SPIN_WITHIN`], outside the presenting lock), then record and show.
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

/// Which of `dlssfg`'s `generated[k]` a slide is written into: `made` many exist (the slide cap when N's
/// pictures were made), late slides reuse them in turn (lists on one queue run in order, so the earlier use
/// is done) (pure; tested).
fn slide_index(shown: usize, made: u8) -> u8 {
    (shown % usize::from(made.max(1))) as u8
}

fn ema(old: Option<Duration>, sample: Duration) -> Duration {
    let sample = sample.clamp(INTERVAL_MIN, INTERVAL_MAX);
    match old {
        None => sample,
        Some(old) => Duration::from_secs_f64(old.as_secs_f64() * (1.0 - FOLLOW) + sample.as_secs_f64() * FOLLOW),
    }
}

/// A fence value reached on the card: `completed` read from the fence (`u64::MAX`: the device is gone, never
/// reached) (pure; tested).
fn reached(completed: u64, value: u64) -> bool {
    completed != u64::MAX && completed >= value
}

/// N+1's copy (or any `Sent`) has finished on the card, not only been signalled.
fn done_on_card(host: &Host, ready: Sent) -> bool {
    // SAFETY: a host queue's live fence.
    let completed = unsafe { host.queue_fence(ready.queue).GetCompletedValue() };
    reached(completed, ready.value)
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

/// Waits on the swap chain's frame-latency waitable object, at most `ms` ([`WAITABLE_MS`] or [`PLACE_MS`]).
fn wait_waitable(object: Option<HANDLE>, ms: u32) -> Waited {
    let Some(object) = object.filter(|h| !h.is_invalid()) else { return Waited::Ready };
    // SAFETY: a waitable object handle we hold open (our duplicate, `duplicate`), the swap chain's while its
    // presenter or the presenting lock is held (`wait_place`), or a test's event.
    let status = unsafe { windows::Win32::System::Threading::WaitForSingleObject(object, ms) };
    waited_from(status)
}

/// With VSync, before each Present on a chain with the waitable object: waits until fewer pictures than its frame
/// latency are queued ahead of the screen, [`PLACE_MS`] at most; whether that came. The caller holds what keeps
/// the chain. (Such a chain's Present never waits by itself, and each one made without its place stays in the queue
/// for good: given up after 2 ms, the queue grew past any latency.)
pub(crate) fn wait_place(host: &Host) -> bool {
    wait_waitable(waitable(host), PLACE_MS) == Waited::Ready
}

/// The swap chain's frame-latency waitable object (`Host::frame_latency_waitable`): only valid until the
/// chain is made again, so it is duplicated under the presenting lock and the duplicate is waited on outside it.
fn waitable(host: &Host) -> Option<HANDLE> {
    host.frame_latency_waitable()
}

/// A duplicate of `h` that this side owns (closed by [`close_handle`]); None when it cannot be made.
fn duplicate(h: HANDLE) -> Option<HANDLE> {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut own: windows_sys::Win32::Foundation::HANDLE = std::ptr::null_mut();
    // SAFETY: the process pseudo handle; `h` is the swap chain's open waitable object (the presenting lock is
    // held by the caller); the duplicate is ours until `close_handle`.
    let ok = unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(process, h.0, process, &raw mut own, 0, 0, DUPLICATE_SAME_ACCESS)
    };
    (ok != 0 && !own.is_null()).then_some(HANDLE(own))
}

fn close_handle(h: HANDLE) {
    // SAFETY: our own duplicate, closed once.
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(h) };
}

/// The display as the spacing clock needs it: the rate of the screen the window is on (kept by `outputrate`
/// until the window or the screen changes; where that is not known the primary screen's, read once), tearing
/// read once, VSync as it stands.
fn display() -> Display {
    static PRIMARY: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    static TEARING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let vsync = crate::host::vsync_requested();
    let hwnd = crate::host::presentation_hwnd() as usize;
    let own = if hwnd == 0 { None } else { crate::outputrate::exact_refresh(hwnd) };
    let refresh_hz = own.map_or_else(
        || *PRIMARY.get_or_init(|| crate::hwinfo::detect().display.map_or(0, |d| d.refresh_hz) as f32),
        |r| hz_of(r, vsync),
    );
    let tearing = *TEARING.get_or_init(tearing_supported);
    // (VRR is not readable through DXGI; the tearing support stands in for it.)
    Display { refresh_hz, vrr: tearing && !vsync, vsync, tearing: tearing && !vsync }
}

/// The screen's rate for the grid (pure; tested): with VSync the true one, as each picture is shown for whole
/// refreshes of it (59.94 taken for 60 plans more pictures than are shown; `clock::counted_hz` keeps the slide of
/// a cap at half of it); without, whole Hz, as the primary screen's is read.
fn hz_of(r: crate::outputrate::Refresh, vsync: bool) -> f32 {
    let hz = r.num as f32 / r.den as f32;
    if vsync { hz } else { hz.round() }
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
    /// Slides with N+1's motion not made (N shown again in their place).
    next_not_made: u64,
    /// Slides recorded by path ([`SlidePath`]): along N+1's motion (mode 0), along N's own because N+1's copy was not
    /// recorded yet, because it was not done on the card yet.
    paths: [u64; 3],
    /// N+1's picture held for the early-N+1 rule.
    kept_held: u64,
    /// The grid moved onto N's run on the card / gave up waiting for it.
    anchor_moved: u64,
    anchor_gave_up: u64,
    /// Slides sent in fence mode.
    frac_slides: u64,
    /// Slides sent on the card grid (behind their gates, `cardgrid`).
    card_slides: u64,
    /// How long after its Present call each N's list was seen run on the card (µs), to the end even past N+1.
    card_lag_us: Vec<u32>,
    /// Latency (1023 aux 1): the title's present to N's list run on the card (µs), and the title's wait for
    /// `dlssfg`'s presenting lock, which the pacer holds through its Present calls (µs; over [`BLOCKED`]).
    title_lag_us: Vec<u32>,
    title_wait_us: Vec<u32>,
    title_waits_long: u64,
    /// N's list not yet run on the card when N+1 came.
    pending_at_next: u64,
    /// Frames planned with no slide while the slide passes were still being built ([`passes_warm`]).
    warming: u64,
    /// The picture ring (1022 aux 3): frames queued behind an earlier one's slides, slides let go because their
    /// pictures were made again, presents that waited for a gate first, title presents that went another way
    /// with slides still queued (those let go).
    ring_queued: u64,
    ring_lost: u64,
    ring_gate_waits: u64,
    ring_let_go: u64,
    /// 1022 aux 4 (the ring's safety line): title presents queued behind a frame still to send its own picture
    /// ([`ring_queues`]), the swap chain's presentation mode at the window's end
    /// (`PresentingMv::presentation_mode`: 0 not read, 1 composed, 2 overlay, 3 none, 4 composition failure).
    ring_kept_waits: u64,
    mode: u8,
    /// 1022 aux 5 (the catch-up, `CMAC_AMD_MUDVISION_CATCHUP`): own pictures held by it (once per frame), the longest
    /// such hold (µs), slides let go by its late rule (also in `dropped_early`), own pictures let go at N+1 while
    /// held by it.
    catchup_held: u64,
    catchup_hold_max_us: u32,
    late_dropped: u64,
    catchup_kept_lost: u64,
}

/// The lines of one window: 1006, 1009, 1010, 1019's `p`, 1022 (`pace`) and 1023 (`anchor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lines {
    slides: [u64; 4],
    present: [u64; 4],
    spacing: [u64; 4],
    guard: [u64; 4],
    pace: [u64; 4],
    /// 1023 (`anchor`): card lag p50, p95, pending at N+1, warming.
    anchor: [u64; 4],
    /// 1023 aux 1 (latency): the title's present to N on the card p50, p95, the title's lock wait p95, long waits.
    latency: [u64; 4],
    /// 1022 aux 3 (the picture ring): queued, lost, gate waits, let go.
    ring: [u64; 4],
    /// 1022 aux 4 (the ring's safety): presentation mode, title presents queued behind an own picture, gates let go by
    /// the watchdog (filled in by `say`), the ring on.
    safety: [u64; 4],
    /// 1022 aux 5 (the catch-up): own pictures held, the longest hold µs, late slides let go, own pictures lost.
    catchup: [u64; 4],
}

impl Window {
    /// One of our presents: how long the call took, and the gap since the one before.
    fn present(&mut self, took: Duration, hold: Option<Duration>) {
        self.present_us.push(micros(took));
        if took > BLOCKED {
            self.blocked += 1;
        }
        self.hold(hold);
    }

    fn hold(&mut self, hold: Option<Duration>) {
        if let Some(hold) = hold {
            self.hold_max_us = self.hold_max_us.max(micros(hold));
        }
    }

    /// A slide shown (made): its step against the planned step, and its record time against its record point.
    fn slide(&mut self, step_err: Option<Duration>, content_err: Duration) {
        self.shown += 1;
        if let Some(e) = step_err {
            self.step_err_us.push(micros(e));
        }
        self.content_err_us.push(micros(content_err));
    }

    /// The window's lines, and a fresh window; none when no title frame was seen. `frac_timeouts`: the fence
    /// guard's, since the last window.
    fn take(&mut self, cfg: &switches::Config, frac_timeouts: u64) -> Option<Lines> {
        let mut w = std::mem::take(self);
        if w.frames == 0 {
            return None;
        }
        let present_p99 = events::percentiles(&mut w.present_us)[3];
        let step_p99 = events::percentiles(&mut w.step_err_us)[3];
        let content_p99 = events::percentiles(&mut w.content_err_us)[3];
        let lag = events::percentiles(&mut w.card_lag_us);
        let title_lag = events::percentiles(&mut w.title_lag_us);
        let title_wait = events::percentiles(&mut w.title_wait_us);
        Some(Lines {
            slides: [w.shown, w.dropped_early, w.added_late, w.skipped_gate],
            present: [u64::from(present_p99), w.blocked, u64::from(cfg.buffers), u64::from(cfg.latency)],
            spacing: [u64::from(step_p99), u64::from(content_p99), u64::from(w.hold_max_us), w.frames],
            guard: [frac_timeouts, w.waitable_timeouts, 0, 0],
            pace: [w.kept_held, w.anchor_moved, w.anchor_gave_up, w.frac_slides + w.card_slides],
            anchor: [u64::from(lag[1]), u64::from(lag[2]), w.pending_at_next, w.warming],
            latency: [u64::from(title_lag[1]), u64::from(title_lag[2]), u64::from(title_wait[2]), w.title_waits_long],
            ring: [w.ring_queued, w.ring_lost, w.ring_gate_waits, w.ring_let_go],
            safety: [u64::from(w.mode), w.ring_kept_waits, 0, u64::from(ring_on())],
            catchup: [w.catchup_held, u64::from(w.catchup_hold_max_us), w.late_dropped, w.catchup_kept_lost],
        })
    }
}

/// 1021 `mudvision_slide1` over a window (pure; tested): slide 1's counts since the last window (made with
/// N+1's camera, made as a plain gap frame, of those camera mode asked but fell back, not made) with the
/// N+1-motion slides not made added to the last. None when nothing happened.
/// 1021 aux [`PATHS_LINE`] over a window (pure; tested): the slides by path and the frames. None when no slide was recorded.
fn paths_line(paths: [u64; 3], frames: u64) -> Option<[u64; 4]> {
    (paths.iter().sum::<u64>() > 0).then_some([paths[0], paths[1], paths[2], frames])
}

fn slide1_line(now: [u64; 4], said: [u64; 4], next_not_made: u64) -> Option<[u64; 4]> {
    let mut d: [u64; 4] = std::array::from_fn(|i| now[i].saturating_sub(said[i]));
    d[3] += next_not_made;
    d.iter().any(|&v| v != 0).then_some(d)
}

/// Shadows follow their caster (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`): slides along N+1's motion that read N's
/// follow field, since the start; and the counts as last said ([fields, gap slides, N+1 slides]).
static FOLLOW_COUNTS: Mutex<[u64; 4]> = Mutex::new([0; 4]);
/// 1012 `mudvision_shadow`'s aux for the follow line: [follow fields made (one per frame), slides along N's own
/// motion that read one, slides along N+1's motion that read one, frames] (the black box's
/// `detect::mudvision::SHADOW_FOLLOW`).
const SHADOW_FOLLOW: u16 = 1;

/// The follow line since the last one (pure; tested): `now` and `said` as [fields, gap slides, N+1 slides].
fn follow_delta(now: [u64; 3], said: [u64; 3]) -> Option<[u64; 3]> {
    let d: [u64; 3] = std::array::from_fn(|i| now[i].saturating_sub(said[i]));
    d.iter().any(|&v| v != 0).then_some(d)
}

fn follow_line() -> Option<[u64; 3]> {
    let [fields, gap] = crate::gdfg::gapframe::mudvision_follow_counts();
    let mut f = FOLLOW_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    // (f: [N+1 slides, said fields, said gap slides, said N+1 slides].)
    let now = [fields, gap, f[0]];
    let d = follow_delta(now, [f[1], f[2], f[3]]);
    f[1] = now[0];
    f[2] = now[1];
    f[3] = now[2];
    d
}

/// 1012 aux for the backward checks' line (`CMAC_AMD_MUDVISION_BACK`, `super::back`): [masks made (one per frame),
/// slides along N's own motion that read one, slides along N+1's motion that read one, frames].
const SHADOW_BACK: u16 = 2;
/// The backward checks' counts as last said ([masks, N+1 slides, gap slides]).
static BACK_SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);

fn back_line() -> Option<[u64; 3]> {
    let now = super::back::counts();
    let mut said = BACK_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let d = follow_delta(now, *said);
    *said = now;
    d
}

/// 1016's `aux` for the card's cut line (the black box's `detect::mudvision::GATES_CARD_CUTS`): [cut verdicts read
/// back, cuts among them (slide 2 shown as N), mode-0 slides with EDGEMOTION, frames]. Not the gates' line (aux 0).
const GATES_CARD_CUTS: u16 = 1;

/// The card cut line's counts as last said.
static CUTS_SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);

fn card_cut_line() -> Option<[u64; 3]> {
    let now = super::slide::cut_counts();
    let mut said = CUTS_SAID.lock().unwrap_or_else(|e| e.into_inner());
    // (The same three-count delta as the follow line's.)
    let d = follow_delta(now, *said);
    *said = now;
    d
}

/// The cut verdicts not read since the last card cut line (`slide::cut_unread`), taken only when the line is said.
static CUTS_UNREAD_SAID: Mutex<u64> = Mutex::new(0);

fn card_cut_unread() -> u64 {
    let now = super::slide::cut_unread();
    let mut said = CUTS_UNREAD_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let d = now.saturating_sub(*said);
    *said = now;
    d
}

/// 1012 aux for the gap-ahead rules' line (`CMAC_AMD_MUDVISION_GAPAHEAD`, `super::gapahead`): [gap slides the edge
/// passes made with any rule, with the reactive pull, with the point read, frames].
const SHADOW_GAPAHEAD: u16 = 3;
/// The gap-ahead counts as last said ([rules, react, point]).
static GAPAHEAD_SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);

fn gapahead_line() -> Option<[u64; 3]> {
    let now = super::gapahead::counts();
    let mut said = GAPAHEAD_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let d = follow_delta(now, *said);
    *said = now;
    d
}

/// Slide 1's even mode (`CMAC_AMD_MUDVISION_SLIDE1=even`): its counts as last said.
static EVEN_SAID: Mutex<[u64; 4]> = Mutex::new([0; 4]);

/// 1021 aux [`super::slide1::EVEN_LINE`] since the last one: [uneven with N+1's camera, uneven made as the gap frame, steady,
/// N+1's camera known]. None when nothing happened (gap and camera mode: never).
fn even_line() -> Option<[u64; 4]> {
    let now = super::slide1::even_counts();
    let mut said = EVEN_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let d = slide1_line(now, *said, 0);
    *said = now;
    d
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

fn abs_diff(a: Instant, b: Instant) -> Duration {
    if a >= b { a - b } else { b - a }
}

/// N's list of ours (its kept picture) as our fence will show it run: the grid's anchor.
struct Anchor {
    fence: ID3D12Fence,
    value: u64,
    /// The CPU time of N's Present call (the grid's provisional anchor).
    since: Instant,
}

/// What the anchor says at `now` (pure; tested).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnchorSays {
    /// Not run yet: look again soon.
    Pending,
    /// Run: the grid moves to `now` when that is past the provisional anchor by more than [`ANCHOR_SLACK`].
    Ran(Option<Instant>),
    /// Waited until the first record point ([`anchor_most`]; or the device is gone): the provisional anchor stays.
    GaveUp,
}

fn anchor_says(completed: u64, value: u64, since: Instant, now: Instant, most: Duration) -> AnchorSays {
    if completed == u64::MAX {
        return AnchorSays::GaveUp;
    }
    if completed >= value {
        return AnchorSays::Ran((now > since + ANCHOR_SLACK).then_some(now));
    }
    if now.saturating_duration_since(since) >= most { AnchorSays::GaveUp } else { AnchorSays::Pending }
}

/// How long the anchor may be waited for (pure; tested): until the provisional grid's first record point
/// (`first_record_at`), and never past one real interval. Never longer: a pending anchor must not hold a due slide.
///
/// (Holding every slide while N's list has not run drops most slides when the card runs a frame behind: they
/// are all let go at N+1. The provisional grid on N's Present call is kept unless the card runs N in time.)
fn anchor_most(since: Instant, first_record_at: Option<Instant>, interval: Duration) -> Duration {
    first_record_at.map_or(Duration::ZERO, |at| at.saturating_duration_since(since).min(interval))
}

/// N's list run on the card, measured for 1023 whether or not the anchor still waits for it.
struct Lag {
    n: FrameId,
    fence: ID3D12Fence,
    value: u64,
    since: Instant,
    /// The title's present of N (1023 aux 1's latency starts there).
    title: Option<Instant>,
}

/// The most lags looked at (the card is never this many frames behind).
const LAGS: usize = 8;

/// The lags whose lists have run by `completed(fence, value)` are taken out as their lag at `now` (pure in the
/// fence read; tested through [`lag_done`]).
fn lag_done(completed: u64, value: u64) -> bool {
    completed == u64::MAX || completed >= value
}

/// The lags' turn: each list seen run is counted (its lag since its Present call), a removed device ends them.
fn lag_turn(s: &mut State, now: Instant) {
    let window = &mut s.window;
    s.lags.retain(|l| {
        // SAFETY: our live fence.
        let completed = unsafe { l.fence.GetCompletedValue() };
        if !lag_done(completed, l.value) {
            return true;
        }
        if completed != u64::MAX {
            window.card_lag_us.push(micros(now.saturating_duration_since(l.since)));
            if let Some(t) = l.title {
                window.title_lag_us.push(micros(now.saturating_duration_since(t)));
            }
        }
        false
    });
}

/// This N, as the pacer works through it.
struct Frame {
    n: FrameId,
    /// N's GDFG stash id (for the cut pass and the stash read).
    stash_game: u64,
    /// N's own picture still to show.
    kept_pending: bool,
    /// The kept picture was held for the early-N+1 rule (counted once).
    held: bool,
    /// Known once N is shown; None also once N+1 came (N closed: nothing of N is shown after it).
    times: Option<FrameTimes>,
    sched: Sched,
    /// How many slide pictures `dlssfg` made for N (the slide cap at the title's present).
    made: u8,
    /// The gates let N's slides through.
    open: bool,
    /// Until N's list is seen run on the card.
    anchor: Option<Anchor>,
    /// N's slides go on the card's grid (`cardgrid`, decided when they are planned).
    card: bool,
    /// Our fence's value once N's own list has run (the card grid's anchor), once N is shown.
    kept_value: Option<u64>,
    /// When the title presented N (the catch-up's "ready", with the last picture let go).
    arrived: Instant,
    /// N's grid step (its first slide's distance from N), once its slides are planned.
    step: Option<Duration>,
    /// N's own picture was held by the catch-up (counted once).
    caught: bool,
}

/// The card grid could not run (no gate fence, a wait refused, no thread): the processor's grid for the rest of
/// the run.
static CARD_BROKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `cardgrid` could not start its thread.
pub(crate) fn gate_broken() {
    CARD_BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
    super::cardgrid::reset();
}

/// Whether N's slides go on the card's grid (pure; tested): asked for, a present queue of ours with the slides on
/// it, enough back buffers for the presents queued ahead, and it has not broken.
fn card_grid_for(cfg: &switches::Config, has_queue: bool, buffers: u32, made: u8, broken: bool) -> bool {
    cfg.grid == switches::Grid::Card
        && cfg.queue == switches::SlideQueue::Present
        && has_queue
        && !broken
        && super::cardgrid::buffers_enough(buffers, made)
}

/// The picture ring is asked for and may run here: RING under the master (with the card grid), a full memory level
/// (a reduced one, 8 GB cards: off, as 2 deep loses slides and 3 sets are ~330 MB at 4K) and none of the parts that
/// keep per-frame things outside the ring (SHADOW, REFLECT, FILL). Fixed for the run once the level is decided.
pub(crate) fn ring_wanted() -> bool {
    let cfg = switches::config();
    // (QUEUE=present only: a slide made on the graphics queue waits for our last list on one fence, which the
    // ring's split, `dlssfg::MvSplit`, gives two.)
    cfg.ring
        && cfg.queue == switches::SlideQueue::Present
        && !cfg.shadow
        && !cfg.reflect
        && !cfg.fill
        && super::memory::current() == Some(super::memory::Level::Full)
}

/// The picture ring runs now: Mud-Vision on, [`ring_wanted`], the card grid not broken, N+1's copies 3 deep.
pub(crate) fn ring_on() -> bool {
    switches::on()
        && ring_wanted()
        && !CARD_BROKEN.load(std::sync::atomic::Ordering::Relaxed)
        && super::inputs::ring_safe()
}

/// `dlssfg` makes frame `n`'s pictures again for a newer frame: nothing more of `n` is sent (counted lost).
pub(crate) fn ring_reused(n: FrameId) {
    state(|s| {
        if let Some(f) = s.frame.as_mut().filter(|f| f.n == n) {
            let lost = u64::from(f.sched.drop_rest()) + if f.kept_pending { u64::from(f.made) } else { 0 };
            s.window.ring_lost += lost;
            s.window.dropped_early += lost;
            close(f);
        }
        let mut lost = 0;
        s.later.retain(|f| {
            if f.n == n {
                lost += u64::from(f.made);
            }
            f.n != n
        });
        s.window.ring_lost += lost;
        s.window.dropped_early += lost;
        advance(s);
    });
}

/// N has nothing more to send: its own picture shown and its slides sent (or let go) (pure; tested).
fn frame_done(f: &Frame) -> bool {
    !f.kept_pending && f.sched.upcoming().is_none()
}

/// With the picture ring, a title present's frame waits its turn (pure; tested): frames are queued already, or the
/// frame the pacer works on still has a present to send, its own picture included. (Queueing only behind
/// slides still to send lets N+1's own picture go unseen: with the card ~31-33 ms behind the title it waits for N's
/// last gate, and the title's present of N+2 comes before that, so every other frame was lost.)
fn ring_queues(later_queued: bool, current: Option<&Frame>) -> bool {
    later_queued || current.is_some_and(|f| !frame_done(f) && (f.card || f.kept_pending))
}

/// The next frame of the ring takes its turn once the one before is done.
fn advance(s: &mut State) {
    if s.later.is_empty() || s.frame.as_ref().is_some_and(|f| !frame_done(f)) {
        return;
    }
    s.frame = s.later.pop_front();
}

/// A title present went another way with frames still queued: everything not yet sent is let go (as `catch_up`
/// without the ring), so nothing of an earlier frame reaches the screen after the title's own picture.
fn let_go_all(s: &mut State) {
    let mut lost = 0;
    if let Some(f) = s.frame.as_mut() {
        lost += u64::from(f.sched.drop_rest());
        close(f);
    }
    for f in s.later.drain(..) {
        lost += u64::from(f.made);
    }
    if lost != 0 {
        s.window.ring_let_go += 1;
    }
    s.window.dropped_early += lost;
}

/// A fence-mode slide sent, its fence not signalled yet.
#[derive(Clone, Copy, Debug)]
struct Armed {
    value: u64,
    /// The record point: the fence is signalled here.
    signal_at: Instant,
    target: Instant,
    made: bool,
}

#[derive(Default)]
struct State {
    frame: Option<Frame>,
    interval: Option<Duration>,
    last_title: Option<Instant>,
    /// Our last present (CPU, entered) and, for a slide, the time it was let go (record mode: its Present;
    /// fence mode: its fence signal) with its target.
    last_present: Option<Instant>,
    last_slide: Option<(Instant, Instant)>,
    /// The waitable wait for the next present was made ([`wait_outside`]).
    waited: bool,
    armed: Option<Armed>,
    window: Window,
    said: Option<Instant>,
    slide1_said: [u64; 4],
    /// N's lists not yet seen run on the card, for 1023 (at most [`LAGS`]).
    lags: Vec<Lag>,
    /// The picture ring ([`ring_on`]): frames the title presented whose turn comes once the frame before has sent
    /// its slides, oldest first.
    later: std::collections::VecDeque<Frame>,
    /// A title present began ([`Side::catch_up`]) and Mud-Vision has not taken its frame ([`Side::at_title_present`]).
    /// Seen by the pacer, that present went another way (its picture shown or presented by the title's thread): the
    /// slides still queued are let go, as without the ring.
    title_pending: bool,
    /// The pacer waits for a gate before its next present (counted once per present).
    gate_waiting: bool,
    /// When the presentation mode was read last ([`MODE_EVERY`]).
    mode_read: Option<Instant>,
    /// The catch-up's view of the last frame shown ([`catchup_last`]).
    pace: Option<PaceLast>,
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
    /// N+1's motion has finished on the card.
    uses_next: bool,
    index: u8,
    /// The shadow maps' copy has finished on the card.
    shadow_waited: bool,
    /// Which path the slide takes, and why ([`slide_path`]).
    path: SlidePath,
}

/// Which pass draws a slide (1021 aux [`PATHS_LINE`]): mode 0 along N+1's motion (`slide::record`), or the gap path along
/// N's own (`slide1::record`) because N+1's motion copy was not recorded yet, or recorded but not done on the card yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlidePath {
    Next = 0,
    NoCopy = 1,
    NotDone = 2,
}

/// 1021's `aux` for the paths line (the black box's `detect::mudvision::SLIDE1_PATHS`): [N+1's motion, N's own with no
/// copy of N+1's yet, N's own with N+1's copy not done on the card, frames] over the window.
pub(crate) const PATHS_LINE: u16 = 2;

/// The path for a slide (pure; tested): whether N+1's copy is recorded, and whether it is done on the card.
fn slide_path(copied: bool, done: bool) -> SlidePath {
    match (copied, done) {
        (false, _) => SlidePath::NoCopy,
        (true, false) => SlidePath::NotDone,
        (true, true) => SlidePath::Next,
    }
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

fn set_current(c: Option<Current>) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = c;
}

fn current() -> Option<Current> {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// Whether the last [`record_slide`] on this thread made its slide (None: it did not run).
    static MADE: Cell<Option<bool>> = const { Cell::new(None) };
    /// What the pacer waits for outside the presenting lock before its next turn ([`wait_outside`]).
    static OUTSIDE: RefCell<Option<Outside>> = const { RefCell::new(None) };
}

/// A wait the pacer makes outside `dlssfg`'s presenting lock.
#[derive(Debug)]
struct Outside {
    /// Spin to this record point first.
    until: Option<Instant>,
    /// Then wait on this waitable object (our duplicate, closed after).
    waitable: Option<HANDLE>,
    /// The waitable wait for the next present is done after this.
    marks_waited: bool,
}

/// The pacer (in `dlssfg`) asks this after [`tick`]: true when it must let go of its presenting lock and call
/// [`wait_outside`] before its next turn.
pub(crate) fn wants_outside() -> bool {
    OUTSIDE.with(|o| o.borrow().is_some())
}

/// The pacer's wait outside its presenting lock: the spin to the record point, then the frame-latency waitable
/// (2 ms at most, a timeout counted). Never holds a lock while it waits.
pub(crate) fn wait_outside() {
    let Some(o) = OUTSIDE.with(|o| o.borrow_mut().take()) else { return };
    if let Some(at) = o.until {
        clock::wait_until(at);
    }
    let mut timed_out = false;
    if let Some(h) = o.waitable {
        timed_out = wait_waitable(Some(h), WAITABLE_MS) != Waited::Ready;
        close_handle(h);
    }
    state(|s| {
        if timed_out {
            s.window.waitable_timeouts += 1;
        }
        if o.marks_waited {
            s.waited = true;
        }
    });
}

fn ask_outside(o: Outside) {
    OUTSIDE.with(|slot| {
        if let Some(old) = slot.borrow_mut().replace(o)
            && let Some(h) = old.waitable
        {
            close_handle(h);
        }
    });
}

/// May a present be made now? `until`: a record point still to spin to. The spin and the waitable wait (once
/// per present) are asked of the pacer outside its lock ([`wait_outside`]); false until they are done.
fn ready_to_present(host: &Host, until: Option<Instant>) -> bool {
    let mut need_wait = !state(|s| s.waited);
    // (With VSync: here, under the lock, as the Present of a plain chain would wait. The title's next present waits
    // behind it only while the queue is full, so a title faster than the screen is held to it as always.)
    if need_wait && crate::host::vsync_requested() {
        let in_time = wait_place(host);
        state(|s| {
            s.waited = true;
            s.window.waitable_timeouts += u64::from(!in_time);
        });
        need_wait = false;
    }
    let handle = if need_wait { waitable(host).filter(|h| !h.is_invalid()).and_then(duplicate) } else { None };
    if until.is_none() && handle.is_none() {
        if need_wait {
            // (No waitable object: nothing to wait on.)
            state(|s| s.waited = true);
        }
        return true;
    }
    ask_outside(Outside { until, waitable: handle, marks_waited: need_wait });
    false
}

/// Fence mode's CPU fence (`CMAC_AMD_MUDVISION_FRAC=fence`): the last value handed out, the one armed (value,
/// the guard's deadline), and the guard's timeouts.
struct FracFence {
    fence: ID3D12Fence,
    sent: u64,
    armed: Option<(u64, Instant)>,
    timeouts: u64,
}

static FRAC: Mutex<Option<FracFence>> = Mutex::new(None);
/// Fence mode could not run (no fence, a wait refused): record mode for the rest of the run.
static FRAC_BROKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn frac<R>(f: impl FnOnce(&mut Option<FracFence>) -> R) -> R {
    f(&mut FRAC.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The next value of our fence, armed with a deadline the guard keeps; the fence made (and the guard thread
/// started) the first time.
fn frac_next(host: &Host, deadline: Instant) -> Option<(ID3D12Fence, u64)> {
    let got = frac(|slot| {
        if slot.is_none() {
            use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
            // SAFETY: plain object creation on the host's device.
            let fence = unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            *slot = Some(FracFence { fence, sent: 0, armed: None, timeouts: 0 });
        }
        let f = slot.as_mut()?;
        if let Some((value, _)) = f.armed.take() {
            // (One slide at a time; one left armed is let go first.)
            // SAFETY: our fence; a CPU signal.
            let _ = unsafe { f.fence.Signal(value) };
        }
        f.sent += 1;
        f.armed = Some((f.sent, deadline));
        Some((f.fence.clone(), f.sent))
    });
    if got.is_some() {
        start_guard();
    }
    got
}

/// The armed value's deadline moves to its record point plus [`FRAC_TIMEOUT`].
fn frac_deadline(value: u64, deadline: Instant) {
    frac(|slot| {
        if let Some(f) = slot.as_mut()
            && let Some(armed) = f.armed.as_mut().filter(|a| a.0 == value)
        {
            armed.1 = deadline;
        }
    });
}

/// Signals `value` now (or whatever is armed, `None`); true if it was still armed (not the guard's already).
fn frac_release(value: Option<u64>) -> bool {
    frac(|slot| {
        let Some(f) = slot.as_mut() else { return false };
        match f.armed {
            Some((v, _)) if value.is_none_or(|want| want == v) => {
                f.armed = None;
                // SAFETY: our fence; a CPU signal.
                let _ = unsafe { f.fence.Signal(v) };
                true
            }
            _ => false,
        }
    })
}

/// The guard: what is armed past its deadline is signalled ("skip"), counted.
fn guard_turn(now: Instant) {
    frac(|slot| {
        let Some(f) = slot.as_mut() else { return };
        if let Some((v, deadline)) = f.armed
            && now >= deadline
        {
            f.armed = None;
            f.timeouts += 1;
            // SAFETY: our fence; a CPU signal.
            let _ = unsafe { f.fence.Signal(v) };
        }
    });
}

fn start_guard() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("mud-vision fence guard".into()).spawn(|| {
            loop {
                std::thread::sleep(GUARD_EVERY);
                guard_turn(Instant::now());
            }
        });
        if spawned.is_err() {
            // (Without its guard the fence could be left unsignalled: fence mode is not used.)
            FRAC_BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

fn take_frac_timeouts() -> u64 {
    frac(|slot| slot.as_mut().map_or(0, |f| std::mem::take(&mut f.timeouts)))
}

/// Plan of this N's slides, stats, waitable. Held by `dlssfg`'s `Presenting`; inert until the first
/// title present under Mud-Vision. Its state lives in this module (the pacer's [`tick`] reaches it without
/// `Presenting`'s fields); dropping the side (a chain remade, the generator changed) starts it anew.
#[derive(Default)]
pub(crate) struct Side {
    live: bool,
}

impl Drop for Side {
    fn drop(&mut self) {
        if self.live {
            let _ = frac_release(None);
            super::cardgrid::reset();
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
        // (The latest pictures: N's, just made.)
        p.use_frame(None);
        let stash_game = p.sources().map_or(0, |s| s.stash_game);
        let ring = ring_on();
        // (`dlssfg` made N's slide pictures with this cap just before: `picture_count`.)
        let made = switches::slide_cap(crate::dlssfg::asked());
        state(|s| {
            lag_turn(s, now);
            s.title_pending = false;
            // The picture ring: behind an earlier frame still sending its slides, or still waiting to send its own
            // picture, N waits its turn ([`ring_queues`]).
            let queue_it = ring && ring_queues(!s.later.is_empty(), s.frame.as_ref());
            if queue_it && s.frame.as_ref().is_some_and(|f| f.kept_pending) && s.later.is_empty() {
                s.window.ring_kept_waits += 1;
            }
            // (1023: the frame before's list still not run on the card now that N is here.)
            if let Some(old_n) = s.later.back().or(s.frame.as_ref()).map(|f| f.n)
                && s.lags.iter().any(|l| l.n == old_n)
            {
                s.window.pending_at_next += 1;
            }
            if queue_it {
                s.window.ring_queued += 1;
            } else {
                if let Some(old) = s.frame.as_mut() {
                    // (`catch_up` let these go already; a present without it lets them go here.)
                    s.window.dropped_early += u64::from(old.sched.drop_rest());
                }
                // (None queued unless the ring just went off.)
                let_go_all(s);
            }
            if let Some(last) = s.last_title {
                s.interval = Some(ema(s.interval, now - last));
            }
            s.last_title = Some(now);
            s.window.frames += 1;
            let frame = Frame {
                n,
                stash_game,
                kept_pending: true,
                held: false,
                times: None,
                sched: Sched::default(),
                made,
                open: false,
                anchor: None,
                card: false,
                kept_value: None,
                arrived: now,
                step: None,
                caught: false,
            };
            if queue_it {
                s.later.push_back(frame);
            } else {
                s.frame = Some(frame);
            }
        });
    }

    /// N+1 is here: the slides of N not yet presented are let go (`mudvision_slides.dropped_early`) and N is
    /// closed: no late slide of N and no kept picture of N after this, whether or not N+1 then
    /// goes through Mud-Vision. A fence-mode slide still armed is let go at once. Lists already sent stay.
    pub(crate) fn catch_up(&mut self) {
        if !self.live {
            return;
        }
        let _ = frac_release(None);
        // (The picture ring: N's pictures stay, so its slides stay queued unless this present goes another way.)
        let ring = ring_on();
        state(|s| {
            s.armed = None;
            if ring {
                s.title_pending = true;
                return;
            }
            if let Some(f) = s.frame.as_mut() {
                s.window.dropped_early += u64::from(f.sched.drop_rest());
                // (Held by the catch-up when N+1 came: N's own picture is let go, as at the early-N+1 hold.)
                if f.kept_pending && f.caught {
                    s.window.catchup_kept_lost += 1;
                }
                close(f);
            }
        });
        set_current(None);
    }

    /// A resize, a remade chain, a generator change (`dlssfg`'s `mv_reset`): nothing of the old N is kept.
    pub(crate) fn reset(&mut self) {
        if !self.live {
            return;
        }
        let _ = frac_release(None);
        super::cardgrid::reset();
        state(|s| {
            if let Some(f) = s.frame.as_mut() {
                s.window.dropped_early += u64::from(f.sched.drop_rest());
            }
            s.frame = None;
            for f in s.later.drain(..) {
                s.window.dropped_early += u64::from(f.made);
            }
            s.title_pending = false;
            s.gate_waiting = false;
            s.armed = None;
            s.lags.clear();
            s.last_slide = None;
            s.last_present = None;
            s.pace = None;
        });
        set_current(None);
    }
}

/// N closed: nothing more of it is shown (pure; tested).
fn close(f: &mut Frame) {
    f.sched.drop_rest();
    f.times = None;
    f.kept_pending = false;
    f.anchor = None;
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
    if mv {
        warm_early(host);
        stall(|w| w.tick(Instant::now()));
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

/// Our present through `show` (the waitable wait is made before, outside the lock), timed.
fn timed_present(show: impl FnOnce() -> Option<(Instant, i32)>) -> Option<(Instant, i32, Duration)> {
    state(|s| s.waited = false);
    let start = Instant::now();
    let Some(shown) = show() else {
        // (Nothing presented: with VSync the place waited for is the next present's.)
        state(|s| s.waited = crate::host::vsync_requested());
        return None;
    };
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

/// The time N+1's motion is (or is expected) ready on the card: now when its copy has finished there,
/// else the G-buffer end's usual time after N's display (an expectation only: each slide checks again).
fn motion_ready_at(host: &Host, n: FrameId, shown_n: Instant) -> Option<Instant> {
    let next = FrameId(n.0 + 1);
    if super::inputs::next_motion(next).is_some_and(|m| done_on_card(host, m.ready)) {
        return Some(Instant::now());
    }
    super::stamps::last_gbuf_end_us().map(|us| shown_n + Duration::from_micros(u64::from(us)))
}

/// N was shown at `shown_n`: gate and plan its slides (or count them gated).
fn plan_slides(p: &impl PresentingMv, host: &Host, shown_n: Instant) {
    let Some((n, stash_game, made, interval)) =
        state(|s| s.frame.as_ref().map(|f| (f.n, f.stash_game, f.made, s.interval)))
    else {
        return;
    };
    let Some(interval) = interval else { return };
    let d = display();
    let sim_step = super::simstep::step_of(n).unwrap_or(interval);
    let times =
        FrameTimes { shown_n, sim_step, real_interval_ema: interval, motion_ready_at: motion_ready_at(host, n, shown_n) };
    let gate = gate_for(p, n, stash_game, interval, clock::counted_hz(&d));
    let gated_open = gate == Gate::Open && made > 0;
    // (The slide passes are built off the pacer first: no slide until they are, never a compile in a present.)
    let warm = !gated_open || passes_warm(host);
    let open = gated_open && warm;
    let plan = open.then(|| clock::plan(&times, &d, made));
    let cfg = switches::config();
    let buffers = super::memory::buffers_for(super::memory::current(), cfg.buffers);
    let planned = plan.as_ref().map_or(0, |p| u8::try_from(p.targets.len()).unwrap_or(u8::MAX));
    let broken = CARD_BROKEN.load(std::sync::atomic::Ordering::Relaxed);
    let card = planned > 0 && card_grid_for(cfg, p.present_queue().is_some(), buffers, planned, broken);
    if let Some(f) = frame::ring().get_mut(n) {
        f.presented_at = Some(shown_n);
        f.shown_at = Some(shown_n);
    }
    state(|s| {
        let Some(f) = s.frame.as_mut().filter(|f| f.n == n) else { return };
        f.times = Some(times);
        f.open = open;
        f.card = card;
        f.step = plan.as_ref().and_then(|p| p.targets.first()).map(|t| t.saturating_duration_since(shown_n));
        match plan {
            Some(plan) => f.sched = Sched::from_plan(&plan),
            None if !warm => s.window.warming += 1,
            None => s.window.skipped_gate += u64::from(made.max(1)),
        }
    });
    let now = Instant::now();
    match blocked_by(gate, made, warm, planned) {
        None => stall(|w| w.planned(now)),
        Some(reason) => stall(|w| w.blocked(now, reason)),
    }
}

/// Why no slide was planned for N (pure; tested), None when slides were planned.
fn blocked_by(gate: Gate, made: u8, warm: bool, planned: u8) -> Option<Blocked> {
    if gate != Gate::Open {
        Some(Blocked::Gate(gate))
    } else if made == 0 {
        Some(Blocked::NothingMade)
    } else if !warm {
        Some(Blocked::Warming)
    } else if planned == 0 {
        Some(Blocked::NothingMade)
    } else {
        None
    }
}

/// The slide passes' warm-up: not started, being built (on a thread of its own), built, failed.
const WARM_NOT: u8 = 0;
const WARM_BUILDING: u8 = 1;
const WARM_DONE: u8 = 2;
const WARM_FAILED: u8 = 3;
static WARM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(WARM_NOT);

/// What the warm-up does next from `state` (pure; tested): (start a build now, slides may be planned).
fn warm_step(state: u8) -> (bool, bool) {
    match state {
        WARM_NOT => (true, false),
        WARM_DONE => (false, true),
        // (Failed: Mud-Vision is off by then; or no thread could be made for it, and `record` builds them.)
        WARM_FAILED => (false, true),
        _ => (false, false),
    }
}

/// True once the passes a slide records with (the gap passes of slide 1, the camera ones in camera mode, the
/// slide pass) are built. The first call starts their build on a thread of its own: the first slide used to
/// compile them inside its present, under `dlssfg`'s presenting lock (over a second, the title's own
/// present held behind it).
fn passes_warm(host: &Host) -> bool {
    use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
    let (start, ready) = warm_step(WARM.load(Acquire));
    if start && WARM.compare_exchange(WARM_NOT, WARM_BUILDING, AcqRel, Acquire).is_ok() {
        let device = host.device.clone();
        // (Camera and even mode use both: the camera passes where N+1's camera is taken, the plain ones where it is
        // not (even mode's steady frames, camera mode's fall-back). Both built here, never in a present.)
        let camera = switches::config().slide1 != switches::Slide1::Gap;
        // (2026-12-31: every independent build on a thread of its own, through Mud-Vision's shader cache. One after
        // another, compiled each start, they kept slides off for the first 60-95 s of play: the slide shader alone is
        // about 19 s of FXC on an idle CPU.)
        let spawned = std::thread::Builder::new().name("mud-vision warm".into()).spawn(move || {
            let began = Instant::now();
            let (slide_device, back_device) = (device.clone(), device.clone());
            let (gap, slide) = std::thread::scope(|s| {
                let slide = s.spawn(move || super::shadercache::scope(|| super::slide::warm(&slide_device)));
                // (BACK's passes: a build that fails leaves the slides without the mask, never off.)
                let back = s.spawn(move || super::shadercache::scope(|| super::back::warm(&back_device)));
                let gap = crate::gdfg::gapframe::mudvision_warm_all(&device, camera);
                let _ = back.join();
                (gap, slide.join().unwrap_or(false))
            });
            let ok = gap && slide;
            let (read, compiled) = super::shadercache::counts();
            tracing::info!(
                ms = began.elapsed().as_millis() as u64,
                built = ok,
                from_cache = read,
                compiled,
                "Mud-Vision: the slide passes built off the pacer (slides wait for them)"
            );
            WARM.store(if ok { WARM_DONE } else { WARM_FAILED }, Release);
        });
        if spawned.is_err() {
            // (No thread: built in the first slide's present, as before.)
            WARM.store(WARM_FAILED, Release);
        }
    }
    ready
}

/// The warm-up's state for the stall line: 0 not started, 1 building, 2 built, 3 failed.
fn warm_state() -> u8 {
    WARM.load(std::sync::atomic::Ordering::Acquire)
}

/// Starts the slide passes' build as soon as Mud-Vision is on (at the title's presents, in its menus and loading
/// screens), not at the first open gate of play (2026-12-31: started there, slides waited 60-95 s of play for it).
fn warm_early(host: &Host) {
    if WARM.load(std::sync::atomic::Ordering::Acquire) == WARM_NOT && super::memory::allowed() {
        let _ = passes_warm(host);
    }
}

/// Why no slide was planned for a frame (the stall line, 1016 aux [`GATES_STALL`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Blocked {
    /// The slide passes were still being built ([`passes_warm`]).
    Warming,
    /// A gate held ([`gates::slides_allowed`]).
    Gate(Gate),
    /// GDFG made no frame to slide for N (`made` 0).
    NothingMade,
    /// No frame reached the planner (frame generation off or not set up yet, no interval yet).
    NoFrame,
}

impl Blocked {
    /// The stall line's code (pure; tested): 1 warming, 2 nothing made, 3 no frame, 10 + the gate's `repr`.
    fn code(self) -> u64 {
        match self {
            Blocked::Warming => 1,
            Blocked::NothingMade => 2,
            Blocked::NoFrame => 3,
            Blocked::Gate(g) => 10 + g as u64,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Blocked::Warming => "the slide passes still being built (warm-up)",
            Blocked::NothingMade => "GDFG made no frame to slide for",
            Blocked::NoFrame => "no frame reached the planner (frame generation off, not set up yet, or no interval)",
            Blocked::Gate(Gate::Open) => "open",
            Blocked::Gate(Gate::CameraCut) => "gate: camera cut",
            Blocked::Gate(Gate::CameraJump) => "gate: camera jump",
            Blocked::Gate(Gate::NoVelocityPass) => "gate: no velocity pass (menu, map or loading)",
            Blocked::Gate(Gate::Paused) => "gate: paused",
            Blocked::Gate(Gate::FastReal) => "gate: real frames too fast for the refresh",
            Blocked::Gate(Gate::Remaking) => "gate: swap chain being remade",
            Blocked::Gate(Gate::Unfocused) => "gate: window not focused",
            Blocked::Gate(Gate::MemoryOff) => "gate: memory level off",
            Blocked::Gate(Gate::NoPicture) => "gate: no picture of N",
        }
    }

    /// Expected outside play (menus, loading, the window in the back): said at info, the rest as warnings.
    fn expected(self) -> bool {
        matches!(self, Blocked::NoFrame | Blocked::Gate(Gate::NoVelocityPass | Gate::Unfocused | Gate::Paused))
    }
}

/// No slide for this long while Mud-Vision is on: the stall line names why.
const STALL_AFTER: Duration = Duration::from_secs(2);
/// The same reason said again at most this often while it holds.
const STALL_AGAIN: Duration = Duration::from_secs(30);
/// 1016's `aux` for the stall line (the black box's `detect::mudvision::GATES_STALL`): the reason's code
/// ([`Blocked::code`]), ms with no slide, frames blocked, 1 when slides came again (the reason the last one held).
const GATES_STALL: u16 = 2;

/// What the stall watch says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StallSay {
    /// No slide for `for_` (frames blocked `frames`), the latest reason `reason`.
    Blocked { reason: Blocked, for_: Duration, frames: u64 },
    /// Slides planned again after `after` with no slide, the last reason `reason`.
    Again { reason: Blocked, after: Duration, frames: u64 },
}

/// The stall watch (pure; tested): fed every planner verdict and every title present.
#[derive(Debug, Default)]
struct Stall {
    since: Option<Instant>,
    reason: Option<Blocked>,
    frames: u64,
    said_at: Option<Instant>,
    said: Option<Blocked>,
    /// The planner's last verdict (planned or blocked).
    verdict_at: Option<Instant>,
}

impl Stall {
    /// Slides planned for a frame.
    fn planned(&mut self, now: Instant) -> Option<StallSay> {
        self.verdict_at = Some(now);
        let since = self.since.take()?;
        let said = self.said_at.take().is_some();
        self.said = None;
        let (reason, frames) = (self.reason.take()?, std::mem::take(&mut self.frames));
        said.then(|| StallSay::Again { reason, after: now.saturating_duration_since(since), frames })
    }

    /// No slide planned for a frame, for `reason`.
    fn blocked(&mut self, now: Instant, reason: Blocked) -> Option<StallSay> {
        self.verdict_at = Some(now);
        self.hold(now, reason)
    }

    /// At a title present: no planner verdict for [`STALL_AFTER`] counts as [`Blocked::NoFrame`].
    fn tick(&mut self, now: Instant) -> Option<StallSay> {
        match self.verdict_at {
            Some(at) if now.saturating_duration_since(at) < STALL_AFTER => None,
            _ => self.hold(now, Blocked::NoFrame),
        }
    }

    fn hold(&mut self, now: Instant, reason: Blocked) -> Option<StallSay> {
        let since = *self.since.get_or_insert(now);
        self.reason = Some(reason);
        self.frames += 1;
        let for_ = now.saturating_duration_since(since);
        if for_ < STALL_AFTER {
            return None;
        }
        let due = match (self.said_at, self.said) {
            (Some(at), Some(r)) => r != reason || now.saturating_duration_since(at) >= STALL_AGAIN,
            _ => true,
        };
        due.then(|| {
            self.said_at = Some(now);
            self.said = Some(reason);
            StallSay::Blocked { reason, for_, frames: self.frames }
        })
    }
}

static STALL: Mutex<Option<Stall>> = Mutex::new(None);

/// Feeds the stall watch and says what it says (log line and 1016 aux [`GATES_STALL`]).
fn stall(f: impl FnOnce(&mut Stall) -> Option<StallSay>) {
    let said = f(STALL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Stall::default));
    let Some(said) = said else { return };
    let warm = warm_state();
    match said {
        StallSay::Blocked { reason, for_, frames } => {
            let ms = for_.as_millis() as u64;
            if reason.expected() {
                tracing::info!(ms, frames, warm, "Mud-Vision: no slides, blocked by: {}", reason.name());
            } else {
                tracing::warn!(ms, frames, warm, "Mud-Vision: no slides, blocked by: {}", reason.name());
            }
            events::emit_note(events::GATES, GATES_STALL, [reason.code(), ms, frames, 0], reason.name());
        }
        StallSay::Again { reason, after, frames } => {
            let ms = after.as_millis() as u64;
            tracing::info!(ms, frames, warm, "Mud-Vision: slides again after a stall, last blocked by: {}", reason.name());
            events::emit_note(events::GATES, GATES_STALL, [reason.code(), ms, frames, 1], reason.name());
        }
    }
}

/// N's list was seen run on the card at `ran`: the grid moves onto it while no slide of N was shown Not gated again, nothing counted again.
fn replan(host: &Host, ran: Instant) {
    let Some((n, mut times, made, open)) = state(|s| {
        let f = s.frame.as_ref()?;
        (f.sched.shown == 0 && f.sched.late == 0).then_some((f.n, f.times?, f.made, f.open))
    }) else {
        return;
    };
    times.shown_n = ran;
    times.motion_ready_at = motion_ready_at(host, n, ran);
    let plan = open.then(|| clock::plan(&times, &display(), made));
    if let Some(f) = frame::ring().get_mut(n) {
        f.shown_at = Some(ran);
    }
    state(|s| {
        let Some(f) = s.frame.as_mut().filter(|f| f.n == n) else { return };
        f.times = Some(times);
        if let Some(plan) = plan {
            f.sched = Sched::from_plan(&plan);
        }
        s.window.anchor_moved += 1;
    });
}

/// The anchor's turn: true while N's list is not yet seen run and the provisional grid's first record point has
/// not come ([`anchor_most`]); the pacer then sleeps at most [`ANCHOR_POLL`]. It never holds a due slide.
fn anchor_turn(host: &Host, now: Instant, lead: Duration) -> bool {
    let Some((fence, value, since, most)) = state(|s| {
        let f = s.frame.as_ref()?;
        let a = f.anchor.as_ref()?;
        let interval = f.times.map_or(INTERVAL_MAX, |t| t.real_interval_ema);
        let first = f.sched.slides.first().map(|p| p.target.checked_sub(lead).unwrap_or(p.target));
        Some((a.fence.clone(), a.value, a.since, anchor_most(a.since, first, interval)))
    }) else {
        return false;
    };
    // SAFETY: our live fence.
    let completed = unsafe { fence.GetCompletedValue() };
    match anchor_says(completed, value, since, now, most) {
        AnchorSays::Pending => true,
        AnchorSays::GaveUp => {
            state(|s| {
                if let Some(f) = s.frame.as_mut() {
                    f.anchor = None;
                }
                s.window.anchor_gave_up += 1;
            });
            false
        }
        AnchorSays::Ran(moved) => {
            state(|s| {
                if let Some(f) = s.frame.as_mut() {
                    f.anchor = None;
                }
            });
            if let Some(ran) = moved {
                replan(host, ran);
            }
            false
        }
    }
}

/// The record lead: slide card cost p99 + queue start p99 (the probe's; not known here yet) + margin.
fn lead() -> Duration {
    let cost_p99 = super::slide::cost_window().map_or(0, |c| c[1]);
    clock::lead(cost_p99, 0)
}

/// Fence mode's turn: a slide sent and armed has its fence signalled at its record point (spun to outside the
/// lock). None: nothing armed.
fn frac_turn(now: Instant) -> Option<Duration> {
    let armed = state(|s| s.armed)?;
    match step_for(now, armed.signal_at) {
        Step::Sleep(w) => Some(w),
        Step::WaitThenShow(at) => {
            ask_outside(Outside { until: Some(at), waitable: None, marks_waited: false });
            Some(Duration::ZERO)
        }
        Step::ShowNow => {
            let ours = frac_release(Some(armed.value));
            let at = Instant::now();
            state(|s| {
                s.armed = None;
                let hold = s.last_slide.map(|(l, _)| at.saturating_duration_since(l));
                s.window.hold(hold);
                if armed.made {
                    let step_err = step_error(s.last_slide, at, armed.target);
                    // (Content: when the card was let go against the record point; the guard's late signal too.)
                    s.window.slide(step_err, if ours { abs_diff(at, armed.signal_at) } else { FRAC_TIMEOUT });
                }
                s.last_slide = Some((at, armed.target));
                if let Some(p) = s.pace.as_mut() {
                    p.at = Some(armed.target.max(at));
                }
            });
            Some(Duration::ZERO)
        }
    }
}

/// The gap since the last slide against the planned gap between their targets.
fn step_error(last: Option<(Instant, Instant)>, at: Instant, target: Instant) -> Option<Duration> {
    last.map(|(was, was_target)| {
        let planned = target.saturating_duration_since(was_target);
        let actual = at.saturating_duration_since(was);
        if actual > planned { actual - planned } else { planned - actual }
    })
}

/// The pacer's turn. Asks clock.rs for the next target; when a slide's record point (target − lead) has
/// come and gates::slides_allowed holds: picks slide 1 (slide1.rs) or a slide with N+1's motion
/// (inputs::next_motion done on the card), records and shows it at its target. The waitable wait (timeout
/// 2 ms, counted) and the last spin are made outside the lock ([`wants_outside`]). Returns the time to sleep.
/// None: not Mud-Vision.
pub(crate) fn tick(p: &mut impl PresentingMv, host: &Host) -> Option<std::time::Duration> {
    if !switches::on() {
        return None;
    }
    // (The swap chain's presentation mode, composed or not, for 1022 aux 4: read once a second.)
    let now0 = Instant::now();
    if state(|s| s.mode_read.is_none_or(|t| now0.saturating_duration_since(t) >= MODE_EVERY)) {
        let mode = p.presentation_mode();
        state(|s| {
            s.mode_read = Some(now0);
            s.window.mode = mode;
        });
    }
    say();
    // (A capture's frames whose lists have run are written: `CMAC_AMD_MUDVISION_CAPTURE`.)
    super::capture::poll();
    let now = Instant::now();
    state(|s| {
        lag_turn(s, now);
        // (The picture ring: a title present that went another way lets the queued slides go; then the next
        // frame's turn, once the one before is done.)
        if std::mem::take(&mut s.title_pending) {
            let_go_all(s);
        }
        advance(s);
    });
    let ring = ring_on();
    // A fence-mode slide sent: its fence is signalled at its record point, before anything else.
    if let Some(wait) = frac_turn(now) {
        return Some(wait);
    }
    let d = display();
    // N's own picture first: at once, or one minimum step after the last slide.
    if state(|s| s.frame.as_ref().is_some_and(|f| f.kept_pending)) {
        // (The picture ring: sent once every gate before it has gone; the card grid's thread wakes the pacer then.)
        if ring && gate_wait() {
            return Some(RING_LOOK);
        }
        // (The catch-up, `CMAC_AMD_MUDVISION_CATCHUP`: no sooner than a step after the last picture let go, less an
        // eighth at most; counted once per frame where it holds longer than the early-N+1 rule.)
        let catchup = switches::config().catchup;
        let released = if catchup { super::cardgrid::last_release() } else { None };
        let (hold_to, floor) = state(|s| {
            let floor = clock::kept_at(&d, s.last_slide.map(|(at, _)| at), now);
            let Some(f) = s.frame.as_mut() else { return (floor, floor) };
            let to = kept_hold_to(floor, catchup, &d, f.arrived, s.pace, released);
            if to > floor && to > now && !std::mem::replace(&mut f.caught, true) {
                s.window.catchup_held += 1;
                s.window.catchup_hold_max_us = s.window.catchup_hold_max_us.max(micros(to - now));
            }
            (to, floor)
        });
        // (1022 `kept_held` stays the early-N+1 rule's own count; the catch-up's is aux 5.)
        let floor_holds = floor > now;
        let until = match step_for(now, hold_to) {
            Step::Sleep(w) => {
                if floor_holds {
                    state(|s| count_held(s));
                }
                return Some(w);
            }
            Step::WaitThenShow(at) => {
                if floor_holds {
                    state(|s| count_held(s));
                }
                Some(at)
            }
            Step::ShowNow => None,
        };
        if !ready_to_present(host, until) {
            return Some(Duration::ZERO);
        }
        if !state(|s| s.frame.as_mut().is_some_and(|f| std::mem::take(&mut f.kept_pending))) {
            return Some(Duration::ZERO);
        }
        let kept_n = state(|s| s.frame.as_ref().map(|f| f.n));
        super::slidecap::next(kept_n, None, Some(hold_to));
        p.use_frame(kept_n);
        if let Some((entered, _hr, took)) = timed_present(|| p.show_kept(host)) {
            state(|s| {
                let hold = s.last_present.map(|l| entered.saturating_duration_since(l));
                s.window.present(took, hold);
                s.last_present = Some(entered);
                s.last_slide = None;
                s.pace = None;
            });
            plan_slides(p, host, entered);
            // N's list is behind our fence's last value: the grid moves onto its run on the card.
            // (Only with slides planned; its lag is measured for 1023 either way.)
            let (fence, value) = p.our_fence();
            let (fence, value) = (fence.clone(), value);
            // (Watched on the card in either grid: the card grid's anchor, the black box's 1010 aux 1.)
            let interval = state(|s| s.interval).unwrap_or(INTERVAL_MAX);
            super::cardgrid::watch_kept(&fence, value, entered, interval);
            state(|s| {
                let Some(f) = s.frame.as_mut() else { return };
                f.kept_value = Some(value);
                // (The catch-up's last frame: N, its own Present the last picture let go until a slide of it.)
                s.pace = f.step.map(|step| PaceLast { step, card: f.card, since: entered, at: Some(entered) });
                // (The card grid anchors on the card itself: no grid to move.)
                if !f.sched.slides.is_empty() && !f.card {
                    f.anchor = Some(Anchor { fence: fence.clone(), value, since: entered });
                }
                if s.lags.len() >= LAGS {
                    s.lags.remove(0);
                }
                let title = s.last_title;
                s.lags.push(Lag { n: f.n, fence, value, since: entered, title });
            });
        }
        return Some(Duration::ZERO);
    }
    let lead = lead();
    // N's list seen run or not: the grid moves onto it only while that is before the first record point; a
    // pending anchor only shortens the pacer's sleep, it never holds a slide (`anchor_most`).
    let anchor_pending = anchor_turn(host, now, lead);
    let cfg = switches::config();
    // Card grid (`cardgrid`): N's slides are sent at once behind their gates; no stale skip, no late slide.
    let card = state(|s| s.frame.as_ref().is_some_and(|f| f.card && f.kept_value.is_some()));
    let fence = !card
        && cfg.frac == switches::Frac::Fence
        && p.present_queue().is_some()
        && !FRAC_BROKEN.load(std::sync::atomic::Ordering::Relaxed);
    // The next slide of N, if any is due.
    let chosen = state(|s| {
        let last_let_go = s.last_slide.map(|(at, _)| at);
        let f = s.frame.as_mut()?;
        let times = f.times?;
        if !card {
            s.window.dropped_early += u64::from(f.sched.skip_stale(now, lead));
            // (The catch-up's late rule: a slide over half a step late with another after it, or past HITCH.)
            if cfg.catchup
                && let Some(step) = f.step
            {
                let hitch_end = times.shown_n + times.real_interval_ema * HITCH;
                let late = u64::from(f.sched.drop_late(now, lead, step, CATCHUP_ROOM, hitch_end));
                s.window.dropped_early += late;
                s.window.late_dropped += late;
            }
        }
        if !card && f.sched.upcoming().is_none() && cfg.late && f.sched.late < MOST_LATE {
            // (Only once N+1 is overdue; one minimum step after the last slide and past the lead.)
            let after_last = last_let_go.zip(clock::min_step(&d)).map(|(at, step)| at + step);
            let earliest = after_last.map_or(now + lead, |at| at.max(now + lead));
            if let Some((target, a)) = clock::late_slide(&times, &d, now, f.sched.shown, earliest) {
                f.sched.push_late(target, a);
                s.window.added_late += 1;
            }
        }
        match f.sched.upcoming() {
            Some(slide) => Some(Ok((f.n, times, slide, f.sched.shown, f.made))),
            None => Some(Err(clock::overdue_at(&times))),
        }
    });
    let (n, times, slide, shown, made) = match chosen {
        Some(Ok(c)) => c,
        // Nothing planned left: look again when N+1 would be overdue (a title present wakes the pacer sooner).
        Some(Err(overdue)) if cfg.late => {
            return Some(overdue.checked_duration_since(now).map_or(IDLE, |w| w.min(IDLE)).max(ANCHOR_POLL));
        }
        _ => return Some(IDLE),
    };
    // (The picture ring: each slide sent just in time, once every gate before it has gone.)
    if ring && card && gate_wait() {
        return Some(RING_LOOK);
    }
    let record_at = slide.target.checked_sub(lead).unwrap_or(slide.target);
    let send_at = if fence { record_at.checked_sub(FENCE_AHEAD).unwrap_or(record_at) } else { record_at };
    // (Card grid: sent now; its time is kept on the card by its gate.)
    let step = if card { Step::ShowNow } else { step_for(now, send_at) };
    let until = match step {
        Step::Sleep(w) => return Some(if anchor_pending { w.min(ANCHOR_POLL) } else { w }),
        Step::WaitThenShow(at) => Some(at),
        Step::ShowNow => None,
    };
    if !ready_to_present(host, until) {
        return Some(Duration::ZERO);
    }
    // The fraction for when this slide now reaches the screen (later than planned if the pacer is late).
    // (Card grid: the planned one, for its distance from N on the card.)
    let started = Instant::now();
    let let_go = if fence { record_at.max(started) } else { started };
    let display_at = (let_go + lead).max(slide.target);
    let a = if !card && display_at > slide.target { fraction(display_at, times.shown_n, times.sim_step) } else { slide.a };
    let offset = slide.target.saturating_duration_since(times.shown_n);
    let next = FrameId(n.0 + 1);
    // (N+1's motion only once its copy has finished on the card: no GPU wait behind a slide.)
    let next_copy = super::inputs::next_motion(next);
    let path = slide_path(next_copy.is_some(), next_copy.is_some_and(|m| done_on_card(host, m.ready)));
    let uses_next = path == SlidePath::Next;
    let index = slide_index(shown, made);
    let shadow_waited =
        cfg.shadow && uses_next && super::shadow::maps_for(n).is_some_and(|m| done_on_card(host, m.ready));
    // Fence mode: the present queue waits for our fence's next value before the slide's list.
    let armed = if fence {
        let deadline = record_at.max(started) + FRAC_TIMEOUT;
        let sent = frac_next(host, deadline).and_then(|(f, v)| {
            let queued = p.present_queue().is_some_and(|q| q.wait_other(&f, v).is_ok());
            if !queued {
                let _ = frac_release(Some(v));
            }
            queued.then_some(v)
        });
        if sent.is_none() {
            // (No fence, or the wait refused: record mode from here on.)
            FRAC_BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
            return Some(Duration::ZERO);
        }
        sent
    } else {
        None
    };
    // Card grid: the present queue waits for the slide's gate, let go by `cardgrid` at N's run + its offset.
    let gate = if card {
        let queued = super::cardgrid::next_gate(&host.device).and_then(|(f, v)| {
            let ok = p.present_queue().is_some_and(|q| q.wait_other(&f, v).is_ok());
            if !ok {
                super::cardgrid::release_unsent(v);
            }
            ok.then_some(v)
        });
        if queued.is_none() {
            // (No gate fence, or the wait refused: the processor's grid from the next frame on.)
            CARD_BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
            state(|s| {
                if let Some(f) = s.frame.as_mut() {
                    s.window.dropped_early += u64::from(f.sched.drop_rest());
                }
            });
            return Some(Duration::ZERO);
        }
        queued
    } else {
        None
    };
    set_current(Some(Current { n, a, uses_next, index, shadow_waited, path }));
    MADE.with(|m| m.set(None));
    // (`dlssfg` records what is staged in the list that shows the slide, into `generated[index]`.)
    crate::dlssfg::stage_slide(crate::dlssfg::SlideStage {
        record: Some(Box::new(move |list, src| record_slide(list, src, index))),
        after: None,
    });
    super::slidecap::next(Some(n), Some(index), Some(slide.target));
    p.use_frame(Some(n));
    let shown_now = timed_present(|| p.show_slide(host, index));
    set_current(None);
    let made_it = MADE.with(Cell::take).unwrap_or(false) && shown_now.is_some();
    if cfg.capture != 0 && shown_now.is_some() {
        // (The slide's list has been sent with our fence's last value behind it: a capture in it can be read.)
        let (fence, value) = p.our_fence();
        super::capture::sent(fence, value);
    }
    if let Some(v) = armed {
        if shown_now.is_some() {
            frac_deadline(v, record_at.max(started) + FRAC_TIMEOUT);
        } else {
            // (Nothing sent behind the wait: let it go at once.)
            let _ = frac_release(Some(v));
        }
    }
    // Watched on the card (either grid; the card grid's gate is let go from there), or the gate let go at once.
    let kept_value = state(|s| s.frame.as_ref().filter(|f| f.n == n).and_then(|f| f.kept_value));
    match (shown_now.is_some(), kept_value) {
        (true, Some(anchor)) => {
            let (fence, done) = p.our_fence();
            super::cardgrid::watch_slide(fence, anchor, done, offset, gate, started, times.real_interval_ema);
        }
        _ => {
            if let Some(v) = gate {
                super::cardgrid::release_unsent(v);
            }
        }
    }
    state(|s| {
        if let Some(f) = s.frame.as_mut().filter(|f| f.n == n) {
            f.sched.done_one(shown_now.is_some());
        }
        let Some((entered, _hr, took)) = shown_now else { return };
        if gate.is_some() {
            // (Card grid: its steps and content error are the card's, `cardgrid`, 1010.)
            let hold = s.last_present.map(|l| entered.saturating_duration_since(l));
            s.window.present(took, hold);
            if made_it {
                s.window.shown += 1;
            }
            s.window.card_slides += 1;
            s.last_present = Some(entered);
            s.last_slide = Some((entered, slide.target));
            return;
        }
        if let Some(v) = armed {
            // (Fence mode: the slide is let go at its fence signal, `frac_turn`; its stats are taken there.)
            s.window.present(took, None);
            s.window.frac_slides += 1;
            s.armed = Some(Armed { value: v, signal_at: record_at.max(started), target: slide.target, made: made_it });
            s.last_present = Some(entered);
            return;
        }
        let hold = s.last_present.map(|l| entered.saturating_duration_since(l));
        s.window.present(took, hold);
        if made_it {
            let step_err = step_error(s.last_slide, entered, slide.target);
            s.window.slide(step_err, abs_diff(started, record_at));
        }
        s.last_present = Some(entered);
        s.last_slide = Some((entered, slide.target));
        if let Some(p) = s.pace.as_mut() {
            p.at = Some(display_at.max(entered));
        }
    });
    Some(Duration::ZERO)
}

/// The picture ring: true while a gate sent before is still held (the next present waits; counted once per present).
fn gate_wait() -> bool {
    let held = !super::cardgrid::all_let_go();
    state(|s| {
        if held && !std::mem::replace(&mut s.gate_waiting, true) {
            s.window.ring_gate_waits += 1;
        }
        if !held {
            s.gate_waiting = false;
        }
    });
    held
}

fn count_held(s: &mut State) {
    if let Some(f) = s.frame.as_mut()
        && !std::mem::replace(&mut f.held, true)
    {
        s.window.kept_held += 1;
    }
}

/// Inside `dlssfg`'s `show(Shown::Slide(k))` list (present queue), before its copy-to-back: writes the slide
/// [`tick`] chose into `src.out` (`generated[k]`). N+1's motion when its copy has finished on the card, else
/// slide 1's path along N's own motion. False: not made; the caller shows N's kept picture instead, not
/// counted as generated (`dlssfg`) nor as shown (1006), counted as not made (1021).
pub(crate) fn record_slide(list: &ID3D12GraphicsCommandList, src: &SlideSources, k: u8) -> bool {
    let made = record_chosen(list, src, k);
    // (The shadows' follow field made in this slide is taken as sent only when the slide is made: one not made
    // is not sent, and the next slide makes the field again.)
    if switches::config().shadow_follow {
        crate::gdfg::gapframe::mudvision_follow_settle(made);
    }
    // (BACK's mask and N kept, made in this slide: as the follow field.)
    if switches::config().back {
        super::back::settle(made);
    }
    MADE.with(|m| m.set(Some(made)));
    made
}

fn record_chosen(list: &ID3D12GraphicsCommandList, src: &SlideSources, k: u8) -> bool {
    if !switches::on() {
        return false;
    }
    let Some(c) = current().filter(|c| c.index == k) else { return false };
    state(|s| s.window.paths[c.path as usize] += 1);
    if !c.uses_next {
        return super::slide1::record(list, c.n, src, c.a);
    }
    let Some(next) = super::inputs::next_motion(FrameId(c.n.0 + 1)) else {
        return super::slide1::record(list, c.n, src, c.a);
    };
    // (Without N's HUD-less picture the HUD cannot be told apart and would be moved: none made.)
    if src.hudless.is_none() {
        state(|s| s.window.next_not_made += 1);
        return false;
    }
    // (N's stash is readable only inside `with_stash`, which puts it back after: the slide is recorded there.)
    let copy = |s: &crate::gdfg::StashRead| crate::gdfg::StashRead { tex: s.tex.clone(), share: s.share, near_larger: s.near_larger, log_depth: s.log_depth };
    let made = if super::steady::flags() & super::steady::flag::NEXT != 0 {
        // (STEADY's NEXT: N+1's stash too, made on the list that copied N+1's motion (`inputs::record_copy`), so done on
        // the card with the copy `next` is; both held readable while the slide is recorded.)
        let game = super::inputs::next_stash_game(FrameId(c.n.0 + 1));
        crate::gdfg::with_stash_pair(list, src.stash_game, game, |n, e| record_next(list, src, c, &next, n.map(copy), e.map(copy)))
    } else {
        let read = |s: &crate::gdfg::StashRead| record_next(list, src, c, &next, Some(copy(s)), None);
        match crate::gdfg::with_stash(list, src.stash_game, read) {
            Some(made) => made,
            None => record_next(list, src, c, &next, None, None),
        }
    };
    if !made {
        state(|s| s.window.next_not_made += 1);
    }
    made
}

/// The frame whose G-buffer surfaces the fill reads for N's slides: N+1's, as N+1's motion (pure).
fn fill_frame(n: FrameId) -> FrameId {
    FrameId(n.0 + 1)
}

/// [`record_slide`] with N+1's motion: the slide pass (`slide::record`) with what the switches add, and the
/// capture of its inputs (`CMAC_AMD_MUDVISION_CAPTURE`). Only with N's HUD-less picture.
fn record_next(
    list: &ID3D12GraphicsCommandList,
    src: &SlideSources,
    c: Current,
    next: &super::inputs::NextMotion,
    stash: Option<crate::gdfg::StashRead>,
    next_stash: Option<crate::gdfg::StashRead>,
) -> bool {
    let cfg = switches::config();
    let Some(hudless) = src.hudless.map(|h| (h, HUDLESS_REST)) else { return false };
    // (Only where the maps' copy has finished on the card: `tick`.)
    let shadow = if c.shadow_waited { super::shadow::maps_for(c.n) } else { None };
    // (N+1's albedo and normal: the same slot as N+1's motion, finished on the card with it.)
    // (`surfaces_of_next` takes N+1's own id: `surfaces_for` would add one again.)
    let surfaces = if cfg.fill { super::fill::surfaces_of_next(fill_frame(c.n)) } else { None };
    // (No reflection layer here: the slide pass picks N+1's own layer itself, `slide::reflect_layer`.)
    let rot = if cfg.input_cam { input_turn(c.n, c.a, src.size) } else { None };
    // (Shadows follow their caster: N's follow field, made once per frame, shared with the gap path's slides.)
    // (BACK: N's backward mask, made once per frame before the follow field, which reads it; shared with the gap
    // path's slides.)
    let back = stash.as_ref().and_then(|s| super::back::mask_for(list, s, hudless, c.n.0));
    let follow = if cfg.shadow_follow {
        stash.as_ref().and_then(|s| crate::gdfg::gapframe::mudvision_follow_field(list, s, hudless, c.n.0, back.as_ref()))
    } else {
        None
    };
    let stash_tex = stash.as_ref().map(|s| s.tex.clone());
    // (STEADY's GLASS, HALO and GAPS: N's own phase-82 depth, only while an own slot holds N, its copy has finished on the card
    // (never waited for) and it is addressed as N+1's; else the stash's covered test. A bound one is leased to this
    // list until it has run (`inputs::hold_for_list`): no copy writes it while the slide waits at its gate. Counted
    // for 1008 aux 2.)
    // (Also for the cut pass, STEADY2's CUTS: it judges N's depth like with like only with N's own.)
    let own = if super::steady::flags() & super::steady::flag::OWN_DEPTH != 0 || super::steady::flags2() & super::steady::flag2::CUTS != 0 {
        let got = super::inputs::own_depth(c.n).and_then(|o| {
            if !crate::host::host().is_some_and(|h| done_on_card(h, o.ready)) {
                Err(super::inputs::OwnRefused::NotDone)
            } else if o.render != next.render {
                Err(super::inputs::OwnRefused::Size)
            } else {
                Ok(o)
            }
        });
        super::inputs::own_counted(got.as_ref().map(|_| ()).map_err(|e| *e));
        got.ok()
    } else {
        None
    };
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
            reflect: None,
            rot,
            follow: follow.as_ref(),
            n_depth: own.as_ref().map(|o| o.depth()),
            step: super::steady::step_of(c.n),
            next_stash,
            back: back.as_ref(),
            tiles: cfg.tiles,
            steady2: None,
            two_cam: super::twosided::camera_of(c.n),
        },
    };
    let made = super::slide::record(&inputs);
    // (The slide recorder's debug option, `CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`: this slide's inputs copied out. Off:
    // one atomic load.)
    if made && super::slidecap::inputs_wanted() {
        super::slidecap::inputs_path_a(&inputs);
    }
    if made && let Some(own) = own {
        super::inputs::hold_for_list(own);
    }
    if made && follow.is_some() {
        FOLLOW_COUNTS.lock().unwrap_or_else(|e| e.into_inner())[0] += 1;
    }
    if made && back.is_some() {
        super::back::count_slide(true);
    }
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

/// The turn the mouse made since N+1's camera read, eased toward N+1 by `a`, as the shader's uv offset
/// (`inputcam`); noted as applied for 1015's snap-back. None: no turn, or N's camera (its projection) unknown.
fn input_turn(n: FrameId, a: f32, size: [u32; 2]) -> Option<[f32; 2]> {
    use super::inputcam;
    let scale = frame::ring().get(n).and_then(|f| f.camera).map(|c| c.scale)?;
    let rot = inputcam::rotation_toward(FrameId(n.0 + 1), Instant::now())?;
    let uv = inputcam::uv_offset(inputcam::blend_to_next(rot, a), scale);
    inputcam::note_applied(uv, [size[0] as f32, size[1] as f32]);
    Some(uv)
}

/// Every 5 s: 1006 mudvision_slides, 1009 mudvision_present, 1010 mudvision_spacing, 1019's fence and waitable
/// timeouts, 1021 `mudvision_slide1` (slide 1's counts, not-made slides) and 1022 `mudvision_pace` (kept
/// held, anchor moved, anchor gave up, fence-mode slides) and 1023 `mudvision_anchor`. Called on each pacer turn; says nothing between
/// windows or when no title frame was seen.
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
        let slide1_now = super::slide1::counts();
        let slide1 = slide1_line(slide1_now, s.slide1_said, s.window.next_not_made);
        s.slide1_said = slide1_now;
        let paths = paths_line(s.window.paths, s.window.frames);
        let frac_timeouts = take_frac_timeouts();
        s.window.take(switches::config(), frac_timeouts).map(|l| (l, slide1, paths))
    });
    let Some((l, slide1, paths)) = lines else { return };
    let card = switches::config().grid == switches::Grid::Card;
    // 1010 aux 1: every picture of ours on the card's timeline (`cardgrid`); on the card grid it is also aux 0's.
    let (card_line, card_timeouts) = super::cardgrid::take_line();
    let mut spacing = l.spacing;
    if let Some(c) = card_line
        && card
        && spacing[0] == 0
        && spacing[1] == 0
    {
        spacing[0] = c[0];
        spacing[1] = c[1];
    }
    events::emit(events::SLIDES, 0, l.slides);
    events::emit(events::PRESENT, 0, l.present);
    events::emit(events::SPACING, 0, spacing);
    if let Some(c) = card_line {
        events::emit(events::SPACING, 1, c);
    }
    let mut guard = l.guard;
    guard[0] += card_timeouts;
    // 1007: the slides' card time (`slide::cost_window`); aux 1 = the present queue (where the slides are
    // recorded unless QUEUE=graphics; QUEUE=compute falls back to it), no queue wait measured here (0).
    if let Some([p50, p99]) = super::slide::cost_window() {
        events::emit(events::QUEUE, 1, [0, u64::from(p50), u64::from(p99), l.spacing[3]]);
    }
    if guard.iter().any(|&v| v != 0) {
        events::emit(events::GUARD, 0, guard);
    }
    if let Some(p) = slide1 {
        events::emit(events::SLIDE1, 0, p);
    }
    if let Some(p) = even_line() {
        events::emit(events::SLIDE1, super::slide1::EVEN_LINE, p);
    }
    if let Some(p) = paths {
        events::emit(events::SLIDE1, PATHS_LINE, p);
        tracing::info!(next = p[0], no_copy = p[1], not_done = p[2], frames = p[3], "Mud-Vision slide paths (5 s): N+1's motion, N's own with no N+1 copy yet, N's own with N+1's copy not done on the card");
    }
    // 1016 aux 1 (the card's own cut verdicts, `CMAC_AMD_MUDVISION_CUTS`; EDGEMOTION's slides): since the last line.
    if let Some(cl) = card_cut_line() {
        let p = [cl[0], cl[1], cl[2], l.spacing[3]];
        // (Verdicts whose list was not yet seen run when their slot came up: skipped, never waited for; in the note.)
        match card_cut_unread() {
            0 => events::emit(events::GATES, GATES_CARD_CUTS, p),
            u => events::emit_note(events::GATES, GATES_CARD_CUTS, p, &format!("unread_verdicts={u}")),
        }
    }
    if let Some([fields, gap, next]) = follow_line() {
        events::emit(events::SHADOW, SHADOW_FOLLOW, [fields, gap, next, l.spacing[3]]);
    }
    if let Some([masks, next, gap]) = back_line() {
        events::emit(events::SHADOW, SHADOW_BACK, [masks, gap, next, l.spacing[3]]);
    }
    if let Some([rules, react, point]) = gapahead_line() {
        events::emit(events::SHADOW, SHADOW_GAPAHEAD, [rules, react, point, l.spacing[3]]);
    }
    if l.pace.iter().any(|&v| v != 0) {
        // (aux 1: fence mode; 2: the card grid.)
        let aux = if card { 2 } else { u16::from(switches::config().frac == switches::Frac::Fence) };
        events::emit(events::PACE, aux, l.pace);
    }
    if l.anchor.iter().any(|&v| v != 0) {
        events::emit(events::ANCHOR, 0, l.anchor);
    }
    if l.latency.iter().any(|&v| v != 0) {
        events::emit(events::ANCHOR, ANCHOR_LATENCY, l.latency);
    }
    if l.ring.iter().any(|&v| v != 0) {
        events::emit(events::PACE, PACE_RING, l.ring);
    }
    // 1022 aux 4: the presentation mode (composed or not) with the ring's safety counts.
    let mut safety = l.safety;
    safety[2] = super::cardgrid::take_watchdog();
    if safety.iter().any(|&v| v != 0) {
        events::emit(events::PACE, PACE_SAFETY, safety);
    }
    // 1022 aux 5: the catch-up's holds and the slides its late rule let go.
    if l.catchup.iter().any(|&v| v != 0) {
        events::emit(events::PACE, PACE_CATCHUP, l.catchup);
    }
}

/// 1023's `aux` for the latency line (the black box's `detect::mudvision::ANCHOR_LATENCY`).
const ANCHOR_LATENCY: u16 = 1;

/// The title's present waited `waited` for `dlssfg`'s presenting lock (`dlssfg::present`, Mud-Vision on only):
/// the pacer holds it through its Present calls, which block while presents are queued behind the card grid's
/// gates. Counted for 1023 aux 1.
pub(crate) fn title_waited(waited: Duration) {
    if !switches::on() {
        return;
    }
    state(|s| {
        s.window.title_wait_us.push(micros(waited));
        if waited > BLOCKED {
            s.window.title_waits_long += 1;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines' `aux` numbers are the black box's (its detectors and schema text read them by these).
    #[test]
    fn the_aux_lines_are_the_black_boxs() {
        use mudskipper_blackbox::detect::mudvision as bb;
        assert_eq!(SHADOW_FOLLOW, bb::SHADOW_FOLLOW);
        assert_eq!(SHADOW_BACK, bb::SHADOW_BACK);
        assert_eq!(SHADOW_GAPAHEAD, bb::SHADOW_GAPAHEAD);
        assert_eq!(GATES_CARD_CUTS, bb::GATES_CARD_CUTS);
        assert_eq!(GATES_STALL, bb::GATES_STALL);
    }

    /// The stall line's reasons: a closed gate first, then nothing made, then the warm-up, then an empty plan.
    #[test]
    fn blocked_by_names_the_first_that_holds() {
        assert_eq!(blocked_by(Gate::Open, 1, true, 1), None);
        assert_eq!(blocked_by(Gate::Open, 1, false, 0), Some(Blocked::Warming));
        assert_eq!(blocked_by(Gate::Unfocused, 1, true, 0), Some(Blocked::Gate(Gate::Unfocused)));
        assert_eq!(blocked_by(Gate::Open, 0, true, 0), Some(Blocked::NothingMade));
        assert_eq!(blocked_by(Gate::Open, 2, true, 0), Some(Blocked::NothingMade));
    }

    /// Every reason has its own code (the black box reads them back), every gate included.
    #[test]
    fn blocked_codes_are_distinct() {
        let gates = [
            Gate::Open, Gate::CameraCut, Gate::CameraJump, Gate::NoVelocityPass, Gate::Paused, Gate::FastReal,
            Gate::Remaking, Gate::Unfocused, Gate::MemoryOff, Gate::NoPicture,
        ];
        let mut all: Vec<Blocked> = vec![Blocked::Warming, Blocked::NothingMade, Blocked::NoFrame];
        all.extend(gates.into_iter().map(Blocked::Gate));
        let mut codes: Vec<u64> = all.iter().map(|b| b.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), all.len());
        assert_eq!(Blocked::Warming.code(), mudskipper_blackbox::detect::mudvision::STALL_WARMING);
        assert!(!Blocked::Warming.expected() && Blocked::NoFrame.expected());
    }

    /// Nothing under 2 s; said at 2 s, again on a new reason or after 30 s; "again" only after a stall was said.
    #[test]
    fn the_stall_watch_says_long_stalls_only() {
        let t0 = Instant::now();
        let mut w = Stall::default();
        assert_eq!(w.blocked(t0, Blocked::Warming), None);
        assert_eq!(w.blocked(t0 + ms(1_999), Blocked::Warming), None);
        assert_eq!(
            w.blocked(t0 + ms(2_000), Blocked::Warming),
            Some(StallSay::Blocked { reason: Blocked::Warming, for_: ms(2_000), frames: 3 })
        );
        assert_eq!(w.blocked(t0 + ms(3_000), Blocked::Warming), None, "said once");
        assert!(matches!(w.blocked(t0 + ms(4_000), Blocked::Gate(Gate::Paused)), Some(StallSay::Blocked { .. })), "a new reason");
        assert_eq!(w.blocked(t0 + ms(5_000), Blocked::Gate(Gate::Paused)), None);
        assert!(w.blocked(t0 + ms(34_000), Blocked::Gate(Gate::Paused)).is_some(), "30 s on");
        assert_eq!(
            w.planned(t0 + ms(35_000)),
            Some(StallSay::Again { reason: Blocked::Gate(Gate::Paused), after: ms(35_000), frames: 7 })
        );
        // (A short stall: nothing said either way.)
        assert_eq!(w.blocked(t0 + ms(36_000), Blocked::Warming), None);
        assert_eq!(w.planned(t0 + ms(37_000)), None);
        assert_eq!(w.planned(t0 + ms(38_000)), None);
    }

    /// Title presents with no planner verdict for 2 s count as no frame; a recent verdict keeps them quiet.
    #[test]
    fn the_stall_watch_ticks_to_no_frame() {
        let t0 = Instant::now();
        let mut w = Stall::default();
        assert_eq!(w.tick(t0), None);
        assert_eq!(
            w.tick(t0 + ms(2_000)),
            Some(StallSay::Blocked { reason: Blocked::NoFrame, for_: ms(2_000), frames: 2 })
        );
        let mut w = Stall::default();
        assert_eq!(w.planned(t0), None);
        assert_eq!(w.tick(t0 + ms(1_000)), None);
        assert_eq!(w.tick(t0 + ms(1_500)), None, "the planner spoke within 2 s");
        assert_eq!(w.tick(t0 + ms(2_500)), None, "blocked from 2.5 s: not yet 2 s");
        assert!(w.tick(t0 + ms(4_500)).is_some());
    }

    /// The shadows' line says only what is new since it last spoke, and nothing when nothing is.
    #[test]
    fn the_follow_line_says_what_is_new() {
        assert_eq!(follow_delta([0, 0, 0], [0, 0, 0]), None);
        assert_eq!(follow_delta([5, 3, 2], [5, 3, 2]), None);
        assert_eq!(follow_delta([9, 3, 4], [5, 3, 2]), Some([4, 0, 2]));
        // (A count below what was said, never: nothing negative.)
        assert_eq!(follow_delta([1, 7, 0], [2, 3, 0]), Some([0, 4, 0]));
    }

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
                    s.done_one(true);
                }
                Step::ShowNow => {
                    shown.push((now, slide_index(s.shown, 3)));
                    s.done_one(true);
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
        s.done_one(true);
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
        s.done_one(true);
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
        assert_eq!(wait_waitable(None, PLACE_MS), Waited::Ready);
        // A real event never set: the wait gives up after about WAITABLE_MS.
        // SAFETY: a fresh unnamed manual-reset event, closed below.
        let event = unsafe { windows::Win32::System::Threading::CreateEventW(None, true, false, None) }.expect("event");
        let start = Instant::now();
        assert_eq!(wait_waitable(Some(event), WAITABLE_MS), Waited::TimedOut);
        assert!(start.elapsed() < Duration::from_millis(500), "bounded");
        // With VSync the place is waited out, and still not for good.
        let start = Instant::now();
        assert_eq!(wait_waitable(Some(event), PLACE_MS), Waited::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(u64::from(PLACE_MS) / 2), "more than two refreshes at 60 Hz");
        assert!(start.elapsed() < Duration::from_secs(5), "bounded");
        // SAFETY: set, then waited on: signalled.
        unsafe { windows::Win32::System::Threading::SetEvent(event) }.expect("set");
        assert_eq!(wait_waitable(Some(event), WAITABLE_MS), Waited::Ready);
        // SAFETY: ours.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    }

    #[test]
    fn window_lines() {
        let cfg = switches::config_for(|_| None, false);
        let mut w = Window::default();
        assert_eq!(w.take(&cfg, 0), None, "no title frame: nothing said");
        w.frames = 3;
        w.present(Duration::from_micros(300), None);
        w.present(Duration::from_micros(2500), Some(ms(7)));
        w.slide(Some(Duration::from_micros(200)), Duration::from_micros(50));
        w.slide(None, Duration::from_micros(90));
        w.dropped_early = 2;
        w.added_late = 1;
        w.skipped_gate = 4;
        w.waitable_timeouts = 5;
        let l = w.take(&cfg, 6).expect("lines");
        assert_eq!(l.slides, [2, 2, 1, 4]);
        assert_eq!(l.present, [2500, 1, u64::from(cfg.buffers), u64::from(cfg.latency)]);
        assert_eq!(l.spacing, [200, 90, 7000, 3]);
        assert_eq!(l.guard, [6, 5, 0, 0]);
        assert_eq!(w.frames, 0, "a fresh window");
        assert_eq!(w.take(&cfg, 0), None);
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
        assert!(!switches::measuring() && !switches::config().master);
    }

    #[test]
    fn the_stamps_end_frame_maps_onto_the_rings_ids() {
        // N = 10 just presented; the stamps moved on to their frame 5, so N is their 4.
        assert_eq!(end_frame_id(FrameId(10), 5, 4), Some(FrameId(10)));
        assert_eq!(end_frame_id(FrameId(10), 5, 2), Some(FrameId(8)));
        // Before the ring's first frame: none.
        assert_eq!(end_frame_id(FrameId(1), 10, 2), None);
    }

    /// A slide whose Present was not made moves the pacer on but is not counted as shown.
    #[test]
    fn a_slide_not_presented_is_not_counted() {
        let t0 = Instant::now();
        let mut s = Sched::from_plan(&plan_of(t0, &[4, 8, 12]));
        s.done_one(false);
        assert_eq!((s.next, s.shown), (1, 0));
        s.done_one(true);
        assert_eq!((s.next, s.shown), (2, 1));
    }

    /// The picture index follows the pictures made for N, not a cap read later.
    #[test]
    fn slide_index_follows_the_pictures_made() {
        // Two made (Reduced); the cap went up to 4 since: still within the two.
        assert_eq!((0..5).map(|i| slide_index(i, 2)).collect::<Vec<_>>(), [0, 1, 0, 1, 0]);
    }

    /// Ready on the card only once the fence reached the value; a removed device never is.
    #[test]
    fn motion_ready_only_when_reached_on_the_card() {
        assert!(!reached(4, 5), "signal sent, not run");
        assert!(reached(5, 5));
        assert!(reached(9, 5));
        assert!(!reached(u64::MAX, 5), "removed device");
    }

    /// The grid's anchor moves onto N's run on the card, or stays after a whole interval.
    #[test]
    fn the_anchor_follows_the_card() {
        let t0 = Instant::now();
        let most = ms(16);
        assert_eq!(anchor_says(3, 4, t0, t0 + ms(2), most), AnchorSays::Pending);
        assert_eq!(anchor_says(4, 4, t0, t0 + ms(8), most), AnchorSays::Ran(Some(t0 + ms(8))));
        // Run within the slack of the Present call: the grid stays.
        assert_eq!(anchor_says(4, 4, t0, t0 + Duration::from_micros(200), most), AnchorSays::Ran(None));
        assert_eq!(anchor_says(3, 4, t0, t0 + ms(16), most), AnchorSays::GaveUp);
        assert_eq!(anchor_says(u64::MAX, 4, t0, t0 + ms(1), most), AnchorSays::GaveUp);
    }

    /// N+1 closes N: no slide left, no times (so no late slide), no kept picture of N.
    #[test]
    fn catch_up_closes_the_frame() {
        let t0 = Instant::now();
        let mut f = Frame {
            n: FrameId(7),
            stash_game: 0,
            kept_pending: true,
            held: false,
            times: Some(FrameTimes {
                shown_n: t0,
                sim_step: ms(19),
                real_interval_ema: ms(19),
                motion_ready_at: None,
            }),
            sched: Sched::from_plan(&plan_of(t0, &[4, 8, 12])),
            made: 3,
            open: true,
            anchor: None,
            card: false,
            kept_value: None,
            arrived: Instant::now(),
            step: None,
            caught: false,
        };
        close(&mut f);
        assert!(!f.kept_pending);
        assert!(f.times.is_none());
        assert_eq!(f.sched.upcoming(), None);
    }

    /// The fill reads N+1's surfaces, the frame whose motion the slide uses.
    #[test]
    fn the_fill_reads_the_frame_of_the_motion() {
        let n = FrameId(41);
        assert_eq!(fill_frame(n), FrameId(n.0 + 1));
    }

    /// 1021: slide 1's counts per window, with the N+1-motion slides not made added to `not made`.
    #[test]
    fn the_slide_path_is_said_with_its_reason() {
        assert_eq!(slide_path(false, false), SlidePath::NoCopy);
        assert_eq!(slide_path(false, true), SlidePath::NoCopy, "no copy: nothing to be done");
        assert_eq!(slide_path(true, false), SlidePath::NotDone);
        assert_eq!(slide_path(true, true), SlidePath::Next);
        assert_eq!([SlidePath::Next as usize, SlidePath::NoCopy as usize, SlidePath::NotDone as usize], [0, 1, 2]);
        assert_eq!(paths_line([3, 0, 225], 230), Some([3, 0, 225, 230]));
        assert_eq!(paths_line([0, 0, 0], 230), None, "no slide recorded: nothing said");
        assert_ne!(PATHS_LINE, super::super::slide1::EVEN_LINE);
    }

    #[test]
    fn slide1_line_is_the_windows_change() {
        assert_eq!(slide1_line([5, 9, 2, 1], [3, 4, 2, 0], 2), Some([2, 5, 0, 3]));
        assert_eq!(slide1_line([5, 9, 2, 1], [5, 9, 2, 1], 0), None, "nothing happened: nothing said");
    }

    #[test]
    fn window_pace_line() {
        let cfg = switches::config_for(|_| None, false);
        let mut w = Window { frames: 1, kept_held: 2, anchor_moved: 3, anchor_gave_up: 1, frac_slides: 4, ..Window::default() };
        w.next_not_made = 9;
        let l = w.take(&cfg, 0).expect("lines");
        assert_eq!(l.pace, [2, 3, 1, 4]);
        assert_eq!(l.slides[0], 0, "not-made slides are not shown");
    }

    /// The spin and the waitable wait are asked of the pacer outside its lock, then done.
    #[test]
    fn waits_go_outside_the_lock() {
        assert!(!wants_outside());
        let at = Instant::now() + Duration::from_micros(300);
        ask_outside(Outside { until: Some(at), waitable: None, marks_waited: false });
        assert!(wants_outside());
        wait_outside();
        assert!(Instant::now() >= at);
        assert!(!wants_outside());
        // Nothing asked: returns at once.
        wait_outside();
    }

    #[test]
    fn the_card_grid_needs_its_queue_and_buffers() {
        let on = switches::config_for(|n| (n == switches::MASTER).then(|| "1".to_owned()), true);
        assert_eq!(on.grid, switches::Grid::Card);
        assert!(card_grid_for(&on, true, 12, 3, false));
        assert!(!card_grid_for(&on, false, 12, 3, false), "no present queue of ours");
        assert!(!card_grid_for(&on, true, 6, 3, false), "too few back buffers");
        assert!(card_grid_for(&on, true, 6, 1, false));
        assert!(!card_grid_for(&on, true, 12, 3, true), "broken");
        let cpu = switches::config_for(
            |n| match n {
                switches::MASTER => Some("1".to_owned()),
                switches::GRID => Some("cpu".to_owned()),
                _ => None,
            },
            true,
        );
        assert!(!card_grid_for(&cpu, true, 12, 3, false));
    }

    fn ring_frame(n: u64, kept_pending: bool, slides_left: &[u64]) -> Frame {
        let t0 = Instant::now();
        Frame {
            n: FrameId(n),
            stash_game: 0,
            kept_pending,
            held: false,
            times: None,
            sched: Sched::from_plan(&plan_of(t0, slides_left)),
            made: 3,
            open: true,
            anchor: None,
            card: true,
            kept_value: None,
            arrived: Instant::now(),
            step: None,
            caught: false,
        }
    }

    /// The picture ring: a title present queues behind a frame still to send its own picture, not only behind one
    /// still sending slides (the earlier ring let that frame go unseen and lost every other frame).
    #[test]
    fn the_ring_queues_behind_an_own_picture_still_to_send() {
        // Its own picture still to send (its slides not planned yet, so not on the card grid yet): queued.
        let mut waiting = ring_frame(5, true, &[]);
        waiting.card = false;
        assert!(ring_queues(false, Some(&waiting)));
        // Sending its slides: queued, as before.
        assert!(ring_queues(false, Some(&ring_frame(5, false, &[4, 8]))));
        // Done, or none: the title's frame goes at once; frames already queued: behind them.
        assert!(!ring_queues(false, Some(&ring_frame(5, false, &[]))));
        assert!(!ring_queues(false, None));
        assert!(ring_queues(true, None));
        // (The processor's grid, its own picture sent: not the ring's, as before.)
        let mut cpu = ring_frame(5, false, &[4]);
        cpu.card = false;
        assert!(!ring_queues(false, Some(&cpu)));
    }

    /// The picture ring: the next frame takes its turn only once the one before has nothing left to send.
    #[test]
    fn the_ring_takes_frames_in_order() {
        let mut s = State::default();
        s.frame = Some(ring_frame(5, false, &[4, 8]));
        s.later.push_back(ring_frame(6, true, &[]));
        advance(&mut s);
        assert_eq!(s.frame.as_ref().map(|f| f.n), Some(FrameId(5)), "N still sending: N+1 waits");
        let f = s.frame.as_mut().unwrap();
        f.sched.done_one(true);
        f.sched.done_one(true);
        assert!(frame_done(f));
        advance(&mut s);
        assert_eq!(s.frame.as_ref().map(|f| f.n), Some(FrameId(6)));
        assert!(s.later.is_empty());
        // (Its own picture still to show: not done.)
        assert!(!frame_done(s.frame.as_ref().unwrap()));
    }

    /// A title present that went another way lets every queued slide go: nothing of N after the title's picture.
    #[test]
    fn the_ring_lets_go_when_the_title_shows_itself() {
        let mut s = State::default();
        s.frame = Some(ring_frame(5, false, &[4, 8, 12]));
        s.later.push_back(ring_frame(6, true, &[]));
        let_go_all(&mut s);
        assert!(s.later.is_empty());
        let f = s.frame.as_ref().unwrap();
        assert!(frame_done(f) && !f.kept_pending);
        // 3 slides of N and N+1's 3.
        assert_eq!((s.window.dropped_early, s.window.ring_let_go), (6, 1));
        // Nothing queued: nothing counted.
        let mut empty = State::default();
        let_go_all(&mut empty);
        assert_eq!((empty.window.dropped_early, empty.window.ring_let_go), (0, 0));
    }

    /// The early-N+1 hold is counted once per frame.
    #[test]
    fn kept_hold_counted_once() {
        let mut s = State::default();
        s.frame = Some(Frame {
            n: FrameId(1),
            stash_game: 0,
            kept_pending: true,
            held: false,
            times: None,
            sched: Sched::default(),
            made: 2,
            open: false,
            anchor: None,
            card: false,
            kept_value: None,
            arrived: Instant::now(),
            step: None,
            caught: false,
        });
        count_held(&mut s);
        count_held(&mut s);
        assert_eq!(s.window.kept_held, 1);
    }

    #[test]
    fn step_error_against_the_planned_gap() {
        let t0 = Instant::now();
        assert_eq!(step_error(None, t0, t0), None);
        let e = step_error(Some((t0, t0)), t0 + ms(5), t0 + ms(4)).unwrap();
        assert_eq!(e, ms(1));
    }

    /// The pacer between N's Present call (`t0`) and N+1's title present (`t0 + next`), as `tick` runs it, every
    /// 0.25 ms: the anchor (N's list seen run on the card `card_lag` after `t0`), stale slides, record points. With
    /// `holds` a pending anchor holds every slide for up to one interval (the earlier rule); without, the
    /// anchor is waited for at most until the first record point and never holds a slide (`anchor_most`).
    /// Returns (planned, shown, dropped early).
    fn fly_frame(slides: u8, interval: Duration, next: Duration, card_lag: Duration, holds: bool) -> (u32, u32, u32) {
        let t0 = Instant::now();
        let d = Display { refresh_hz: 240.0, vrr: true, vsync: false, tearing: true };
        let lead = Duration::from_micros(800);
        let mut times = FrameTimes { shown_n: t0, sim_step: interval, real_interval_ema: interval, motion_ready_at: None };
        let mut sched = Sched::from_plan(&clock::plan(&times, &d, slides));
        let planned = sched.slides.len() as u32;
        let first = sched.slides.first().map(|p| p.target - lead);
        let most = if holds { interval } else { anchor_most(t0, first, interval) };
        let mut anchored = planned > 0;
        let mut dropped = 0;
        let mut now = t0;
        while now < t0 + next {
            now += Duration::from_micros(250);
            if anchored {
                let completed = u64::from(now >= t0 + card_lag);
                match anchor_says(completed, 1, t0, now, most) {
                    AnchorSays::Pending if holds => continue,
                    AnchorSays::Pending => {}
                    AnchorSays::Ran(moved) => {
                        anchored = false;
                        if let Some(ran) = moved.filter(|_| sched.shown == 0) {
                            times.shown_n = ran;
                            sched = Sched::from_plan(&clock::plan(&times, &d, slides));
                        }
                    }
                    AnchorSays::GaveUp => anchored = false,
                }
            }
            dropped += sched.skip_stale(now, lead);
            if let Some(up) = sched.upcoming()
                && !matches!(step_for(now, up.target - lead), Step::Sleep(_))
            {
                sched.done_one(true);
            }
        }
        dropped += sched.drop_rest();
        (planned, sched.shown as u32, dropped)
    }

    /// ~50 fps on 240 Hz VRR (interval 20 ms), N+1 19-21 ms apart: (planned, shown, dropped early) over 100 frames.
    fn fly(slides: u8, card_lag: Duration, holds: bool) -> (u32, u32, u32) {
        (0..100u64).fold((0, 0, 0), |(p, s, d), i| {
            let next = Duration::from_micros(19_000 + 500 * (i % 5));
            let (fp, fs, fd) = fly_frame(slides, ms(20), next, card_lag, holds);
            (p + fp, s + fs, d + fd)
        })
    }

    /// The card runs N's list more than a frame after its Present call: a pacer that holds every slide until it
    /// ran (or one interval passed) drops slides early at N+1, with 1 slide or 3 alike. Without holds every one
    /// is shown.
    #[test]
    fn a_card_a_frame_behind_drops_no_slide() {
        let lag = ms(22);
        for slides in [1u8, 3] {
            let (planned, shown, dropped) = fly(slides, lag, true);
            assert_eq!(planned, 100 * u32::from(slides));
            // (With holds: a slide only where N+1 came later than a whole interval, 3 frames of 5 here, and then one
            // stale slide at most; every slide of the frames where N+1 came in time dropped.)
            assert_eq!((shown, dropped), (60, planned - 60), "with holds, {slides} slides");
            let (planned, shown, dropped) = fly(slides, lag, false);
            assert_eq!((shown, dropped), (planned, 0), "fixed, {slides} slides");
        }
    }

    /// With the card close behind (2 ms), the anchor still moves the grid onto N's run and every slide
    /// still fits before N+1; with the card later than the first record point the provisional grid stands.
    #[test]
    fn the_anchor_moves_the_grid_only_in_time() {
        for slides in [1u8, 3] {
            let (planned, shown, dropped) = fly(slides, ms(2), false);
            assert_eq!((shown, dropped), (planned, 0), "{slides} slides");
        }
        let t0 = Instant::now();
        let iv = ms(20);
        assert_eq!(anchor_most(t0, Some(t0 + ms(4)), iv), ms(4));
        assert_eq!(anchor_most(t0, Some(t0 + ms(30)), iv), iv, "never past one interval");
        assert_eq!(anchor_most(t0, None, iv), Duration::ZERO, "no slide: nothing to wait for");
        assert_eq!(anchor_says(0, 1, t0, t0 + ms(4), anchor_most(t0, Some(t0 + ms(4)), iv)), AnchorSays::GaveUp);
    }

    #[test]
    fn a_fractional_rate_keeps_the_slide_of_a_cap_at_half_of_it() {
        // Without VSync whole Hz, with it the true rate.
        let hz = |num, den| hz_of(crate::outputrate::Refresh { num, den }, false);
        let read = [hz(60_000, 1001), hz(59_951, 1000), hz(120_000, 1001), hz(143_981, 1000), hz(60, 1)];
        assert_eq!(read, [60.0, 60.0, 120.0, 144.0, 60.0]);
        let ntsc = hz_of(crate::outputrate::Refresh { num: 60_000, den: 1001 }, true);
        assert!((ntsc - 59.94).abs() < 0.001, "{ntsc}");
        let slides = |refresh_hz, vsync| {
            let interval = Duration::from_micros(33_333);
            let times = FrameTimes { shown_n: Instant::now(), sim_step: interval, real_interval_ema: interval, motion_ready_at: None };
            let d = Display { refresh_hz, vrr: false, vsync, tearing: false };
            let open = f64::from(clock::counted_hz(&d)) * interval.as_secs_f64() >= 2.0;
            let plan = clock::plan(&times, &d, 3);
            (open, plan.len(), plan.targets.first().map(|&t| t - times.shown_n))
        };
        assert_eq!(slides(59.94, false).1, 0);
        // One slide, let through by the gate too, and one true refresh after N.
        let (open, count, first) = slides(ntsc, true);
        assert_eq!((open, count), (true, 1));
        assert!((first.unwrap().as_secs_f64() - 1001.0 / 60_000.0).abs() < 1e-6, "{first:?}");
    }

    /// The slide passes are not compiled in the first slide's present. The warm-up plans no slide until
    /// they are built on a thread of its own; without a thread the slides are as before.
    #[test]
    fn slides_wait_for_the_warm_passes() {
        assert_eq!(warm_step(WARM_NOT), (true, false));
        assert_eq!(warm_step(WARM_BUILDING), (false, false));
        assert_eq!(warm_step(WARM_DONE), (false, true));
        assert_eq!(warm_step(WARM_FAILED), (false, true));
    }

    /// 1023: the card lag's p50/p95, frames not run at N+1, frames warming.
    #[test]
    fn window_anchor_line() {
        let cfg = switches::config_for(|_| None, false);
        let mut w = Window { frames: 4, pending_at_next: 3, warming: 2, ..Window::default() };
        w.card_lag_us = vec![21_000, 19_000, 25_000, 22_000];
        let l = w.take(&cfg, 0).expect("lines");
        assert_eq!(l.anchor, [21_000, 25_000, 3, 2]);
        assert!(lag_done(5, 5) && lag_done(u64::MAX, 5) && !lag_done(4, 5));
    }

    /// GDFG's rule (`gdfg_side::shown_at` for a frame's first picture, its own test's numbers): a step after the last,
    /// or when ready if later; waiting past the room shortens the step by an eighth at most; none before: when ready.
    #[test]
    fn the_catch_up_is_gdfgs_first_picture_rule() {
        let t = Instant::now();
        let step = Some(ms(8));
        assert_eq!(catchup_at(t, None, step, 0.5), t);
        assert_eq!(catchup_at(t, Some(t), None, 0.5), t);
        assert_eq!(catchup_at(t + ms(10), Some(t), step, 0.5), t + ms(10));
        // (Ready at t, due 8 ms on: past the room of 4 by 4, shortened by 1 ms, an eighth.)
        assert_eq!(catchup_at(t, Some(t), step, 0.5), t + ms(7));
        assert_eq!(catchup_at(t, Some(t), step, 0.0), t + ms(7));
        // (Within the room: not moved; past it by less than an eighth: by that.)
        assert_eq!(catchup_at(t + ms(5), Some(t), step, 0.5), t + ms(8));
        assert_eq!(catchup_at(t + Duration::from_micros(3_500), Some(t), step, 0.5), t + Duration::from_micros(7_500));
    }

    /// The last picture: the processor's grid's own record; the card's last gate only once let go after its frame's
    /// own picture; no grid before, nothing.
    #[test]
    fn the_catch_up_reads_the_right_last_picture() {
        let t = Instant::now();
        let cpu = PaceLast { step: ms(5), card: false, since: t, at: Some(t + ms(9)) };
        assert_eq!(catchup_last(Some(cpu), Some(t + ms(30))), Some((t + ms(9), ms(5))), "the card's release not read");
        let card = PaceLast { card: true, ..cpu };
        assert_eq!(catchup_last(Some(card), Some(t + ms(14))), Some((t + ms(14), ms(5))));
        assert_eq!(catchup_last(Some(card), None), None, "a gate still held: as before");
        assert_eq!(catchup_last(Some(card), Some(t - ms(1))), None, "an older frame's gate");
        assert_eq!(catchup_last(None, Some(t)), None);
        // (Off, or a VSync screen whose flip queue paces N: the early-N+1 rule alone.)
        let vrr = Display { refresh_hz: 360.0, vrr: true, vsync: false, tearing: true };
        let vsync = Display { refresh_hz: 60.0, vrr: false, vsync: true, tearing: false };
        let floor = t + ms(10);
        assert_eq!(kept_hold_to(floor, false, &vrr, floor, Some(cpu), None), floor);
        assert_eq!(kept_hold_to(floor, true, &vsync, floor, Some(cpu), None), floor);
        // (Ready at 10, last at 9, step 5: due 14, 1.5 ms past the room of 2.5: an eighth early, 13.375.)
        assert_eq!(kept_hold_to(floor, true, &vrr, floor, Some(cpu), None), t + ms(14) - ms(5) / 8);
        // (Ready at 12, within the room: 14.)
        assert_eq!(kept_hold_to(t + ms(12), true, &vrr, t + ms(12), Some(cpu), None), t + ms(14));
        // (The ring on the card's grid: ready when the last gate went, so an eighth early.)
        let gone = t + ms(14);
        assert_eq!(kept_hold_to(t, true, &vrr, t, Some(card), Some(gone)), gone + ms(5) - ms(5) / 8);
    }

    /// The late rule: a slide over half a step late with another after it is let go for the next; the last one only
    /// past HITCH.
    #[test]
    fn the_catch_up_lets_late_slides_go() {
        let t0 = Instant::now();
        let lead = ms(1);
        let hitch = t0 + ms(40);
        let mut s = Sched::from_plan(&plan_of(t0, &[4, 8, 12]));
        assert_eq!(s.drop_late(t0 + ms(2), lead, ms(4), 0.5, hitch), 0, "on time");
        assert_eq!(s.drop_late(t0 + ms(5), lead, ms(4), 0.5, hitch), 0, "2 ms late: within half a step");
        assert_eq!(s.drop_late(t0 + Duration::from_micros(5_500), lead, ms(4), 0.5, hitch), 1, "2.5 ms late: let go");
        assert_eq!(s.upcoming().map(|p| p.target), Some(t0 + ms(8)));
        let mut s = Sched::from_plan(&plan_of(t0, &[12]));
        assert_eq!(s.drop_late(t0 + ms(20), lead, ms(4), 0.5, hitch), 0, "the last one stays");
        assert_eq!(s.drop_late(t0 + ms(40), lead, ms(4), 0.5, hitch), 1, "past HITCH");
        assert_eq!(s.upcoming(), None);
    }

    /// 1022 aux 5: the catch-up's line.
    #[test]
    fn window_catchup_line() {
        let cfg = switches::config_for(|_| None, false);
        let mut w = Window { frames: 2, catchup_held: 3, catchup_hold_max_us: 1_250, late_dropped: 2, catchup_kept_lost: 1, ..Window::default() };
        let l = w.take(&cfg, 0).expect("lines");
        assert_eq!(l.catchup, [3, 1_250, 2, 1]);
    }

    /// The catch-up's timeline twin (the processor's grid, a 360 Hz VRR screen, up to 3 slides, a pacer on time): a
    /// title present at each of `titles` (ms); N's own picture at its hold (`kept_at`, and the catch-up when on), N's
    /// slides at their record points until N+1 comes (then let go), N let go at N+1 if still held. Returns the times
    /// (ms) our pictures reach the screen (own: its Present; a slide: its target), which are own, and own ones lost.
    fn fly_pace(titles: &[f64], catchup: bool) -> (Vec<f64>, Vec<bool>, u32) {
        let t0 = Instant::now();
        let at = |m: f64| t0 + Duration::from_secs_f64(m / 1000.0);
        let back = |i: Instant| i.duration_since(t0).as_secs_f64() * 1000.0;
        let d = Display { refresh_hz: 360.0, vrr: true, vsync: false, tearing: true };
        let lead = Duration::from_micros(800);
        let (mut shown, mut own, mut lost) = (Vec::new(), Vec::new(), 0);
        let (mut interval, mut last_title, mut last_slide, mut pace) = (None, None::<Instant>, None, None);
        for (i, &arrive) in titles.iter().enumerate() {
            let arrived = at(arrive);
            if let Some(l) = last_title {
                interval = Some(ema(interval, arrived - l));
            }
            last_title = Some(arrived);
            let next = titles.get(i + 1).map(|&m| at(m));
            let hold = kept_hold_to(clock::kept_at(&d, last_slide, arrived), catchup, &d, arrived, pace, None);
            if next.is_some_and(|n| n <= hold) {
                lost += 1;
                continue;
            }
            shown.push(back(hold));
            own.push(true);
            last_slide = None;
            pace = None;
            let Some(iv) = interval else { continue };
            let times = FrameTimes { shown_n: hold, sim_step: iv, real_interval_ema: iv, motion_ready_at: None };
            let plan = clock::plan(&times, &d, 3);
            pace = plan.targets.first().map(|t| PaceLast { step: *t - hold, card: false, since: hold, at: Some(hold) });
            for &t in &plan.targets {
                let go = t - lead;
                if next.is_some_and(|n| n <= go) {
                    break;
                }
                shown.push(back(t));
                own.push(false);
                last_slide = Some(go);
                if let Some(p) = pace.as_mut() {
                    p.at = Some(t);
                }
            }
        }
        (shown, own, lost)
    }

    fn gaps(shown: &[f64]) -> Vec<f64> {
        shown.windows(2).map(|w| w[1] - w[0]).collect()
    }

    /// An even timeline (50 fps): the catch-up changes nothing, picture for picture.
    #[test]
    fn the_catch_up_leaves_an_even_timeline_alone() {
        let titles: Vec<f64> = (0..40).map(|i| f64::from(i) * 20.0).collect();
        let off = fly_pace(&titles, false);
        let on = fly_pace(&titles, true);
        assert_eq!(off, on);
        assert!(off.0.len() > 150 && off.2 == 0, "slides shown: {}", off.0.len());
        let g = gaps(&on.0[1..]);
        assert!(g.iter().all(|&s| (s - 5.0).abs() < 1e-6), "an even 5 ms grid: {g:?}");
    }

    /// A hold, then a jump (a 40 ms frame, then two title frames 4 ms apart, then 12 ms to the even beat again): without
    /// the catch-up the bunched own pictures follow each other 4 ms apart and N+1 comes 2.28 ms after a slide (the
    /// snap); with it every picture keeps at least 7/8 of the grid step it follows (the smallest, 4.2 ms after the jump:
    /// 3.675 ms), each own picture waits 2.6 ms at most, none is lost, and the timeline is the off one again by 260 ms.
    #[test]
    fn the_catch_up_spreads_a_hold_then_jump() {
        let mut titles: Vec<f64> = (0..10).map(|i| f64::from(i) * 20.0).collect();
        titles.extend([220.0, 224.0, 228.0]);
        titles.extend((0..12).map(|i| 240.0 + f64::from(i) * 20.0));
        let (off, off_own, off_lost) = fly_pace(&titles, false);
        let (on, on_own, on_lost) = fly_pace(&titles, true);
        let min = |v: &[f64]| v.iter().cloned().fold(f64::MAX, f64::min);
        let (g_off, g_on) = (gaps(&off), gaps(&on));
        assert_eq!((off_lost, on_lost), (0, 0));
        assert!(min(&g_off) < 2.3, "the snap: {:.3}", min(&g_off));
        assert!(min(&g_on) >= 0.875 * 4.2 - 1e-6, "spread: {:.3}", min(&g_on));
        // (Each own picture waits 2.6 ms at most after its title present: 2, 2.5 and 2.575 here.)
        let own_on: Vec<f64> = on.iter().zip(&on_own).filter(|(_, o)| **o).map(|(t, _)| *t).collect();
        for (t, a) in own_on.iter().zip(&titles) {
            assert!(t - a >= -1e-9 && t - a <= 2.6, "own picture at {t:.3} for {a}");
        }
        assert_eq!(off_own.iter().filter(|o| **o).count(), titles.len(), "every own picture shown, off");
        assert_eq!(on_own.iter().filter(|o| **o).count(), titles.len(), "every own picture shown, on");
        let before = |v: &[f64]| v.iter().filter(|&&t| t < 220.0).cloned().collect::<Vec<_>>();
        assert_eq!(before(&off), before(&on));
        let tail = |v: &[f64]| v.iter().filter(|&&t| t >= 260.0).cloned().collect::<Vec<_>>();
        assert_eq!(tail(&off), tail(&on), "back on the off timeline");
    }
}
