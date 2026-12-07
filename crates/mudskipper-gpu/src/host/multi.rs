//! Frame generation at three or four frames for one of the game's
//! ([`crate::live::FRAMEGEN_TIMES`] 3 or 4): two or three in-between
//! frames of ours, shown by a thread of ours a third (a quarter) of the
//! game's frame time apart. Four as larp's `mvfg.rs` goes to (larp-github
//! deb2a0d, GPL-3.0-or-later); below, "three" stands for either.
//!
//! FFX's frame-generation swap chain paces one generated frame a present
//! and asks for no more (the SDK's frame generation is 2x). So at the
//! game's present ([`taken`]), with our in-between frames on
//! (`crate::interp`: the game's motion vectors), the picture is copied to a
//! texture of ours and the frames at a third and two thirds of the way from
//! the last one to it are made on a list of ours, then all three are handed
//! to the thread ([`pace`]), which presents them through the same swap
//! chain with FFX generating none (`crate::framegen::Swap::before_present`
//! while [`pacing`]): the first at once, the next a third of the game's
//! frame time later, the game's own picture at two thirds; the game's
//! next present comes a third after that. The overlay is drawn on each, as
//! with frame generation off; the HUD is kept out of the in-between frames
//! by the HUD-less picture of the frame.
//!
//! Where an in-between frame cannot be made (no game motion for the frame,
//! as in menus; a format the card cannot write): while the thread is still
//! showing frames, the game's picture alone is handed to it (that frame has
//! no in-between frames); with the thread done, the frame goes the usual
//! way, FFX's one in-between frame. The game's present never waits for the
//! thread (it did: up to two thirds of a frame, a hitch each time).
//! If the game's next present comes before the thread is done, the rest of
//! the in-between frames are left out and the game's picture is shown at
//! once.
//!
//! With the presents sent ahead (`MUD_RELAY`, [`super::late_free_present`])
//! the copy and the in-between frames are too, on a list whose last flight
//! has finished: waited for, they settled everything in the air each game
//! frame (the card's work and the title's preparing no longer overlapping).
//! The queue keeps them in order: the thread's presents go behind them, the
//! title's next frame too.
//!
//! With our own pacer (`MUD_FG_OWN_PACER=1`, `crate::framegen::own_pacer`)
//! there is no FFX swap chain: two frames for one go this way too (one
//! in-between frame, at half the game's frame time), and a frame without
//! one of ours is shown as it is.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{Host, HostList, transition};

thread_local! {
    /// This thread is ours, showing the frames.
    static PACING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// This thread is presenting one of our in-between frames, and whether
    /// it was made with the HUD-less picture.
    static BETWEEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the calling thread is ours, presenting in-between frames: FFX
/// generates none for its presents and takes no HUD-less picture.
pub(crate) fn pacing() -> bool {
    PACING.with(std::cell::Cell::get)
}

/// While our thread presents one of our in-between frames: whether it was
/// made with the HUD-less picture. The rate meter counts it as generated,
/// not as one of the game's frames (`crate::framegen::Swap::after_present`).
pub(crate) fn showing_between() -> Option<bool> {
    BETWEEN.with(std::cell::Cell::get)
}

/// How many in-between frames of ours are asked for and can be made (2
/// for three frames for one, 3 for four): frame generation on with FFX's
/// swap chain, our in-between frames, no debug view. `None`: two for one,
/// FFX's.
fn wanted() -> Option<usize> {
    let own = crate::framegen::status() == crate::framegen::Status::Own;
    let between = between_for(crate::live::FRAMEGEN_TIMES.get(), own)?;
    (crate::live::FRAMEGEN.get()
        && crate::interp::on()
        && crate::interp::view() == 0
        && (own || crate::framegen::status() == crate::framegen::Status::Ready))
        .then_some(between)
}

/// The in-between frames of ours for `times` frames per game frame; with
/// our own pacer (`own`), two for one too.
fn between_for(times: f32, own: bool) -> Option<usize> {
    match times.round() {
        t if t >= 4.0 => Some(3),
        t if t >= 3.0 => Some(2),
        _ if own => Some(1),
        _ => None,
    }
}

/// The game's frame time as its presents come (an average), within these.
const LEAST: Duration = Duration::from_millis(4);
const MOST: Duration = Duration::from_millis(200);

/// The share of a new interval in the average.
const FOLLOW: f64 = 0.2;

fn average(was: Option<Duration>, new: Duration) -> Duration {
    let new = new.clamp(LEAST, MOST);
    match was {
        None => new,
        Some(was) => was.mul_f64(1.0 - FOLLOW) + new.mul_f64(FOLLOW),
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

/// The textures of one game frame: its picture, and the in-between frames
/// before it (two or three).
struct Set {
    picture: ID3D12Resource,
    between: Vec<ID3D12Resource>,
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
    /// With [`pace_from_made`] and the list sent ahead: the host fence's
    /// value once the in-between frames are made. The frames after the
    /// first are moved by the time that took ([`moved_by`]).
    made: Option<u64>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Job {}

static PENDING: Mutex<Option<Job>> = Mutex::new(None);
static MOVED: Condvar = Condvar::new();
/// The thread is showing a job.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Jobs handed over and frames left out (the game's next present came
/// first), for the log.
static JOBS: AtomicU64 = AtomicU64::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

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

fn make(host: &Host, size: (u32, u32), format: DXGI_FORMAT, count: usize) -> Option<Made> {
    let mut sets = Vec::with_capacity(3);
    for _ in 0..3 {
        sets.push(Set {
            picture: texture(host, size, format, false)?,
            between: (0..count).map(|_| texture(host, size, format, true)).collect::<Option<Vec<_>>>()?,
        });
    }
    let list = new_list(host)?;
    tracing::info!(
        ?size,
        format = format.0,
        "{} frames for one: our {count} in-between frames, shown by a thread of ours",
        count + 1
    );
    Some(Made { size, format, count, sets, lists: vec![(list, 0)], next: 0, last_present: None, interval: None })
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
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some() || BUSY.load(Relaxed)
}

/// Waits (at most `most`) until the thread has shown all it was given.
fn wait_idle(most: Duration) {
    let until = Instant::now() + most;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    while pending.is_some() || BUSY.load(Relaxed) {
        let now = Instant::now();
        if now >= until {
            return;
        }
        pending = MOVED.wait_timeout(pending, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// At the game's present of `texture` (in `state`, title frame `frame`):
/// with three frames for one, the in-between frames made and all three
/// handed to the thread. False: the present goes on as usual.
pub(super) fn taken(host: &Host, texture: &ID3D12Resource, state: u32, frame: u64) -> bool {
    if pacing() {
        return false;
    }
    static WAS: AtomicBool = AtomicBool::new(false);
    let Some(count) = wanted() else {
        // (Switched off: what the thread has is shown before the usual way.)
        if WAS.swap(false, Relaxed) {
            wait_idle(MOST);
            if let Some(m) = MADE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.last_present = None;
            }
        }
        return false;
    };
    WAS.store(true, Relaxed);
    record(host, texture, state, frame, count)
}

fn record(host: &Host, texture: &ID3D12Resource, state: u32, frame: u64, count: usize) -> bool {
    // SAFETY: a live resource's description.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.MipLevels != 1 || desc.DepthOrArraySize != 1 {
        return false;
    }
    let size = (desc.Width as u32, desc.Height);
    let mut guard = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|m| (m.size, m.format, m.count) != (size, desc.Format, count)) {
        // (A list or the thread may still hold the old ones: they keep them.)
        *guard = make(host, size, desc.Format, count);
    }
    let Some(m) = guard.as_mut() else {
        return false;
    };
    let now = Instant::now();
    if let Some(last) = m.last_present {
        m.interval = Some(average(m.interval, now - last));
    }
    m.last_present = Some(now);
    let k = m.next;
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
    let hudless = crate::framegen::hudless_picture(size);
    if let Some(h) = &hudless {
        list.keep(h);
    }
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
        }
        crate::interp::generate(&crate::interp::Request {
            list: l,
            frame: &set.picture,
            frame_state: D3D12_RESOURCE_STATE_COMMON,
            outputs: set.between.iter().map(|b| (b, D3D12_RESOURCE_STATE_COMMON)).collect(),
            reset: crate::framegen::take_reset(),
            game: Some(crate::framegen::prepared_for()),
            rect: None,
            hudless: hudless.as_ref().map(|h| (h, D3D12_RESOURCE_STATE_COMMON)),
        })
    };
    list.close();
    // (The thread's presents copy from these behind it on the queue.)
    let paced = pace_from_made();
    let (handed, until_made) = if ahead {
        m.lists[at].1 = host.execute_own(list);
        (now, paced.then(super::own_signal).filter(|&v| v != 0))
    } else {
        // (Waited for: made by now.)
        host.execute(&[list]);
        (if paced { Instant::now() } else { now }, None)
    };
    // No in-between frames: the game's picture alone while the thread
    // shows frames; else the usual way (FFX's).
    if !made && !showing() {
        return false;
    }
    m.next = (k + 1) % m.sets.len();
    let frames = if made {
        set.between.iter().cloned().chain([set.picture.clone()]).collect()
    } else {
        vec![set.picture.clone()]
    };
    let job = Job {
        frames,
        frame,
        interval: m.interval.unwrap_or(MOST),
        at: handed,
        hudless: hudless.is_some(),
        made: if made { until_made } else { None },
    };
    drop(guard);
    start();
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(job);
    MOVED.notify_all();
    let jobs = JOBS.fetch_add(1, Relaxed) + 1;
    if jobs.is_power_of_two() && jobs >= 64 {
        tracing::info!(jobs, left_out = LEFT_OUT.load(Relaxed), "three frames for one: game frames shown so, in-between frames left out");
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

/// Waits until the host fence reaches `value` (the in-between frames of a
/// job handed over at `at` are made), or until [`moved_by`] would move the
/// frames no further, or a newer job comes; how long after `at` that was.
fn wait_made(host: &Host, value: u64, at: Instant, interval: Duration) -> Duration {
    let most = interval / 4;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        // SAFETY: the host's fence.
        let done = unsafe { host.fence.GetCompletedValue() } >= value;
        let took = at.elapsed();
        if done || took >= most || pending.is_some() {
            return took;
        }
        pending = MOVED.wait_timeout(pending, Duration::from_micros(500)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// The thread: each job's frames, evenly over the game's frame time.
fn pace() {
    PACING.with(|p| p.set(true));
    let Some(host) = super::host() else {
        return;
    };
    let state = D3D12_RESOURCE_STATE_COMMON.0 as u32;
    loop {
        let job = {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = pending.take() {
                    BUSY.store(true, Relaxed);
                    break job;
                }
                pending = MOVED.wait(pending).unwrap_or_else(|e| e.into_inner());
            }
        };
        let n = job.frames.len();
        // When the frames are due from: the handover, or (`pace_from_made`)
        // that moved by the time the card took to make them.
        let mut from = job.at;
        for (i, frame) in job.frames.iter().enumerate() {
            let last = i + 1 == n;
            if i == 1
                && let Some(value) = job.made
            {
                from += moved_by(wait_made(host, value, job.at, job.interval), job.interval);
            }
            // Until it is due, unless the game's next frame came: then the
            // rest of the in-between frames are left out.
            let newer = {
                let until = from + due(i, n, job.interval);
                let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let now = Instant::now();
                    if pending.is_some() || now >= until {
                        break pending.is_some();
                    }
                    pending = MOVED.wait_timeout(pending, until - now).unwrap_or_else(|e| e.into_inner()).0;
                }
            };
            if newer && !last {
                LEFT_OUT.fetch_add(1, Relaxed);
                continue;
            }
            BETWEEN.with(|b| b.set((!last).then_some(job.hudless)));
            let _ = host.present_planes(frame, state, None, job.frame);
            BETWEEN.with(|b| b.set(None));
        }
        BUSY.store(false, Relaxed);
        MOVED.notify_all();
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
        assert_eq!(between_for(2.0, false), None);
        assert_eq!(between_for(2.0, true), Some(1));
        assert_eq!(between_for(3.0, false), Some(2));
        assert_eq!(between_for(4.0, true), Some(3));
        // The in-between times interp makes them at: thirds, quarters.
        assert_eq!((0..3).map(|i| crate::interp::time_of(i, 3)).collect::<Vec<_>>(), [0.25, 0.5, 0.75]);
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
        let a = average(Some(ms(100)), ms(50));
        assert_eq!(a, ms(90));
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
            assert!(make(host, (64, 64), format, 2).is_some(), "format {}", format.0);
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
}
