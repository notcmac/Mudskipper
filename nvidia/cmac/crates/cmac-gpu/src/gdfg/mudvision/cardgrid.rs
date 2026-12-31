//! The card's grid (`CMAC_AMD_MUDVISION_GRID=card`, the default under the master): N's slides spaced on the
//! card's timeline, where the screen sees them, not on the processor's.
//!
//! Why (research/lookahead/spacing-fix-2026-12-29.md): with interval 0 and tearing a present flips the moment its
//! list has run on the present queue. On the GPU-bound title the card runs N's own list ~31 ms after its Present
//! call (1023 card lag p50 [measured]), more than a real interval (~21 ms) later. Slides presented on the
//! processor's grid (N's Present call + k·step) are all queued behind N's list, so they ran and flipped 1.0, 2.3
//! and 3.7 ms after N (PresentMon, 3 slides [measured]): display step p50 1.34 ms.
//!
//! What this does:
//! - The pacer sends N's slides right after N's own picture, each behind a GPU wait on a CPU fence of ours (the
//!   gate, [`next_gate`]). Their order on the present queue is the one it always was (N, N's slides, N+1), so the
//!   lists they read are protected as before (a list of ours waits for the last one of ours sent).
//! - This module's thread watches our fence: when N's list has run (the anchor, about when N is on the screen) it
//!   lets slide k's gate go at `anchor + offset_k − lead`, `offset_k` the slide's planned distance from N
//!   (`clock::plan`: k · interval / (count + 1)) and `lead` the measured time from a gate's release to its list
//!   having run (EMA). The slide's fraction is the one planned for `offset_k`, so its content matches its time.
//! - Every gate goes by [`hold_most`] after it was sent, whatever happens (counted as a timeout, 1019): a gate never
//!   holds the queue for good. A removed device or a reset lets them all go at once.
//! - The fence's values are signalled in order and never lower ([`Gates`]).
//! - Every picture of ours watched here (in either grid) gives the black box its time on the card: the steps
//!   between pictures, their error against the planned steps and each slide's content error against its time
//!   from N (1010 `aux` 1, [`take_line`]).
//!
//! Every path is reached only from `present` under `mudvision::on()`; with every switch off nothing here runs.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::core::Interface;

/// The least a gate is held after its list was sent before it goes anyway (a timeout); [`hold_most`].
const HOLD_LEAST: Duration = Duration::from_millis(80);
/// A gate goes anyway after this many real intervals (at least [`HOLD_LEAST`]).
const HOLD_INTERVALS: u32 = 3;
/// The release-to-run lead before any slide was measured, its bounds, and the EMA weight.
const LEAD_START: Duration = Duration::from_micros(1_000);
const LEAD_MIN: Duration = Duration::from_micros(150);
const LEAD_MAX: Duration = Duration::from_millis(4);
const LEAD_FOLLOW: f64 = 0.15;
/// The anchors (N's run times) remembered after N's entry left the queue.
const ANCHORS: usize = 8;
/// A gap between two pictures longer than this is a pause, not a step.
const PAUSE: Duration = Duration::from_millis(100);
/// An entry not seen run this long after it was sent is let go (a fence replaced, a list never sent).
const FORGET: Duration = Duration::from_secs(1);
/// Closer than this to a release the thread spins instead of sleeping.
const SPIN: Duration = Duration::from_micros(1_500);
/// The thread's longest sleep while it watches.
const NAP: Duration = Duration::from_millis(2);
/// The watchdog: a gate held this long (a hard deadline, past every hold of [`hold_most`] at a sane frame rate) is let
/// go with every gate after it, whatever the card grid's thread does ([`watchdog_due`]).
const WATCHDOG_HOLD: Duration = Duration::from_millis(500);
/// How often the watchdog looks.
const WATCHDOG_EVERY: Duration = Duration::from_millis(50);

/// Gates let go by the watchdog since the last window (1022 aux 4).
static WATCHDOG_FIRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the watchdog lets every gate go now (pure; tested): one has been held since `held_since` for at least
/// [`WATCHDOG_HOLD`].
pub(crate) fn watchdog_due(held_since: Option<Instant>, now: Instant) -> bool {
    held_since.is_some_and(|since| now.saturating_duration_since(since) >= WATCHDOG_HOLD)
}

/// How long a gate sent at an interval of `interval` may hold its list (pure; tested).
pub(crate) fn hold_most(interval: Duration) -> Duration {
    (interval * HOLD_INTERVALS).max(HOLD_LEAST)
}

/// Whether the swap chain's back buffers let `made` slides a frame be queued on the card's grid without the
/// Present call waiting (pure; tested): about 2.5 real frames of presents are queued, so 3 per picture of a frame.
pub(crate) fn buffers_enough(buffers: u32, made: u8) -> bool {
    buffers >= 3 * (u32::from(made) + 1)
}

/// One picture of ours on the present queue: N's own (offset 0, no gate) or one of its slides.
#[derive(Clone, Copy, Debug)]
struct Entry {
    /// Our fence's value once N's own list has run: the anchor.
    anchor: u64,
    /// Our fence's value once this picture's list has run.
    done: u64,
    /// The planned distance from N's display.
    offset: Duration,
    /// The gate's value (card grid), none for N's own picture and the processor's grid.
    gate: Option<u64>,
    sent: Instant,
    /// The real interval when it was sent.
    interval: Duration,
    released: Option<Instant>,
    done_at: Option<Instant>,
}

impl Entry {
    fn is_anchor(&self) -> bool {
        self.anchor == self.done && self.gate.is_none() && self.offset.is_zero()
    }
}

/// The last picture seen run, for the steps.
#[derive(Clone, Copy, Debug)]
struct Last {
    at: Instant,
    anchor: u64,
    offset: Duration,
    interval: Duration,
}

/// A window's samples (µs) and counts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Samples {
    pub steps_us: Vec<u32>,
    pub step_err_us: Vec<u32>,
    pub content_err_us: Vec<u32>,
    pub timeouts: u64,
}

/// What the thread does after a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Turn {
    /// Signal the gates' fence to this value now.
    pub release: Option<u64>,
    /// The next gate is due then (or its hold ends then).
    pub wake: Option<Instant>,
    /// The lowest value of our fence still to be seen run.
    pub watch: Option<u64>,
}

/// The grid's pure core: pictures in queue order, the anchors, the lead, the window (tested with a timing model).
#[derive(Clone, Debug)]
pub(crate) struct Core {
    entries: VecDeque<Entry>,
    anchors: VecDeque<(u64, Instant)>,
    lead: Duration,
    last: Option<Last>,
    pub(crate) samples: Samples,
}

impl Default for Core {
    fn default() -> Self {
        Self { entries: VecDeque::new(), anchors: VecDeque::new(), lead: LEAD_START, last: None, samples: Samples::default() }
    }
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

fn abs_diff(a: Duration, b: Duration) -> Duration {
    if a > b { a - b } else { b - a }
}

impl Core {
    /// N's own picture was sent; its list signals our fence to `value`.
    pub(crate) fn kept(&mut self, value: u64, sent: Instant, interval: Duration) {
        self.entries.push_back(Entry {
            anchor: value,
            done: value,
            offset: Duration::ZERO,
            gate: None,
            sent,
            interval,
            released: None,
            done_at: None,
        });
    }

    /// A slide of the N whose list signals `anchor` was sent; its own list signals `done`.
    pub(crate) fn slide(&mut self, anchor: u64, done: u64, offset: Duration, gate: Option<u64>, sent: Instant, interval: Duration) {
        self.entries.push_back(Entry { anchor, done, offset, gate, sent, interval, released: None, done_at: None });
    }

    pub(crate) fn lead(&self) -> Duration {
        self.lead
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn anchor_at(anchors: &VecDeque<(u64, Instant)>, value: u64) -> Option<Instant> {
        anchors.iter().find(|(v, _)| *v == value).map(|(_, at)| *at)
    }

    /// One picture seen run at `now`: the anchor, the lead, the window's samples.
    fn seen(&mut self, e: Entry, now: Instant) {
        if e.is_anchor() {
            if self.anchors.len() >= ANCHORS {
                self.anchors.pop_front();
            }
            self.anchors.push_back((e.done, now));
        }
        if let Some(r) = e.released {
            let run = now.saturating_duration_since(r);
            let next = self.lead.as_secs_f64() * (1.0 - LEAD_FOLLOW) + run.as_secs_f64() * LEAD_FOLLOW;
            self.lead = Duration::from_secs_f64(next).clamp(LEAD_MIN, LEAD_MAX);
        }
        if !e.offset.is_zero()
            && let Some(at) = Self::anchor_at(&self.anchors, e.anchor)
        {
            self.samples.content_err_us.push(micros(abs_diff(now.saturating_duration_since(at), e.offset)));
        }
        if let Some(l) = self.last {
            let step = now.saturating_duration_since(l.at);
            if step < PAUSE {
                let planned =
                    if l.anchor == e.anchor { e.offset.saturating_sub(l.offset) } else { l.interval.saturating_sub(l.offset) };
                self.samples.steps_us.push(micros(step));
                self.samples.step_err_us.push(micros(abs_diff(step, planned)));
            }
        }
        self.last = Some(Last { at: now, anchor: e.anchor, offset: e.offset, interval: e.interval });
    }

    /// The turn at `now` with our fence at `completed` (u64::MAX: the device is gone).
    pub(crate) fn turn(&mut self, now: Instant, completed: u64) -> Turn {
        let gone = completed == u64::MAX;
        // Pictures run, in queue order.
        for i in 0..self.entries.len() {
            let e = self.entries[i];
            if e.done_at.is_none() && (gone || completed >= e.done) {
                self.entries[i].done_at = Some(now);
                if !gone {
                    self.seen(e, now);
                }
            }
        }
        // Gates due, in order: the first one not due stops the rest (the fence's values go up in order).
        let mut t = Turn::default();
        let lead = self.lead;
        for e in self.entries.iter_mut() {
            let Some(gate) = e.gate else { continue };
            if e.released.is_some() {
                continue;
            }
            let hold_end = e.sent + hold_most(e.interval);
            let due = if gone {
                Some(now)
            } else {
                Self::anchor_at(&self.anchors, e.anchor).map(|at| (at + e.offset).checked_sub(lead).unwrap_or(at))
            };
            let go = match due {
                Some(at) if at <= now => true,
                _ if now >= hold_end => {
                    self.samples.timeouts += 1;
                    true
                }
                Some(at) => {
                    t.wake = Some(at.min(hold_end));
                    false
                }
                None => {
                    t.wake = Some(hold_end);
                    false
                }
            };
            if !go {
                break;
            }
            e.released = Some(now);
            t.release = Some(t.release.map_or(gate, |r: u64| r.max(gate)));
        }
        // Done and let go (or long forgotten): off the front.
        while let Some(front) = self.entries.front() {
            let finished = front.done_at.is_some() && (front.gate.is_none() || front.released.is_some());
            let stale = now.saturating_duration_since(front.sent) > FORGET && (front.gate.is_none() || front.released.is_some());
            if finished || stale {
                self.entries.pop_front();
            } else {
                break;
            }
        }
        t.watch = self.entries.iter().find(|e| e.done_at.is_none()).map(|e| e.done);
        t
    }

    /// Every gate still held is let go (a reset, a gate refused): the highest value to signal.
    pub(crate) fn release_all(&mut self, now: Instant) -> Option<u64> {
        let mut most = None;
        for e in self.entries.iter_mut().filter(|e| e.released.is_none()) {
            if let Some(g) = e.gate {
                e.released = Some(now);
                most = Some(most.map_or(g, |m: u64| m.max(g)));
            }
        }
        most
    }

    /// The gates up to `value` count as let go (signalled by the pacer itself).
    pub(crate) fn released_up_to(&mut self, value: u64, now: Instant) {
        for e in self.entries.iter_mut() {
            if e.gate.is_some_and(|g| g <= value) && e.released.is_none() {
                e.released = Some(now);
            }
        }
    }

    /// The window's samples, and a fresh window.
    pub(crate) fn take(&mut self) -> Samples {
        std::mem::take(&mut self.samples)
    }
}

/// 1010 `aux` 1 from a window's samples (pure; tested): the step error p99, the content error p99, the step p95
/// and p50 (µs), all on the card's timeline. None for an empty window.
pub(crate) fn line_of(mut s: Samples) -> Option<[u64; 4]> {
    if s.steps_us.is_empty() && s.content_err_us.is_empty() {
        return None;
    }
    let steps = super::events::percentiles(&mut s.steps_us);
    let err = super::events::percentiles(&mut s.step_err_us);
    let content = super::events::percentiles(&mut s.content_err_us);
    Some([u64::from(err[3]), u64::from(content[3]), u64::from(steps[2]), u64::from(steps[1])])
}

/// The gates' CPU fence: the last value handed out and the highest signalled (never signalled lower).
struct Gates {
    fence: ID3D12Fence,
    sent: u64,
    signalled: u64,
    /// Since when the first gate still held has been held (none: all let go), for the watchdog.
    held_since: Option<Instant>,
    /// When the fence was last raised (a gate let go), for the pacer's catch-up ([`last_release`]).
    released_at: Option<Instant>,
}

impl Gates {
    fn signal(&mut self, value: u64) {
        let value = value.min(self.sent);
        if value > self.signalled {
            self.signalled = value;
            self.released_at = Some(Instant::now());
            self.held_since = (self.signalled < self.sent).then(Instant::now);
            // SAFETY: our fence; a CPU signal, never lower than one made before.
            let _ = unsafe { self.fence.Signal(value) };
        }
    }
}

struct Live {
    /// Our presents' fence (`PresentingMv::our_fence`); another one starts the core anew.
    fence: Option<ID3D12Fence>,
    gates: Option<Gates>,
    core: Core,
    /// The last window's lines given out, and the timeouts since.
    timeouts: u64,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

fn live<R>(f: impl FnOnce(&mut Live) -> R) -> R {
    let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    f(held.get_or_insert_with(|| Live { fence: None, gates: None, core: Core::default(), timeouts: 0 }))
}

/// Our fence for this picture: another fence than the core's (a chain remade) lets every gate go and starts anew.
fn use_fence(l: &mut Live, fence: &ID3D12Fence) {
    if l.fence.as_ref().is_some_and(|f| f.as_raw() == fence.as_raw()) {
        return;
    }
    let now = Instant::now();
    if let Some(v) = l.core.release_all(now)
        && let Some(g) = l.gates.as_mut()
    {
        g.signal(v);
    }
    l.core = Core::default();
    l.fence = Some(fence.clone());
}

/// N's own picture was sent (either grid): watched for the anchor and the black box.
pub(crate) fn watch_kept(fence: &ID3D12Fence, value: u64, sent: Instant, interval: Duration) {
    live(|l| {
        use_fence(l, fence);
        l.core.kept(value, sent, interval);
    });
    start();
    WAKE.notify_one();
}

/// A slide of N (anchor `anchor`) was sent: its list signals `done`; `gate`: the card grid's gate it waits on.
pub(crate) fn watch_slide(fence: &ID3D12Fence, anchor: u64, done: u64, offset: Duration, gate: Option<u64>, sent: Instant, interval: Duration) {
    live(|l| {
        use_fence(l, fence);
        l.core.slide(anchor, done, offset, gate, sent, interval);
    });
    start();
    WAKE.notify_one();
}

/// The next gate: the fence (made the first time on `device`) and its value for the next slide's wait.
pub(crate) fn next_gate(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Option<(ID3D12Fence, u64)> {
    live(|l| {
        if l.gates.is_none() {
            use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
            // SAFETY: plain object creation on the host's device.
            let fence = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            l.gates = Some(Gates { fence, sent: 0, signalled: 0, held_since: None, released_at: None });
        }
        let g = l.gates.as_mut()?;
        if g.signalled >= g.sent {
            g.held_since = Some(Instant::now());
        }
        g.sent += 1;
        Some((g.fence.clone(), g.sent))
    })
}

/// A gate handed out whose slide was not sent (or not watched): let go at once, with every gate before it.
pub(crate) fn release_unsent(value: u64) {
    live(|l| {
        l.core.released_up_to(value, Instant::now());
        if let Some(g) = l.gates.as_mut() {
            g.signal(value);
        }
    });
}

/// Every gate handed out has gone (none yet: true). The picture ring (`present::ring_on`) sends a present only then,
/// so at most one of ours waits behind a gate when DXGI takes it (2026-12-29: with 2 or more queued behind a gate
/// the Present call blocked, with 1 or none it never did).
pub(crate) fn all_let_go() -> bool {
    let held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    held.as_ref().and_then(|l| l.gates.as_ref()).is_none_or(|g| g.signalled >= g.sent)
}

/// When the last gate was let go, once every gate handed out has gone (none while one is held, or before any went).
/// A gate goes `lead` before its slide's list runs, so this is about when the last slide reaches the screen less
/// that lead: the pacer's catch-up (`present::catchup_at`, `CMAC_AMD_MUDVISION_CATCHUP`) spaces N's own picture
/// from it, as the processor's grid does from the last slide's Present.
pub(crate) fn last_release() -> Option<Instant> {
    let held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let g = held.as_ref()?.gates.as_ref()?;
    (g.signalled >= g.sent).then_some(g.released_at).flatten()
}

/// A reset (a remade chain, the generator changed, Mud-Vision's side dropped): every gate goes, nothing is kept.
pub(crate) fn reset() {
    let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = held.as_mut() else { return };
    if let Some(g) = l.gates.as_mut() {
        let all = g.sent;
        g.signal(all);
    }
    l.timeouts += l.core.samples.timeouts;
    l.core = Core::default();
    l.fence = None;
}

/// The release-to-run lead the core has measured.
#[allow(dead_code)] // (Read by the tests and kept for the probe's use.)
pub(crate) fn lead() -> Duration {
    live(|l| l.core.lead())
}

/// The window's 1010 `aux` 1 line and the gates' timeouts since the last window.
pub(crate) fn take_line() -> (Option<[u64; 4]>, u64) {
    let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = held.as_mut() else { return (None, 0) };
    let s = l.core.take();
    let timeouts = s.timeouts + std::mem::take(&mut l.timeouts);
    (line_of(s), timeouts)
}

fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("mud-vision card grid".into()).spawn(run);
        if let Err(e) = spawned {
            // (No thread: every gate is let go by the pacer's fallback, `present::gate_broken`.)
            tracing::warn!(error = %e, "mud-vision: no card grid thread; the processor's grid is used");
            super::present::gate_broken();
        }
        // The watchdog, a thread of its own: no gate stays held past [`WATCHDOG_HOLD`], whatever the card grid's
        // thread does (2026-12-29 night: a hang with the card stopped; that one was a fence cycle, `dlssfg::MvSplit`,
        // but a gate must never be able to stop the card either).
        let watched = std::thread::Builder::new().name("mud-vision gate watchdog".into()).spawn(watchdog);
        if let Err(e) = watched {
            tracing::warn!(error = %e, "mud-vision: no gate watchdog thread; the processor's grid is used");
            super::present::gate_broken();
        }
    });
}

/// The watchdog's thread ([`watchdog_due`]): every gate goes once one has been held past the hard deadline.
fn watchdog() {
    loop {
        std::thread::sleep(WATCHDOG_EVERY);
        let fired = {
            let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            match held.as_mut() {
                Some(l) if l.gates.as_ref().is_some_and(|g| watchdog_due(g.held_since, Instant::now())) => {
                    let now = Instant::now();
                    let _ = l.core.release_all(now);
                    if let Some(g) = l.gates.as_mut() {
                        let all = g.sent;
                        g.signal(all);
                    }
                    true
                }
                _ => false,
            }
        };
        if fired {
            let n = WATCHDOG_FIRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 8 || n.is_power_of_two() {
                tracing::warn!(fired = n + 1, held_ms = WATCHDOG_HOLD.as_millis() as u64, "mud-vision: a card grid gate was held past the watchdog's deadline; every gate let go");
            }
            crate::dlssfg::wake_pacer();
        }
    }
}

/// Gates the watchdog let go since the last window (1022 aux 4).
pub(crate) fn take_watchdog() -> u64 {
    WATCHDOG_FIRED.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// The thread: each turn reads our fence, lets the due gates go, then waits for the next picture to run (an
/// event on our fence) or the next gate (sleep, then a spin).
fn run() {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    // SAFETY: a plain auto-reset event, ours for the thread's life.
    let event = unsafe { CreateEventW(None, false, false, None) }.ok();
    let timer = Timer::create();
    loop {
        let turn = {
            let mut held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            let idle = held.as_ref().is_none_or(|l| l.core.is_empty() || l.fence.is_none());
            if idle {
                let _ = WAKE.wait_timeout(held, Duration::from_millis(50));
                continue;
            }
            let l = held.as_mut().expect("checked above");
            let fence = l.fence.clone().expect("checked above");
            // SAFETY: our live fence.
            let completed = unsafe { fence.GetCompletedValue() };
            let t = l.core.turn(Instant::now(), completed);
            let mut let_go = false;
            if let (Some(v), Some(g)) = (t.release, l.gates.as_mut()) {
                let_go = v > g.signalled;
                g.signal(v);
            }
            (t, fence, let_go)
        };
        let (t, fence, let_go) = turn;
        // (The picture ring: the pacer sends the next present the moment a gate goes, not at its next look.)
        if let_go && super::switches::config().ring {
            crate::dlssfg::wake_pacer();
        }
        let now = Instant::now();
        let until = t.wake.map(|w| w.saturating_duration_since(now));
        if until.is_some_and(|u| u <= SPIN) {
            // (Close to a release: look again at once.)
            std::thread::yield_now();
            continue;
        }
        let nap = until.map_or(NAP, |u| (u - SPIN).min(NAP));
        // (The fence's event wakes the thread the moment the picture has run; the nap's end is kept by a
        // high-resolution timer, not the wait's millisecond timeout, which the system timer can stretch to 15 ms.)
        let armed = match (t.watch, event.as_ref()) {
            // SAFETY: our fence and our event.
            (Some(v), Some(ev)) => unsafe { fence.SetEventOnCompletion(v, *ev).is_ok() },
            _ => false,
        };
        match (armed, event.as_ref(), timer.as_ref()) {
            (true, Some(ev), Some(tm)) => tm.wait_either(ev.0 as isize, nap),
            (true, Some(ev), None) => {
                // SAFETY: our event; the wait ends by its timeout.
                let _ = unsafe { WaitForSingleObject(*ev, (nap.as_millis() as u32).max(1)) };
            }
            (_, _, Some(tm)) => tm.wait_either(0, nap),
            _ => std::thread::sleep(nap),
        }
    }
}

/// A high-resolution waitable timer of the grid thread's.
struct Timer(windows_sys::Win32::Foundation::HANDLE);

impl Timer {
    fn create() -> Option<Self> {
        use windows_sys::Win32::System::Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, TIMER_ALL_ACCESS,
        };
        // SAFETY: an anonymous high-resolution waitable timer; a null return is handled.
        let h = unsafe {
            CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)
        };
        (!h.is_null()).then_some(Self(h))
    }

    /// Waits for `event` (0: none) or `d`, whichever comes first.
    fn wait_either(&self, event: isize, d: Duration) {
        use windows_sys::Win32::System::Threading::{SetWaitableTimer, WaitForMultipleObjects};
        let due = -((d.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
        // SAFETY: our timer and a non-null `due`.
        if unsafe { SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) } == 0 {
            std::thread::sleep(d);
            return;
        }
        let both = [self.0, event as windows_sys::Win32::Foundation::HANDLE];
        let count = if event == 0 { 1 } else { 2 };
        // SAFETY: live handles; any one ends the wait; 50 ms at most whatever happens.
        let _ = unsafe { WaitForMultipleObjects(count, both.as_ptr(), 0, 50) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: f64) -> Duration {
        Duration::from_secs_f64(v / 1e3)
    }

    #[test]
    fn hold_and_buffers() {
        assert_eq!(hold_most(ms(10.0)), HOLD_LEAST);
        assert_eq!(hold_most(ms(40.0)), ms(120.0));
        assert!(buffers_enough(12, 3) && !buffers_enough(6, 3));
        assert!(buffers_enough(6, 1) && !buffers_enough(4, 1));
    }

    #[test]
    fn gates_go_in_order_at_anchor_plus_offset() {
        let t0 = Instant::now();
        let mut c = Core::default();
        let i = ms(21.0);
        c.kept(1, t0, i);
        c.slide(1, 2, ms(5.25), Some(1), t0, i);
        c.slide(1, 3, ms(10.5), Some(2), t0, i);
        // N not run yet: nothing goes; wake at the hold's end.
        let t = c.turn(t0 + ms(5.0), 0);
        assert_eq!(t.release, None);
        assert_eq!(t.watch, Some(1));
        assert_eq!(t.wake, Some(t0 + hold_most(i)));
        // N runs at 30 ms: slide 1 due at 30 + 5.25 − 1 (the starting lead).
        let t = c.turn(t0 + ms(30.0), 1);
        assert_eq!(t.release, None);
        assert_eq!(t.wake, Some(t0 + ms(34.25)));
        let t = c.turn(t0 + ms(34.25), 1);
        assert_eq!(t.release, Some(1));
        assert_eq!(t.wake, Some(t0 + ms(39.5)));
        assert_eq!(t.watch, Some(2));
    }

    #[test]
    fn a_gate_never_holds_past_its_hold() {
        let t0 = Instant::now();
        let mut c = Core::default();
        c.kept(1, t0, ms(21.0));
        c.slide(1, 2, ms(5.0), Some(1), t0, ms(21.0));
        let t = c.turn(t0 + hold_most(ms(21.0)), 0);
        assert_eq!(t.release, Some(1));
        assert_eq!(c.samples.timeouts, 1);
        // A removed device lets everything go at once.
        let mut c = Core::default();
        c.kept(1, t0, ms(21.0));
        c.slide(1, 2, ms(5.0), Some(7), t0, ms(21.0));
        c.slide(1, 3, ms(10.0), Some(8), t0, ms(21.0));
        assert_eq!(c.turn(t0 + ms(1.0), u64::MAX).release, Some(8));
        assert!(c.is_empty());
    }

    #[test]
    fn the_watchdog_lets_go_past_its_deadline() {
        let t0 = Instant::now();
        assert!(!watchdog_due(None, t0 + ms(10_000.0)));
        assert!(!watchdog_due(Some(t0), t0 + ms(499.0)));
        assert!(watchdog_due(Some(t0), t0 + WATCHDOG_HOLD));
        // (Past every hold the card grid's own thread keeps at 10 fps and up.)
        assert!(hold_most(ms(100.0)) < WATCHDOG_HOLD);
    }

    #[test]
    fn release_all_and_up_to() {
        let t0 = Instant::now();
        let mut c = Core::default();
        c.kept(1, t0, ms(21.0));
        c.slide(1, 2, ms(5.0), Some(3), t0, ms(21.0));
        c.slide(1, 3, ms(10.0), Some(4), t0, ms(21.0));
        c.released_up_to(3, t0);
        assert_eq!(c.release_all(t0), Some(4));
        assert_eq!(c.release_all(t0), None);
    }

    #[test]
    fn line_of_a_window() {
        assert_eq!(line_of(Samples::default()), None);
        let s = Samples { steps_us: vec![5000, 5200, 5400], step_err_us: vec![100, 300, 200], content_err_us: vec![50], timeouts: 0 };
        assert_eq!(line_of(s), Some([300, 50, 5400, 5200]));
    }

    // ---- The timing model: the 2026-12-29 flights' card, 240 Hz VRR with tearing, the present queue in order. ----

    /// One present on the model's present queue.
    struct Q {
        /// Ready to run (its CPU send, its gate's release, or N's graphics work done).
        ready: f64,
        cost: f64,
        gate: Option<u64>,
        done: Option<f64>,
        /// Our fence's value after it.
        value: u64,
        /// N's own picture: its title present (the model's latency starts there).
        title: Option<f64>,
    }

    /// What a model flight measured: display times, latency (title present to N on the screen, ms) and, at each
    /// Present call, how many presents of ours were already queued behind a gate not yet let go (the 2026-12-29
    /// flights' Present calls blocked only with 2 or more there: the blocking risk).
    struct Flown {
        shown: Vec<f64>,
        latency: Vec<f64>,
        behind_gate: Vec<usize>,
    }

    /// Presents of ours queued at or behind the first gate not yet let go at `released`.
    fn behind_gate(q: &[Q], released: &[(u64, f64)]) -> usize {
        let held = |g: u64| !released.iter().any(|(v, _)| *v >= g);
        q.iter().filter(|e| e.done.is_none()).skip_while(|e| !e.gate.is_some_and(held)).count()
    }

    /// Flies `frames` real frames: real interval `interval` ms, the card finishing N `lag` ms after its title
    /// present, `slides` a frame planned as `clock::plan` does, the processor's grid (`card` false: slide k
    /// presented at N's Present call + k·step − lead, the 2026-12-29 pacer) or the card's. Returns the display
    /// times (a present flips when its list has run: interval 0 with tearing).
    fn fly(frames: usize, interval: f64, lag: f64, slides: u32, card: bool) -> Vec<f64> {
        fly_all(frames, interval, lag, slides, card).shown
    }

    /// [`fly`], with the latency and the presents behind a gate at each call.
    fn fly_all(frames: usize, interval: f64, lag: f64, slides: u32, card: bool) -> Flown {
        let mut depth: Vec<usize> = Vec::new();
        let step = interval / f64::from(slides + 1);
        let (kept_cost, slide_cost, cpu_lead) = (0.3, 1.0, 1.3);
        let t0 = Instant::now();
        let at = |m: f64| t0 + ms(m);
        let mut core = Core::default();
        let mut q: Vec<Q> = Vec::new();
        let mut value = 0u64;
        let mut gate_sent = 0u64;
        let mut signalled = 0u64;
        let mut released_at: Vec<(u64, f64)> = Vec::new();
        // Card jitter of the title's frames (a fixed pattern, ±0.6 ms).
        let jitter = |n: usize| [0.0, 0.4, -0.3, 0.6, -0.5, 0.2, -0.1][n % 7];
        // A slide's card time swings 0.6-1.5 ms on the 99 %-busy card (PresentMon GPU time [measured]).
        let cost_swing = |n: usize| [1.0, 0.6, 1.5, 0.8, 1.2, 0.9, 1.4, 0.7][n % 8];
        let end = frames as f64 * interval + 200.0;
        let mut now = 0.0;
        let dt = 0.05;
        let mut next_frame = 0usize;
        // The processor's grid: slides waiting for their CPU send time.
        let mut cpu_pending: Vec<(f64, usize)> = Vec::new();
        while now < end {
            // Title present N: its picture sent at once (N's list waits for the graphics work, `lag` later).
            if next_frame < frames && now >= next_frame as f64 * interval {
                let p = next_frame as f64 * interval;
                value += 1;
                if p > 1_000.0 {
                    depth.push(behind_gate(&q, &released_at));
                }
                q.push(Q { ready: p + lag + jitter(next_frame), cost: kept_cost, gate: None, done: None, value, title: Some(p) });
                let anchor = value;
                core.kept(anchor, at(p), ms(interval));
                for k in 1..=slides {
                    let offset = step * f64::from(k);
                    if card {
                        gate_sent += 1;
                        value += 1;
                        if p > 1_000.0 {
                            depth.push(behind_gate(&q, &released_at));
                        }
                        q.push(Q {
                            ready: f64::INFINITY,
                            cost: slide_cost * cost_swing(gate_sent as usize),
                            gate: Some(gate_sent),
                            done: None,
                            value,
                            title: None,
                        });
                        core.slide(anchor, value, ms(offset), Some(gate_sent), at(p), ms(interval));
                    } else {
                        cpu_pending.push((p + offset - cpu_lead, k as usize));
                    }
                }
                next_frame += 1;
            }
            if !card {
                cpu_pending.retain(|&(send, _)| {
                    if now >= send {
                        value += 1;
                        q.push(Q { ready: send, cost: slide_cost * cost_swing(value as usize), gate: None, done: None, value, title: None });
                        false
                    } else {
                        true
                    }
                });
            }
            // The present queue: in order, one list at a time.
            let mut free = 0.0f64;
            for e in q.iter_mut() {
                if let Some(d) = e.done {
                    free = free.max(d);
                    continue;
                }
                let ready = match e.gate {
                    Some(g) => released_at.iter().find(|(v, _)| *v >= g).map_or(f64::INFINITY, |&(_, t)| t),
                    None => e.ready,
                };
                let start = ready.max(free);
                if start + e.cost <= now {
                    e.done = Some(start + e.cost);
                    free = start + e.cost;
                } else {
                    break;
                }
            }
            let completed = q.iter().take_while(|e| e.done.is_some()).last().map_or(0, |e| e.value);
            if card {
                let t = core.turn(at(now), completed);
                if let Some(v) = t.release
                    && v > signalled
                {
                    signalled = v;
                    released_at.push((v, now));
                }
            }
            now += dt;
        }
        let mut shown: Vec<f64> = q.iter().filter_map(|e| e.done).collect();
        shown.sort_by(f64::total_cmp);
        let latency = q.iter().filter_map(|e| Some(e.done? - e.title.filter(|&t| t > 1_000.0)?)).collect();
        Flown { shown, latency, behind_gate: depth }
    }

    fn pct(v: &mut [f64], p: f64) -> f64 {
        v.sort_by(f64::total_cmp);
        v[((p * v.len() as f64) as usize).min(v.len() - 1)]
    }

    /// Display steps of a flight after its first second (its warm-up).
    fn steps(shown: &[f64]) -> Vec<f64> {
        shown.windows(2).filter(|w| w[0] > 1_000.0).map(|w| w[1] - w[0]).collect()
    }

    #[test]
    fn the_processors_grid_bunches_the_slides_behind_n() {
        // 47 fps, card 31 ms behind its Present call (1023 p50), 3 slides: as PresentMon measured (step p50 1.34 ms).
        let mut s = steps(&fly(150, 21.3, 31.0, 3, false));
        let (p50, p95) = (pct(&mut s, 0.5), pct(&mut s, 0.95));
        eprintln!("processor's grid, 3 slides: step p50 {p50:.2} p95 {p95:.2} ms");
        assert!(p50 < 1.5, "p50 {p50}");
        assert!(p95 > 15.0, "p95 {p95}");
        // (1 slide: every other step is the one after N, as PresentMon measured: p50 1.56 ms there.)
        let mut s = steps(&fly(150, 21.3, 31.0, 1, false));
        assert!(pct(&mut s, 0.45) < 2.0);
    }

    #[test]
    fn the_cards_grid_spaces_them_evenly_on_the_screen() {
        for (slides, lag) in [(3u32, 31.0), (1, 31.0), (3, 12.0), (3, 45.0)] {
            let mut s = steps(&fly(150, 21.3, lag, slides, true));
            let want = 21.3 / f64::from(slides + 1);
            let err: Vec<f64> = s.iter().map(|x| (x - want).abs()).collect();
            let (p50, p95) = (pct(&mut s, 0.5), pct(&mut s, 0.95));
            let mut e = err;
            let e99 = pct(&mut e, 0.99);
            eprintln!("card grid, {slides} slides, card {lag} ms behind: step p50 {p50:.2} p95 {p95:.2} err p99 {e99:.2} ms");
            assert!((p50 - want).abs() < 0.3, "slides {slides} lag {lag}: p50 {p50} want {want}");
            assert!(p95 < want + 1.5, "slides {slides} lag {lag}: p95 {p95}");
            // (The model's title jitter is ±0.6 ms a frame: the steps around N carry it.)
            assert!(e99 < 1.6, "slides {slides} lag {lag}: step error p99 {e99}");
        }
    }

    /// 2026-12-29 22:07-22:13 flights: card ~29-31 ms behind, 46-49 fps, 240 Hz, 1 and 3 slides. The card grid
    /// adds no latency to N (N's own list is never held: its latency is the card's lag, as on the processor's
    /// grid), and its presents wait behind gates: the blocking risk the flights showed (1009).
    #[test]
    fn latency_and_presents_behind_gates() {
        for (slides, lag, fps) in [(1u32, 29.0, 49.0), (1, 31.0, 46.0), (3, 29.0, 46.0), (3, 31.0, 49.0)] {
            let interval = 1_000.0 / fps;
            let card = fly_all(150, interval, lag, slides, true);
            let cpu = fly_all(150, interval, lag, slides, false);
            let (mut lc, mut lp) = (card.latency.clone(), cpu.latency.clone());
            let (c50, c95, p50) = (pct(&mut lc, 0.5), pct(&mut lc, 0.95), pct(&mut lp, 0.5));
            let risky = card.behind_gate.iter().filter(|&&d| d >= 2).count();
            let deepest = card.behind_gate.iter().copied().max().unwrap_or(0);
            eprintln!(
                "{slides} slides, card {lag} ms behind, {fps} fps: latency card grid p50 {c50:.2} p95 {c95:.2} ms, processor's grid p50 {p50:.2} ms; presents behind a gate at the call: {risky} of {} with 2 or more, at most {deepest}",
                card.behind_gate.len()
            );
            // N is never held on the card grid: its latency is the title's own lag (+ its list), as on the old grid.
            assert!((c50 - p50).abs() < 0.2, "slides {slides}: card {c50} cpu {p50}");
            assert!((c50 - lag).abs() < 1.0, "slides {slides}: latency {c50} lag {lag}");
            // (With N's slides queued at N, every later present waits behind a gate: the risk is the design's.)
            assert!(deepest >= slides as usize, "slides {slides}: deepest {deepest}");
            assert!(cpu.behind_gate.iter().all(|&d| d == 0));
        }
    }

    // ---- The lock model (2026-12-29 late, the picture ring): the title's present and the pacer's presents share
    // `dlssfg`'s presenting lock; a pacer Present call blocks while 2 or more presents of ours are already queued
    // behind gates not yet let go, until the next gate goes (the 22:09 flight: blocked calls returned 0.9-1.1 ms
    // before a flip, i.e. at a gate's release; 1 or none behind a gate never blocked). ----

    /// What a lock-model flight measured.
    struct Locked {
        /// Display steps after the first second (ms).
        steps: Vec<f64>,
        /// The title's wait for the presenting lock at each of its presents (ms).
        title_wait: Vec<f64>,
        /// The title's present intervals (ms).
        title_interval: Vec<f64>,
        /// Slides planned but never sent (the ring full).
        lost: usize,
        /// Pacer Present calls that blocked.
        blocked: usize,
        /// Title present to N on the screen (ms).
        latency: Vec<f64>,
        /// Every present's list run (= its flip with tearing), in order, after the first second (ms).
        flips: Vec<f64>,
        /// Frames whose own picture was never sent (let go before it was).
        frames_lost: usize,
    }

    /// One present of ours the pacer still has to send, in order.
    #[derive(Clone, Copy)]
    struct ToSend {
        frame: usize,
        /// 0: N's own picture; k: slide k.
        k: u32,
    }

    /// Flies the card grid with the lock: `ring` 0 = the 48990b3a pacer (N's presents sent at once after the
    /// title's present, the lock held through all of them), else the ring of that depth (each present sent once
    /// every gate before it has gone, the lock held for that present alone; at the title's present a frame whose
    /// pictures the ring needs again loses the slides it has not sent). The title presents every `interval` ms
    /// unless held: its next present comes `cpu` ms after its last returned at the soonest.
    fn fly_locked(frames: usize, interval: f64, lag: f64, slides: u32, ring: usize) -> Locked {
        fly_locked_as(frames, interval, lag, slides, ring, false)
    }

    /// [`fly_locked`]; `replace_pending`: the ring as built in 2eeaac2b, where a title present that finds the frame
    /// before still waiting to send its own picture (and no other frame queued) lets that frame go unseen instead of
    /// queueing it (`present::Side::at_title_present` before the 2026-12-29 night fix).
    fn fly_locked_as(frames: usize, interval: f64, lag: f64, slides: u32, ring: usize, replace_pending: bool) -> Locked {
        let step = interval / f64::from(slides + 1);
        let (kept_cost, slide_cost, send_cost, title_hold, cpu) = (0.3, 1.0, 0.3, 0.5, 0.7 * interval);
        let t0 = Instant::now();
        let at = |m: f64| t0 + ms(m);
        let jitter = |n: usize| [0.0, 0.4, -0.3, 0.6, -0.5, 0.2, -0.1][n % 7];
        let cost_swing = |n: usize| [1.0, 0.6, 1.5, 0.8, 1.2, 0.9, 1.4, 0.7][n % 8];
        let mut core = Core::default();
        let mut q: Vec<Q> = Vec::new();
        let (mut value, mut gate_sent, mut signalled) = (0u64, 0u64, 0u64);
        let mut released_at: Vec<(u64, f64)> = Vec::new();
        // Per frame: its title present (when it returned), its anchor value once its own picture was sent.
        let mut title_at: Vec<f64> = Vec::new();
        // (When it came: the latency starts there, whatever it then waited.)
        let mut title_came: Vec<f64> = Vec::new();
        let mut anchor_of: Vec<Option<u64>> = Vec::new();
        let mut todo: std::collections::VecDeque<ToSend> = std::collections::VecDeque::new();
        let mut out = Locked {
            steps: Vec::new(),
            title_wait: Vec::new(),
            title_interval: Vec::new(),
            lost: 0,
            blocked: 0,
            latency: Vec::new(),
            flips: Vec::new(),
            frames_lost: 0,
        };
        // The pacer: busy sending until `busy_until`; blocked on a gate's release first when `blocked_on`.
        let mut busy_until = 0.0f64;
        let mut blocked_on: Option<ToSend> = None;
        // Old pacer: holds the lock from the first send of a frame's train to its last.
        let mut train_holds = false;
        // The title: wants to present at `title_wants`, waits for the lock since `title_since`.
        let mut title_wants = 0.0f64;
        let mut title_since: Option<f64> = None;
        let mut last_return: Option<f64> = None;
        let end = frames as f64 * interval + 300.0;
        let dt = 0.05;
        let mut now = 0.0;
        while now < end {
            // The present queue, in order (as `fly`).
            let mut free = 0.0f64;
            for e in q.iter_mut() {
                if let Some(d) = e.done {
                    free = free.max(d);
                    continue;
                }
                let ready = match e.gate {
                    Some(g) => released_at.iter().find(|(v, _)| *v >= g).map_or(f64::INFINITY, |&(_, t)| t),
                    None => e.ready,
                };
                let start = ready.max(free);
                if start + e.cost <= now {
                    e.done = Some(start + e.cost);
                    free = start + e.cost;
                } else {
                    break;
                }
            }
            let completed = q.iter().take_while(|e| e.done.is_some()).last().map_or(0, |e| e.value);
            let t = core.turn(at(now), completed);
            if let Some(v) = t.release
                && v > signalled
            {
                signalled = v;
                released_at.push((v, now));
            }
            let gates_open = signalled >= gate_sent;
            let pacer_free = now >= busy_until && blocked_on.is_none();
            // The title's present: it takes the lock when the pacer does not hold it.
            if title_at.len() < frames && now >= title_wants && title_since.is_none() {
                title_since = Some(now);
            }
            let lock_held_by_pacer = !pacer_free || (ring == 0 && train_holds);
            if let Some(since) = title_since
                && !lock_held_by_pacer
            {
                let n = title_at.len();
                let ret = now + title_hold;
                out.title_wait.push(now - since);
                if let Some(l) = last_return {
                    out.title_interval.push(ret - l);
                }
                last_return = Some(ret);
                title_since = None;
                title_wants = (ret + cpu - title_hold).max((n + 1) as f64 * interval);
                // The ring: the frames still sending need their pictures; past the depth the oldest loses its
                // unsent slides (its own picture is kept).
                if ring > 0 {
                    let alive = |todo: &std::collections::VecDeque<ToSend>| {
                        let mut f: Vec<usize> = todo.iter().map(|s| s.frame).collect();
                        f.dedup();
                        f
                    };
                    while alive(&todo).len() + 1 > ring {
                        let oldest = todo.front().map(|s| s.frame).unwrap_or(usize::MAX);
                        let before = todo.len();
                        todo.retain(|s| s.frame != oldest || s.k == 0);
                        out.lost += before - todo.len();
                        if todo.len() == before {
                            break;
                        }
                    }
                }
                // (2eeaac2b: the frame before, alone and its own picture not yet sent, is let go unseen.)
                if ring > 0 && replace_pending && todo.front().is_some_and(|s| s.k == 0) {
                    let f = todo.front().map(|s| s.frame);
                    if todo.iter().all(|s| Some(s.frame) == f) {
                        out.lost += todo.len().saturating_sub(1);
                        out.frames_lost += 1;
                        todo.clear();
                    }
                }
                title_at.push(ret);
                title_came.push(since);
                anchor_of.push(None);
                for k in 0..=slides {
                    todo.push_back(ToSend { frame: n, k });
                }
                // (Its presents may go once the title's present has let the lock go.)
                busy_until = busy_until.max(ret);
            }
            // The pacer: the next present, if it may go.
            let pacer_free = now >= busy_until && blocked_on.is_none();
            if let Some(s) = blocked_on
                && released_at.last().is_some_and(|&(_, t)| t >= now - dt)
            {
                blocked_on = None;
                busy_until = now + send_cost;
                let _ = s;
            }
            if pacer_free {
                if ring == 0 {
                    train_holds = todo.front().is_some_and(|s| title_at.get(s.frame).is_some_and(|&t| t <= now));
                }
                let next = todo.front().copied().filter(|s| title_at.get(s.frame).is_some_and(|&t| t <= now));
                let may = next.is_some() && (ring == 0 || gates_open);
                if let (Some(s), true) = (next, may) {
                    todo.pop_front();
                    let behind = behind_gate(&q, &released_at);
                    let p = (s.frame as f64) * interval;
                    value += 1;
                    if s.k == 0 {
                        q.push(Q { ready: (p + lag + jitter(s.frame)).max(now), cost: kept_cost, gate: None, done: None, value, title: Some(title_came[s.frame]) });
                        core.kept(value, at(now), ms(interval));
                        anchor_of[s.frame] = Some(value);
                    } else if let Some(anchor) = anchor_of[s.frame] {
                        gate_sent += 1;
                        q.push(Q {
                            ready: f64::INFINITY,
                            cost: slide_cost * cost_swing(gate_sent as usize),
                            gate: Some(gate_sent),
                            done: None,
                            value,
                            title: None,
                        });
                        core.slide(anchor, value, ms(step * f64::from(s.k)), Some(gate_sent), at(now), ms(interval));
                    }
                    if behind >= 2 {
                        out.blocked += 1;
                        blocked_on = Some(s);
                    } else {
                        busy_until = now + send_cost;
                    }
                }
            }
            now += dt;
        }
        let mut shown: Vec<f64> = q.iter().filter_map(|e| e.done).collect();
        shown.sort_by(f64::total_cmp);
        out.steps = steps(&shown);
        out.flips = shown.iter().copied().filter(|&t| t > 1_000.0).collect();
        out.latency = q.iter().filter_map(|e| Some(e.done? - e.title.filter(|&t| t > 1_000.0)?)).collect();
        out.title_wait.drain(..out.title_wait.len().min(50));
        out.title_interval.drain(..out.title_interval.len().min(50));
        out
    }

    #[test]
    fn the_ring_frees_the_title_and_keeps_the_spacing() {
        for (slides, lag, fps) in [(3u32, 29.0, 46.0), (3, 31.0, 49.0), (1, 29.0, 49.0), (1, 31.0, 46.0), (2, 30.0, 47.0)] {
            let interval = 1_000.0 / fps;
            let want = interval / f64::from(slides + 1);
            let mut row = Vec::new();
            for ring in [0usize, 2, 3] {
                let mut l = fly_locked(200, interval, lag, slides, ring);
                let (s50, s95) = (pct(&mut l.steps, 0.5), pct(&mut l.steps, 0.95));
                let (w95, w99) = (pct(&mut l.title_wait, 0.95), pct(&mut l.title_wait, 0.99));
                let (i50, i95) = (pct(&mut l.title_interval, 0.5), pct(&mut l.title_interval, 0.95));
                let lat = pct(&mut l.latency, 0.5);
                let long = l.title_wait.iter().filter(|&&w| w > 2.0).count();
                eprintln!(
                    "{slides} slides, card {lag} ms behind, {fps} fps, ring {ring}: step p50 {s50:.2} p95 {s95:.2} ms; title lock wait p95 {w95:.2} p99 {w99:.2} ms, over 2 ms {long} of {}; title interval p50 {i50:.2} p95 {i95:.2} ms; blocked {}; lost slides {}; latency p50 {lat:.2} ms",
                    l.title_wait.len(),
                    l.blocked,
                    l.lost
                );
                row.push((s50, s95, w95, i95, l.lost, l.blocked, lat));
            }
            let (old, r3) = (row[0], row[2]);
            // The ring: the title's wait is gone, nothing lost, the steps as before (p50/p95 within 0.3 ms).
            assert!(r3.2 < 1.0, "slides {slides}: ring 3 title wait p95 {}", r3.2);
            assert_eq!(r3.4, 0, "slides {slides}: ring 3 lost slides");
            assert_eq!(r3.5, 0, "slides {slides}: ring 3 blocked presents");
            assert!((r3.0 - want).abs() < 0.3 && (r3.0 - old.0).abs() < 0.3, "slides {slides}: step p50 {} old {}", r3.0, old.0);
            assert!((r3.1 - old.1).abs() < 0.3, "slides {slides}: step p95 {} old {}", r3.1, old.1);
            // (Latency: the held title was back pressure, it came later against the card; free, it comes as soon as
            // its own work allows, so N's latency is the card's lag again, as with 1 slide in the flights.)
            assert!((r3.6 - lag).abs() < 1.0 && r3.6 >= old.6 - 0.5, "slides {slides}: latency {} old {} lag {lag}", r3.6, old.6);
            // (Depth 2 is too shallow with the card 31 ms behind: the title's present after next comes before N's last
            // slide may go, and N loses it. So no 2-deep ring: below the depth's memory the old pacer.)
            let r2 = row[1];
            assert!(r2.2 < 1.0, "slides {slides}: ring 2 {r2:?}");
        }
    }

    /// What reaches the screen of `flips` (ms): independent flip (tearing) shows each at its flip; composed (the
    /// desktop compositor at `refresh` Hz, a topmost overlay on 2026-12-29 night) shows at most one picture a vblank,
    /// the last one ready by it, and lets the rest go.
    fn on_screen(flips: &[f64], composed: bool, refresh: f64) -> Vec<f64> {
        if !composed {
            return flips.to_vec();
        }
        let p = 1_000.0 / refresh;
        let mut shown: Vec<f64> = Vec::new();
        for &t in flips {
            let vblank = (t / p).ceil() * p;
            if shown.last() != Some(&vblank) {
                shown.push(vblank);
            }
        }
        shown
    }

    /// The 2026-12-29 chain 5 flights (exe affb6c13, composed): the ring showed 98 pictures a second against 166 with
    /// RING=0. Cause: with the card ~31-33 ms behind the title, N+1's own picture waits for N's last gate (anchor +
    /// 3/4 interval), and the title's present of N+2 comes before that; the 2eeaac2b ring then let N+1 go unseen
    /// (not counted) and took N+2, whose own picture's list runs a whole card lag later: so every other frame was
    /// lost, composed or not. Queued behind it instead, every frame is shown and the steps are kept.
    #[test]
    fn the_ring_shows_every_frame_composed_or_not() {
        for (slides, lag, fps) in [(3u32, 33.0, 46.0), (3, 31.0, 46.0), (1, 33.0, 46.0), (1, 36.0, 46.0)] {
            let interval = 1_000.0 / fps;
            let mut rows = Vec::new();
            for (name, ring, replace) in [("ring 0", 0usize, false), ("ring 2eeaac2b", 3, true), ("ring fixed", 3, false)] {
                let l = fly_locked_as(200, interval, lag, slides, ring, replace);
                for composed in [false, true] {
                    let shown = on_screen(&l.flips, composed, 240.0);
                    let span = (shown.last().copied().unwrap_or(0.0) - shown.first().copied().unwrap_or(0.0)).max(1.0);
                    let per_s = (shown.len().saturating_sub(1)) as f64 * 1_000.0 / span;
                    let mut st: Vec<f64> = shown.windows(2).map(|w| w[1] - w[0]).collect();
                    let (s50, s95) = (pct(&mut st, 0.5), pct(&mut st, 0.95));
                    let longest = st.iter().copied().fold(0.0, f64::max);
                    eprintln!(
                        "{slides} slides, card {lag} ms behind, {fps} fps, {name}, {}: shown {per_s:.1}/s, step p50 {s50:.2} p95 {s95:.2} longest {longest:.2} ms; frames lost {}, slides lost {}",
                        if composed { "composed" } else { "independent" },
                        l.frames_lost,
                        l.lost
                    );
                    rows.push((name, composed, per_s, s95, longest, l.frames_lost));
                }
            }
            let get = |n: &str, c: bool| *rows.iter().find(|r| r.0 == n && r.1 == c).expect("flown");
            // The 2eeaac2b ring loses frames (3 slides: about every other one, as flown).
            if slides == 3 {
                let old = get("ring 2eeaac2b", true);
                assert!(old.5 > 50, "slides {slides} lag {lag}: old ring lost {} frames", old.5);
            }
            for composed in [false, true] {
                let (r0, fixed) = (get("ring 0", composed), get("ring fixed", composed));
                assert_eq!(fixed.5, 0, "slides {slides} lag {lag}: the fixed ring lost frames");
                // At least as many pictures on the screen as RING=0, and no long hold.
                assert!(fixed.2 >= r0.2 - 1.0, "slides {slides} lag {lag} composed {composed}: shown {} against {}", fixed.2, r0.2);
                assert!(fixed.4 <= r0.4 + 1.0, "slides {slides} lag {lag} composed {composed}: longest {} against {}", fixed.4, r0.4);
            }
        }
    }

    #[test]
    fn the_core_sees_the_cards_steps() {
        // Everything the model flew is in the window: steps and content error on the card's timeline.
        let t0 = Instant::now();
        let mut c = Core::default();
        c.kept(1, t0, ms(20.0));
        c.slide(1, 2, ms(5.0), None, t0, ms(20.0));
        c.turn(t0 + ms(30.0), 1);
        c.turn(t0 + ms(31.0), 2);
        let s = c.take();
        assert_eq!(s.steps_us, vec![1000]);
        assert_eq!(s.step_err_us, vec![4000]);
        assert_eq!(s.content_err_us, vec![4000]);
    }
}
