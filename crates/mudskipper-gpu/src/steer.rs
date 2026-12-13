//! Steering for scripted walks (`MUD_AUTO_STEER=1`; off by default, in
//! every build).
//!
//! `claude-tools\test-run.ps1 -Move` holds the left stick up (`MUD_KEYS`)
//! and the player walks into walls. With the switch on, the game's main depth
//! target is sampled once a frame at the end of the frame (`crate::host`'s
//! steer pass: [`ROWS`] rows of [`COLUMNS`] points, a few microseconds of the
//! card, read back a frame or two later), and while the scripted keys hold
//! the left stick up the right stick (the camera, which the walk follows) is
//! turned:
//!
//! - away from an obstacle ahead: in the middle third of the view, above and
//!   beside the player, something nearer than the player's own distance from
//!   the camera plus `MUD_AUTO_STEER_NEAR` metres (4 by default), towards the
//!   more open of the left and right thirds, until the middle is clear by half
//!   as much again;
//! - a little, all the time, away from a side third within that distance and
//!   at most half as far as the other (walking along a wall);
//! - when the walk is stuck: the view beside and above the player (the sky
//!   left out) has not changed from a second before for 2 s while the stick
//!   is up: for 1.2 s, the other way each time and longer each time in a row
//!   (up to 4.8 s), so a corner is got out of;
//! - otherwise towards open ground (2026-12-12, the user: "path find better and
//!   actually walk towards open areas"): each column's openness is how far
//!   the ground reaches there ([`OPEN_ROWS`], each sample at most
//!   [`OPEN_CAP`] m, so the sky is no way), smoothed over five columns and a
//!   little in favour of the middle; where the most open column is at least
//!   [`SEEK_BETTER`] times as open as straight ahead, and straight ahead is
//!   under [`SEEK_ENOUGH`] m, the camera turns towards it in proportion to how
//!   far off it is (at most [`SEEK_MOST`]), smoothed from frame to frame. The
//!   way it opens moves to the middle as the camera turns, so the turn ends
//!   by itself.
//!
//! The player is the nearest thing in the lower middle of the view (a
//! third-person camera); its distance makes the obstacle test relative.
//! Distances are from the depth's nearness with a near plane of 0.1 m taken
//! for the game's (its projection is not known here); far values (beyond
//! 1 km: the sky, or nothing drawn) read as 1000 m. Whether the depth is
//! larger near (reversed) is told from the far values the samples hold (0 or
//! 1), reversed until told otherwise. The log line every 5 s says what the
//! steering did and saw, for tuning.
//!
//! The main depth target is the depth target the game bound most often in a
//! frame among those of the picture's size ([`depth_bound`]); square shadow
//! maps and smaller buffers are left out. The stick is fed to the title
//! through the same path as `MUD_KEYS` (`mudskipper-hle`'s scripted sticks),
//! so the window needs no focus. Nothing is saved, nothing changes with the
//! switch off but one load a call.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Whether steering is asked for (`MUD_AUTO_STEER=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_AUTO_STEER");
        if on {
            tracing::info!(beyond_player_m = near_m(), "auto-steer (MUD_AUTO_STEER): the scripted walk is steered by the game's depth");
        }
        on
    })
}

/// `MUD_AUTO_STEER_DRIVE=1` (off unless set; 2026-12-12, driving test runs,
/// `claude-tools/test-run.ps1 -Drive`): the steering drives a vehicle while
/// the scripted keys hold W (its accelerator): the turn goes to the left
/// stick (the wheel) and the chase camera, following the vehicle, turns
/// with it; the vehicle is the nearest thing in the lower middle, as the
/// player on foot.
pub fn driving() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_AUTO_STEER_DRIVE");
        if on {
            tracing::info!("auto-steer (MUD_AUTO_STEER_DRIVE): a vehicle is driven: the turn goes to its wheel while W is held");
        }
        on
    })
}

/// How far past the player an obstacle is near (`MUD_AUTO_STEER_NEAR`,
/// metres; 4 by default).
fn near_m() -> f32 {
    static NEAR: OnceLock<f32> = OnceLock::new();
    *NEAR.get_or_init(|| {
        std::env::var("MUD_AUTO_STEER_NEAR")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(4.0)
    })
}

/// The samples: [`ROWS`] rows of [`COLUMNS`] points across the picture.
pub(crate) const COLUMNS: usize = 32;
pub(crate) const ROWS: usize = 8;
pub(crate) const SAMPLES: usize = COLUMNS * ROWS;
/// The rows' heights, as shares of the picture from its top: the first for
/// the far values (sky), the next above the player's head and the horizon,
/// the last ones through the player.
pub(crate) const ROW_AT: [f32; ROWS] = [0.15, 0.25, 0.32, 0.39, 0.46, 0.53, 0.60, 0.67];

/// The columns of the thirds, and of the player in the middle one.
const LEFT: std::ops::Range<usize> = 0..10;
const MIDDLE: std::ops::Range<usize> = 10..22;
const RIGHT: std::ops::Range<usize> = 22..32;
const PLAYER: std::ops::Range<usize> = 13..19;
/// The rows above the player's head (the middle third whole there), those
/// beside the player (its columns left out), those through the player, and
/// those of the side thirds.
const ABOVE: std::ops::Range<usize> = 2..4;
const BESIDE: std::ops::Range<usize> = 4..6;
const THROUGH: std::ops::Range<usize> = 5..8;
const SIDES: std::ops::Range<usize> = 2..7;

/// The near plane taken for the game's (metres).
const NEAR_PLANE: f32 = 0.1;
/// The right stick's push while turning, and while keeping off a wall.
const TURN: f32 = 0.6;
const NUDGE: f32 = 0.25;
/// The samples a frame's are compared with for being stuck: about this old.
const CHANGE_OVER: Duration = Duration::from_secs(1);
/// Unchanged samples for this long while walking: stuck.
const STUCK_AFTER: Duration = Duration::from_secs(2);
/// A turn when stuck lasts this long times the stuck turns in a row (at most
/// [`STUCK_MOST`] of them; a row ends [`STUCK_RUN_ENDS`] after the last
/// one); one around an obstacle at most [`TURN_MOST`], and at least
/// [`TURN_LEAST`].
const STUCK_TURN: Duration = Duration::from_millis(1200);
const STUCK_MOST: u32 = 4;
const STUCK_RUN_ENDS: Duration = Duration::from_secs(10);
const TURN_MOST: Duration = Duration::from_secs(3);
const TURN_LEAST: Duration = Duration::from_millis(300);
/// Below this relative change (of three quarters of the samples beside and
/// above the player that are not far, over [`CHANGE_OVER`]) the view is
/// taken as unchanged; with fewer than [`CHANGE_LEAST`] such samples it is
/// taken as changed.
const STILL: f32 = 0.01;
const CHANGE_LEAST: usize = 8;
/// A player nearer or farther than these (m) is not taken for one.
const PLAYER_NEAREST: f32 = 0.5;
const PLAYER_FARTHEST: f32 = 12.0;
/// The player's distance taken while none has been seen (m).
const PLAYER_UNSEEN: f32 = 3.0;
/// The rows a column's openness is read from (the ground from the horizon
/// to near the player's feet), and the most a sample counts (m).
const OPEN_ROWS: std::ops::Range<usize> = 3..7;
const OPEN_CAP: f32 = 150.0;
/// Seeking open ground: the most open column at least this many times as
/// open as straight ahead, straight ahead under [`SEEK_ENOUGH`] m; the turn
/// per share of half the view the way is off the middle, at most
/// [`SEEK_MOST`]; the share of a frame's new turn taken (smoothing).
const SEEK_BETTER: f32 = 1.6;
const SEEK_ENOUGH: f32 = 60.0;
/// Early avoidance (2026-12-12, the user: "doesnt look far enough away so
/// you hit something before turning"): an obstacle ahead within this many
/// times the obstacle distance, not yet within it, turns gently towards the
/// more open side, harder as it nears (at most [`EARLY_MOST`] of a full turn).
const EARLY: f32 = 1.6;
const EARLY_MOST: f32 = 0.5;
const SEEK_GAIN: f32 = 0.9;
const SEEK_MOST: f32 = 0.45;
const SEEK_EASE: f32 = 0.25;

/// The stick's x the steering asks for now (f32 bits).
static TURNING: AtomicU32 = AtomicU32::new(0);
/// The pace asked for now ([`Pace`]): the throttle (or on foot the stick's
/// share) and the brake, from 0 to 1 (f32 bits).
static THROTTLE: AtomicU32 = AtomicU32::new(0x3f80_0000);
static BRAKE: AtomicU32 = AtomicU32::new(0);

/// The throttle the steering asks for now (2026-12-12, the user: "speed
/// depending on how much space you have in front of you"): 1 with the switch
/// off or nothing read yet.
pub fn throttle() -> f32 {
    if !on() {
        return 1.0;
    }
    f32::from_bits(THROTTLE.load(Relaxed))
}

/// The brake the steering asks for now (0 with the switch off).
pub fn brake() -> f32 {
    if !on() {
        return 0.0;
    }
    f32::from_bits(BRAKE.load(Relaxed))
}

/// Pace by the free distance ahead (`gap`: the distance ahead less the
/// player's or the vehicle's, in metres): the throttle rises from 0 at
/// [`STOP_SHARE`] of the obstacle distance past the player to 1 at
/// [`OPEN_SHARE`] of it; within the first it brakes ([`STOP_BRAKE`]); when the
/// gap closes fast enough to be gone within [`CONTACT_S`] it brakes the harder
/// the sooner, the throttle cut; while turning hard at most [`TURN_PACE`]. The
/// throttle and the brake ease from frame to frame ([`PACE_EASE`]); while
/// there is room at least [`LEAST_PACE`], so the walk or the drive goes on.
const STOP_SHARE: f32 = 0.6;
const OPEN_SHARE: f32 = 2.5;
const STOP_BRAKE: f32 = 0.6;
const CONTACT_S: f32 = 1.5;
const TURN_PACE: f32 = 0.5;
const PACE_EASE: f32 = 0.2;
const LEAST_PACE: f32 = 0.25;

/// The pace's state: the gap and when it was read last (for how fast it
/// closes, smoothed), and the throttle and brake asked last.
#[derive(Debug, Default)]
pub(crate) struct Pace {
    gap: Option<(Duration, f32)>,
    closing: f32,
    pub(crate) throttle: f32,
    pub(crate) brake: f32,
}

impl Pace {
    /// One frame at `now`: the free distance ahead `gap` (m), the obstacle
    /// distance past the player `beyond` (m), the turn asked (`turn`): the
    /// throttle and the brake.
    pub(crate) fn step(&mut self, now: Duration, gap: f32, beyond: f32, turn: f32) -> (f32, f32) {
        let gap = gap.max(0.0);
        if let Some((at, was)) = self.gap {
            let dt = now.saturating_sub(at).as_secs_f32();
            if dt > 0.0 {
                let rate = ((was - gap) / dt).clamp(-100.0, 100.0);
                self.closing += (rate - self.closing) * 0.3;
            }
        }
        self.gap = Some((now, gap));
        let (stop, open) = (beyond * STOP_SHARE, beyond * OPEN_SHARE);
        let mut throttle = ((gap - stop) / (open - stop).max(1e-3)).clamp(0.0, 1.0);
        let mut brake = 0.0f32;
        if gap < stop {
            throttle = 0.0;
            brake = STOP_BRAKE;
        } else {
            throttle = throttle.max(LEAST_PACE);
        }
        if self.closing > 0.5 {
            let contact = gap / self.closing;
            if contact < CONTACT_S {
                throttle = 0.0;
                brake = brake.max((1.0 - contact / CONTACT_S).clamp(0.0, 1.0));
            }
        }
        if turn.abs() >= TURN - 1e-6 {
            throttle = throttle.min(TURN_PACE);
        }
        self.throttle += (throttle - self.throttle) * PACE_EASE;
        self.brake += (brake - self.brake) * PACE_EASE;
        if self.brake < 0.02 {
            self.brake = 0.0;
        }
        (self.throttle, self.brake)
    }
}
/// Whether the scripted keys hold the left stick up now.
static WALKING: AtomicBool = AtomicBool::new(false);

/// The right stick's x to add to the scripted sticks now (0 with the switch
/// off, or while not walking).
pub fn turn() -> f32 {
    if !on() || !WALKING.load(Relaxed) {
        return 0.0;
    }
    f32::from_bits(TURNING.load(Relaxed))
}

/// The scripted keys hold the left stick up (`walking`) or not.
pub fn walking(walking: bool) {
    if on() {
        WALKING.store(walking, Relaxed);
    }
}

/// Depth targets the game bound since the last present: by title resource,
/// how often.
static BOUND: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);

/// The game bound title resource `depth` as its depth target
/// (`crate::draw::State::set_targets`). One load with the switch off.
pub(crate) fn depth_bound(depth: usize) {
    if !on() || depth == 0 {
        return;
    }
    let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    *bound.get_or_insert_with(HashMap::new).entry(depth).or_insert(0) += 1;
}

/// The depth targets bound since the last call, most bound first, and
/// emptied.
pub(crate) fn take_bound() -> Vec<(usize, u32)> {
    let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    let mut all: Vec<(usize, u32)> = bound.as_mut().map(|b| b.drain().collect()).unwrap_or_default();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all
}

/// Of `candidates` (title resource, binds, its size), the main depth target
/// for a picture of `picture`: the most bound of the picture's size, else of
/// its proportions and at least half its width.
pub(crate) fn main_depth(candidates: &[(usize, u32, (u32, u32))], picture: (u32, u32)) -> Option<usize> {
    let same = |size: (u32, u32)| size == picture;
    let like = |(w, h): (u32, u32)| {
        w * 2 >= picture.0 && h > 0 && picture.1 > 0 && {
            let a = w as f32 / h as f32;
            let b = picture.0 as f32 / picture.1 as f32;
            (a - b).abs() < 0.02
        }
    };
    let best = |ok: &dyn Fn((u32, u32)) -> bool| candidates.iter().filter(|c| ok(c.2)).max_by_key(|c| c.1).map(|c| c.0);
    best(&same).or_else(|| best(&like))
}

/// The main depth target chosen last, the times it changed, and the most
/// depth targets of the picture's size bound in one frame, since the last
/// log line.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);
static CHOSEN_CHANGED: AtomicU64 = AtomicU64::new(0);
static RIVALS: AtomicUsize = AtomicUsize::new(0);

/// The main depth target chosen for a frame was title resource `title`, of
/// `same_size` depth targets of the picture's size bound in it.
pub(crate) fn chose(title: usize, same_size: usize) {
    if CHOSEN.swap(title, Relaxed) != title {
        CHOSEN_CHANGED.fetch_add(1, Relaxed);
    }
    RIVALS.fetch_max(same_size, Relaxed);
}

/// What a frame's samples say: the player's distance (m) if it is seen, the
/// distance ahead in the middle third above and beside it, the left and
/// right thirds', how much the view beside and above the player changed from
/// the samples it is compared with, and the middle third's distance row by
/// row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub(crate) player: Option<f32>,
    pub(crate) ahead: f32,
    pub(crate) left: f32,
    pub(crate) right: f32,
    pub(crate) change: f32,
    pub(crate) rows: [f32; ROWS],
    /// Each column's openness: the median distance of its ground rows
    /// ([`OPEN_ROWS`]; the player's columns above the player only), each
    /// sample at most [`OPEN_CAP`] m.
    pub(crate) open: [f32; COLUMNS],
}

impl Default for View {
    fn default() -> View {
        View { player: None, ahead: 0.0, left: 0.0, right: 0.0, change: 0.0, rows: [0.0; ROWS], open: [0.0; COLUMNS] }
    }
}

/// Whether depth is larger near, told from the far values among `raw`:
/// exactly 0 (reversed) or 1 (not); `None` with neither more common.
pub(crate) fn reversed(raw: &[f32]) -> Option<bool> {
    let zeros = raw.iter().filter(|&&d| d <= 1e-7).count();
    let ones = raw.iter().filter(|&&d| d >= 1.0 - 1e-7).count();
    match zeros.cmp(&ones) {
        std::cmp::Ordering::Greater => Some(true),
        std::cmp::Ordering::Less => Some(false),
        std::cmp::Ordering::Equal => None,
    }
}

/// The distance (m) of a depth value, the near plane taken as
/// [`NEAR_PLANE`] and the far one at infinity; far values (beyond 1 km: the
/// sky, or nothing drawn) are 1 km.
pub(crate) fn distance(d: f32, reversed: bool) -> f32 {
    let nearness = if reversed { d } else { 1.0 - d };
    if !nearness.is_finite() || nearness <= NEAR_PLANE / 1000.0 {
        return 1000.0;
    }
    (NEAR_PLANE / nearness).min(1000.0)
}

/// The `q`-th quantile of `values` (sorted here); 1 km for none.
fn quantile(values: &mut [f32], q: f32) -> f32 {
    if values.is_empty() {
        return 1000.0;
    }
    values.sort_by(f32::total_cmp);
    values[((values.len() - 1) as f32 * q).round() as usize]
}

/// A frame's [`View`] from its samples (`raw`, row by row) and those its
/// change is from (`before`: about [`CHANGE_OVER`] older).
pub(crate) fn view(raw: &[f32; SAMPLES], before: Option<&[f32; SAMPLES]>, reversed: bool) -> View {
    let at = |row: usize, column: usize| distance(raw[row * COLUMNS + column], reversed);
    let cells = |rows: std::ops::Range<usize>, columns: &mut dyn Iterator<Item = usize>| -> Vec<f32> {
        let columns: Vec<usize> = columns.collect();
        rows.flat_map(|r| columns.iter().map(move |&c| (r, c))).map(|(r, c)| at(r, c)).collect()
    };
    // The player: the nearest of its columns through it, if near enough.
    let player = cells(THROUGH, &mut PLAYER.clone()).into_iter().fold(f32::INFINITY, f32::min);
    let player = (PLAYER_NEAREST..=PLAYER_FARTHEST).contains(&player).then_some(player);
    // Ahead: the near quarter above its head (the middle third whole) and
    // beside it (its columns left out).
    let mut ahead = cells(ABOVE, &mut MIDDLE.clone());
    ahead.extend(cells(BESIDE, &mut MIDDLE.clone().filter(|c| !PLAYER.contains(c))));
    let ahead = quantile(&mut ahead, 0.25);
    let left = quantile(&mut cells(SIDES, &mut LEFT.clone()), 0.5);
    let right = quantile(&mut cells(SIDES, &mut RIGHT.clone()), 0.5);
    let mut rows = [0.0; ROWS];
    for (r, row) in rows.iter_mut().enumerate() {
        *row = quantile(&mut cells(r..r + 1, &mut MIDDLE.clone()), 0.5);
    }
    // The change: of three quarters of the samples below the top row (the
    // player's own animation left out) that are not far now or before.
    let change = before.map_or(1.0, |before| {
        let mut changes: Vec<f32> = (1..ROWS)
            .flat_map(|r| (0..COLUMNS).filter(move |c| r < BESIDE.start || !PLAYER.contains(c)).map(move |c| r * COLUMNS + c))
            .filter(|&i| distance(raw[i], reversed) < 1000.0 && distance(before[i], reversed) < 1000.0)
            .map(|i| {
                let (a, b) = (raw[i], before[i]);
                (a - b).abs() / a.abs().max(b.abs()).max(1e-9)
            })
            .collect();
        if changes.len() < CHANGE_LEAST {
            1.0
        } else {
            quantile(&mut changes, 0.75)
        }
    });
    let mut open = [0.0; COLUMNS];
    for (c, o) in open.iter_mut().enumerate() {
        let rows = if PLAYER.contains(&c) { OPEN_ROWS.start..BESIDE.start } else { OPEN_ROWS };
        let mut column: Vec<f32> = rows.map(|r| at(r, c).min(OPEN_CAP)).collect();
        *o = quantile(&mut column, 0.5);
    }
    View { player, ahead, left, right, change, rows, open }
}

/// Of a view's column openness `open`: the most open way (smoothed over five
/// columns, a little in favour of the middle) as its column, its openness,
/// and straight ahead's openness. Pure.
fn open_way(open: &[f32; COLUMNS]) -> (usize, f32, f32) {
    let smooth = |c: usize| {
        let from = c.saturating_sub(2);
        let to = (c + 2).min(COLUMNS - 1);
        open[from..=to].iter().sum::<f32>() / (to - from + 1) as f32
    };
    let middle = (COLUMNS - 1) as f32 / 2.0;
    let score = |c: usize| smooth(c) * (1.0 - 0.25 * (c as f32 - middle).abs() / middle);
    let best = (0..COLUMNS).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap_or(COLUMNS / 2);
    let ahead = 0.5 * (smooth(COLUMNS / 2 - 1) + smooth(COLUMNS / 2));
    (best, smooth(best), ahead)
}

/// A turn: the way (+1 right, -1 left), since when, and for how long when
/// for being stuck.
#[derive(Clone, Copy, Debug)]
struct Turn {
    way: f32,
    since: Duration,
    stuck_for: Option<Duration>,
}

/// The steering's state.
#[derive(Debug, Default)]
pub(crate) struct Steer {
    turning: Option<Turn>,
    still_since: Option<Duration>,
    next_stuck_way: f32,
    /// Stuck turns in a row, and when the last ended.
    stuck_run: u32,
    stuck_ended: Option<Duration>,
    /// The player's distance, smoothed.
    player: Option<f32>,
    /// The turn towards open ground last asked for (smoothed).
    seeking: f32,
    pub(crate) counts: Counts,
}

/// What the steering did since the last line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Counts {
    pub(crate) right: u32,
    pub(crate) left: u32,
    pub(crate) stuck: u32,
    /// Frames nudged off a wall, and frames the view was unchanged.
    pub(crate) nudged: u32,
    pub(crate) still: u32,
    /// Frames turned towards open ground, and away from an obstacle coming
    /// ([`EARLY`]).
    pub(crate) seek: u32,
    pub(crate) early: u32,
}

impl Steer {
    /// One frame's view at `now`, the stick up or not (`walking`), an
    /// obstacle being one `beyond` metres past the player or nearer: the
    /// right stick's x.
    pub(crate) fn step(&mut self, now: Duration, walking: bool, v: View, beyond: f32) -> f32 {
        if !walking {
            self.turning = None;
            self.still_since = None;
            self.seeking = 0.0;
            return 0.0;
        }
        if let Some(p) = v.player {
            self.player = Some(self.player.map_or(p, |q| q + (p - q) * 0.1));
        }
        let near = self.player.unwrap_or(PLAYER_UNSEEN) + beyond;
        if v.change < STILL {
            self.counts.still += 1;
            self.still_since.get_or_insert(now);
        } else {
            self.still_since = None;
        }
        if let Some(t) = self.turning {
            let long = now.saturating_sub(t.since);
            let done = match t.stuck_for {
                Some(f) => long >= f,
                None => long >= TURN_MOST || (long >= TURN_LEAST && v.ahead > near * 1.5),
            };
            if !done {
                return t.way * TURN;
            }
            if t.stuck_for.is_some() {
                self.stuck_ended = Some(now);
            }
            self.turning = None;
            self.still_since = None;
        }
        if self.still_since.is_some_and(|s| now.saturating_sub(s) >= STUCK_AFTER) {
            if self.stuck_ended.is_some_and(|e| now.saturating_sub(e) >= STUCK_RUN_ENDS) {
                self.stuck_run = 0;
            }
            self.stuck_run = (self.stuck_run + 1).min(STUCK_MOST);
            let way = if self.next_stuck_way == 0.0 { 1.0 } else { self.next_stuck_way };
            self.next_stuck_way = -way;
            self.turning = Some(Turn { way, since: now, stuck_for: Some(STUCK_TURN * self.stuck_run) });
            self.still_since = None;
            self.counts.stuck += 1;
            return way * TURN;
        }
        if v.ahead < near {
            let way = if v.right >= v.left { 1.0 } else { -1.0 };
            if way > 0.0 {
                self.counts.right += 1;
            } else {
                self.counts.left += 1;
            }
            self.turning = Some(Turn { way, since: now, stuck_for: None });
            return way * TURN;
        }
        // An obstacle coming (within [`EARLY`] times the distance): a gentle
        // turn towards the more open side, harder as it nears.
        if v.ahead < near * EARLY {
            let way = if v.right >= v.left { 1.0 } else { -1.0 };
            let closeness = (1.0 - (v.ahead - near) / (near * (EARLY - 1.0))).clamp(0.0, 1.0);
            self.counts.early += 1;
            self.seeking = 0.0;
            return way * TURN * EARLY_MOST * (0.3 + 0.7 * closeness);
        }
        // Along a wall: a side within the obstacle distance, the other at
        // least twice as far: a little away from it.
        if v.left < near && v.right >= v.left * 2.0 {
            self.counts.nudged += 1;
            return NUDGE;
        }
        if v.right < near && v.left >= v.right * 2.0 {
            self.counts.nudged += 1;
            return -NUDGE;
        }
        // Towards open ground.
        let (best, best_open, ahead_open) = open_way(&v.open);
        let middle = (COLUMNS - 1) as f32 / 2.0;
        let want = if best_open >= ahead_open * SEEK_BETTER && ahead_open < SEEK_ENOUGH {
            ((best as f32 - middle) / middle * SEEK_GAIN).clamp(-SEEK_MOST, SEEK_MOST)
        } else {
            0.0
        };
        self.seeking += (want - self.seeking) * SEEK_EASE;
        if self.seeking.abs() < 0.03 {
            self.seeking = if want == 0.0 { 0.0 } else { self.seeking };
            return 0.0;
        }
        self.counts.seek += 1;
        self.seeking
    }

    /// The player's distance (smoothed) and the obstacle distance with
    /// `beyond`.
    fn near(&self, beyond: f32) -> (Option<f32>, f32) {
        (self.player, self.player.unwrap_or(PLAYER_UNSEEN) + beyond)
    }
}

/// The steering, the samples of about the last second, and the line's sums.
struct Live {
    steer: Steer,
    pace: Pace,
    paces: Vec<f32>,
    brakes: Vec<f32>,
    history: VecDeque<(Instant, [f32; SAMPLES])>,
    reversed: bool,
    start: Instant,
    said: Instant,
    seen: u64,
    ahead: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
    change: Vec<f32>,
    rows: Vec<[f32; ROWS]>,
    far: usize,
    frames: u64,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
/// Frames sampled with no free readback (the card still on the last ones).
static NO_ROOM: AtomicU64 = AtomicU64::new(0);

/// A frame was not sampled: no readback was free.
pub(crate) fn no_room() {
    NO_ROOM.fetch_add(1, Relaxed);
}

/// A frame's samples came back (`raw`, row by row), of a depth target of
/// `size` and DXGI format `format`: the steering steps, and every 5 s the
/// log line.
pub(crate) fn feed(raw: &[f32; SAMPLES], size: (u32, u32), format: i32) {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let l = live.get_or_insert_with(|| Live {
        steer: Steer::default(),
        pace: Pace::default(),
        paces: Vec::new(),
        brakes: Vec::new(),
        history: VecDeque::new(),
        reversed: true,
        start: now,
        said: now,
        seen: 0,
        ahead: Vec::new(),
        left: Vec::new(),
        right: Vec::new(),
        change: Vec::new(),
        rows: Vec::new(),
        far: 0,
        frames: 0,
    });
    if let Some(r) = reversed(raw) {
        l.reversed = r;
    }
    // The samples about a second old (the newest at least that old).
    while l.history.len() >= 2 && now - l.history[1].0 >= CHANGE_OVER {
        l.history.pop_front();
    }
    let before = l.history.front().filter(|(t, _)| now - *t >= CHANGE_OVER).map(|(_, s)| s);
    let v = view(raw, before, l.reversed);
    l.history.push_back((now, *raw));
    let x = l.steer.step(now - l.start, WALKING.load(Relaxed), v, near_m());
    TURNING.store(x.to_bits(), Relaxed);
    // The pace by the free distance ahead, past the player or the vehicle.
    let player = l.steer.near(near_m()).0.unwrap_or(PLAYER_UNSEEN);
    let (throttle, brake) = l.pace.step(now - l.start, v.ahead - player, near_m(), x);
    THROTTLE.store(throttle.to_bits(), Relaxed);
    BRAKE.store(brake.to_bits(), Relaxed);
    l.paces.push(throttle);
    l.brakes.push(brake);
    l.seen += u64::from(v.player.is_some());
    l.ahead.push(v.ahead);
    l.left.push(v.left);
    l.right.push(v.right);
    l.change.push(v.change);
    l.rows.push(v.rows);
    let reversed = l.reversed;
    l.far += raw[COLUMNS..].iter().filter(|&&d| distance(d, reversed) >= 1000.0).count();
    l.frames += 1;
    if now - l.said >= Duration::from_secs(5) {
        let c = std::mem::take(&mut l.steer.counts);
        let (player, near) = l.steer.near(near_m());
        let player = player.map_or_else(|| "not seen yet".to_owned(), |p| format!("{p:.1} m"));
        let (ahead, left, right) = (quantile(&mut l.ahead, 0.5), quantile(&mut l.left, 0.5), quantile(&mut l.right, 0.5));
        let near_ahead = quantile(&mut l.ahead, 0.1);
        let change = quantile(&mut l.change, 0.5);
        let rows: Vec<String> = (0..ROWS)
            .map(|r| {
                let mut column: Vec<f32> = l.rows.iter().map(|row| row[r]).collect();
                format!("{:.0}% {:.1}", ROW_AT[r] * 100.0, quantile(&mut column, 0.5))
            })
            .collect();
        let far = 100.0 * l.far as f64 / (l.frames as f64 * (SAMPLES - COLUMNS) as f64).max(1.0);
        tracing::info!(
            "auto-steer (MUD_AUTO_STEER), the last 5 s: turns right {}, left {}, stuck {}; frames turned towards open ground {}, early away from an obstacle coming {}, nudged off a wall {}, \
             unchanged {} (median change over 1 s {change:.3}); the player {player} from the camera (seen in {} of {} frames), \
             obstacles within {near:.1} m; ahead {ahead:.1} m (median; nearest tenth {near_ahead:.1}), left third {left:.1}, \
             right third {right:.1}; the middle third by row (m): {}; far (sky or nothing drawn) {far:.0}% of the samples below the \
             top row; {} frames without a free readback; depth target {:?} format {}, {}, the choice changed {} times, up to {} of \
             the picture's size a frame; the pace (throttle, or on foot the stick) median {:.2}, lowest {:.2}; braking in {} frames",
            c.right,
            c.left,
            c.stuck,
            c.seek,
            c.early,
            c.nudged,
            c.still,
            l.seen,
            l.frames,
            rows.join(", "),
            NO_ROOM.swap(0, Relaxed),
            size,
            format,
            if l.reversed { "larger near" } else { "larger far" },
            CHOSEN_CHANGED.swap(0, Relaxed),
            RIVALS.swap(0, Relaxed),
            quantile(&mut l.paces.clone(), 0.5),
            l.paces.iter().copied().fold(1.0, f32::min),
            l.brakes.iter().filter(|&&b| b > 0.05).count(),
        );
        l.paces.clear();
        l.brakes.clear();
        l.seen = 0;
        l.ahead.clear();
        l.left.clear();
        l.right.clear();
        l.change.clear();
        l.rows.clear();
        l.far = 0;
        l.frames = 0;
        l.said = now;
    }
}

/// The game's main depth target was not found for a frame (said once).
pub(crate) fn no_depth(candidates: usize, picture: (u32, u32)) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::info!(candidates, ?picture, "auto-steer (MUD_AUTO_STEER): no depth target of the picture's size bound yet");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Reversed-depth samples of a scene: sky in the top row, the player
    /// `player` metres away through its columns low down, `ahead` metres in
    /// the middle third elsewhere, `left` and `right` in the side thirds.
    fn scene(player: f32, ahead: f32, left: f32, right: f32) -> [f32; SAMPLES] {
        let mut raw = [0.0f32; SAMPLES];
        for r in 1..ROWS {
            for c in 0..COLUMNS {
                let m = if PLAYER.contains(&c) && r >= BESIDE.start {
                    player
                } else if MIDDLE.contains(&c) {
                    ahead
                } else if c < MIDDLE.start {
                    left
                } else {
                    right
                };
                raw[r * COLUMNS + c] = NEAR_PLANE / m;
            }
        }
        raw
    }

    #[test]
    fn depth_reads_as_distance_either_way_and_only_the_sky_is_1000_m() {
        assert!((distance(0.05, true) - 2.0).abs() < 1e-4);
        assert!((distance(0.95, false) - 2.0).abs() < 1e-3);
        assert_eq!(distance(0.0, true), 1000.0);
        assert_eq!(distance(1.0, false), 1000.0);
        // Far but drawn: still read (a real 500 m stays 500 m).
        assert!((distance(NEAR_PLANE / 500.0, true) - 500.0).abs() < 0.1);
        assert_eq!(reversed(&[0.0, 0.0, 0.3]), Some(true));
        assert_eq!(reversed(&[1.0, 1.0, 0.3]), Some(false));
        assert_eq!(reversed(&[0.3, 0.4]), None);
    }

    #[test]
    fn a_view_finds_the_player_the_obstacle_ahead_and_the_open_side() {
        let raw = scene(3.0, 5.0, 4.0, 40.0);
        let v = view(&raw, None, true);
        assert!((v.player.unwrap() - 3.0).abs() < 0.01, "{v:?}");
        assert!((v.ahead - 5.0).abs() < 0.01, "{v:?}");
        assert!((v.left - 4.0).abs() < 0.01 && (v.right - 40.0).abs() < 0.1, "{v:?}");
        // No player near enough: not seen.
        assert_eq!(view(&scene(40.0, 50.0, 50.0, 50.0), None, true).player, None);
    }

    #[test]
    fn the_change_leaves_out_the_player_and_the_sky() {
        let raw = scene(3.0, 5.0, 4.0, 40.0);
        assert_eq!(view(&raw, None, true).change, 1.0);
        assert_eq!(view(&raw, Some(&raw), true).change, 0.0);
        // The player's own animation is no change of the view.
        let mut moved = raw;
        for r in BESIDE.start..ROWS {
            for c in PLAYER {
                moved[r * COLUMNS + c] *= 1.5;
            }
        }
        assert_eq!(view(&moved, Some(&raw), true).change, 0.0);
        // Walking: everything 5% nearer.
        let nearer = raw.map(|d| d * 1.05);
        assert!(view(&nearer, Some(&raw), true).change > STILL);
        // Almost all sky (nothing to tell by): taken as changed.
        let mut sky = [0.0f32; SAMPLES];
        sky[COLUMNS] = 0.01;
        assert_eq!(view(&sky, Some(&sky), true).change, 1.0);
    }

    #[test]
    fn an_obstacle_past_the_player_turns_towards_the_open_side_until_clear() {
        let mut s = Steer::default();
        // Open ahead: straight.
        assert_eq!(s.step(ms(0), true, view(&scene(3.0, 60.0, 30.0, 30.0), None, true), 4.0), 0.0);
        // A wall 3 m past the player (6 m from the camera), the left more
        // open: left.
        let wall = view(&scene(3.0, 6.0, 20.0, 9.0), None, true);
        assert_eq!(s.step(ms(100), true, wall, 4.0), -TURN);
        assert_eq!(s.counts.left, 1);
        // Still turning while it is not clear by half as much again (10.5 m).
        assert_eq!(s.step(ms(600), true, view(&scene(3.0, 9.0, 20.0, 9.0), None, true), 4.0), -TURN);
        // Clear (past the early band, 11.2 m, and no side more open): straight
        // again.
        assert_eq!(s.step(ms(900), true, view(&scene(3.0, 12.0, 12.0, 12.0), None, true), 4.0), 0.0);
        // A turn ends after 3 s whatever is ahead, and a new one begins.
        assert_eq!(s.step(ms(1000), true, wall, 4.0), -TURN);
        assert_eq!(s.step(ms(4100), true, wall, 4.0), -TURN);
        assert_eq!(s.counts.left, 3);
        // Far past the player: no obstacle.
        let mut s = Steer::default();
        assert_eq!(s.step(ms(0), true, view(&scene(3.0, 40.0, 30.0, 30.0), None, true), 4.0), 0.0);
    }

    #[test]
    fn walking_along_a_wall_keeps_a_little_off_it() {
        let mut s = Steer::default();
        // A wall 2.9 m away on the left, open ahead and to the right.
        let along = view(&scene(3.0, 60.0, 2.9, 1000.0), None, true);
        assert_eq!(s.step(ms(0), true, along, 4.0), NUDGE);
        assert_eq!(s.counts.nudged, 1);
        // On the right: the other way.
        let along = view(&scene(3.0, 60.0, 1000.0, 2.9), None, true);
        assert_eq!(s.step(ms(50), true, along, 4.0), -NUDGE);
        // Both sides near alike (a corridor): no nudge.
        let corridor = view(&scene(3.0, 60.0, 3.0, 3.5), None, true);
        assert_eq!(s.step(ms(100), true, corridor, 4.0), 0.0);
    }

    #[test]
    fn a_stuck_walk_turns_one_way_then_longer_the_other() {
        let mut s = Steer::default();
        let open = scene(3.0, 30.0, 30.0, 30.0);
        let still = view(&open, Some(&open), true);
        let mut x = 0.0;
        for t in (0..=2000).step_by(100) {
            x = s.step(ms(t), true, still, 4.0);
        }
        assert_eq!(x, TURN);
        assert_eq!(s.counts.stuck, 1);
        // The first stuck turn lasts 1.2 s, then straight.
        assert_eq!(s.step(ms(3100), true, still, 4.0), TURN);
        assert_eq!(s.step(ms(3300), true, still, 4.0), 0.0);
        for t in (3400..=5400).step_by(100) {
            x = s.step(ms(t), true, still, 4.0);
        }
        assert_eq!(x, -TURN, "the second time the other way");
        // ...and for 2.4 s.
        assert_eq!(s.step(ms(7700), true, still, 4.0), -TURN);
        assert_eq!(s.step(ms(7900), true, still, 4.0), 0.0);
        // A row ends 10 s after its last turn: the next is 1.2 s again.
        let mut s = Steer { stuck_run: 3, stuck_ended: Some(ms(0)), ..Steer::default() };
        for t in (10_000..=12_000).step_by(100) {
            s.step(ms(t), true, still, 4.0);
        }
        assert_eq!(s.step(ms(13_100), true, still, 4.0), TURN);
        assert_eq!(s.step(ms(13_300), true, still, 4.0), 0.0);
    }

    /// A scene whose columns from `from` on are open `far` metres (the rest
    /// as `scene` has them).
    fn opening(raw: [f32; SAMPLES], from: usize, far: f32) -> [f32; SAMPLES] {
        let mut raw = raw;
        for r in 1..ROWS {
            for c in from..COLUMNS {
                if !(PLAYER.contains(&c) && r >= BESIDE.start) {
                    raw[r * COLUMNS + c] = NEAR_PLANE / far;
                }
            }
        }
        raw
    }

    #[test]
    fn the_walk_turns_towards_open_ground_and_stops_turning_when_it_faces_it() {
        let mut s = Steer::default();
        // A street 25 m ahead, a wide open square to the right: turns right,
        // easing in, no more than the most.
        let square = view(&opening(scene(3.0, 25.0, 20.0, 20.0), 26, 140.0), None, true);
        let mut x = 0.0;
        for t in 0..10 {
            x = s.step(ms(t * 30), true, square, 4.0);
        }
        assert!(x > 0.1 && x <= SEEK_MOST, "{x}");
        assert!(s.counts.seek > 0);
        // Facing it (the open ground ahead now): straight again, eased out.
        let facing = view(&scene(3.0, 140.0, 20.0, 20.0), None, true);
        for t in 10..30 {
            x = s.step(ms(t * 30), true, facing, 4.0);
        }
        assert_eq!(x, 0.0);
        // The left: the other way.
        let mut s = Steer::default();
        let mut left = scene(3.0, 25.0, 20.0, 20.0);
        for r in 1..ROWS {
            for c in 0..6 {
                left[r * COLUMNS + c] = NEAR_PLANE / 140.0;
            }
        }
        let left = view(&left, None, true);
        for t in 0..10 {
            x = s.step(ms(t * 30), true, left, 4.0);
        }
        assert!(x < -0.1, "{x}");
        // Open enough ahead already (40 m and more), or the side not twice as
        // open: no seeking.
        let mut s = Steer::default();
        assert_eq!(s.step(ms(0), true, view(&opening(scene(3.0, 60.0, 30.0, 30.0), 26, 150.0), None, true), 4.0), 0.0);
        assert_eq!(s.step(ms(30), true, view(&opening(scene(3.0, 25.0, 20.0, 20.0), 26, 35.0), None, true), 4.0), 0.0);
        // The sky is no way: a column of sky counts as 150 m at most.
        let v = view(&opening(scene(3.0, 25.0, 20.0, 20.0), 26, 1000.0), None, true);
        assert!(v.open[30] <= OPEN_CAP);
    }

    #[test]
    fn an_obstacle_coming_turns_gently_before_it_is_near() {
        let mut s = Steer::default();
        // 7 m is near (3 m to the player, 4 past it); at 10 m, inside the early
        // band (11.2 m): a gentle turn to the open right, under a full one.
        let x = s.step(ms(0), true, view(&scene(3.0, 10.0, 8.0, 30.0), None, true), 4.0);
        assert!(x > 0.0 && x < TURN * EARLY_MOST + 1e-6, "{x}");
        assert_eq!(s.counts.early, 1);
        // Nearer, harder; at the obstacle distance the full turn takes over.
        let nearer = s.step(ms(30), true, view(&scene(3.0, 7.5, 8.0, 30.0), None, true), 4.0);
        assert!(nearer > x, "{nearer} > {x}");
        assert_eq!(s.step(ms(60), true, view(&scene(3.0, 6.0, 8.0, 30.0), None, true), 4.0), TURN);
    }

    #[test]
    fn the_pace_follows_the_room_ahead_and_brakes_for_what_closes_in() {
        let ms = |n: u64| Duration::from_millis(n);
        // Driving, obstacles 25 m past the vehicle: open road (80 m free)
        // eases to full throttle, no brake.
        let mut p = Pace::default();
        let mut out = (0.0, 0.0);
        for t in 0..40 {
            out = p.step(ms(t * 30), 80.0, 25.0, 0.0);
        }
        assert!(out.0 > 0.95 && out.1 == 0.0, "{out:?}");
        // Half the room (37 m): less throttle, still going.
        let mut p = Pace::default();
        for t in 0..40 {
            out = p.step(ms(t * 30), 37.0, 25.0, 0.0);
        }
        assert!(out.0 > LEAST_PACE - 1e-3 && out.0 < 0.6 && out.1 == 0.0, "{out:?}");
        // Something closing in fast (30 m to 10 m in under a second): throttle
        // off, braking.
        let mut p = Pace::default();
        let mut gap = 30.0;
        for t in 0..30 {
            out = p.step(ms(t * 30), gap, 25.0, 0.0);
            gap -= 0.7;
        }
        assert!(out.0 < 0.2 && out.1 > 0.3, "{out:?}");
        // It moved away and the road is open again: speeding up.
        for t in 30..90 {
            out = p.step(ms(t * 30), 80.0, 25.0, 0.0);
        }
        assert!(out.0 > 0.9 && out.1 == 0.0, "{out:?}");
        // Turning hard: at most half throttle.
        let mut p = Pace::default();
        for t in 0..40 {
            out = p.step(ms(t * 30), 80.0, 25.0, TURN);
        }
        assert!(out.0 <= TURN_PACE + 1e-3, "{out:?}");
    }

    #[test]
    fn nothing_turns_while_the_stick_is_not_up() {
        let mut s = Steer::default();
        let wall = view(&scene(3.0, 4.0, 20.0, 2.0), None, true);
        assert_eq!(s.step(ms(0), false, wall, 4.0), 0.0);
        assert_eq!(s.counts, Counts::default());
    }

    #[test]
    fn the_main_depth_is_the_most_bound_of_the_pictures_size() {
        let picture = (2560, 1440);
        let c = [(1, 50, (2048, 2048)), (2, 30, (2560, 1440)), (3, 40, (2560, 1440)), (4, 90, (1280, 720))];
        assert_eq!(main_depth(&c, picture), Some(3));
        // None of the picture's size: of its proportions, half its width or more.
        assert_eq!(main_depth(&c[..1].iter().chain(&c[3..]).copied().collect::<Vec<_>>(), picture), Some(4));
        assert_eq!(main_depth(&c[..1], picture), None);
    }
}
