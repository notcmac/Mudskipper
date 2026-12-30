//! GDFG's side of the presenting (lane gdfg2, 2026-12-22): what Mudskipper's AMD engine's own present
//! path (`host::multi`, `gapframe`, `antilag`) did for its frame generation that cmac's presenting side
//! ([`super::Presenting`]) does not, ported from Mudskipper's AMD engine for [`Generator::Gdfg`] alone. Each
//! is behind a switch; with any other generator nothing here runs, and NVIDIA's paths are as they were.
//!
//! - The AMD engine's pacing, "ready first" (`CMAC_GDFG_PACE=1`; off by default since lane gdfgfix, see [`pace_on`]): a frame's pictures
//!   wait until the card has made its in-between frames (the fence behind them, [`Gate`]); then the first is
//!   shown at once, none sooner than a step after the last picture shown (the step the title's averaged
//!   frame time over the pictures a frame shows), with the AMD engine's room and catch-up ([`shown_at`]);
//!   each after it a step later. Not made within two of the title's frames (a true hitch): the in-between
//!   frames are left out, the title's own picture shown. cmac's own pacer, by contrast, shows the first
//!   generated picture as soon as its list is sent, and the others at steps from the present, shifted by at
//!   most a step for the card's making time; it keeps no step against the last picture shown, so a title's
//!   own picture caught up at a present and the next frame's first picture could follow each other at once.
//!   The steps, how late the pictures were made and how far each step was off are said every five seconds
//!   and go to the black box (`gdfg_pace`, `gdfg_lane`), as the AMD engine's `Spacing` line.
//! - Gap frames (`CMAC_GDFG_GAPS` or `MUD_FG_GAP_FILL`, off by default; [`crate::gdfg::gapframe`]): after
//!   the title's own picture is shown, if its next frame is not here by `CMAC_GDFG_GAP_LATE` (or
//!   `MUD_FG_GAP_LATE`, 1.25) steps, the picture carried on along its own motion is shown (never counted as
//!   frame generation); the next frame's in-between pictures of times already passed are then left out. In
//!   the AMD engine they filled the gaps of its frames alone (frame generation off), on its compute lane; in
//!   cmac the window's presents go on the graphics queue, so they are made there too, and with GDFG on
//!   (2x to 4x) they fill the gaps past its in-between frames: they help where the title's frame is late on
//!   the processor (the card idle), not where the card is.
//! - In-between frames on a compute queue of their own (`CMAC_GDFG_ASYNC` or `MUD_FRAMEGEN_ASYNC`, off by
//!   default; the AMD engine had it on): the title's picture is copied on the graphics queue, the compute
//!   queue waits for that copy on the card and makes the in-between frames while the title's next frame is
//!   drawn, and signals a fence of its own, which the pictures wait for ([`Gate`]); the next list of ours on
//!   the graphics queue waits for it on the card and puts the pictures back to their states of rest
//!   ([`LaneBack`]). A real compute queue (`D3D12_COMMAND_LIST_TYPE_COMPUTE`), new to cmac: its "compute"
//!   host queue is a second direct queue but with `CMAC_ASYNC_COMPUTE=1` (`crate::queues::compute_type`).
//!   Where the card gives none, the graphics queue as before (said, and in the black box).
//! - Anti-Lag 2's frame generation marks ([`crate::antilag::gdfg_marks`]).
//! - The debug shots' key ([`poll_shot_key`]: Ctrl+F12, `CMAC_GDFG_SHOT_KEY`).

use std::any::Any;
use std::time::{Duration, Instant};

use super::*;
use mudskipper_blackbox::schema::{EventKind, StrId};
use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_QUEUE_DESC, ID3D12CommandQueue};

/// What the card's time of a gap frame's list goes under.
const CARD_GAP: &str = "layer: GDFG's gap frames";

// ---- switches ----

/// The first of `names` set, trimmed.
fn value(names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| std::env::var(n).ok()).map(|v| v.trim().to_owned())
}

/// A switch's value: on for `1` or `on`, off for `0` or `off`, `default` otherwise. Pure.
fn flag(value: Option<&str>, default: bool) -> bool {
    match value {
        Some("1" | "on") => true,
        Some("0" | "off") => false,
        _ => default,
    }
}

/// Says a switch once, to the log and the black box.
fn said(name: &str, on: impl std::fmt::Display, what: &str) {
    tracing::info!(%on, "GDFG: {what} ({name})");
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::setting(name, &on.to_string());
    }
}

/// `CMAC_GDFG_PACE`: the AMD engine's ready-first pacing for GDFG's pictures (off unless `1` or `on`).
///
/// Off by default since lane gdfgfix (2026-12-22): in the first in-game run (2x, ray tracing, the card
/// busy) it showed no in-between picture at all. It waits on the processor for the card to have made a
/// frame's in-between pictures, and the card runs about a frame behind the title's present, so they were
/// made 30 to 43 ms after it, after the title's next present (33 ms) had come; that present let them go
/// (cmac keeps one set of pictures, the next frame's copy reuses it; the AMD engine kept a set for each
/// frame in the air), so only the title's own picture was shown: about 30 a second of 30. cmac's own
/// pacer sends the in-between picture's present at once, behind its making on the graphics queue (the
/// card keeps the order), as it does for MVFG.
pub(super) fn pace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag(value(&["CMAC_GDFG_PACE"]).as_deref(), false);
        said("gdfg.pace", u8::from(on), "the AMD engine's pacing, ready first");
        on
    })
}

/// `CMAC_GDFG_GAPS` / `MUD_FG_GAP_FILL`: gap frames (off unless `1` or `on`); with [`pace_on`] only.
pub(super) fn gaps_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = flag(value(&["CMAC_GDFG_GAPS", "MUD_FG_GAP_FILL"]).as_deref(), false);
        let on = asked && pace_on();
        if asked && !on {
            tracing::warn!("GDFG: gap frames need its own pacing (CMAC_GDFG_PACE); none made");
        }
        said("gdfg.gaps", format!("{} late {:.2}", u8::from(on), gap_late()), "gap frames while the title's next frame is late");
        on
    })
}

/// `CMAC_GDFG_GAP_LATE` / `MUD_FG_GAP_LATE=<1.05 to 3>` (1.25): how many steps after the title's own
/// picture its next frame is late and a gap frame shown.
fn gap_late() -> f32 {
    static LATE: OnceLock<f32> = OnceLock::new();
    *LATE.get_or_init(|| gap_late_of(value(&["CMAC_GDFG_GAP_LATE", "MUD_FG_GAP_LATE"]).as_deref()).unwrap_or(GAP_LATE))
}

/// [`gap_late`]'s default (the AMD engine's).
const GAP_LATE: f32 = 1.25;

/// [`gap_late`]'s value, if one in its range. Pure.
fn gap_late_of(value: Option<&str>) -> Option<f32> {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| (1.05..=3.0).contains(v))
}

/// `CMAC_GDFG_ASYNC` / `MUD_FRAMEGEN_ASYNC`: in-between frames on a compute queue of their own (off unless
/// `1` or `on`); with [`pace_on`] only.
pub(super) fn async_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = flag(value(&["CMAC_GDFG_ASYNC", "MUD_FRAMEGEN_ASYNC"]).as_deref(), false);
        let on = asked && pace_on();
        if asked && !on {
            tracing::warn!("GDFG: the compute lane needs its own pacing (CMAC_GDFG_PACE); on the graphics queue");
        }
        said("gdfg.async", u8::from(on), "in-between frames on a compute queue of their own");
        on
    })
}

/// `CMAC_GDFG_PACE_ROOM` / `MUD_FG_PACE_ROOM=<0 to 0.5>` (0.5): how long (a share of a step) a frame's
/// first picture may wait past being made before its steps are shortened towards it ([`shown_at`]).
fn room() -> f32 {
    static ROOM: OnceLock<f32> = OnceLock::new();
    *ROOM.get_or_init(|| {
        value(&["CMAC_GDFG_PACE_ROOM", "MUD_FG_PACE_ROOM"])
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| (0.0..=0.5).contains(v))
            .unwrap_or(0.5)
    })
}

// ---- the AMD engine's pacing (its `host::multi`, pure parts) ----

/// The title's frame time as its presents come (an average), within these.
const LEAST: Duration = Duration::from_millis(4);
const MOST: Duration = Duration::from_millis(200);
/// The share of a new interval in the average.
const FOLLOW: f64 = 0.2;
/// Past this many of the title's frame times after its present, in-between frames not yet made are left out
/// (a true hitch).
const HITCH: u32 = 2;
/// How often the pacing's lines are said.
const PACE_LINE: Duration = Duration::from_secs(5);
/// The card's time to make a gap frame assumed before one was made.
const MAKING_FIRST: Duration = Duration::from_millis(2);

/// The average with a new interval: [`FOLLOW`] of the way to it. Pure.
fn average(was: Option<Duration>, new: Duration) -> Duration {
    let new = new.clamp(LEAST, MOST);
    match was {
        None => new,
        Some(was) => was.mul_f64(1.0 - FOLLOW) + new.mul_f64(FOLLOW),
    }
}

/// When a picture ready at `ready` is shown, the last one having been shown at `last`: a step of `step` after
/// it, or when ready if that is later; at once when ready, `behind`. A frame's first picture (`first`) whose
/// turn comes more than the room (a share of a step) after it was ready has its step shortened by up to an
/// eighth, so the pictures come back towards their making. Pure (the AMD engine's `shown_with_room`).
fn shown_at(ready: Instant, last: Option<Instant>, step: Duration, behind: bool, first: bool, room: f32) -> Instant {
    match last {
        Some(last) if !behind => {
            let due = last + step;
            let catch_up = if first {
                due.saturating_duration_since(ready).saturating_sub(step.mul_f32(room)).min(step / 8)
            } else {
                Duration::ZERO
            };
            ready.max(due - catch_up)
        }
        _ => ready,
    }
}

/// How far ahead a gap frame shown `elapsed` after its real picture is carried on, for a title frame time
/// `frame_time`: that share of it, a whole frame at most. Pure.
fn ahead_of(elapsed: Duration, frame_time: Duration) -> f32 {
    if frame_time.is_zero() {
        return 0.0;
    }
    (elapsed.as_secs_f32() / frame_time.as_secs_f32()).clamp(0.0, crate::gdfg::gapframe::MOST_AHEAD)
}

/// When a gap frame is begun after a real picture shown at `at`, pictures `step` apart: once the next is
/// `late` steps late, less the card's time to make one (`making`). Pure.
fn gap_due(at: Instant, step: Duration, late: f32, making: Duration) -> Instant {
    (at + step.mul_f32(late)).checked_sub(making).unwrap_or(at).max(at)
}

/// Which of a frame's `each` in-between pictures are still ahead of a gap frame carried `ahead` of a
/// frame on (none: all): those at a later time of the frame. Pure.
fn still_ahead(each: u32, ahead: Option<f32>) -> impl Iterator<Item = usize> {
    (0..each).filter(move |&i| ahead.is_none_or(|a| (i + 1) as f32 / (each + 1) as f32 > a + 1e-3)).map(|i| i as usize)
}

/// The 10th, 50th and 90th percentiles and the largest of `values`; zeros with none. Pure.
fn spread(values: &[f32]) -> [f32; 4] {
    if values.is_empty() {
        return [0.0; 4];
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |q: f32| sorted[((sorted.len() - 1) as f32 * q).round() as usize];
    [at(0.1), at(0.5), at(0.9), *sorted.last().unwrap_or(&0.0)]
}

/// Frames generated for in a window before "none shown" is said.
const SHOWN_FRAMES_LEAST: u64 = 30;

/// Frame generation ran for frames enough and showed fewer in-between pictures than a tenth of them (the
/// first in-game run: none, about 30 shown a second of 30). Pure.
fn nothing_shown(generated: u64, frames: u64) -> bool {
    frames >= SHOWN_FRAMES_LEAST && generated * 10 < frames
}

fn millis(d: Duration) -> f32 {
    d.as_secs_f32() * 1e3
}

/// The steps between the pictures shown, for the lines every [`PACE_LINE`] (the AMD engine's `Spacing`).
#[derive(Default)]
struct Spacing {
    last: Option<Instant>,
    /// Each step's distance from its due step, in milliseconds.
    off: Vec<f32>,
    shown: u64,
    /// Frames whose in-between pictures were left out after a true hitch.
    late: u64,
    /// Per frame: how long after the title's present its in-between pictures were made.
    made_after: Vec<f32>,
    jobs: u64,
    /// In-between pictures shown, the title's own shown, in-between pictures made for a frame but let go
    /// unshown, and the title's frames generated for (lane gdfgfix: the black box's `gdfg_shown`).
    generated: u64,
    kept: u64,
    let_go: u64,
    frames: u64,
}

impl Spacing {
    /// A picture shown at `at`, due a whole number of steps of `step` after the last.
    fn shown(&mut self, at: Instant, step: Duration) {
        if let Some(last) = self.last
            && !step.is_zero()
        {
            let (taken, step) = (at.saturating_duration_since(last).as_secs_f64(), step.as_secs_f64());
            let steps = (taken / step).round().max(1.0);
            // (A gap of more than three steps is a pause, not a step.)
            if steps <= 3.0 {
                self.off.push(((taken - steps * step).abs() * 1e3) as f32);
            }
        }
        self.last = Some(at);
        self.shown += 1;
    }

    /// The mean, the 95th percentile and the largest distance from the due step, in milliseconds.
    fn summary(off: &[f32]) -> (f32, f32, f32) {
        if off.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let mut sorted = off.to_vec();
        sorted.sort_by(f32::total_cmp);
        let mean = sorted.iter().sum::<f32>() / sorted.len() as f32;
        let p95 = sorted[((sorted.len() - 1) as f32 * 0.95).round() as usize];
        (mean, p95, *sorted.last().unwrap_or(&0.0))
    }
}

// ---- the compute lane ----

/// The compute queue of [`async_on`], with its fence and its lists (the AMD engine's `Lane`).
struct Lane {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    signalled: u64,
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
}

// SAFETY: D3D12 objects are free-threaded; a lane is used under `LANE`'s lock.
unsafe impl Send for Lane {}

/// The lane, made at the first use; `Err`: the card gave none (not tried again).
static LANE: Mutex<Option<Result<Lane, ()>>> = Mutex::new(None);

fn lane_make(host: &Host) -> Result<Lane, ()> {
    let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COMPUTE, ..Default::default() };
    // SAFETY: plain creations of objects of ours.
    let made = unsafe {
        host.device.CreateCommandQueue::<ID3D12CommandQueue>(&desc).and_then(|queue| {
            let fence = host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)?;
            Ok((queue, fence))
        })
    };
    match made {
        Ok((queue, fence)) => {
            // (GDFG's card time is read in the graphics queue's clock: not taken on a lane whose clock
            // differs.)
            // SAFETY: our queue.
            let clock = unsafe { queue.GetTimestampFrequency() }.ok();
            let same = clock.is_some() && clock == crate::gdfg::costs::graphics_frequency();
            tracing::info!(
                same_clock = same,
                amd = host.is_amd(),
                "GDFG: in-between frames made on a compute queue of their own (CMAC_GDFG_ASYNC)"
            );
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::setting("gdfg.lane", if same { "compute" } else { "compute (untimed: another clock)" });
            }
            LANE_CLOCK_SAME.store(same, Relaxed);
            Ok(Lane { queue, fence, signalled: 0, lists: Vec::new() })
        }
        Err(e) => {
            tracing::warn!(error = %e, "GDFG: no compute queue of its own; its frames are made on the graphics queue");
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::setting("gdfg.lane", "none (graphics queue)");
            }
            Err(())
        }
    }
}

/// The lane's timestamps tick as the graphics queue's (GDFG's card time is taken there too).
static LANE_CLOCK_SAME: AtomicBool = AtomicBool::new(false);

/// Whether GDFG's frames are made on the lane now: the switch, and the lane there (made at the first ask).
pub(super) fn lane_ready(host: &Host) -> bool {
    if !async_on() {
        return false;
    }
    let mut lane = held(&LANE);
    lane.get_or_insert_with(|| lane_make(host)).is_ok()
}

/// Records with `record` on a list of the lane whose last work has run, which the lane runs once `after`
/// (a fence of ours on the graphics queue, and its value) is reached on the card, signalling its fence
/// behind it: the fence and its value, with `record`'s result; none where no list could be had or run.
fn on_lane<R>(host: &Host, after: (&ID3D12Fence, u64), record: impl FnOnce(&ID3D12GraphicsCommandList) -> R) -> Option<(R, ID3D12Fence, u64)> {
    let mut slot = held(&LANE);
    let Some(Ok(lane)) = slot.as_mut() else { return None };
    // SAFETY: our fence.
    let reached = unsafe { lane.fence.GetCompletedValue() };
    let at = match lane.lists.iter().position(|(_, _, done_at)| *done_at <= reached) {
        Some(at) => at,
        None => {
            // SAFETY: plain creations of objects of ours.
            let made = unsafe {
                host.device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_COMPUTE).and_then(|allocator| {
                    let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list))
                })
            };
            let (allocator, list) = made.inspect_err(|e| tracing::warn!(error = %e, "GDFG: no compute list")).ok()?;
            lane.lists.push((allocator, list, 0));
            lane.lists.len() - 1
        }
    };
    let next = lane.signalled + 1;
    let (allocator, list, done_at) = &mut lane.lists[at];
    // SAFETY: nothing recorded on the list runs any more (its fence value reached); the list is closed before
    // it runs; our queue and fences.
    let out = unsafe {
        allocator.Reset().ok()?;
        list.Reset(&*allocator, None).ok()?;
        crate::gdfg::costs::untimed(!LANE_CLOCK_SAME.load(Relaxed));
        let out = record(list);
        crate::gdfg::costs::untimed(false);
        list.Close().ok()?;
        lane.queue.Wait(after.0, after.1).ok()?;
        lane.queue.ExecuteCommandLists(&[Some(list.cast().ok()?)]);
        lane.queue.Signal(&lane.fence, next).ok()?;
        out
    };
    *done_at = next;
    lane.signalled = next;
    Some((out, lane.fence.clone(), next))
}

/// Waits (at most `most`) until the lane's work has all run.
fn lane_idle(most: Duration) -> bool {
    let until = Instant::now() + most;
    loop {
        let done = match held(&LANE).as_ref() {
            // SAFETY: our fence.
            Some(Ok(lane)) => (unsafe { lane.fence.GetCompletedValue() }) >= lane.signalled,
            _ => true,
        };
        if done {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// What the next list of ours on the graphics queue does first after a frame's in-between frames were sent
/// to the lane: waits on the card for the lane's fence, and puts the frame's pictures back to their states of
/// rest (the lane leaves the title's kept picture as a shader's read and the generated ones in unordered
/// access; a compute list cannot move them to the graphics stages' states).
pub(super) struct LaneBack {
    fence: ID3D12Fence,
    value: u64,
    pictures: Arc<Pictures>,
}

impl LaneBack {
    /// The wait, for [`Host::run_own_after`].
    pub(super) fn after(&self) -> (&ID3D12Fence, u64) {
        (&self.fence, self.value)
    }

    /// What the list that puts the pictures back names, for [`Presenting::retire`].
    pub(super) fn into_held(self) -> Box<dyn Any + Send> {
        Box::new(self.pictures)
    }

    /// The pictures back to their states of rest, on `list` (open, of the graphics queue).
    pub(super) fn record(&self, list: &ID3D12GraphicsCommandList) {
        let mut back: Vec<_> =
            self.pictures.generated.iter().map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST)).collect();
        back.push(transition(&self.pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST));
        // SAFETY: an open list of ours; our pictures in the states the lane left them in.
        unsafe { list.ResourceBarrier(&back) };
    }
}

// ---- the side ----

/// What a frame's pictures wait for before their times are set ([`pace_on`]): the fence behind its
/// in-between frames (our graphics fence, or the lane's) and its value, the title's present, and the step.
pub(super) struct Gate {
    fence: ID3D12Fence,
    value: u64,
    at: Instant,
    step: Duration,
    on_lane: bool,
}

/// What a gap frame after a frame's own picture is made from: GDFG's prepare pass of that frame (its stash
/// of the game's motion) and our copy of its HUD-less picture.
struct GapSource {
    game: u64,
    hudless: ID3D12Resource,
}

/// The title's own picture last shown, while a gap frame after it may come.
struct LastReal {
    source: GapSource,
    at: Instant,
    step: Duration,
}

/// GDFG's side of a presenting side ([`super::Presenting::gdfg`]).
#[derive(Default)]
pub(super) struct Side {
    /// The title's frame time, averaged as the AMD engine's pacer did.
    interval: Option<Duration>,
    /// The step between pictures of the frame being shown.
    step: Duration,
    /// When our presenting side last showed a picture.
    last_shown: Option<Instant>,
    /// The frame's pictures wait for their in-between frames to be made.
    pub(super) gate: Option<Gate>,
    /// The first picture of the frame goes at once when made (after a gap frame), not a step after the last.
    at_once: bool,
    spacing: Spacing,
    since: Option<Instant>,
    // (Gap frames.)
    /// What a gap frame after this frame's own picture would be made from, until it is shown.
    gap_next: Option<GapSource>,
    last: Option<LastReal>,
    /// A gap frame was shown since the title's own last picture: how far ahead it was carried.
    filled: Option<f32>,
    /// Our gap frames' textures, used in turn, for pictures of this description; the one shown last.
    gap_outs: Vec<ID3D12Resource>,
    gap_key: Option<(u64, u32, i32)>,
    turn: usize,
    gap_shown: Option<ID3D12Resource>,
    /// The card's time to make one (an average; 0 none made), and the one in the making (our fence's
    /// value behind it, when it was begun).
    making: Duration,
    gap_made: Option<(u64, Instant)>,
    gaps_shown: u64,
    came_first: u64,
    not_made: u64,
    without: u64,
    made_ms: Vec<f32>,
    ahead: Vec<f32>,
    /// Our copy of the frame's HUD-less picture (for the lane and the gap frames), in the state of a
    /// shader's read outside the pixel stage between uses, with the description it was made for.
    hudless_copy: Option<(ID3D12Resource, (u64, u32, i32))>,
    // (The lane.)
    pub(super) lane_back: Option<LaneBack>,
    /// What lists of the lane name, each until the lane's fence passes its value.
    lane_held: Vec<(u64, Box<dyn Any + Send>)>,
    lane_late: u64,
}

impl Side {
    /// The title presented again, `step` after its last present.
    pub(super) fn frame_time(&mut self, step: Duration) {
        self.interval = Some(average(self.interval, step));
    }

    /// GDFG's pictures are paced here (GDFG runs and [`pace_on`]).
    pub(super) fn paces() -> bool {
        running() == Some(Generator::Gdfg) && pace_on()
    }

    /// A newer frame of the title's is here: no gap frame after the last picture any more. How far ahead the
    /// gap frame shown since, if one was, was carried on.
    pub(super) fn newer(&mut self) -> Option<f32> {
        if let Some(last) = self.last.take()
            && Instant::now() >= gap_due(last.at, last.step, gap_late(), self.making_now())
        {
            // (Due, and the title's frame came first.)
            self.came_first += 1;
        }
        self.filled.take()
    }

    fn making_now(&self) -> Duration {
        if self.making.is_zero() { MAKING_FIRST } else { self.making }
    }

    /// Our copy of the HUD-less picture `hudless` for pictures of `size`, made at the first use (none where
    /// the sizes differ or it cannot be made).
    pub(super) fn hudless_copy(&mut self, hudless: &ID3D12Resource, size: [u32; 2]) -> Option<ID3D12Resource> {
        let (desc, key) = describe(hudless);
        if [desc.Width as u32, desc.Height] != size {
            return None;
        }
        if let Some((copy, made_for)) = &self.hudless_copy
            && *made_for == key
        {
            return Some(copy.clone());
        }
        let mut desc = desc;
        desc.Alignment = 0;
        desc.Flags = D3D12_RESOURCE_FLAG_NONE;
        let copy = texture(&desc, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)?;
        self.hudless_copy = Some((copy.clone(), key));
        Some(copy)
    }

    /// Mud-Vision's picture ring only (`Presenting::mv_rotate`): our HUD-less copy swapped for another frame's, so
    /// each frame of the ring keeps its own; GDFG never calls it.
    pub(super) fn swap_hudless_copy(
        &mut self,
        other: Option<(ID3D12Resource, (u64, u32, i32))>,
    ) -> Option<(ID3D12Resource, (u64, u32, i32))> {
        std::mem::replace(&mut self.hudless_copy, other)
    }

    /// The frame just generated may have a gap frame after its own picture (`game`: its prepare pass;
    /// `hudless`: our copy of its HUD-less picture).
    pub(super) fn gap_source(&mut self, game: u64, hudless: Option<ID3D12Resource>, reset: bool) {
        self.gap_next = match hudless {
            Some(hudless) if gaps_on() && game != 0 && !reset => Some(GapSource { game, hudless }),
            _ => None,
        };
    }

    /// Something of the lane's list ran with: kept until the lane's fence passes `value`.
    pub(super) fn lane_hold(&mut self, value: u64, thing: Box<dyn Any + Send>) {
        self.lane_held.push((value, thing));
    }

    /// What the lane's lists that have run held is let go; whether the lane has nothing in the air.
    pub(super) fn reap_lane(&mut self) -> bool {
        if self.lane_held.is_empty() && self.lane_back.is_none() {
            return true;
        }
        let reached = match held(&LANE).as_ref() {
            // SAFETY: our fence.
            Some(Ok(lane)) => unsafe { lane.fence.GetCompletedValue() },
            _ => u64::MAX,
        };
        self.lane_held.retain(|(value, _)| *value > reached);
        self.lane_held.is_empty()
    }

    /// A picture was shown at `at`: `kept`, the title's own; `gap`, a gap frame.
    pub(super) fn shown(&mut self, at: Instant, kept: bool, gap: bool) {
        self.last_shown = Some(at);
        self.spacing.shown(at, self.step);
        if kept {
            self.spacing.kept += 1;
        } else if !gap {
            self.spacing.generated += 1;
        }
        if kept && !gap {
            self.filled = None;
            self.last = self.gap_next.take().map(|source| LastReal { source, at, step: self.step });
            if self.last.is_none() && gaps_on() {
                self.without += 1;
            }
        }
    }

    /// `n` in-between pictures made (or queued) for a frame were let go unshown.
    pub(super) fn let_go(&mut self, n: u64) {
        self.spacing.let_go += n;
    }

    /// The title's frame was generated for.
    pub(super) fn generated_for(&mut self) {
        self.spacing.frames += 1;
    }

    /// The texture a [`Shown::Gap`] shows.
    pub(super) fn gap_texture(&self) -> Option<ID3D12Resource> {
        self.gap_shown.clone()
    }

    /// The lines every [`PACE_LINE`], and their black box events.
    pub(super) fn say(&mut self, on_lane: bool) {
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() < PACE_LINE {
            return;
        }
        let s = &mut self.spacing;
        let (mean, p95, most) = Spacing::summary(&s.off);
        let [m10, m50, m90, mmax] = spread(&s.made_after);
        tracing::info!(
            "GDFG frame pacing ({}{}): {} pictures shown in {:.1} s; steps off their due step by {mean:.2} ms in the mean, \
             {p95:.2} at the 95th percentile, {most:.2} at most; in-between frames made after the title's present \
             {m10:.1} / {m50:.1} / {m90:.1} / {mmax:.1} ms (10th / 50th / 90th percentile / most) for {} frames, {} left out \
             after a true hitch",
            if pace_on() { "the AMD engine's, ready first" } else { "cmac's" },
            if on_lane { ", on the compute lane" } else { "" },
            s.shown,
            since.elapsed().as_secs_f64(),
            s.jobs,
            s.late,
        );
        tracing::info!(
            "GDFG shown ({}): {} in-between pictures and {} of the title's own in {:.1} s, {} in-between pictures let go \
             unshown, for {} frames generated for",
            if pace_on() { "the AMD engine's pacing" } else { "cmac's pacer" },
            s.generated,
            s.kept,
            since.elapsed().as_secs_f64(),
            s.let_go,
            s.frames,
        );
        if nothing_shown(s.generated, s.frames) {
            tracing::warn!(
                generated = s.generated,
                frames = s.frames,
                let_go = s.let_go,
                "GDFG: frame generation showed none of its in-between pictures (the screen shows the title's frames alone){}",
                if pace_on() { "; CMAC_GDFG_PACE=0 for cmac's own pacer" } else { "" }
            );
        }
        let us = |ms: f32| (f64::from(ms) * 1e3) as u64;
        if mudskipper_blackbox::running() {
            mudskipper_blackbox::event_with(
                EventKind::GdfgShown,
                u16::from(pace_on()),
                StrId::NONE,
                [s.generated, s.kept, s.let_go, s.frames],
            );
            let aux = u16::from(pace_on()) | (u16::from(on_lane) << 1);
            mudskipper_blackbox::event_with(EventKind::GdfgPace, aux, StrId::NONE, [s.shown, us(mean), us(p95), us(most)]);
            if on_lane {
                mudskipper_blackbox::event_with(EventKind::GdfgLane, 2, StrId::NONE, [s.jobs, self.lane_late, us(m50), us(mmax)]);
            }
        }
        if gaps_on() {
            let [g10, g50, g90, gmax] = spread(&self.made_ms);
            let [a10, a50, a90, _] = spread(&self.ahead);
            tracing::info!(
                "GDFG gap frames (late {:.2} of a step): {} shown (not shown as frame generation), {} not shown (the title's \
                 frame first), {} not made, {} real pictures without what one is made from (no HUD-less picture or game \
                 motion of their own, a reset); made in {g10:.1} / {g50:.1} / {g90:.1} / {gmax:.1} ms, carried on \
                 {a10:.2} / {a50:.2} / {a90:.2} of a frame",
                gap_late(),
                self.gaps_shown,
                self.came_first,
                self.not_made,
                self.without,
            );
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::event_with(
                    EventKind::GdfgGaps,
                    (gap_late() * 100.0).round() as u16,
                    StrId::NONE,
                    [self.gaps_shown, self.came_first, self.not_made, self.without],
                );
            }
            (self.gaps_shown, self.came_first, self.not_made, self.without) = (0, 0, 0, 0);
            self.made_ms.clear();
            self.ahead.clear();
        }
        if let Some(marks) = crate::antilag::gdfg_marks_window() {
            tracing::info!(
                ends = marks[0],
                generated = marks[1],
                real = marks[2],
                refused = marks[3],
                "GDFG: Anti-Lag 2's frame generation marks sent (CMAC_GDFG_ANTILAG_MARKS)"
            );
            if mudskipper_blackbox::running() {
                mudskipper_blackbox::event(EventKind::GdfgMarks, marks);
            }
        }
        self.spacing = Spacing { last: self.spacing.last, ..Spacing::default() };
        self.lane_late = 0;
        self.since = Some(Instant::now());
    }
}

/// Queues the frame's pictures after a generation (GDFG, [`pace_on`]): the in-between ones still ahead of a
/// gap frame shown since (`ahead`), then the title's own, their times set once `gate` (the fence behind the
/// in-between frames and its value) is reached.
pub(super) fn queue(p: &mut Presenting, each: u32, now: Instant, gate: (ID3D12Fence, u64), on_lane: bool, ahead: Option<f32>) {
    let side = &mut p.gdfg;
    let interval = side.interval.unwrap_or(p.interval);
    side.step = interval / (each + 1);
    side.at_once = ahead.is_some();
    let mut left_out = 0;
    // (Placeholders: [`tick`] sets the times once the frames are made.)
    let later = now + interval * HITCH;
    for i in 0..each as usize {
        if still_ahead(each, ahead).any(|k| k == i) {
            p.waiting.push_back((later, Shown::Generated(i)));
        } else {
            left_out += 1;
        }
    }
    DROPPED.fetch_add(left_out, Relaxed);
    side.let_go(left_out);
    p.waiting.push_back((later, Shown::Kept));
    p.anchor = None;
    side.gate = Some(Gate { fence: gate.0, value: gate.1, at: now, step: side.step, on_lane });
}

/// The pacer's GDFG part, before its own (with the lock held): sets a gated frame's times once it is made,
/// and makes and shows a gap frame when one is due. `Some`: the pacer waits that long (the lock let go) and
/// looks again; `None`: its own part goes on.
pub(super) fn tick(p: &mut Presenting, host: &Host) -> Option<Duration> {
    if running() != Some(Generator::Gdfg) {
        return None;
    }
    p.gdfg.reap_lane();
    let now = Instant::now();
    if let Some(gate) = &p.gdfg.gate {
        // SAFETY: a live fence of ours.
        let made = unsafe { gate.fence.GetCompletedValue() } >= gate.value;
        let interval = p.gdfg.interval.unwrap_or(p.interval);
        if !made && now < gate.at + interval * HITCH {
            return Some(Duration::from_micros(200));
        }
        let gate = p.gdfg.gate.take()?;
        let side = &mut p.gdfg;
        side.spacing.jobs += 1;
        if made {
            side.spacing.made_after.push(millis(now.saturating_duration_since(gate.at)));
            let first = if side.at_once { now } else { shown_at(now, side.last_shown, gate.step, false, true, room()) };
            for (k, (at, _)) in p.waiting.iter_mut().enumerate() {
                *at = first + gate.step * k as u32;
            }
        } else {
            // A true hitch: the in-between pictures left out, the title's own shown now (after the frames on the
            // card: the lists keep their order there).
            side.spacing.late += 1;
            if gate.on_lane {
                side.lane_late += 1;
            }
            let before = p.waiting.len();
            p.waiting.retain(|(_, shown)| *shown == Shown::Kept);
            DROPPED.fetch_add((before - p.waiting.len()) as u64, Relaxed);
            side.let_go((before - p.waiting.len()) as u64);
            for (at, _) in p.waiting.iter_mut() {
                *at = now;
            }
        }
        side.at_once = false;
        return None;
    }
    // A gap frame in the making: its making time once our fence passes it.
    if let Some((value, begun)) = p.gdfg.gap_made
        && p.observe() >= value
    {
        let took = begun.elapsed();
        let side = &mut p.gdfg;
        side.making = if side.making.is_zero() { took } else { side.making.mul_f32(0.8) + took.mul_f32(0.2) };
        side.made_ms.push(millis(took));
        side.gap_made = None;
    }
    if !p.waiting.is_empty() {
        return None;
    }
    let Some(last) = &p.gdfg.last else {
        return p.gdfg.gap_made.is_some().then_some(Duration::from_micros(500));
    };
    let due = gap_due(last.at, last.step, gap_late(), p.gdfg.making_now());
    if now < due {
        return Some(due - now);
    }
    fill(p, host);
    None
}

/// The gap frame after the title's own last picture: made on a list of ours and shown.
fn fill(p: &mut Presenting, host: &Host) {
    let Some(last) = p.gdfg.last.take() else { return };
    let Some(pictures) = p.pictures.clone() else { return };
    let (desc, key) = describe(&pictures.kept);
    if p.gdfg.gap_key != Some(key) {
        p.gdfg.gap_outs = (0..2).filter_map(|_| texture(&desc, PICTURE_REST)).collect();
        p.gdfg.gap_key = Some(key);
    }
    if p.gdfg.gap_outs.len() < 2 {
        p.gdfg.not_made += 1;
        return;
    }
    let side = &mut p.gdfg;
    side.turn = 1 - side.turn;
    let out = side.gap_outs[side.turn].clone();
    let begun = Instant::now();
    let interval = side.interval.unwrap_or(p.interval);
    let ahead = ahead_of((begun + side.making_now()).saturating_duration_since(last.at), interval);
    let mut made = false;
    let source = &last.source;
    let ran = p.run(host, CARD_GAP, None, |list, _| {
        made = crate::gdfg::gapframe::record(&crate::gdfg::gapframe::Request {
            list,
            game: source.game,
            frame: (&pictures.kept, PICTURE_REST),
            hudless: (&source.hudless, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
            ui: None,
            out: (&out, PICTURE_REST),
            ahead,
        });
    });
    // (What the list names, until it has run.)
    p.retire(Box::new((out.clone(), source.hudless.clone(), pictures.clone())));
    if !ran || !made {
        p.gdfg.not_made += 1;
        return;
    }
    p.gdfg.gap_made = Some((p.sent, begun));
    p.gdfg.gap_shown = Some(out);
    if p.show(host, Shown::Gap).is_some() {
        let side = &mut p.gdfg;
        side.filled = Some(ahead);
        side.gaps_shown += 1;
        side.ahead.push(ahead);
    }
}

/// After a frame's in-between frames were recorded for the lane (`frame` to make them): sends them there,
/// behind our graphics fence's last value. The lane's fence and value to wait for; none where the lane
/// could not take them (the caller makes them on the graphics queue).
pub(super) fn to_lane(
    p: &mut Presenting,
    host: &Host,
    context: &crate::gdfg::Context,
    frame: &crate::gdfg::Frame,
    keep: Box<dyn Any + Send>,
) -> Option<(Result<(), String>, ID3D12Fence, u64)> {
    let pictures = p.pictures.clone()?;
    // (The graphics queue's own fence once Mud-Vision's picture ring has run: the main one never gets that value.)
    let (graphics, sent) = p.behind_graphics();
    let (result, fence, value) = on_lane(host, (&graphics, sent), |list| context.generate(list, frame))?;
    p.gdfg.lane_back = Some(LaneBack { fence: fence.clone(), value, pictures });
    p.gdfg.lane_hold(value, keep);
    Some((result, fence, value))
}

/// Settles the lane (a resize, generation going off): at most `most`.
pub(super) fn settle_lane(p: &mut Presenting, most: Duration) -> bool {
    let idle = lane_idle(most);
    p.gdfg.reap_lane();
    idle
}

/// `CMAC_GDFG_SHOT_KEY`: the key (a virtual-key code, decimal or `0x` hex, held with Ctrl) that asks GDFG
/// for a shot of every debug view of its next in-between frame ([`crate::gdfg::shoot`]; the AMD engine's
/// `[` key, which cmac gives to the mouse's sensitivity): Ctrl+F12 unless set; `0` or `off`: none. Read at
/// most every 50 ms while GDFG generates, with the title's window in front.
pub(super) fn poll_shot_key() {
    static KEY: OnceLock<Option<i32>> = OnceLock::new();
    let Some(key) = *KEY.get_or_init(|| {
        let key = shot_key_of(value(&["CMAC_GDFG_SHOT_KEY"]).as_deref());
        tracing::info!(key = ?key.map(|k| format!("Ctrl+{k:#04x}")), "GDFG: the debug shots' key (CMAC_GDFG_SHOT_KEY)");
        key
    }) else {
        return;
    };
    static LAST: Mutex<(Option<Instant>, bool)> = Mutex::new((None, false));
    let mut last = held(&LAST);
    if last.0.is_some_and(|at| at.elapsed() < Duration::from_millis(50)) {
        return;
    }
    last.0 = Some(Instant::now());
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: plain queries of the foreground window and the keys' states.
    let down = unsafe {
        let window = GetForegroundWindow();
        let ours = !window.is_invalid() && GetWindowThreadProcessId(window, Some(&mut pid)) != 0 && pid == std::process::id();
        ours && GetAsyncKeyState(0x11) < 0 && GetAsyncKeyState(key) < 0
    };
    if down && !last.1 {
        crate::gdfg::shoot();
        tracing::info!("GDFG: a shot of every view of the next in-between frame asked for (CMAC_GDFG_SHOT_KEY)");
        if mudskipper_blackbox::running() {
            mudskipper_blackbox::mark("gdfg shot", 0);
        }
    }
    last.1 = down;
}

/// [`poll_shot_key`]'s key for a value of `CMAC_GDFG_SHOT_KEY`: F12 (0x7B) unless set; none for `0` or
/// `off`; a code from 1 to 254. Pure.
fn shot_key_of(value: Option<&str>) -> Option<i32> {
    match value {
        None | Some("") => Some(0x7B),
        Some("0" | "off") => None,
        Some(v) => {
            let code = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")).map_or_else(|| v.parse::<i32>().ok(), |hex| i32::from_str_radix(hex, 16).ok());
            match code.filter(|c| (1..=254).contains(c)) {
                Some(c) => Some(c),
                None => {
                    tracing::warn!(value = v, "CMAC_GDFG_SHOT_KEY: expected a key code from 1 to 254; Ctrl+F12 kept");
                    Some(0x7B)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switches_read_as_documented() {
        assert!(flag(Some("1"), false) && flag(Some("on"), false) && !flag(Some("0"), true) && !flag(Some("off"), true));
        assert!(flag(None, true) && !flag(None, false) && flag(Some("x"), true));
        assert_eq!(gap_late_of(Some("1.5")), Some(1.5));
        assert_eq!(gap_late_of(Some("1.0")), None);
        assert_eq!(gap_late_of(Some("4")), None);
        assert_eq!(gap_late_of(None), None);
        assert_eq!(shot_key_of(None), Some(0x7B));
        assert_eq!(shot_key_of(Some("off")), None);
        assert_eq!(shot_key_of(Some("0x7A")), Some(0x7A));
        assert_eq!(shot_key_of(Some("120")), Some(120));
        assert_eq!(shot_key_of(Some("999")), Some(0x7B));
    }

    #[test]
    fn the_frame_time_is_an_average_within_bounds() {
        let ms = Duration::from_millis;
        assert_eq!(average(None, ms(20)), ms(20));
        assert_eq!(average(None, ms(1)), LEAST);
        assert_eq!(average(None, ms(900)), MOST);
        let a = average(Some(ms(20)), ms(30));
        assert!(a > ms(21) && a < ms(23), "{a:?}");
    }

    /// The AMD engine's rule: a step after the last, or when ready if later; a first picture well past its
    /// making shortened by an eighth of a step at most; at once when behind or with none before.
    #[test]
    fn a_picture_is_shown_a_step_after_the_last_or_when_ready() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let step = ms(8);
        assert_eq!(shown_at(t, None, step, false, true, 0.5), t);
        assert_eq!(shown_at(t + ms(10), Some(t), step, false, false, 0.5), t + ms(10));
        assert_eq!(shown_at(t, Some(t), step, false, false, 0.5), t + ms(8));
        assert_eq!(shown_at(t, Some(t), step, true, false, 0.5), t);
        // (Ready at t, due 8 ms on: past the room of 4 by 4, shortened by 1 ms, an eighth.)
        assert_eq!(shown_at(t, Some(t), step, false, true, 0.5), t + ms(7));
        // (No room: by an eighth at once.)
        assert_eq!(shown_at(t, Some(t), step, false, true, 0.0), t + ms(7));
        // (Within the room: not moved.)
        assert_eq!(shown_at(t + ms(5), Some(t), step, false, true, 0.5), t + ms(8));
    }

    #[test]
    fn a_gap_frame_is_due_late_less_its_making_and_carried_at_most_a_frame() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(gap_due(t, ms(16), 1.25, ms(2)), t + ms(18));
        assert_eq!(gap_due(t, ms(16), 1.25, ms(40)), t);
        assert!((ahead_of(ms(8), ms(16)) - 0.5).abs() < 1e-6);
        assert_eq!(ahead_of(ms(40), ms(16)), 1.0);
        assert_eq!(ahead_of(ms(8), Duration::ZERO), 0.0);
    }

    /// After a gap frame carried `a` of a frame on, the in-between pictures of earlier times are left out.
    #[test]
    fn in_between_pictures_behind_a_gap_frame_are_left_out() {
        assert_eq!(still_ahead(3, None).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(still_ahead(3, Some(0.3)).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(still_ahead(3, Some(0.5)).collect::<Vec<_>>(), [2]);
        assert_eq!(still_ahead(1, Some(0.5)).count(), 0);
        assert_eq!(still_ahead(1, Some(0.2)).collect::<Vec<_>>(), [0]);
        assert_eq!(still_ahead(3, Some(1.0)).count(), 0);
    }

    #[test]
    fn none_shown_is_told_only_with_frames_enough() {
        assert!(nothing_shown(0, 150));
        assert!(nothing_shown(14, 150));
        assert!(!nothing_shown(15, 150));
        assert!(!nothing_shown(0, 29));
        let mut side = Side::default();
        side.shown(Instant::now(), false, false);
        side.shown(Instant::now(), true, false);
        side.shown(Instant::now(), false, true);
        side.let_go(2);
        side.generated_for();
        assert_eq!((side.spacing.generated, side.spacing.kept, side.spacing.let_go, side.spacing.frames), (1, 1, 2, 1));
    }

    #[test]
    fn the_spacing_counts_steps_off_their_due_step() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut s = Spacing::default();
        for at in [0, 8, 17, 24, 64] {
            s.shown(t + ms(at), ms(8));
        }
        assert_eq!(s.shown, 5);
        // (0 → 8: 0 off; 8 → 17: 1; 17 → 24: 1; 24 → 64: a pause, left out.)
        assert_eq!(s.off.len(), 3);
        let (mean, _, most) = Spacing::summary(&s.off);
        assert!((mean - 2.0 / 3.0).abs() < 0.01 && (most - 1.0).abs() < 0.01, "{mean} {most}");
        assert_eq!(spread(&[]), [0.0; 4]);
    }
}
