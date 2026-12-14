//! Frame generation's frames shown by a thread of ours: two, three or four
//! frames for one of the game's ([`crate::live::FRAMEGEN_TIMES`]), one to
//! three in-between frames of ours (GDFG, `crate::interp`) shown evenly over
//! the game's frame time. Four as larp's `mvfg.rs` goes to (larp-github
//! deb2a0d, GPL-3.0-or-later); below, "three" stands for any of them.
//!
//! Since 2026-12-12 every generated frame is ours and every frame of a run
//! with them goes through this thread on a plain DXGI flip-model swap chain
//! (FFX's frame-generation swap chain, which paced the presents before, was
//! removed with FSR's frame generation; the own-pacer switch was the test of
//! this way). At the game's present ([`taken`]), with our in-between frames
//! on, the picture is copied to a texture of ours and the frames at a third
//! and two thirds of the way from the last one to it are made on a list of
//! ours, then all three are handed to the thread ([`pace`]), which presents
//! them: the first at once, the next a third of the game's frame time later,
//! the game's own picture at two thirds; the game's next present comes a
//! third after that. The overlay is drawn on each; the HUD is kept out of
//! the in-between frames by the HUD-less picture of the frame.
//!
//! Where an in-between frame cannot be made (no game motion for the frame,
//! as in menus; a format the card cannot write): while the thread is still
//! showing frames, the game's picture alone is handed to it (that frame has
//! no in-between frames); with the thread done, the frame goes the usual
//! way, shown as it is. The game's present never waits for the thread (it
//! did: up to two thirds of a frame, a hitch each time). If the game's next
//! present comes before the thread is done, the rest of the in-between
//! frames are left out and the game's picture is shown at once.
//!
//! With the presents sent ahead (`MUD_RELAY`, [`super::late_free_present`])
//! the copy and the in-between frames are too, on a list whose last flight
//! has finished: waited for, they settled everything in the air each game
//! frame (the card's work and the title's preparing no longer overlapping).
//! The queue keeps them in order: the thread's presents go behind them, the
//! title's next frame too.
//!
//! On the lane (`MUD_FRAMEGEN_ASYNC`, on by default, [`async_on`]), and for every job with
//! `MUD_FRAMEGEN_EVEN_PACE=1` ([`even_pace`]), a job's frames go from when
//! they are made ([`ready_first`]): the first at once, each after it a step
//! later on a high-resolution timer, none left out but after a true hitch.
//! Either way the steps between the frames shown, when the in-between frames
//! were made and how far apart the game's presents came are said every five
//! seconds ([`Spacing`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::{Host, HostList, transition};

/// The lane's recording on a thread of its own (`MUD_FG_RECORD_THREAD`).
mod later;

thread_local! {
    /// This thread is ours, showing the frames.
    static PACING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// This thread is presenting one of our in-between frames, and whether
    /// it was made with the HUD-less picture.
    static BETWEEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// This thread is presenting a gap frame ([`Gaps`]).
    static GAP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the calling thread is ours, presenting the frames.
pub(crate) fn pacing() -> bool {
    PACING.with(std::cell::Cell::get)
}

/// While our thread presents one of our in-between frames: whether it was
/// made with the HUD-less picture. The rate meter counts it as generated,
/// not as one of the game's frames (`crate::framegen::Rates`).
pub(crate) fn showing_between() -> Option<bool> {
    BETWEEN.with(std::cell::Cell::get)
}

/// What the present being made on this thread is: one of the game's frames,
/// one of our in-between frames, or a gap frame (neither real nor generated:
/// never shown as frame generation).
pub(crate) fn shown() -> crate::framegen::Shown {
    if GAP.with(std::cell::Cell::get) {
        return crate::framegen::Shown::Gap;
    }
    match showing_between() {
        Some(hudless) => crate::framegen::Shown::Between { hudless },
        None => crate::framegen::Shown::Real,
    }
}

/// `MUD_FG_GAP_FILL` (on unless `0` or `off`; the user's mode 1, 2026-12-12:
/// "always on use of mvfg to bump up and fill gaps in our fps lows (not
/// displayed as frame gen on)"): every frame of a run with the upscaler is
/// shown by this thread as soon as the card has made it, never held, and
/// where the game's next frame is late ([`gap_late`]), the last one carried
/// on along its motion (`crate::gapframe`) is shown at the time it was due
/// ([`Gaps`]). Never counted or shown as frame generation; with frame
/// generation on (2x to 4x) it fills the gaps beyond its in-between frames
/// the same way.
pub(crate) fn gaps_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = gaps_switch(std::env::var("MUD_FG_GAP_FILL").ok().as_deref());
        tracing::info!(on, late = gap_late(), "frame generation: gaps filled unseen while the game's next frame is late (MUD_FG_GAP_FILL, MUD_FG_GAP_LATE)");
        on
    })
}

/// [`gaps_on`]'s value: on for `1` or `on` (off by default again since 2026-12-12 evening (the user: only what they tested and approved stays on); `1` on). Pure.
fn gaps_switch(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1" | "on"))
}

/// `MUD_FG_GAP_LATE=<1.05 to 3>` (1.25 by default): how late the game's next
/// frame is, in its frame times since the last real frame was shown, when a
/// gap frame is shown in its place. Lower fills more (also frames only a
/// little late, the card's time for each taken from the game's next frame);
/// higher fills only the long stalls.
fn gap_late() -> f32 {
    static LATE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *LATE.get_or_init(|| {
        let asked = std::env::var("MUD_FG_GAP_LATE").ok();
        let late = gap_late_of(asked.as_deref());
        if asked.is_some() && late.is_none() {
            tracing::warn!(value = asked.as_deref().unwrap_or_default(), "MUD_FG_GAP_LATE: expected 1.05 to 3; 1.25 kept");
        }
        late.unwrap_or(GAP_LATE)
    })
}

/// [`gap_late`]'s default.
const GAP_LATE: f32 = 1.25;

/// [`gap_late`]'s value, if one in its range. Pure.
fn gap_late_of(value: Option<&str>) -> Option<f32> {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && (1.05..=3.0).contains(v))
}

/// Whether the gaps are filled for frames presented now: the switch, our
/// frames possible this run, and the lane of our own the gap frames are made
/// on.
fn gaps_now(host: &Host) -> bool {
    gaps_on() && crate::framegen::ready() && crate::interp::on() && lane_ready(host)
}

/// How many in-between frames of ours are asked for and can be made (1 for
/// two frames for one, 2 for three, 3 for four): frame generation on, our
/// frames possible this run (`crate::framegen::ready`), our in-between
/// frames (or their debug views, `crate::interp::view`, in their place).
fn wanted() -> Option<usize> {
    let between = between_for(crate::live::FRAMEGEN_TIMES.get());
    (crate::live::FRAMEGEN.get() && crate::interp::on() && crate::framegen::ready())
        .then_some(between)
}

/// The in-between frames of ours for `times` frames per game frame.
fn between_for(times: f32) -> usize {
    match times.round() {
        t if t >= 4.0 => 3,
        t if t >= 3.0 => 2,
        _ => 1,
    }
}

/// `MUD_FRAMEGEN_ASYNC` (on by default; `0` or `off`: on the game's queue
/// as before; A/B-able with `MUD_AB`): our in-between frames are made on a
/// compute queue of our own, a lane beside the game's, instead of on the
/// game's queue in line with its next frame (the user's word, 2026-12-10:
/// frame generation on a lane of its own). At the game's present only the
/// copy of its picture goes on the game's queue; the compute queue waits for
/// that copy on the card, makes the in-between frames while the game's next
/// frame is drawn, and signals a fence of its own, which this thread waits
/// for before it shows them ([`ready_first`]). Two for one go by this thread
/// too ([`between_for`]): the game's present never waits for them. On by
/// default since the user's third frame generation test (2026-12-10,
/// play-1796901414, 2x: exactly twice the frames, none left out, steps 0.55
/// to 0.8 ms off in the mean; "it doubles, feels smooth and looks smooth, no
/// ghosting"; input a little delayed, for later).
fn async_on() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_FRAMEGEN_ASYNC") {
        Some(bit) => Err(bit),
        None => Ok(std::env::var("MUD_FRAMEGEN_ASYNC").map_or(true, |v| !matches!(v.trim(), "0" | "off"))),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// The compute queue of [`async_on`], with its fence and its lists.
struct Lane {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The fence's last value asked for.
    signalled: u64,
    /// Lists in turn: each with its allocator, the fence value its last
    /// work signals (reusable once reached) and the resources it reads and
    /// writes, held until then.
    lists: Vec<LaneList>,
}

struct LaneList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    done_at: u64,
    held: Vec<ID3D12Resource>,
}

// SAFETY: D3D12 objects are free-threaded; a lane is used under `LANE`'s lock.
unsafe impl Send for Lane {}

static LANE: Mutex<Option<Lane>> = Mutex::new(None);

impl Lane {
    fn make(host: &Host) -> Option<Lane> {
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
                tracing::info!("frame generation: in-between frames made on a compute queue of their own (MUD_FRAMEGEN_ASYNC)");
                Some(Lane { queue, fence, signalled: 0, lists: Vec::new() })
            }
            Err(e) => {
                tracing::warn!(error = %e, "frame generation: no compute queue of its own; on the game's queue as before");
                None
            }
        }
    }

    /// A list whose last work has run, reset, or a new one; its place.
    fn take(&mut self, host: &Host) -> Option<usize> {
        // SAFETY: our fence.
        let reached = unsafe { self.fence.GetCompletedValue() };
        let at = match lane_list_free(self.lists.iter().map(|l| l.done_at), reached) {
            Some(at) => at,
            None => {
                // SAFETY: plain creations of objects of ours.
                let made = unsafe {
                    host.device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_COMPUTE).and_then(|allocator| {
                        let list: ID3D12GraphicsCommandList =
                            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None)?;
                        list.Close()?;
                        Ok((allocator, list))
                    })
                };
                let (allocator, list) = made.inspect_err(|e| tracing::warn!(error = %e, "frame generation: no compute list")).ok()?;
                self.lists.push(LaneList { allocator, list, done_at: 0, held: Vec::new() });
                self.lists.len() - 1
            }
        };
        let l = &mut self.lists[at];
        l.held.clear();
        // SAFETY: nothing recorded on it runs any more.
        unsafe { l.allocator.Reset().ok()? };
        // SAFETY: as above.
        unsafe { l.list.Reset(&l.allocator, None).ok()? };
        Some(at)
    }

    /// Waits (at most `most`) until all the lane's work has run.
    fn idle(&self, most: Duration) {
        let until = Instant::now() + most;
        // SAFETY: our fence.
        while unsafe { self.fence.GetCompletedValue() } < self.signalled && Instant::now() < until {
            precise_sleep(Duration::from_micros(200));
        }
    }
}

/// Which of the lane's lists (by the fence value their last work signals)
/// may be recorded again with the fence at `reached`: one whose work has run.
fn lane_list_free(done_at: impl IntoIterator<Item = u64>, reached: u64) -> Option<usize> {
    done_at.into_iter().position(|d| d <= reached)
}

/// The game's frame time as its presents come (an average), within these.
const LEAST: Duration = Duration::from_millis(4);
const MOST: Duration = Duration::from_millis(200);

/// The share of a new interval in the average.
const FOLLOW: f64 = 0.2;

/// The average with a new interval: [`FOLLOW`] of the way to it, or with
/// [`step_follows_faster`] at once to a shorter one.
fn average(was: Option<Duration>, new: Duration) -> Duration {
    average_with(was, new, step_follows_faster())
}

/// [`average`], `faster` saying whether a shorter interval is taken at once.
fn average_with(was: Option<Duration>, new: Duration, faster: bool) -> Duration {
    let new = new.clamp(LEAST, MOST);
    match was {
        None => new,
        Some(was) if faster && new < was => new,
        Some(was) => was.mul_f64(1.0 - FOLLOW) + new.mul_f64(FOLLOW),
    }
}

/// `MUD_FG_STEP_FAST=1` (off by default; `MUD_AB` can pick it): the game's
/// frame time the pacer's steps come from ([`step`]) follows a shorter
/// interval between the game's presents at once, a longer one by [`FOLLOW`]
/// as before. In traffic the presents came 14 / 35 / 53 / 77 ms apart (10th,
/// 50th, 90th percentile, most; play-1797030984, 2026-12-11): after a slow
/// frame the average stayed long for several frames, so each real frame was
/// held half of it after its in-between frame while the next one was already
/// there, and the thread caught up in bursts. Latency's review, 2026-12-12.
fn step_follows_faster() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_FG_STEP_FAST") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on("MUD_FG_STEP_FAST")),
        };
        if bit != Ok(false) {
            tracing::info!(
                ab = bit.is_err(),
                "frame generation: the pacer's step follows a shorter game frame at once, a longer one gradually (MUD_FG_STEP_FAST)"
            );
        }
        bit
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// When frame `i` of `n` of a job handed over at 0 is shown, for a game
/// frame time `interval`: evenly over the frame, the game's picture last.
fn due(i: usize, n: usize, interval: Duration) -> Duration {
    if n <= 1 { Duration::ZERO } else { interval.mul_f64(i as f64 / n as f64) }
}

/// `MUD_FG_PACE_MADE=1`: the steps between the frames shown start when the
/// card has made the in-between frames, not at the game's present. From
/// larp (v1.1.2, its fix #186, `LARP_FG_PACE_MADE` in `larp-gpu\src\dlssfg.rs`,
/// GPL-3.0-or-later). Timed from the present, the first frame shows only
/// once the card has made it, and the next one follows it by a step less
/// that time: short and long gaps in turn. Unset: from the present, as
/// before. Mudskipper(1) had it on by default; off unless `1` since the
/// 2026-12-06 evening merge (plan rule 1: on by default only after an A/B on
/// an AMD and an NVIDIA card).
fn pace_from_made() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("MUD_FG_PACE_MADE").is_none_or(|v| v != "0");
        if on {
            tracing::info!("frame generation: steps between frames from when the card made them (MUD_FG_PACE_MADE=1)");
        }
        on
    })
}

/// How far the frames after the first of a job are moved when the card
/// took `took` to make it, for a game frame time `interval`: by that time,
/// at most a quarter of the frame (larp's bound), so the game's own picture
/// stays ahead of its next present.
fn moved_by(took: Duration, interval: Duration) -> Duration {
    took.min(interval / 4)
}

/// `MUD_FRAMEGEN_EVEN_PACE=1` (off by default; A/B-able with `MUD_AB`;
/// the F1 menu's switch): every job's frames are paced from when they are
/// ready ([`ready_first`]), as the lane's always are. Unset: jobs made on
/// the game's queue go as before.
fn even_pace() -> bool {
    crate::live::FRAMEGEN_EVEN_PACE.get()
}

/// A job's frames paced from when they are ready: on the lane
/// ([`async_on`]) always, else with [`even_pace`]. The user's word
/// (2026-12-10, after the second drive): exactly twice the frames, every real
/// frame with its in-between frame shown, none left out; smoothness before
/// latency. So the thread waits until the job's in-between frames are made
/// (the card's fence; the card runs up to a frame behind the game's present),
/// shows the first at once, and each frame after it a step later (the
/// game's averaged frame time over the frames a job shows); each frame no
/// sooner than a step after the last one shown, the job before's own picture
/// too ([`shown_at`]). A frame made late is shown late and moves the ones
/// after it; it is never left out, except after a true hitch (not made within
/// [`HITCH`] frame times of the present: then the job's in-between frames
/// are). With two jobs or more waiting behind, the steps are not held, so the
/// thread catches up. (Before: an even timeline of the presents, a delay, and
/// late frames left out; at 2x on the lane at 43 to 48 fps it left out 40 to
/// 95 % of the in-between frames: the card made them a varying time after the
/// present, up to a frame.)
fn ready_first(on_lane: bool) -> bool {
    on_lane || even_pace()
}

/// Past this many of the game's frame times after its present, a job's
/// in-between frames not yet made are left out (a true hitch).
const HITCH: u32 = 2;

/// When a frame ready at `ready` is shown, the last one having been shown at
/// `last`: a step of `step` after it, or when ready if that is later; at
/// once when ready, behind (`behind`: jobs waiting), so the thread catches
/// up. A job's first frame (`first`) whose turn comes more than the room
/// ([`room`], half a step by default) after it was ready has its step
/// shortened by up to an eighth: the frames then come back towards their
/// making, and a run of late ones does not keep adding to the latency. (The
/// room: a frame made a little late against the others moves nothing,
/// smoothness before latency.)
fn shown_at(ready: Instant, last: Option<Instant>, step: Duration, behind: bool, first: bool) -> Instant {
    shown_with_room(ready, last, step, behind, first, room())
}

/// [`shown_at`] with the room `room` (a share of the step).
fn shown_with_room(ready: Instant, last: Option<Instant>, step: Duration, behind: bool, first: bool, room: f32) -> Instant {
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

/// `MUD_FG_PACE_ROOM=<0 to 0.5>`: how long (a share of a step) a job's
/// first frame may wait past being ready before its steps are shortened
/// towards it ([`shown_at`]); 0.5 by default (as before 2026-12-11). In
/// the steady state a job's in-between frame is shown up to that much after
/// it was made: about 7 ms at 37 fps (U1b, 2026-12-11), latency the room
/// buys smoothness with. Smaller: the in-between frames follow their making
/// more closely, the steps a little less even where the making time varies.
fn room() -> f32 {
    static ROOM: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *ROOM.get_or_init(|| {
        let asked = std::env::var("MUD_FG_PACE_ROOM").ok();
        let room = asked
            .as_deref()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && (0.0..=0.5).contains(v));
        match (asked, room) {
            (Some(_), Some(room)) => tracing::info!(room, "frame generation: a job's first frame waits at most this share of a step past being made (MUD_FG_PACE_ROOM)"),
            (Some(v), None) => tracing::warn!(value = v, "MUD_FG_PACE_ROOM: expected 0 to 0.5; half a step kept"),
            _ => {}
        }
        room.unwrap_or(0.5)
    })
}

/// The step between two frames shown: the game's frame time over the frames
/// a job shows.
fn step(interval: Duration, n: usize) -> Duration {
    interval / n.max(1) as u32
}

/// From how close to a frame's turn the hold spins.
const SPIN: Duration = Duration::from_micros(250);

/// Holds until `due`: a high-resolution timer to [`SPIN`] before, then a
/// spin that gives way (a tenth of a millisecond or better, where a plain
/// wait ends on the system's 1 ms tick).
fn hold_until(due: Instant) {
    loop {
        let now = Instant::now();
        if now >= due {
            return;
        }
        let left = due - now;
        if left > SPIN {
            precise_sleep(left - SPIN);
        } else {
            std::thread::yield_now();
        }
    }
}

/// Sleeps `for_how_long` on a high-resolution waitable timer of this thread
/// (a tenth of a millisecond or better, where a plain wait ends on the
/// system's 1 ms tick); a plain sleep without one. (Also `super::pace`'s.)
pub(crate) fn precise_sleep(for_how_long: Duration) {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS,
        WaitForSingleObject,
    };
    thread_local! {
        static TIMER: HANDLE = {
            // SAFETY: a plain creation of an unnamed timer of this thread's.
            unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS) }
        };
    }
    let timer = TIMER.with(|t| *t);
    if timer.is_null() {
        std::thread::sleep(for_how_long);
        return;
    }
    // Relative, in 100 ns units.
    let due = -((for_how_long.as_nanos() / 100).max(1) as i64);
    // SAFETY: our timer, a relative time, no completion routine.
    let set = unsafe { SetWaitableTimer(timer, &due, 0, None, std::ptr::null(), 0) };
    if set == 0 {
        std::thread::sleep(for_how_long);
        return;
    }
    // SAFETY: our timer's handle.
    unsafe { WaitForSingleObject(timer, INFINITE) };
}

/// The steps between the frames this thread shows, for the log every
/// [`PACE_LINE`]: how far each was from the step it was due to be, frames
/// left out after a true hitch, and when the in-between frames were made.
#[derive(Default)]
struct Spacing {
    last: Option<Instant>,
    /// Each step's distance from its due step, in milliseconds.
    off: Vec<f32>,
    shown: u64,
    late: u64,
    since: Option<Instant>,
    /// Per job, in milliseconds: how long after the game's present its
    /// in-between frames were made (the card's fence reached), and the time
    /// since the game's last present.
    made_after: Vec<f32>,
    /// Per job on the lane: how long after the present the game's picture
    /// was copied (its frame done on the card), what the lane waits for.
    copied_after: Vec<f32>,
    intervals: Vec<f32>,
    /// Per frame shown [`ready_first`]: how much later than a step after the
    /// last one it was shown (a frame made late moves the ones after it).
    after_step: Vec<f32>,
    /// Jobs whose in-between frames were not made before a true hitch.
    not_made: u64,
}

/// The 10th, 50th and 90th percentiles and the largest of `values`, for
/// the log; zeros with none.
fn spread(values: &[f32]) -> [f32; 4] {
    if values.is_empty() {
        return [0.0; 4];
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |q: f32| sorted[((sorted.len() - 1) as f32 * q).round() as usize];
    [at(0.1), at(0.5), at(0.9), *sorted.last().unwrap_or(&0.0)]
}

/// How often the steps are said.
const PACE_LINE: Duration = Duration::from_secs(5);

impl Spacing {
    /// A frame shown at `at`, due a whole number of steps of `step` after the
    /// last (one, or more where frames between were left out: those are
    /// counted apart, not as a step off).
    fn shown(&mut self, at: Instant, step: Duration) {
        if let Some(last) = self.last {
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

    /// The mean, the 95th percentile and the largest distance from the due
    /// step, in milliseconds; zeros with none.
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

    /// The log's lines every [`PACE_LINE`], then begun anew; `first`: the
    /// last job was paced [`ready_first`].
    fn say(&mut self, first: bool) {
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() < PACE_LINE {
            return;
        }
        let (mean, p95, most) = Self::summary(&self.off);
        tracing::info!(
            "frame pacing ({}): {} frames shown by our thread in {:.1} s; steps off their due step by {mean:.2} ms in the \
             mean, {p95:.2} at the 95th percentile, {most:.2} at most; {} in-between frames left out (a true hitch), {} jobs let go waiting",
            if first { "ready first: the lane or MUD_FRAMEGEN_EVEN_PACE" } else { "as before" },
            self.shown,
            since.elapsed().as_secs_f64(),
            self.late,
            JOBS_LOST.swap(0, Relaxed),
        );
        let [m10, m50, m90, mmax] = spread(&self.made_after);
        let [c10, c50, c90, cmax] = spread(&self.copied_after);
        let [i10, i50, i90, imax] = spread(&self.intervals);
        let [a10, a50, a90, amax] = spread(&self.after_step);
        tracing::info!(
            "frame pacing detail, ms as 10th / 50th / 90th percentile / most: in-between frames made after the game's present \
             {m10:.1} / {m50:.1} / {m90:.1} / {mmax:.1} ({} jobs, {} not made before a true hitch), of that the game's picture copied \
             (its frame done on the card) after the present {c10:.1} / {c50:.1} / {c90:.1} / {cmax:.1}; the game's presents apart \
             {i10:.1} / {i50:.1} / {i90:.1} / {imax:.1}; frames shown later than a step after the last {a10:.2} / {a50:.2} / {a90:.2} / {amax:.2}",
            self.made_after.len(),
            self.not_made,
        );
        *self = Spacing { last: self.last, since: Some(Instant::now()), ..Spacing::default() };
    }
}

/// The textures of one game frame: its picture, and the in-between frames
/// before it (none to three); with the gaps filled ([`gaps_on`]), copies of
/// its HUD-less picture and the title's UI layer, made at the first use (of
/// their sources' description), for a gap frame after it.
struct Set {
    picture: ID3D12Resource,
    between: Vec<ID3D12Resource>,
    hudless: Option<ID3D12Resource>,
    ui: Option<ID3D12Resource>,
}

/// What a gap frame after a real frame is made from ([`Gaps`]): the frame as
/// presented, copies of its HUD-less picture and the title's UI layer (all
/// in the common state), its prepare pass's number (the game's motion), the
/// game's frame time the motion is of, and the host fence's value once the
/// copies are made (0: waited for).
#[derive(Clone)]
struct GapSource {
    picture: ID3D12Resource,
    hudless: ID3D12Resource,
    ui: Option<ID3D12Resource>,
    game: u64,
    frame_time: Option<Duration>,
    copied: u64,
}

struct Made {
    size: (u32, u32),
    format: DXGI_FORMAT,
    /// In-between frames a set holds.
    count: usize,
    /// Three, used in turn: the thread may still be showing the last two.
    sets: Vec<Set>,
    /// Lists with the number of their last flight (0: waited for, or none).
    lists: Vec<(HostList, u64)>,
    next: usize,
    last_present: Option<Instant>,
    interval: Option<Duration>,
}
// SAFETY: D3D12 objects are free-threaded; the list is used under the lock.
unsafe impl Send for Made {}

static MADE: Mutex<Option<Made>> = Mutex::new(None);

/// What the thread shows next: the frames in order, the game's frame and
/// time, and when it was handed over.
struct Job {
    frames: Vec<ID3D12Resource>,
    frame: u64,
    interval: Duration,
    at: Instant,
    /// The in-between frames were made with the HUD-less picture.
    hudless: bool,
    /// With [`pace_from_made`] and the list sent ahead, or on the lane
    /// ([`async_on`]): the fence (the host's, or the lane's) and its value
    /// once the in-between frames are made. The frames after the first are
    /// moved by the time that took ([`moved_by`]).
    made: Option<(ID3D12Fence, u64)>,
    /// Made on the lane: an in-between frame is shown only once `made` is
    /// reached (the card's game queue does not wait for the lane).
    on_lane: bool,
    /// On the lane: the host fence and its value once the game's picture is
    /// copied (the game's frame done on the card), what the lane waits for:
    /// for the pacing's log, how much of the wait is the card's lag behind
    /// the present and how much the lane's own making.
    copied: Option<(ID3D12Fence, u64)>,
    /// The host fence's value once the game's picture is copied (0: it was
    /// waited for): what its presents on the queue of ours wait for
    /// (`MUD_PRESENT_QUEUE`, `super::present_queue::AFTER`).
    picture: u64,
    /// The gaps filled ([`gaps_on`]) and nothing of the game's to make in
    /// between: the game's picture alone, shown as soon as the card has made
    /// it, never held to a step.
    at_once: bool,
    /// What a gap frame after it would be made from, if one can be.
    gap: Option<GapSource>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Job {}

static PENDING: Mutex<std::collections::VecDeque<Job>> = Mutex::new(std::collections::VecDeque::new());
static MOVED: Condvar = Condvar::new();
/// The thread is showing a job.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Jobs handed over and frames left out (the game's next present came
/// first), for the log.
static JOBS: AtomicU64 = AtomicU64::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);
/// In-between frames made on the lane ([`async_on`]) too late to be shown,
/// and jobs whose in-between frames were made there.
static LANE_LATE: AtomicU64 = AtomicU64::new(0);
static LANE_JOBS: AtomicU64 = AtomicU64::new(0);
/// The lane could not be made: not tried again.
static LANE_FAILED: AtomicBool = AtomicBool::new(false);
/// Jobs waiting for the thread at most; and those let go past it.
const WAITING: usize = 3;
static JOBS_LOST: AtomicU64 = AtomicU64::new(0);

/// With [`async_on`]: the lane, made at the first use; whether it is there.
fn lane_ready(host: &Host) -> bool {
    if !async_on() || LANE_FAILED.load(Relaxed) {
        return false;
    }
    let mut lane = LANE.lock().unwrap_or_else(|e| e.into_inner());
    if lane.is_none() {
        *lane = Lane::make(host);
        LANE_FAILED.store(lane.is_none(), Relaxed);
    }
    lane.is_some()
}

/// The in-between frames recorded by `record` on a list of the lane, which
/// first waits on the card for the host fence to reach `after` (the copy of
/// the game's picture on the game's queue; 0: nothing to wait for), and
/// holds `held` until it has run. The lane's fence and the value it signals
/// once they are made; `None` when nothing was made.
fn on_lane(
    host: &Host,
    after: u64,
    held: Vec<ID3D12Resource>,
    record: impl FnOnce(&ID3D12GraphicsCommandList) -> bool,
) -> Option<(ID3D12Fence, u64)> {
    let mut guard = LANE.lock().unwrap_or_else(|e| e.into_inner());
    let lane = guard.as_mut()?;
    let at = lane.take(host)?;
    let list = lane.lists[at].list.clone();
    let made = record(&list);
    // SAFETY: an open list of ours.
    unsafe { list.Close().ok()? };
    if !made {
        return None;
    }
    let sent: ID3D12CommandList = list.cast().ok()?;
    lane.signalled += 1;
    let value = lane.signalled;
    // SAFETY: our queue, the host's fence and ours, a closed list of ours.
    unsafe {
        if after != 0 {
            lane.queue.Wait(&host.fence, after).ok()?;
        }
        lane.queue.ExecuteCommandLists(&[Some(sent)]);
        lane.queue.Signal(&lane.fence, value).ok()?;
    }
    let l = &mut lane.lists[at];
    l.done_at = value;
    l.held = held;
    LANE_JOBS.fetch_add(1, Relaxed);
    Some((lane.fence.clone(), value))
}

/// The lane switched off ([`async_on`]): its work runs before the game's
/// queue makes in-between frames again with the same textures (at most
/// `most`). Nothing without a lane.
fn lane_drained(most: Duration) {
    // (MUD_FG_RECORD_THREAD: what was handed to its thread sent first.)
    later::drained(most);
    if let Some(lane) = LANE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        lane.idle(most);
    }
}

fn texture(host: &Host, size: (u32, u32), format: DXGI_FORMAT, writable: bool) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: if writable { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture of ours.
    unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut made,
        )
    }
    .inspect_err(|e| tracing::warn!(error = %e, ?size, format = format.0, "three frames for one: no texture; two instead"))
    .ok()?;
    made
}

/// The textures for pictures of `size` and `format` with `count` in-between
/// frames, and `lists`: those of the setup before, carried over (see
/// [`remade`]), or a new one. Not made: the lists given back.
fn make(host: &Host, size: (u32, u32), format: DXGI_FORMAT, count: usize, mut lists: Vec<(HostList, u64)>) -> Result<Made, Vec<(HostList, u64)>> {
    let mut sets = Vec::with_capacity(3);
    for _ in 0..3 {
        let set = texture(host, size, format, false).and_then(|picture| {
            Some(Set {
                picture,
                between: (0..count).map(|_| texture(host, size, format, true)).collect::<Option<Vec<_>>>()?,
                hudless: None,
                ui: None,
            })
        });
        match set {
            Some(set) => sets.push(set),
            None => return Err(lists),
        }
    }
    if lists.is_empty() {
        match new_list(host) {
            Some(list) => lists.push((list, 0)),
            None => return Err(lists),
        }
    }
    tracing::info!(
        ?size,
        format = format.0,
        "{} frames for one: our {count} in-between frames, shown by a thread of ours{}",
        count + 1,
        if count == 0 { " (the game's frames alone, the gaps filled: MUD_FG_GAP_FILL)" } else { "" }
    );
    Ok(Made { size, format, count, sets, lists, next: 0, last_present: None, interval: None })
}

/// Lists of a setup that could not be made again, kept for good: their last
/// flights may still be on the card (a few, at most once a failure).
struct Stranded(Vec<(HostList, u64)>);
// SAFETY: D3D12 objects are free-threaded; used under the lock.
unsafe impl Send for Stranded {}
static STRANDED: Mutex<Stranded> = Mutex::new(Stranded(Vec::new()));

/// `made` (the setup now, if any) made again for pictures of `size` and
/// `format` with `count` in-between frames, if it is not for them: a change
/// of frame generation's mode (2x to 4x, frame generation on and off with
/// the gaps filled, live from the menu or `MUD_AB`) or of the picture. Its
/// lists go over to the new setup: each may still be in the air on the
/// card (sent ahead, not waited for), and dropping one let go of its
/// allocator and of what it holds (the textures it copies) while the card
/// ran it, which lost the device in a release build at the first live switch
/// from 2x to the gaps alone (play-1797095078, 2026-12-12: "the GPU will
/// not respond to more commands", 0x887A0006). Carried over, a list is
/// recorded again only once its flight has finished ([`free_list`]), and
/// what it holds, the old setup's textures among it, lives until then.
fn remade(made: &mut Option<Made>, host: &Host, size: (u32, u32), format: DXGI_FORMAT, count: usize) {
    if made.as_ref().is_some_and(|m| (m.size, m.format, m.count) == (size, format, count)) {
        return;
    }
    let lists = made.take().map(|m| m.lists).unwrap_or_default();
    *made = match make(host, size, format, count, lists) {
        Ok(m) => Some(m),
        Err(lists) => {
            STRANDED.lock().unwrap_or_else(|e| e.into_inner()).0.extend(lists);
            None
        }
    };
}

fn new_list(host: &Host) -> Option<HostList> {
    let list = host
        .new_list()
        .inspect_err(|e| tracing::warn!(error = %e, "three frames for one: no list; two instead"))
        .ok()?;
    list.close();
    Some(list)
}

/// Which of `flown` (the lists' last flights) may be recorded again, with
/// flights up to `finished` done: one whose flight has finished, if any.
fn free_list(flown: impl IntoIterator<Item = u64>, finished: u64) -> Option<usize> {
    flown.into_iter().position(|f| f <= finished)
}

/// Whether the thread is showing frames or has some to show.
fn showing() -> bool {
    !PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty() || BUSY.load(Relaxed)
}

/// Waits (at most `most`) until the thread has shown all it was given.
fn wait_idle(most: Duration) {
    let until = Instant::now() + most;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    while !pending.is_empty() || BUSY.load(Relaxed) {
        let now = Instant::now();
        if now >= until {
            return;
        }
        pending = MOVED.wait_timeout(pending, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// At the game's present of `texture` (in `state`, title frame `frame`):
/// with three frames for one, the in-between frames made and all three
/// handed to the thread; with the gaps filled ([`gaps_on`]) and no frame
/// generation, the game's picture alone. False: the present goes on as
/// usual.
pub(super) fn taken(host: &Host, texture: &ID3D12Resource, state: u32, frame: u64) -> bool {
    // (`MUD_PRESENT_OFF_LINE`, 2026-12-14: a present handed off the line is
    // shown plainly; taken here it would send on the drawing queue out of
    // the line's order.)
    if pacing() || super::present_off::on_thread() {
        return false;
    }
    // (The lane switched off: its work runs before the game's queue makes
    // in-between frames again here.)
    static WAS_LANE: AtomicBool = AtomicBool::new(false);
    if WAS_LANE.swap(async_on(), Relaxed) && !async_on() {
        lane_drained(MOST);
    }
    static WAS: AtomicBool = AtomicBool::new(false);
    let Some(count) = wanted().or_else(|| gaps_now(host).then_some(0)) else {
        // (Switched off: what the thread has is shown before the usual way.)
        if WAS.swap(false, Relaxed) {
            wait_idle(MOST);
            if let Some(m) = MADE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.last_present = None;
            }
        }
        PLAIN.fetch_add(1, Relaxed);
        return false;
    };
    WAS.store(true, Relaxed);
    let taken = record(host, texture, state, frame, count);
    if !taken {
        PLAIN.fetch_add(1, Relaxed);
    }
    taken
}

/// The game's presents shown the usual way, not by this thread: a gap frame
/// is made only while none came since the real frame it carries on (it would
/// show an older frame after a newer one).
static PLAIN: AtomicU64 = AtomicU64::new(0);
/// The prepare pass the last frame handed over was of: a frame with the
/// same (no new pass since: menus, a pause) has no motion of its own.
static LAST_GAME: AtomicU64 = AtomicU64::new(0);

fn record(host: &Host, texture: &ID3D12Resource, state: u32, frame: u64, count: usize) -> bool {
    // SAFETY: a live resource's description.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.MipLevels != 1 || desc.DepthOrArraySize != 1 {
        return false;
    }
    let size = (desc.Width as u32, desc.Height);
    let mut guard = MADE.lock().unwrap_or_else(|e| e.into_inner());
    // (Another mode or picture: the setup made again, its lists carried over.)
    remade(&mut guard, host, size, desc.Format, count);
    let Some(m) = guard.as_mut() else {
        return false;
    };
    let now = Instant::now();
    if let Some(last) = m.last_present {
        m.interval = Some(average(m.interval, now - last));
    }
    m.last_present = Some(now);
    let k = m.next;
    // With the gaps filled: the HUD-less picture and the UI layer copied into
    // the set beside the picture, for a gap frame after it (not with the
    // in-between frames recorded on a thread of their own: that thread takes
    // the lane fence's values ahead; not after a cut, or for a frame whose
    // UI the HUD-less picture does not leave out).
    // (Not with in-between frames, `count > 0`: 2x fills every gap already,
    // and a gap frame drops the next frame's in-between frames, so with
    // real frames a little uneven they came every third frame and the
    // steps landed 10-12 ms off (the user's drive, 2026-12-12 18:02,
    // play-1797098479: "pretty bad stuttering"); 2x is then as judged.)
    let gaps = gaps_now(host) && !later::on() && count == 0;
    let hudless = crate::framegen::hudless_picture(size);
    // The title's UI layer taken with it (`MUD_FRAMEGEN_UI_LAYER`).
    let ui = crate::framegen::ui_layer().filter(|_| hudless.is_some());
    let (reset, game) = (crate::framegen::take_reset(), crate::framegen::prepared_for());
    let fresh = LAST_GAME.swap(game, Relaxed) != game;
    let gap_copies = match &hudless {
        Some(h) if gaps && fresh && !reset && !crate::framegen::hudless_missed() && game != 0 => {
            let set = &mut m.sets[k];
            let like = |kept: &mut Option<ID3D12Resource>, source: &ID3D12Resource| -> Option<ID3D12Resource> {
                // SAFETY: live resources' descriptions.
                let d = unsafe { source.GetDesc() };
                let fits = kept.as_ref().is_some_and(|t| {
                    // SAFETY: as above.
                    let e = unsafe { t.GetDesc() };
                    (e.Width, e.Height, e.Format) == (d.Width, d.Height, d.Format)
                });
                if !fits {
                    *kept = self::texture(host, (d.Width as u32, d.Height), d.Format, false);
                }
                kept.clone()
            };
            let h_copy = like(&mut set.hudless, h);
            let u_copy = ui.as_ref().and_then(|u| like(&mut set.ui, u));
            h_copy.filter(|_| ui.is_none() || u_copy.is_some()).map(|hc| (hc, u_copy))
        }
        _ => None,
    };
    let ahead = super::late_free_present();
    let at = if ahead {
        let finished = super::FINISHED.load(std::sync::atomic::Ordering::Acquire);
        match free_list(m.lists.iter().map(|(_, f)| *f), finished) {
            Some(i) => i,
            None => {
                let Some(list) = new_list(host) else {
                    return false;
                };
                m.lists.push((list, 0));
                m.lists.len() - 1
            }
        }
    } else {
        0
    };
    let set = &m.sets[k];
    let state = D3D12_RESOURCE_STATES(state as i32);
    let list = &m.lists[at].0;
    list.reset();
    list.keep(texture);
    list.keep(&set.picture);
    for b in &set.between {
        list.keep(b);
    }
    if let Some(h) = &hudless {
        list.keep(h);
    }
    if let Some(u) = &ui {
        list.keep(u);
    }
    if let Some((h, u)) = &gap_copies {
        list.keep(h);
        if let Some(u) = u {
            list.keep(u);
        }
    }
    // On a lane of their own (`async_on`): the in-between frames on the
    // lane's list, below; here only the copy of the game's picture.
    let lane = lane_ready(host);
    // (Every resource the request names is in the common state, as the
    // lane's compute lists take them.)
    let generate = |l: &ID3D12GraphicsCommandList| {
        crate::interp::generate(&crate::interp::Request {
            list: l,
            frame: &set.picture,
            frame_state: D3D12_RESOURCE_STATE_COMMON,
            outputs: set.between.iter().map(|b| (b, D3D12_RESOURCE_STATE_COMMON)).collect(),
            reset,
            game: Some(game),
            rect: None,
            hudless: hudless.as_ref().map(|h| (h, D3D12_RESOURCE_STATE_COMMON)),
            ui: ui.as_ref().map(|u| (u, D3D12_RESOURCE_STATE_COMMON)),
        })
    };
    let made = {
        let l: &ID3D12GraphicsCommandList = &list.list;
        // SAFETY: an open list of ours; the title's picture in `state`, put
        // back; ours in the common state between uses.
        unsafe {
            let mut pre = vec![transition(&set.picture, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)];
            if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                pre.push(transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE));
            }
            l.ResourceBarrier(&pre);
            l.CopyResource(&set.picture, texture);
            let mut post = vec![transition(&set.picture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)];
            if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                post.push(transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state));
            }
            l.ResourceBarrier(&post);
            // (The gap frame's copies: from and to the common state.)
            if let (Some((hc, uc)), Some(h)) = (&gap_copies, &hudless) {
                let pairs: Vec<(&ID3D12Resource, &ID3D12Resource)> =
                    [(hc, h)].into_iter().chain(uc.as_ref().zip(ui.as_ref())).collect();
                let common = D3D12_RESOURCE_STATE_COMMON;
                let pre: Vec<_> = pairs
                    .iter()
                    .flat_map(|(to, from)| [transition(to, common, D3D12_RESOURCE_STATE_COPY_DEST), transition(from, common, D3D12_RESOURCE_STATE_COPY_SOURCE)])
                    .collect();
                l.ResourceBarrier(&pre);
                for (to, from) in &pairs {
                    l.CopyResource(*to, *from);
                }
                let post: Vec<_> = pairs
                    .iter()
                    .flat_map(|(to, from)| [transition(to, D3D12_RESOURCE_STATE_COPY_DEST, common), transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, common)])
                    .collect();
                l.ResourceBarrier(&post);
            }
        }
        count > 0 && !lane && generate(l)
    };
    // (`MUD_FG_SHADOW_MASK=4` on the lane: this frame's changed band and the
    // title's vectors copied for it beside the picture; its blend follows
    // the in-between frame on the lane, `crate::fgshadow::lane_blend`.)
    if lane && count > 0 {
        crate::fgshadow::lane_inputs(list, game, set.between.len());
    }
    list.close();
    // (The thread's presents copy from these behind it on the queue.)
    let paced = pace_from_made();
    let (handed, until_made) = if ahead {
        m.lists[at].1 = host.execute_own(list);
        (now, paced.then(super::own_signal).filter(|&v| v != 0).map(|v| (host.fence.clone(), v)))
    } else {
        // (Waited for: made by now.)
        host.execute(&[list]);
        (if paced { Instant::now() } else { now }, None)
    };
    // The lane: it waits on the card for the copy just sent (the host
    // fence's value after it; none when it was waited for), makes the
    // in-between frames beside the game's next frame, and signals its own.
    let mut copied = None;
    let (made, until_made) = if lane && count > 0 {
        let after = if ahead { super::own_signal() } else { 0 };
        copied = (after != 0).then(|| (host.fence.clone(), after));
        let held = set.between.iter().cloned().chain([set.picture.clone()]).chain(hudless.iter().cloned()).chain(ui.iter().cloned()).collect();
        let with_shadow = |l: &ID3D12GraphicsCommandList| {
            let made = generate(l);
            if made && set.between.len() == 1 {
                crate::fgshadow::lane_blend(l, game, &set.between[0], &set.picture);
            }
            made
        };
        // (MUD_FG_RECORD_THREAD: recorded on a thread of its own, `later`;
        // here, as before, without it or without that thread.)
        let handed_over = if later::on() {
            later::send(later::Work {
                after,
                value: 0,
                held: Vec::<ID3D12Resource>::clone(&held),
                picture: set.picture.clone(),
                between: set.between.clone(),
                hudless: hudless.clone(),
                ui: ui.clone(),
                reset,
                game,
                missed: crate::framegen::hudless_missed(),
            })
        } else {
            None
        };
        match handed_over.or_else(|| on_lane(host, after, held, with_shadow)) {
            Some(made) => (true, Some(made)),
            None => (false, None),
        }
    } else {
        (made, until_made)
    };
    // No in-between frames: the game's picture alone while the thread
    // shows frames, or with the gaps filled (every frame by this thread);
    // else the usual way, as it is.
    if count > 0 && !made && !showing() && !gaps {
        return false;
    }
    m.next = (k + 1) % m.sets.len();
    let frames = if made {
        set.between.iter().cloned().chain([set.picture.clone()]).collect()
    } else {
        vec![set.picture.clone()]
    };
    let picture = if ahead { super::own_signal() } else { 0 };
    let job = Job {
        frames,
        frame,
        interval: m.interval.unwrap_or(MOST),
        at: handed,
        hudless: hudless.is_some(),
        made: if made { until_made } else { None },
        on_lane: lane && made,
        // (With the gaps filled the thread waits for the picture too: it
        // shows each frame once the card has made it, a gap frame before it
        // if it is late.)
        copied: if made { copied } else { (gaps && picture != 0).then(|| (host.fence.clone(), picture)) },
        picture,
        at_once: gaps && !made,
        gap: gap_copies.map(|(hudless, ui)| GapSource {
            picture: set.picture.clone(),
            hudless,
            ui,
            game,
            frame_time: crate::framegen::frame_time_of(game).map(|ms| Duration::from_secs_f32(ms / 1e3)),
            copied: picture,
        }),
    };
    drop(guard);
    start();
    {
        // In order, each job its turn ([`ready_first`]); past [`WAITING`]
        // waiting, the oldest goes (its frames then never shown).
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if pending.len() >= WAITING {
            pending.pop_front();
            JOBS_LOST.fetch_add(1, Relaxed);
        }
        pending.push_back(job);
    }
    MOVED.notify_all();
    let jobs = JOBS.fetch_add(1, Relaxed) + 1;
    if jobs.is_power_of_two() && jobs >= 64 {
        tracing::info!(
            jobs,
            left_out = LEFT_OUT.load(Relaxed),
            on_lane = LANE_JOBS.load(Relaxed),
            lane_late = LANE_LATE.load(Relaxed),
            "three frames for one: game frames shown so, in-between frames left out; of the jobs made on the lane (MUD_FRAMEGEN_ASYNC), in-between frames made too late to be shown"
        );
    }
    true
}

fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("mudskipper three for one".into()).spawn(pace);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "three frames for one: no thread");
        }
    });
}

/// Waits until `fence` reaches `value` (the in-between frames of a job
/// handed over at `at` are made), or until [`moved_by`] would move the
/// frames no further, or a newer job comes; how long after `at` that was.
fn wait_made(fence: &ID3D12Fence, value: u64, at: Instant, interval: Duration) -> Duration {
    let most = interval / 4;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        // SAFETY: a live fence.
        let done = unsafe { fence.GetCompletedValue() } >= value;
        let took = at.elapsed();
        if done || took >= most || !pending.is_empty() {
            return took;
        }
        pending = MOVED.wait_timeout(pending, Duration::from_micros(500)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// When `fence` reached `value` (the in-between frames of a job made),
/// waited for until `until` at most; `None` if not by then.
#[cfg(test)]
fn ready_at(fence: &ID3D12Fence, value: u64, until: Instant) -> Option<Instant> {
    loop {
        // SAFETY: a live fence.
        if unsafe { fence.GetCompletedValue() } >= value {
            return Some(Instant::now());
        }
        if Instant::now() >= until {
            return None;
        }
        precise_sleep(Duration::from_micros(200));
    }
}

/// The thread: each job's frames, evenly over the game's frame time.
fn pace() {
    PACING.with(|p| p.set(true));
    let Some(host) = super::host() else {
        return;
    };
    let state = D3D12_RESOURCE_STATE_COMMON.0 as u32;
    let mut spacing = Spacing::default();
    let mut last_at: Option<Instant> = None;
    // When the last frame paced ready-first was shown.
    let mut last_shown: Option<Instant> = None;
    let mut gaps = Gaps::default();
    loop {
        let job = {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = pending.pop_front() {
                    BUSY.store(true, Relaxed);
                    break job;
                }
                // (The game's next frame late: a gap frame at its time.)
                match gaps.due() {
                    Some(due) if Instant::now() >= due => {
                        drop(pending);
                        gaps.fill(host, &|| false);
                        pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                    }
                    Some(due) => {
                        let left = due.saturating_duration_since(Instant::now());
                        pending = MOVED.wait_timeout(pending, left).unwrap_or_else(|e| e.into_inner()).0;
                    }
                    None => pending = MOVED.wait(pending).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        let steps = step(job.interval, job.frames.len());
        if let Some(last) = last_at {
            spacing.intervals.push(millis(job.at.saturating_duration_since(last)));
        }
        last_at = Some(job.at);
        let first = ready_first(job.on_lane) || job.at_once;
        if first {
            show_ready_first(host, &job, state, steps, &mut last_shown, &mut spacing, &mut gaps);
        } else {
            last_shown = None;
            gaps.newer();
            show_as_before(host, &job, state, steps, &mut spacing);
            gaps.real(&job, Instant::now());
        }
        spacing.say(first);
        gaps.say();
        BUSY.store(false, Relaxed);
        MOVED.notify_all();
    }
}

/// Milliseconds, for the pacing's log.
fn millis(d: Duration) -> f32 {
    d.as_secs_f32() * 1e3
}

/// Presents `frame` of `job` (in `state`), on the queue of ours after the
/// copy of the game's picture where it goes there (`MUD_PRESENT_QUEUE`).
fn present(host: &Host, job: &Job, frame: &ID3D12Resource, state: u32) -> Option<bool> {
    let after = (job.picture != 0).then(|| (host.fence.as_raw() as usize, job.picture));
    super::present_queue::AFTER.with(|a| a.set(after));
    let shown = host.present_planes(frame, state, None, job.frame);
    super::present_queue::AFTER.with(|a| a.set(None));
    shown
}

/// A job's frames shown [`ready_first`]: once its in-between frames are made
/// (until a true hitch, [`HITCH`]), the first at once, each after it a step
/// later, none sooner than a step after the last frame shown ([`shown_at`]).
#[allow(clippy::too_many_arguments)]
fn show_ready_first(
    host: &Host,
    job: &Job,
    state: u32,
    steps: Duration,
    last_shown: &mut Option<Instant>,
    spacing: &mut Spacing,
    gaps: &mut Gaps,
) {
    let n = job.frames.len();
    // (On the lane: when the game's picture was copied, what the lane waits
    // for, for the log; with the gaps filled, what its showing waits for, a
    // gap frame shown meanwhile if it comes late.)
    if let Some((fence, value)) = &job.copied
        && let Some(t) = ready_or_gap(host, gaps, fence, *value, job.at + job.interval * HITCH)
    {
        spacing.copied_after.push(millis(t.saturating_duration_since(job.at)));
    }
    let ready = match &job.made {
        Some((fence, value)) if n > 1 => {
            let ready = ready_or_gap(host, gaps, fence, *value, job.at + job.interval * HITCH);
            match ready {
                Some(t) => spacing.made_after.push(millis(t.saturating_duration_since(job.at))),
                None => spacing.not_made += 1,
            }
            ready
        }
        // (Made on the game's queue before what shows them, or none.)
        _ => Some(job.at),
    };
    // After a gap frame (carried on past the last real frame), the real
    // frame at once, its in-between frames (of earlier times) left out.
    let after_gap = gaps.newer();
    for (i, frame) in job.frames.iter().enumerate() {
        let last = i + 1 == n;
        if after_gap && !last {
            continue;
        }
        // A true hitch: the in-between frames left out, the game's own
        // picture shown.
        let Some(made) = ready.or(last.then_some(job.at)) else {
            spacing.late += 1;
            if job.on_lane {
                LANE_LATE.fetch_add(1, Relaxed);
            }
            continue;
        };
        let behind = PENDING.lock().unwrap_or_else(|e| e.into_inner()).len() >= 2;
        // (The game's frames alone, or after a gap frame: at once, never held
        // to a step.)
        if job.at_once || after_gap {
            hold_until(made);
        } else {
            hold_until(shown_at(made, *last_shown, steps, behind, i == 0));
        }
        let at = Instant::now();
        if let Some(was) = *last_shown {
            spacing.after_step.push(millis(at.saturating_duration_since(was + steps)));
        }
        BETWEEN.with(|b| b.set((!last).then_some(job.hudless)));
        let _ = present(host, job, frame, state);
        BETWEEN.with(|b| b.set(None));
        *last_shown = Some(at);
        spacing.shown(at, steps);
        if last {
            gaps.real(job, at);
        }
    }
}

/// [`ready_at`], showing a gap frame meanwhile where the last real frame's
/// is due ([`Gaps::due`]).
fn ready_or_gap(host: &Host, gaps: &mut Gaps, fence: &ID3D12Fence, value: u64, until: Instant) -> Option<Instant> {
    loop {
        // SAFETY: a live fence.
        if unsafe { fence.GetCompletedValue() } >= value {
            return Some(Instant::now());
        }
        let now = Instant::now();
        if now >= until {
            return None;
        }
        if gaps.due().is_some_and(|due| now >= due) {
            // SAFETY: as above.
            gaps.fill(host, &|| unsafe { fence.GetCompletedValue() } >= value);
            continue;
        }
        precise_sleep(Duration::from_micros(200));
    }
}

/// Gap frames ([`gaps_on`], `crate::gapframe`): after each real frame shown,
/// if the game's next one is not ready by [`gap_late`] of its frame times
/// (less the time the card takes to make one), the last real frame carried
/// on along its motion to the time it is shown (a whole frame at most,
/// `crate::gapframe::MOST_AHEAD`) is made on the lane and shown, unless the
/// real frame is ready first, which is then shown at once. One a real frame:
/// past a whole frame a gap frame would only stand still. Made only from a
/// frame with its HUD-less picture, the game's motion of its own and no
/// camera cut, and while no frame went the usual way since; else the frame
/// stays on screen, as without them.
#[derive(Default)]
struct Gaps {
    /// The last real frame shown, while a gap frame after it may come.
    last: Option<LastReal>,
    /// A gap frame was shown since the last real frame.
    filled: bool,
    /// The gap frames' textures of ours, used in turn (a present may still
    /// read the one before), for pictures of this size and format.
    outs: Vec<ID3D12Resource>,
    out_key: Option<((u32, u32), DXGI_FORMAT)>,
    turn: usize,
    /// The card's time to make one, an average (0: none made yet).
    making: Duration,
    /// For the log: shown, the real frame ready first while one was made,
    /// not made (the passes declined), real frames without what one is made
    /// from; how long each shown took to make, how far ahead it was carried,
    /// and when the counting began.
    shown: u64,
    came_first: u64,
    not_made: u64,
    without: u64,
    made_ms: Vec<f32>,
    ahead: Vec<f32>,
    since: Option<Instant>,
}

/// The last real frame shown: what a gap frame after it is made from, when
/// it was shown, the game's frame time then, its number, and the presents
/// gone the usual way by then ([`PLAIN`]).
struct LastReal {
    source: GapSource,
    at: Instant,
    interval: Duration,
    frame: u64,
    plain: u64,
}

/// The card's time to make a gap frame assumed before one was made.
const MAKING_FIRST: Duration = Duration::from_millis(2);

/// How far ahead a gap frame shown `elapsed` after its real frame is carried
/// on, for a game frame time `frame_time`: that share of it, a whole frame
/// at most. Pure.
fn ahead_of(elapsed: Duration, frame_time: Duration) -> f32 {
    if frame_time.is_zero() {
        return 0.0;
    }
    (elapsed.as_secs_f32() / frame_time.as_secs_f32()).clamp(0.0, crate::gapframe::MOST_AHEAD)
}

/// When a gap frame is begun after a real frame shown at `at`, the game's
/// frames `interval` apart: once the next is [`gap_late`] late, less the
/// card's time to make one (`making`). Pure.
fn gap_due(at: Instant, interval: Duration, late: f32, making: Duration) -> Instant {
    (at + interval.mul_f32(late)).checked_sub(making).unwrap_or(at).max(at)
}

impl Gaps {
    /// A real frame of `job` was shown at `at`: a gap frame may follow it.
    fn real(&mut self, job: &Job, at: Instant) {
        self.filled = false;
        self.last = None;
        if !gaps_on() {
            return;
        }
        match &job.gap {
            Some(source) => {
                self.last = Some(LastReal {
                    source: source.clone(),
                    at,
                    interval: job.interval,
                    frame: job.frame,
                    plain: PLAIN.load(Relaxed),
                });
            }
            None => self.without += 1,
        }
    }

    /// A newer frame is about to be shown: no gap frame after the last real
    /// one any more. Whether a gap frame was shown since it.
    fn newer(&mut self) -> bool {
        self.last = None;
        std::mem::take(&mut self.filled)
    }

    /// When the gap frame after the last real frame is to be begun, if one
    /// may come.
    fn due(&self) -> Option<Instant> {
        let last = self.last.as_ref()?;
        let making = if self.making.is_zero() { MAKING_FIRST } else { self.making };
        Some(gap_due(last.at, last.interval, gap_late(), making))
    }

    /// The gap frame after the last real frame: made on the lane and shown,
    /// unless `real_ready` says the game's next frame is ready first.
    fn fill(&mut self, host: &Host, real_ready: &dyn Fn() -> bool) {
        let Some(last) = self.last.take() else { return };
        if PLAIN.load(Relaxed) != last.plain {
            return;
        }
        let s = &last.source;
        // SAFETY: a live resource's description.
        let desc = unsafe { s.picture.GetDesc() };
        let key = ((desc.Width as u32, desc.Height), desc.Format);
        if self.out_key != Some(key) {
            self.outs = (0..2).filter_map(|_| texture(host, key.0, key.1, true)).collect();
            self.out_key = Some(key);
        }
        if self.outs.len() < 2 {
            self.not_made += 1;
            return;
        }
        self.turn = 1 - self.turn;
        let out = self.outs[self.turn].clone();
        let making = if self.making.is_zero() { MAKING_FIRST } else { self.making };
        let begun = Instant::now();
        let frame_time = s.frame_time.unwrap_or(last.interval);
        let ahead = ahead_of((begun + making).saturating_duration_since(last.at), frame_time);
        let held = [s.picture.clone(), s.hudless.clone(), out.clone()].into_iter().chain(s.ui.iter().cloned()).collect();
        let made = on_lane(host, s.copied, held, |l| {
            crate::gapframe::record(&crate::gapframe::Request {
                list: l,
                game: s.game,
                frame: &s.picture,
                hudless: &s.hudless,
                ui: s.ui.as_ref(),
                out: &out,
                ahead,
            })
        });
        let Some((fence, value)) = made else {
            self.not_made += 1;
            return;
        };
        // (Shown once made; the real frame ready first goes instead. At most
        // a game frame's time: past it the frame is no gap's any more.)
        let until = begun + last.interval;
        loop {
            // SAFETY: the lane's fence.
            if unsafe { fence.GetCompletedValue() } >= value {
                break;
            }
            if real_ready() || Instant::now() >= until {
                self.came_first += 1;
                return;
            }
            precise_sleep(Duration::from_micros(100));
        }
        let took = begun.elapsed();
        self.making = if self.making.is_zero() { took } else { self.making.mul_f32(0.8) + took.mul_f32(0.2) };
        GAP.with(|g| g.set(true));
        let job = Job {
            frames: Vec::new(),
            frame: last.frame,
            interval: last.interval,
            at: begun,
            hudless: true,
            made: None,
            on_lane: true,
            copied: None,
            picture: 0,
            at_once: true,
            gap: None,
        };
        let _ = present(host, &job, &out, D3D12_RESOURCE_STATE_COMMON.0 as u32);
        GAP.with(|g| g.set(false));
        self.filled = true;
        self.shown += 1;
        self.made_ms.push(millis(took));
        self.ahead.push(ahead);
    }

    /// The log's line every [`PACE_LINE`] while the gaps are filled.
    fn say(&mut self) {
        if !gaps_on() {
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() < PACE_LINE {
            return;
        }
        let [m10, m50, m90, mmax] = spread(&self.made_ms);
        let [a10, a50, a90, _] = spread(&self.ahead);
        tracing::info!(
            "gap frames (MUD_FG_GAP_FILL, late {:.2} of a frame): {} shown in {:.1} s (not shown as frame generation), {} not shown \
             (the real frame ready first), {} not made, {} real frames without what one is made from (no HUD-less picture or game \
             motion of their own, a camera cut); made in {m10:.1} / {m50:.1} / {m90:.1} / {mmax:.1} ms (10th / 50th / 90th \
             percentile / most), carried on {a10:.2} / {a50:.2} / {a90:.2} of a frame",
            gap_late(),
            self.shown,
            since.elapsed().as_secs_f64(),
            self.came_first,
            self.not_made,
            self.without,
        );
        (self.shown, self.came_first, self.not_made, self.without) = (0, 0, 0, 0);
        self.made_ms.clear();
        self.ahead.clear();
        self.since = Some(Instant::now());
    }
}

/// A job's frames shown as before (on the game's queue, without
/// [`even_pace`]): from the handover, or (`pace_from_made`) that moved by the
/// time the card took to make them; the rest of the in-between frames left
/// out once the game's next frame has come.
fn show_as_before(host: &Host, job: &Job, state: u32, steps: Duration, spacing: &mut Spacing) {
    let n = job.frames.len();
    let mut from = job.at;
    for (i, frame) in job.frames.iter().enumerate() {
        let last = i + 1 == n;
        if i == 1
            && let Some((fence, value)) = &job.made
        {
            from += moved_by(wait_made(fence, *value, job.at, job.interval), job.interval);
        }
        let until = from + due(i, n, job.interval);
        let newer = {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let now = Instant::now();
                if !pending.is_empty() || now >= until {
                    break !pending.is_empty();
                }
                pending = MOVED.wait_timeout(pending, until - now).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        if newer && !last {
            LEFT_OUT.fetch_add(1, Relaxed);
            continue;
        }
        BETWEEN.with(|b| b.set((!last).then_some(job.hudless)));
        let _ = present(host, job, frame, state);
        BETWEEN.with(|b| b.set(None));
        spacing.shown(Instant::now(), steps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_move_by_the_making_time_at_most_a_quarter_frame() {
        let frame = Duration::from_millis(40);
        assert_eq!(moved_by(Duration::from_millis(3), frame), Duration::from_millis(3));
        assert_eq!(moved_by(Duration::from_millis(30), frame), Duration::from_millis(10));
        // Moved as far as it goes, the game's own picture is still shown by
        // its next present, at two, three and four frames for one.
        for n in 2..=4 {
            assert!(due(n - 1, n, frame) + moved_by(frame, frame) <= frame, "{n} frames");
        }
    }

    #[test]
    fn the_three_frames_are_evenly_over_the_game_frame() {
        let t = Duration::from_millis(90);
        assert_eq!(due(0, 3, t), Duration::ZERO);
        assert_eq!(due(1, 3, t), Duration::from_millis(30));
        assert_eq!(due(2, 3, t), Duration::from_millis(60));
        // (The game's picture alone: at once.)
        assert_eq!(due(0, 1, t), Duration::ZERO);
    }

    #[test]
    fn four_frames_are_a_quarter_apart_and_asked_by_number() {
        let t = Duration::from_millis(100);
        assert_eq!((0..4).map(|i| due(i, 4, t)).collect::<Vec<_>>(), [0, 25, 50, 75].map(Duration::from_millis));
        assert_eq!(between_for(2.0), 1);
        assert_eq!(between_for(3.0), 2);
        assert_eq!(between_for(4.0), 3);
        // The in-between times interp makes them at: thirds, quarters.
        assert_eq!((0..3).map(|i| crate::interp::time_of(i, 3)).collect::<Vec<_>>(), [0.25, 0.5, 0.75]);
    }

    #[test]
    fn steps_lateness_and_the_spacing_line_follow_the_frame_time() {
        let interval = Duration::from_millis(32);
        assert_eq!(step(interval, 4), Duration::from_millis(8));
        assert_eq!(step(interval, 2), Duration::from_millis(16));
        assert_eq!(step(interval, 0), interval);
        let s = step(interval, 4);
        // The spacing: distances from the due step; a pause between jobs is no step.
        let mut spacing = Spacing::default();
        let t = Instant::now();
        for ms in [0u64, 8, 17, 24, 60, 68] {
            spacing.shown(t + Duration::from_millis(ms), s);
        }
        assert_eq!(spacing.shown, 6);
        assert_eq!(spacing.off.len(), 4, "the 36 ms gap is left out");
        let (mean, p95, most) = Spacing::summary(&spacing.off);
        assert!((mean - 0.5).abs() < 1e-3 && (p95 - 1.0).abs() < 1e-3 && (most - 1.0).abs() < 1e-3, "{mean} {p95} {most}");
        assert_eq!(Spacing::summary(&[]), (0.0, 0.0, 0.0));
    }

    #[test]
    fn a_frame_is_shown_a_step_after_the_last_or_when_ready_and_late_ones_are_caught_up() {
        let step = Duration::from_millis(11);
        let t = Instant::now();
        let ms = Duration::from_millis;
        // Ready before its step: at its step.
        assert_eq!(shown_at(t + ms(3), Some(t), step, false, false), t + step);
        // Ready after it: when ready (late, not left out).
        assert_eq!(shown_at(t + ms(15), Some(t), step, false, false), t + ms(15));
        // Nothing shown yet, or jobs waiting: when ready.
        assert_eq!(shown_at(t + ms(3), None, step, false, false), t + ms(3));
        assert_eq!(shown_at(t + ms(3), Some(t), step, true, false), t + ms(3));
        // A job's first frame made long before its turn: its step shortened by
        // an eighth at most; within half a step of it, not at all.
        assert_eq!(shown_at(t, Some(t), step, false, true), t + step - step / 8);
        assert_eq!(shown_at(t + ms(6), Some(t), step, false, true), t + step);
        // (Later in a job: the step as it is.)
        assert_eq!(shown_at(t, Some(t), step, false, false), t + step);
        // No room (MUD_FG_PACE_ROOM=0): shortened from the first moment past
        // being ready, still by an eighth at most a job.
        assert_eq!(shown_with_room(t + ms(6), Some(t), step, false, true, 0.0), t + step - step / 8);
        assert_eq!(shown_with_room(t + ms(10), Some(t), step, false, true, 0.0), t + ms(10));
        assert_eq!(shown_with_room(t + ms(6), Some(t), step, false, true, 0.5), t + step);
    }

    /// The second drive (2026-12-10: 2x on the lane at 48 fps, most
    /// in-between frames left out) as a run, with the user's requirement:
    /// every in-between frame shown, the frames evenly stepped. The game's
    /// presents every 20 to 25 ms with 3 ms of jitter either way, the card
    /// making the in-between frames 3 to 21 ms after the present (it runs
    /// behind), changing slowly with 3 ms of noise on top.
    #[test]
    fn at_2x_every_in_between_frame_is_shown_evenly_whenever_the_card_makes_it() {
        for frame_ms in [20.0, 22.5, 25.0] {
            let mut seed = 0x2545_f491_4f6c_dd1d_u64;
            let mut random = move || {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            let ms = |m: f64| Duration::from_secs_f64(m / 1e3);
            let base = Instant::now();
            let (mut interval, mut last_at) = (None, None::<Instant>);
            let mut last_shown = None::<Instant>;
            let mut spacing = Spacing::default();
            let mut waited = Vec::new();
            let mut shown_between = 0;
            for k in 0..600 {
                let at = base + ms(frame_ms * f64::from(k) + 50.0 + (random() - 0.5) * 6.0);
                if let Some(last) = last_at {
                    interval = Some(average(interval, at - last));
                }
                last_at = Some(at);
                let frame = interval.unwrap_or(ms(frame_ms));
                let s = step(frame, 2);
                let lag = 12.0 + 6.0 * (f64::from(k) / 30.0).sin() + (random() - 0.5) * 6.0;
                let ready = at + ms(lag);
                // The in-between frame, then the game's own picture.
                for i in 0..2 {
                    let shown = shown_at(ready, last_shown, s, false, i == 0);
                    if k >= 20 {
                        spacing.shown(shown, s);
                        if i == 0 {
                            shown_between += 1;
                            waited.push(millis(shown.saturating_duration_since(ready)));
                        }
                    }
                    last_shown = Some(shown);
                }
            }
            let (mean, p95, _) = Spacing::summary(&spacing.off);
            let [.., w90, wmax] = spread(&waited);
            assert_eq!(shown_between, 580, "{frame_ms} ms: every in-between frame shown");
            assert!(mean < 1.0 && p95 < 3.0, "{frame_ms} ms: steps off by {mean} ms in the mean, {p95} at the 95th percentile");
            // The latency stays bounded: in-between frames shown soon after made.
            assert!(w90 < frame_ms as f32 / 2.0 && wmax < frame_ms as f32, "{frame_ms} ms: shown after made {w90} at the 90th percentile, {wmax} at most");
        }
    }

    #[test]
    fn on_the_lane_two_for_one_go_by_our_thread_and_its_lists_come_back_once_run() {
        // Ours: one in-between frame at 2x.
        assert_eq!(between_for(2.0), 1);
        // A lane list is reused once the lane's fence passed its work.
        assert_eq!(lane_list_free([3, 5], 4), Some(0));
        assert_eq!(lane_list_free([5, 6], 4), None);
        assert_eq!(lane_list_free([0], 0), Some(0), "never used");
    }

    /// The lane on the card: a list run after the host fence's value, its
    /// own fence reached, the list taken again after.
    #[test]
    fn the_lane_runs_its_lists_and_signals_its_fence() {
        let Some(host) = super::super::host() else {
            return;
        };
        // (The lane is the process's: one test of it at a time.)
        let _one = later::LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *LANE.lock().unwrap() = Lane::make(host);
        assert!(LANE.lock().unwrap().is_some(), "a compute queue");
        // SAFETY: the host's fence.
        let after = unsafe { host.fence.GetCompletedValue() };
        let mut recorded = 0;
        for round in 1..=3u64 {
            let made = on_lane(host, after, Vec::new(), |_| {
                recorded += 1;
                true
            });
            let (fence, value) = made.expect("sent");
            assert_eq!(value, round);
            assert!(ready_at(&fence, value, Instant::now() + Duration::from_secs(5)).is_some(), "round {round} ran");
        }
        assert_eq!(recorded, 3);
        // Nothing made: nothing sent, the fence not moved.
        assert!(on_lane(host, 0, Vec::new(), |_| false).is_none());
        let lane = LANE.lock().unwrap().take().unwrap();
        assert_eq!(lane.signalled, 3);
        assert_eq!(lane.lists.len(), 1, "the one list was taken again each time");
    }

    #[test]
    fn a_list_is_recorded_again_once_its_flight_has_finished() {
        assert_eq!(free_list([0], 0), Some(0));
        assert_eq!(free_list([12, 9], 10), Some(1));
        assert_eq!(free_list([12, 11], 10), None);
        assert_eq!(free_list(std::iter::empty(), 10), None);
    }

    #[test]
    fn the_frame_time_is_an_average_within_bounds() {
        let ms = Duration::from_millis;
        assert_eq!(average(None, ms(100)), ms(100));
        assert_eq!(average(None, ms(1)), LEAST);
        assert_eq!(average(None, ms(5000)), MOST);
        let a = average_with(Some(ms(100)), ms(50), false);
        assert_eq!(a, ms(90));
    }

    /// `MUD_FG_STEP_FAST`: a shorter frame taken at once, a longer one
    /// gradually, within the same bounds.
    #[test]
    fn the_step_follows_a_faster_frame_at_once_and_a_slower_one_gradually() {
        let ms = Duration::from_millis;
        assert_eq!(average_with(Some(ms(50)), ms(20), true), ms(20));
        let slower = average_with(Some(ms(20)), ms(70), true);
        assert!(slower.abs_diff(ms(30)) < Duration::from_micros(1), "{slower:?}");
        assert_eq!(average_with(Some(ms(20)), ms(1), true), LEAST);
        assert_eq!(average_with(None, ms(35), true), ms(35));
        // A run of 14 / 53 ms frames stays near the short side's step, where
        // the plain average sits in the middle.
        let (mut fast, mut plain) = (Some(ms(30)), Some(ms(30)));
        for i in 0..20 {
            let new = if i % 2 == 0 { ms(14) } else { ms(53) };
            fast = Some(average_with(fast, new, true));
            plain = Some(average_with(plain, new, false));
        }
        assert!(fast.unwrap() < ms(23), "{fast:?}");
        assert!(plain.unwrap() > ms(28), "{plain:?}");
    }

    /// Every format a picture can be presented in (`super::swap_format`'s
    /// families) gets its textures, sRGB ones too.
    #[test]
    fn the_textures_are_made_for_every_presented_format() {
        let Some(host) = super::super::host() else {
            return;
        };
        let formats = [
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            DXGI_FORMAT_R8G8B8A8_TYPELESS,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            DXGI_FORMAT_B8G8R8A8_TYPELESS,
            DXGI_FORMAT_R10G10B10A2_UNORM,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        ];
        for format in formats {
            assert!(make(host, (64, 64), format, 2, Vec::new()).is_ok(), "format {}", format.0);
        }
    }

    #[test]
    fn our_thread_alone_is_pacing() {
        assert!(!pacing());
        let other = std::thread::spawn(|| {
            PACING.with(|p| p.set(true));
            pacing()
        });
        assert!(other.join().unwrap());
        assert!(!pacing());
    }

    /// `MUD_FG_GAP_FILL` on unless `0` or `off`; `MUD_FG_GAP_LATE` within
    /// 1.05 to 3, else the default.
    #[test]
    fn the_gap_switches_read_as_documented() {
        assert!(!gaps_switch(None) && gaps_switch(Some("1")) && gaps_switch(Some(" on ")) && !gaps_switch(Some("")));
        assert!(!gaps_switch(Some("0")) && !gaps_switch(Some(" off ")));
        assert_eq!(gap_late_of(Some("1.5")), Some(1.5));
        assert_eq!(gap_late_of(Some(" 2 ")), Some(2.0));
        assert_eq!(gap_late_of(Some("1.0")), None);
        assert_eq!(gap_late_of(Some("4")), None);
        assert_eq!(gap_late_of(Some("x")), None);
        assert_eq!(gap_late_of(None), None);
        assert!((1.05..=3.0).contains(&GAP_LATE));
    }

    /// A gap frame is begun once the next frame is late by the share asked
    /// for, less the card's making time, never before its real frame; it is
    /// carried on by the time since its real frame over the game's frame
    /// time, a whole frame at most.
    #[test]
    fn a_gap_frame_comes_when_the_next_frame_is_late_and_goes_at_most_a_frame_ahead() {
        let ms = Duration::from_millis;
        let t = Instant::now();
        assert_eq!(gap_due(t, ms(24), 1.25, ms(2)), t + ms(28));
        assert_eq!(gap_due(t, ms(24), 1.25, Duration::ZERO), t + ms(30));
        assert_eq!(gap_due(t, ms(4), 1.25, ms(20)), t, "never before the real frame");
        assert!((ahead_of(ms(12), ms(24)) - 0.5).abs() < 1e-6);
        assert_eq!(ahead_of(ms(30), ms(24)), crate::gapframe::MOST_AHEAD);
        assert_eq!(ahead_of(ms(30), Duration::ZERO), 0.0);
        // At 42 fps with the default: begun at 1.25 frames less 2 ms, shown
        // about then, carried on a whole frame (the late real frame then
        // repeats its place, never steps back).
        let due = gap_due(t, ms(24), GAP_LATE, ms(2));
        assert_eq!(ahead_of(due + ms(2) - t, ms(24)), 1.0);
    }

    /// The live switch of frame generation's mode (2x, 3x, 4x, the gaps
    /// alone), many times over, as `record` makes it, with work of the old
    /// setups still in the air at each switch: the picture's copy sent ahead
    /// on the drawing queue, in-between frames made on the lane from the old
    /// set's textures, and a gap frame on the lane (the game's motion stashed
    /// for it). Every list of the setups before goes over to the next one (a
    /// list dropped while its flight ran lost the device in a release build,
    /// play-1797095078), and the device stays.
    #[test]
    fn switching_modes_with_work_in_the_air_keeps_the_lists_and_the_device() {
        let Some(host) = super::super::host() else {
            return;
        };
        // (The lane is the process's: one test of it at a time.)
        let _one = later::LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *LANE.lock().unwrap() = Lane::make(host);
        let (size, format) = ((1920u32, 1080u32), DXGI_FORMAT_R8G8B8A8_UNORM);
        let game = texture(host, size, format, false).expect("the game's picture");
        let out = texture(host, size, format, true).expect("a gap frame's texture");
        // (The game's motion for the gap frames: none, at the picture's size.)
        let still = |f: DXGI_FORMAT| {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(size.0),
                Height: size.1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: f,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation of a texture of ours.
            unsafe {
                host.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, None, &mut made)
                    .expect("a texture");
            }
            made.expect("a texture")
        };
        let (motion, depth) = (still(DXGI_FORMAT_R32G32_FLOAT), still(DXGI_FORMAT_R32_FLOAT));
        let common = D3D12_RESOURCE_STATE_COMMON;
        let mut made: Option<Made> = None;
        let mut lists_before: Vec<usize> = Vec::new();
        let mut gap_frames = 0;
        for round in 0..30u64 {
            let count = [1, 0, 2, 0, 3, 1][round as usize % 6];
            remade(&mut made, host, size, format, count);
            let m = made.as_mut().expect("a setup");
            assert_eq!(m.count, count);
            let now: Vec<usize> = m.lists.iter().map(|(l, _)| l.list.as_raw() as usize).collect();
            assert!(lists_before.iter().all(|l| now.contains(l)), "round {round}: every list of the setups before carried over");
            // The picture's copy, sent ahead (with the game's motion stashed
            // on the same list, as a prepare pass would).
            let finished = super::super::FINISHED.load(std::sync::atomic::Ordering::Acquire);
            let at = match free_list(m.lists.iter().map(|(_, f)| *f), finished) {
                Some(i) => i,
                None => {
                    m.lists.push((new_list(host).expect("a list"), 0));
                    m.lists.len() - 1
                }
            };
            let set = &m.sets[m.next];
            let list = &m.lists[at].0;
            list.reset();
            list.keep(&game);
            list.keep(&set.picture);
            let id = 990_000 + round;
            // SAFETY: an open list of ours; our textures in the common state
            // between uses, put back.
            unsafe {
                let l: &ID3D12GraphicsCommandList = &list.list;
                l.ResourceBarrier(&[transition(&set.picture, common, D3D12_RESOURCE_STATE_COPY_DEST), transition(&game, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                l.CopyResource(&set.picture, &game);
                l.ResourceBarrier(&[transition(&set.picture, D3D12_RESOURCE_STATE_COPY_DEST, common), transition(&game, D3D12_RESOURCE_STATE_COPY_SOURCE, common)]);
                let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
                assert!(crate::interp::stash(&crate::interp::GameMotion {
                    list: l,
                    frame: id,
                    motion: (&motion, read),
                    depth: (&depth, read),
                    render: [size.0, size.1],
                    grid: [size.0, size.1],
                    scale: [1.0, 1.0],
                    inverted: true,
                    reactive: None,
                    transparency: None,
                    camera: None,
                }));
            }
            list.close();
            m.lists[at].1 = host.execute_own(list);
            let after = super::super::own_signal();
            // In-between frames of the set on the lane (a copy of its
            // picture: what the lane holds of it).
            for b in set.between.clone() {
                let picture = set.picture.clone();
                let sent = on_lane(host, after, vec![picture.clone(), b.clone()], |l| {
                    // SAFETY: an open list of the lane; ours in the common state.
                    unsafe {
                        l.ResourceBarrier(&[transition(&b, common, D3D12_RESOURCE_STATE_COPY_DEST), transition(&picture, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                        l.CopyResource(&b, &picture);
                        l.ResourceBarrier(&[transition(&b, D3D12_RESOURCE_STATE_COPY_DEST, common), transition(&picture, D3D12_RESOURCE_STATE_COPY_SOURCE, common)]);
                    }
                    true
                });
                assert!(sent.is_some(), "round {round}: an in-between frame sent");
            }
            // A gap frame of this set's picture, pending on the lane as the
            // mode switches.
            let picture = set.picture.clone();
            let gap = on_lane(host, after, vec![picture.clone(), out.clone()], |l| {
                crate::gapframe::record(&crate::gapframe::Request { list: l, game: id, frame: &picture, hudless: &picture, ui: None, out: &out, ahead: 0.5 })
            });
            gap_frames += usize::from(gap.is_some());
            m.next = (m.next + 1) % m.sets.len();
            lists_before = m.lists.iter().map(|(l, _)| l.list.as_raw() as usize).collect();
        }
        assert!(gap_frames > 0, "gap frames made while switching");
        super::super::settle_now(super::super::WHY_SYNC);
        lane_drained(Duration::from_secs(5));
        // SAFETY: a plain query of the host device.
        let removed = unsafe { host.device.GetDeviceRemovedReason() };
        assert!(removed.is_ok(), "the device stayed: {removed:?}");
        drop(made);
        LANE.lock().unwrap().take();
    }

    /// Our queues together on the card for many frames with random timing,
    /// as a run has them: the picture's copy sent ahead on the drawing
    /// queue, in-between frames on the lane after it, gap frames on the lane
    /// (some shown, some left as the real frame comes first), the presents'
    /// lists on the queue of ours after the picture's copy, and live switches
    /// of the mode. Every queue reaches every value it was given within a
    /// bound: no queue of ours waits for a value never signalled, and none
    /// waits for another that waits for it.
    #[test]
    fn our_queues_never_wait_past_a_bound_with_gap_frames_and_mode_switches() {
        let Some(host) = super::super::host() else {
            return;
        };
        let _one = later::LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *LANE.lock().unwrap() = Lane::make(host);
        let _ = super::super::present_queue::for_swap_chain(host);
        let (size, format) = ((1280u32, 720u32), DXGI_FORMAT_R8G8B8A8_UNORM);
        let game = texture(host, size, format, false).expect("the game's picture");
        let back = texture(host, size, format, false).expect("a stand-in for the swap chain's buffer");
        let outs = [texture(host, size, format, true).expect("a gap texture"), texture(host, size, format, true).expect("a gap texture")];
        let common = D3D12_RESOURCE_STATE_COMMON;
        let copy = |l: &ID3D12GraphicsCommandList, to: &ID3D12Resource, from: &ID3D12Resource| {
            // SAFETY: an open list; textures of ours in the common state, put back.
            unsafe {
                l.ResourceBarrier(&[transition(to, common, D3D12_RESOURCE_STATE_COPY_DEST), transition(from, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                l.CopyResource(to, from);
                l.ResourceBarrier(&[transition(to, D3D12_RESOURCE_STATE_COPY_DEST, common), transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, common)]);
            }
        };
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n.max(1)
        };
        let mut made: Option<Made> = None;
        let presents: Vec<HostList> = (0..4).map(|_| new_list(host).expect("a list")).collect();
        let mut present_runs: Vec<Option<(ID3D12Fence, u64)>> = vec![None; presents.len()];
        let mut last_lane: Option<(ID3D12Fence, u64)> = None;
        let bound = Duration::from_secs(5);
        let reached = |fence: &ID3D12Fence, value: u64| {
            let until = Instant::now() + bound;
            // SAFETY: a live fence.
            while unsafe { fence.GetCompletedValue() } < value {
                if Instant::now() >= until {
                    return false;
                }
                precise_sleep(Duration::from_micros(200));
            }
            true
        };
        let (mut shown, mut dropped) = (0, 0);
        for round in 0..120u64 {
            // (A live switch now and then.)
            let count = if random(8) == 0 { random(4) as usize } else { made.as_ref().map_or(1, |m| m.count) };
            remade(&mut made, host, size, format, count);
            let m = made.as_mut().expect("a setup");
            let finished = super::super::FINISHED.load(std::sync::atomic::Ordering::Acquire);
            let at = match free_list(m.lists.iter().map(|(_, f)| *f), finished) {
                Some(i) => i,
                None => {
                    m.lists.push((new_list(host).expect("a list"), 0));
                    m.lists.len() - 1
                }
            };
            let set = &m.sets[m.next];
            let list = &m.lists[at].0;
            list.reset();
            list.keep(&game);
            list.keep(&set.picture);
            copy(&list.list, &set.picture, &game);
            list.close();
            m.lists[at].1 = host.execute_own(list);
            let after = super::super::own_signal();
            for b in set.between.clone() {
                let picture = set.picture.clone();
                last_lane = on_lane(host, after, vec![picture.clone(), b.clone()], |l| {
                    copy(l, &b, &picture);
                    true
                })
                .or(last_lane);
            }
            // The real frame's present on the queue of ours, after the copy.
            let k = (round % presents.len() as u64) as usize;
            if let Some((fence, value)) = &present_runs[k] {
                assert!(reached(fence, *value), "round {round}: a present's list ran within {bound:?}");
            }
            let p = &presents[k];
            p.reset();
            p.keep(&set.picture);
            p.keep(&back);
            copy(&p.list, &back, &set.picture);
            p.close();
            super::super::present_queue::AFTER.with(|a| a.set((after != 0).then(|| (host.fence.as_raw() as usize, after))));
            present_runs[k] = super::super::present_queue::execute(host, p, super::super::present_queue::NO_SLOT);
            super::super::present_queue::AFTER.with(|a| a.set(None));
            // A gap frame of it now and then, shown (its copy to the buffer
            // on the queue of ours) or left (the real frame first).
            if random(3) == 0 {
                let out = outs[(round % 2) as usize].clone();
                let picture = set.picture.clone();
                let gap = on_lane(host, after, vec![picture.clone(), out.clone()], |l| {
                    copy(l, &out, &picture);
                    true
                });
                if let Some((fence, value)) = gap.clone() {
                    if random(2) == 0 {
                        assert!(reached(&fence, value), "round {round}: a gap frame made within {bound:?}");
                        let p = &presents[k];
                        if let Some((pf, pv)) = &present_runs[k] {
                            assert!(reached(pf, *pv), "round {round}: the present before ran");
                        }
                        p.reset();
                        p.keep(&out);
                        p.keep(&back);
                        copy(&p.list, &back, &out);
                        p.close();
                        present_runs[k] = super::super::present_queue::execute(host, p, super::super::present_queue::NO_SLOT);
                        shown += 1;
                    } else {
                        dropped += 1;
                    }
                }
                last_lane = gap.or(last_lane);
            }
            m.next = (m.next + 1) % m.sets.len();
            std::thread::sleep(Duration::from_micros(random(3000)));
        }
        assert!(shown > 0 && dropped > 0, "gap frames shown {shown} and left {dropped}");
        super::super::settle_now(super::super::WHY_SYNC);
        for (fence, value) in present_runs.iter().flatten().chain(last_lane.iter()) {
            assert!(reached(fence, *value), "every queue of ours reached its last value within {bound:?}");
        }
        // SAFETY: the host's fence; a plain query of the device.
        unsafe {
            let signalled = super::super::own_signal();
            assert!(reached(&host.fence, signalled), "the drawing queue reached its last value");
            assert!(host.device.GetDeviceRemovedReason().is_ok(), "the device stayed");
        }
        drop(made);
        LANE.lock().unwrap().take();
    }

    /// After a gap frame the next job's in-between frames are left out (their
    /// times lie before the gap frame's) and its real frame shown at once; a
    /// newer frame ends the wait for a gap after the last real one.
    #[test]
    fn a_newer_frame_ends_the_gap_and_says_whether_one_was_shown() {
        let mut gaps = Gaps::default();
        assert!(gaps.due().is_none(), "nothing shown yet");
        gaps.filled = true;
        assert!(gaps.newer(), "a gap frame was shown");
        assert!(!gaps.newer(), "said once");
        assert!(gaps.due().is_none());
    }
}
