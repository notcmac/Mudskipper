//! 2026-12-20. With the card idle enough (the driver's own reports of its busy share) and
//! no waits for it, the ticks go without the driver's sleep and its low latency mode is
//! paused; the first sign of a busy card brings both back. Through NVAPI only: Streamline
//! keeps its sleep.
//!
//! 2026-12-22. Until this day the driver's function was only looked for in a trial run
//! (`crate::rev5::driver`), so the automatic policy had no reports to go by and always
//! slept.
use super::samples::Report;
use super::{ACTIVE, API, Api, GIVEN, LAST, Mode, REFUSED};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// `CMAC_REFLEX_CPU_SLEEP`: the driver's sleep while the processor limits
/// the frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CpuSleep {
    /// None while [`CpuBound`] says so.
    Auto,
    /// Before every tick.
    Always,
    /// None, whatever the limit.
    Never,
}

fn parse_cpu_sleep(value: &str) -> CpuSleep {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => CpuSleep::Auto,
        "always" => CpuSleep::Always,
        "never" => CpuSleep::Never,
        _ => {
            tracing::warn!(value, "Invalid CMAC_REFLEX_CPU_SLEEP, using auto");
            CpuSleep::Auto
        }
    }
}

pub(super) fn policy() -> CpuSleep {
    static POLICY: OnceLock<CpuSleep> = OnceLock::new();
    *POLICY.get_or_init(|| parse_cpu_sleep(&std::env::var("CMAC_REFLEX_CPU_SLEEP").unwrap_or_default()))
}

/// Whether a tick sleeps through NVAPI. `held`: frame generation paces the
/// frames by this sleep, so it stays in every policy.
const fn should_sleep(policy: CpuSleep, cpu_bound: bool, held: bool) -> bool {
    held || match policy {
        CpuSleep::Auto => !cpu_bound,
        CpuSleep::Always => true,
        CpuSleep::Never => false,
    }
}

/// What needs the sleep for its own pacing.
#[derive(Clone, Copy, Default)]
struct Pacing {
    limit: bool,
    /// Frames are generated now.
    generating: bool,
    /// The generator is asked for, also before the present that starts it.
    dlss: bool,
    fsr: bool,
    xess: bool,
}

impl Pacing {
    const fn holds(self) -> bool {
        self.limit || self.generating || self.dlss || self.fsr || self.xess
    }
}

fn sleep_held() -> bool {
    Pacing {
        limit: false,
        generating: crate::dlssfg::running().is_some(),
        dlss: crate::dlssfg::dlss_wanted(),
        fsr: crate::dlssfg::fsr_wanted(),
        xess: crate::xefg::on(),
    }
    .holds()
}

/// One presented frame's waits, in microseconds.
#[derive(Clone, Copy, Default)]
pub(crate) struct Load {
    /// The submitting thread stood waiting for the card.
    pub(crate) gpu_wait_us: u64,
    /// Inside the swap chain's `Present`, which blocks on a full queue.
    pub(crate) present_us: u64,
    /// The frame cap's waits.
    pub(crate) paced_us: u64,
}

/// The card's busy share by the driver's reports of its last
/// [`SHARE_FRAMES`] finished frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reading {
    busy: u64,
    /// The newest report's frame, and how many numbers it is behind the last
    /// one presented: counted again at every frame ([`Reading::at`]).
    newest: u64,
    behind: u64,
}

impl Reading {
    /// This reading with `presented` as the last frame presented, while it
    /// still says something of the card.
    fn at(self, presented: u64) -> Result<Self, Unread> {
        // A number never presented wraps to a large distance.
        let behind = presented.wrapping_sub(self.newest);
        if behind > STALE { Err(Unread::Stale(behind)) } else { Ok(Self { behind, ..self }) }
    }
}

/// Why there is no [`Reading`]. The card counts as busy then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unread {
    /// Not asked yet.
    Not,
    NoFunction,
    /// NVAPI's status.
    Refused(i32),
    /// Too few frames finished since the mode was turned on.
    Few,
    /// The newest report is this many frame numbers behind.
    Stale(u64),
    /// The newest report is still this frame's, as at the reading before.
    Frozen(u64),
    /// Our reports out of order or twice for one frame.
    Disordered,
    /// Other markers left too few of our frames or no reliable GPU times.
    Foreign,
    /// A report without the card's times.
    Untimed,
}

/// How far the newest report may be behind the last frame presented.
const STALE: u64 = 32;

/// Whether a report has the card's times.
fn has_gpu_times(r: &Report) -> bool {
    r.gpu_start != 0 && r.gpu_end > r.gpu_start && r.gpu_active_us != 0
}

/// Said once, with a full window of our own reports, so that a start with
/// only an overlay's markers does not use the one line up.
fn log_foreign(own: &[&Report], foreign: &[&Report]) {
    static LOG: std::sync::Once = std::sync::Once::new();
    LOG.call_once(|| {
        let game = own[own.len() - 1];
        let overlay = foreign.iter().rev().copied().find(|r| has_gpu_times(r)).unwrap_or(foreign[0]);
        tracing::info!(
            own = own.len(),
            timed_own = own.iter().filter(|r| has_gpu_times(r)).count(),
            foreign = foreign.len(),
            timed_foreign = foreign.iter().filter(|r| has_gpu_times(r)).count(),
            ?game,
            overlay_frame = format_args!("{:#018x}", overlay.frame),
            ?overlay,
            "Reflex: another program's latency markers are in the driver's reports; ours are told from them"
        );
    });
}

/// The card's busy share from the driver's reports: how long it ran each
/// frame's work, without the gaps inside the frame, against the time from
/// frame to frame.
///
/// The newest [`WINDOW`] reports have to be good. The share is the mean over
/// up to [`SHARE_FRAMES`], as far back as good reports go on: with the
/// processor at its limit the frames' lengths jitter so much that the mean of
/// only [`WINDOW`] of them shows a busy card every few seconds.
///
/// `since` is the last frame number from before the mode was given,
/// `presented` the last frame presented. Our ticks give numbers ahead of it:
/// such reports are left out until their present. Only a number above
/// `last_issued` must be someone else's.
fn gpu_busy(reports: &[Report], since: u64, presented: u64, last_issued: u64) -> Result<Reading, Unread> {
    let mut own: Vec<&Report> = Vec::with_capacity(reports.len());
    let mut foreign: Vec<&Report> = Vec::new();
    for r in reports {
        if r.frame > last_issued {
            foreign.push(r);
        } else if r.frame > since && r.frame <= presented {
            own.push(r);
        }
    }
    let mixed = !foreign.is_empty();
    if own.len() < WINDOW {
        return Err(if mixed { Unread::Foreign } else { Unread::Few });
    }
    if mixed {
        log_foreign(&own, &foreign);
    }
    let mut from = own.len() - WINDOW;
    let newest = &own[from..];
    if newest.windows(2).any(|pair| pair[0].frame >= pair[1].frame) {
        return Err(Unread::Disordered);
    }
    let timed = |r: &Report| has_gpu_times(r) && (mixed || r.gpu_frame_us != 0);
    if newest.iter().any(|r| !timed(r)) || (mixed && newest.windows(2).any(|pair| pair[0].gpu_end >= pair[1].gpu_end)) {
        return Err(if mixed { Unread::Foreign } else { Unread::Untimed });
    }
    // With other markers, `gpu_frame_us` can start at the overlay's end: one
    // end more is taken as the start of our first whole interval.
    let limit = SHARE_FRAMES + usize::from(mixed);
    while from > 0 && own.len() - from < limit {
        let older = own[from - 1];
        if older.frame >= own[from].frame || !timed(older) || (mixed && older.gpu_end >= own[from].gpu_end) {
            break;
        }
        from -= 1;
    }
    let last = own[own.len() - 1];
    let counted = &own[from + usize::from(mixed)..];
    let span = if mixed {
        // The sum of the steps from end to end, each checked to rise above.
        last.gpu_end - own[from].gpu_end
    } else {
        counted.iter().map(|r| u64::from(r.gpu_frame_us)).sum()
    };
    let mut active: u64 = counted.iter().map(|r| u64::from(r.gpu_active_us)).sum();
    // An overlay that marks inside Present can be given part of our work on
    // the card: ends in (first, last] count, unless a report of ours has them.
    for r in &foreign {
        if has_gpu_times(r)
            && r.gpu_end > own[from].gpu_end
            && r.gpu_end <= last.gpu_end
            && counted.binary_search_by_key(&r.gpu_end, |game| game.gpu_end).is_err()
        {
            active += u64::from(r.gpu_active_us);
        }
    }
    let busy = active * 100 / span.max(1);
    Reading { busy: busy.min(100), newest: last.frame, behind: 0 }.at(presented)
}
/// Why the sleep stays, or comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeps {
    /// Frame generation needs it ([`Pacing`]).
    Pacing = 0,
    /// Nothing is known of the card ([`Unread`]).
    Unread = 1,
    GpuBusy = 2,
    GpuWait = 3,
    Present = 4,
    /// The frame cap holds the frames back, whatever the card does.
    Cap = 5,
}

impl Keeps {
    /// Whether the card may be the limit, or is not known not to be.
    const fn card(self) -> bool {
        !matches!(self, Self::Pacing | Self::Cap)
    }
}

/// What a presented frame changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The ticks go without the sleep from here.
    Begins,
    Ends(Keeps),
}

/// Tells the stretches in which the processor limits the frame rate.
/// Going without the sleep takes [`CpuBound::need`] frames in a row; the
/// sleep is back at the first frame that waits, or once the card was read as
/// busy for [`BUSY_FRAMES`] in a row.
struct CpuBound {
    presents: [u64; WINDOW],
    at: usize,
    /// Frames in a row that let a stretch begin, and how many it takes.
    calm: u32,
    need: u32,
    /// Frames in a row with the card's share at the upper mark of
    /// [`BUSY_PERCENT`].
    busy: u32,
    /// How many more calm frames than busy ones the sleep had since `need`
    /// last changed ([`EASE_FRAMES`]).
    eased: u32,
    /// Frames of the stretch under way, `None` while the tick sleeps.
    without: Option<u32>,
    /// Frames per [`Keeps`] since the last line.
    kept: [u32; 6],
}

/// Frames from one call for the reports to the next.
const WINDOW: usize = 4;
// A window with an overlay's markers in it needs at least two ends for one interval.
const _: () = assert!(WINDOW >= 2);
/// The frames the card's busy share is a mean of.
const SHARE_FRAMES: usize = 16;
/// More than [`SHARE_FRAMES`]: one long frame with an idle card lowers every
/// share it is part of, and alone must not begin a stretch.
const CALM_FRAMES: u32 = 32;
const _: () = assert!(CALM_FRAMES as usize >= SHARE_FRAMES + 2 * WINDOW);
/// A busy card ends a stretch with the fourth reading in a row that shows it.
/// With the share's own delay the sleep is back about 30 frames after the
/// card became the limit.
const BUSY_FRAMES: u32 = 3 * WINDOW as u32 + 1;
/// A stretch the card ends before this many frames doubles what the next
/// one takes, up to [`CALM_MOST`]. The frame cap says nothing of the card,
/// so a stretch it ends costs the next one nothing.
const SHORT_STRETCH: u32 = 240;
const CALM_MOST: u32 = 128;
/// This many more calm frames than busy ones with the sleep halve what the
/// next stretch takes, down to [`CALM_FRAMES`]: a busy scene that is over
/// does not hold back the rest of the session. Busy is from the lower mark of
/// [`BUSY_PERCENT`] here: the driver's sleep leaves gaps, and a card at its
/// limit then often shows only some 90 %.
const EASE_FRAMES: u32 = 128;
/// The card's busy share in percent, and a wait in microseconds: below the
/// first a stretch may begin, from the second on it ends.
const BUSY_PERCENT: [u64; 2] = [88, 96];
const WAIT_US: [u64; 2] = [500, 2_000];
const PRESENT_US: [u64; 2] = [2_000, 5_000];

impl CpuBound {
    const fn new() -> Self {
        Self { presents: [0; WINDOW], at: 0, calm: 0, need: CALM_FRAMES, busy: 0, eased: 0, without: None, kept: [0; 6] }
    }

    /// The mean `Present` of the last [`WINDOW`] frames.
    fn present_us(&self) -> u64 {
        self.presents.iter().sum::<u64>() / WINDOW as u64
    }

    /// What speaks for the sleep at this frame. The cap comes last: with a
    /// busy card too, the card is the reason. In a stretch a busy card alone
    /// has to last ([`BUSY_FRAMES`]), the waits do not.
    fn keeps(&self, load: Load, busy: Option<u64>, held: bool) -> Option<Keeps> {
        let level = usize::from(self.without.is_some());
        if held {
            return Some(Keeps::Pacing);
        }
        let Some(busy) = busy else { return Some(Keeps::Unread) };
        let waits = [
            (load.gpu_wait_us >= WAIT_US[level], Keeps::GpuWait),
            (self.present_us() >= PRESENT_US[level], Keeps::Present),
            (load.paced_us >= WAIT_US[level], Keeps::Cap),
        ]
        .into_iter()
        .find_map(|(over, why)| over.then_some(why));
        if busy < BUSY_PERCENT[level] || (waits.is_none() && level == 1 && self.busy < BUSY_FRAMES) {
            return waits;
        }
        Some(Keeps::GpuBusy)
    }

    /// A frame with the sleep, and what spoke for it. A wait, a pacer or an
    /// unknown card says nothing here.
    fn ease(&mut self, keeps: Option<Keeps>) {
        match keeps {
            None => self.eased += 1,
            Some(Keeps::GpuBusy) => self.eased = self.eased.saturating_sub(1),
            Some(_) => {}
        }
        if self.eased >= EASE_FRAMES {
            self.eased = 0;
            self.need = (self.need / 2).max(CALM_FRAMES);
        }
    }

    /// A frame was presented, with the card's busy share as last read
    /// (`None`: not known). Whether a stretch began or ended with it.
    fn frame(&mut self, load: Load, busy: Option<u64>, held: bool) -> Option<Change> {
        self.presents[self.at] = load.present_us;
        self.at = (self.at + 1) % WINDOW;
        let full = busy.is_some_and(|busy| busy >= BUSY_PERCENT[1]);
        self.busy = if full { self.busy.saturating_add(1) } else { 0 };
        let keeps = self.keeps(load, busy, held);
        if let Some(why) = keeps {
            self.kept[why as usize] += 1;
        }
        let Some(frames) = self.without else {
            self.calm = if keeps.is_none() { self.calm + 1 } else { 0 };
            self.ease(keeps);
            if self.calm < self.need {
                return None;
            }
            self.calm = 0;
            self.without = Some(0);
            return Some(Change::Begins);
        };
        let Some(why) = keeps else {
            let frames = frames.saturating_add(1);
            self.without = Some(frames);
            if frames >= SHORT_STRETCH {
                self.need = CALM_FRAMES;
            }
            return None;
        };
        if why.card() && frames < SHORT_STRETCH {
            self.need = (self.need * 2).min(CALM_MOST);
        }
        self.eased = 0;
        self.without = None;
        Some(Change::Ends(why))
    }
}

/// What the driver's reports are held against.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Stamp {
    /// Counts each time a mode was given to the driver. 0 before the first.
    /// Nothing read or concluded in one generation counts in another.
    generation: u64,
    /// The last frame number given before this generation.
    since: u64,
    /// The highest frame number whose present has begun.
    presented: u64,
}

/// [`CpuBound`] with the driver's reports it goes by, for one generation.
struct Watch {
    generation: u64,
    bound: CpuBound,
    reading: Result<Reading, Unread>,
    /// The newest report's frame at the last usable call.
    seen: u64,
    /// Frames until the reports are read again: every [`WINDOW`] frames.
    next: usize,
    /// Reports up to this frame number are from before the generation.
    since: u64,
    /// Since the last line: readings, those that gave a busy share, the sum
    /// of these shares, and the calls' microseconds and the longest.
    readings: u64,
    usable: u64,
    busy_sum: u64,
    read_us: u64,
    read_longest_us: u64,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch::new());

impl Watch {
    const fn new() -> Self {
        Self {
            generation: 0,
            bound: CpuBound::new(),
            reading: Err(Unread::Not),
            seen: 0,
            next: 0,
            since: 0,
            readings: 0,
            usable: 0,
            busy_sum: 0,
            read_us: 0,
            read_longest_us: 0,
        }
    }

    /// Starts anew for `generation` (0: for none).
    fn reset(&mut self, generation: u64, since: u64) {
        self.generation = generation;
        self.bound = CpuBound::new();
        self.reading = Err(Unread::Not);
        self.seen = 0;
        self.next = 0;
        self.since = self.since.max(since);
    }

    /// One presented frame: whether a stretch began or ended with it. The
    /// mode can change during the driver's call, so the stamp is asked again
    /// after it, and a reading from across a change is dropped.
    fn frame(
        &mut self,
        load: Load,
        held: bool,
        stamp: impl Fn() -> Stamp,
        read: impl FnOnce() -> Result<Vec<Report>, Unread>,
    ) -> Option<Change> {
        let now = stamp();
        if self.generation != now.generation {
            self.reset(now.generation, now.since);
        }
        if self.due() {
            self.read(read, now.presented);
            let after = stamp();
            if self.generation != after.generation {
                self.reset(after.generation, after.since);
                return None;
            }
        }
        self.reading = self.reading.and_then(|r| r.at(now.presented));
        self.bound.frame(load, self.reading.ok().map(|r| r.busy), held)
    }

    /// One more frame. Whether the reports are read at it.
    fn due(&mut self) -> bool {
        let due = self.next == 0;
        self.next = if due { WINDOW - 1 } else { self.next - 1 };
        due
    }

    fn read(&mut self, read: impl FnOnce() -> Result<Vec<Report>, Unread>, presented: u64) {
        let before = Instant::now();
        let reports = read();
        let us = before.elapsed().as_micros() as u64;
        self.read_us += us;
        self.read_longest_us = self.read_longest_us.max(us);
        self.readings += 1;
        // Read after the call, to have the numbers given while it ran.
        self.reading = reports.and_then(|r| gpu_busy(&r, self.since, presented, LAST.load(Relaxed).max(presented)));
        let Ok(reading) = self.reading else { return };
        // A stretch begins only with reports that go on.
        if reading.newest <= self.seen && self.bound.without.is_none() {
            self.reading = Err(Unread::Frozen(reading.newest));
            return;
        }
        self.seen = self.seen.max(reading.newest);
        self.usable += 1;
        self.busy_sum += reading.busy;
    }
}

/// The generation whose ticks go without the driver's sleep, 0 for none.
static CPU_BOUND: AtomicU64 = AtomicU64::new(0);

const fn cpu_bound_in(verdict: u64, generation: u64) -> bool {
    generation != 0 && verdict == generation
}

/// Whether [`CpuBound`] has a say: the mode on, through NVAPI, in auto.
const fn follows_cpu_bound(active: bool, streamline: bool, policy: CpuSleep) -> bool {
    active && !streamline && matches!(policy, CpuSleep::Auto)
}

fn nvapi() -> Option<&'static Api> {
    API.get().and_then(|api| api.as_ref().ok()).filter(|api| !api.streamline)
}

fn follows_cpu_bound_now() -> bool {
    follows_cpu_bound(ACTIVE.load(Relaxed), nvapi().is_none(), policy())
}

/// The generation, its first frame and whether the driver's low latency
/// mode is paused now ([`pace`]).
struct Pace {
    generation: u64,
    since: u64,
    paused: bool,
}

static PACE: Mutex<Pace> = Mutex::new(Pace { generation: 0, since: 0, paused: false });
static PRESENTED: AtomicU64 = AtomicU64::new(0);

fn pace_state() -> std::sync::MutexGuard<'static, Pace> {
    PACE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A mode was given to the driver, with `last` the last frame number: a new
/// generation, with no pause.
pub(super) fn given(last: u64) {
    let mut p = pace_state();
    p.generation += 1;
    p.since = last;
    p.paused = false;
}

/// Whether the driver's low latency mode is paused now ([`pace`]).
pub(super) fn paused() -> bool {
    pace_state().paused
}

/// A frame's present began.
pub(super) fn presented(frame: u64) {
    PRESENTED.fetch_max(frame, Relaxed);
}

fn stamp() -> Stamp {
    let p = pace_state();
    Stamp { generation: p.generation, since: p.since, presented: PRESENTED.load(Relaxed) }
}

/// Whether ticks sleep through NVAPI now, with the driver's low latency
/// mode paused while they do not and back when they do. A call the driver
/// refused is made again at the next tick.
pub(super) fn pace(api: &Api) -> bool {
    let held = sleep_held();
    let boost = GIVEN.load(Relaxed) == Mode::Boost as u8;
    let mut p = pace_state();
    let sleeps = should_sleep(policy(), cpu_bound_in(CPU_BOUND.load(Relaxed), p.generation), held);
    if ACTIVE.load(Relaxed) && sleeps == p.paused {
        // (Whatever the ticks do, a card kept awake stays so, `super::lift`.)
        if super::give_mode(api, sleeps, sleeps && boost || super::GIVEN_LIFT.load(Relaxed)) == 0 {
            p.paused = !sleeps;
        } else {
            REFUSED.fetch_add(1, Relaxed);
        }
    }
    !p.paused
}

/// What held the last frame presented back ([`held_us`]).
static HELD_US: AtomicU64 = AtomicU64::new(0);

/// How long the last frame presented was held back by the card, a frame cap or a full queue of
/// pictures, in microseconds (2026-12-30, for `CMAC_JOB_RAISE`).
pub fn held_us() -> u64 {
    HELD_US.load(Relaxed)
}

/// Notes it.
pub fn note_held_us(us: u64) {
    HELD_US.store(us, Relaxed);
}

/// (What a `Present` takes in any case counts for nothing.)
fn held_us_of(load: Load) -> u64 {
    load.gpu_wait_us + load.paced_us + load.present_us.saturating_sub(PRESENT_US[0])
}

/// A frame of the title's was presented.
pub(crate) fn frame_load(load: Load) {
    note_held_us(held_us_of(load));
    if policy() != CpuSleep::Auto {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let api = if follows_cpu_bound_now() { nvapi() } else { None };
    let Some(api) = api else {
        CPU_BOUND.store(0, Relaxed);
        watch.reset(0, LAST.load(Relaxed));
        return;
    };
    // Lock order: [`WATCH`], then [`PACE`].
    let read = || super::samples::busy_reports(api).ok_or(Unread::NoFunction)?.map_err(Unread::Refused);
    let Some(change) = watch.frame(load, sleep_held(), stamp, read) else { return };
    CPU_BOUND.store(if change == Change::Begins { watch.generation } else { 0 }, Relaxed);
    // Now, not at the next tick: a busy card has its low latency mode back
    // for the frames already on their way.
    let sleeps = pace(api);
    let reading = watch.reading;
    let present_us = watch.bound.present_us();
    let need = watch.bound.need;
    drop(watch);
    match (change, sleeps) {
        (Change::Begins, false) => tracing::info!(
            ?reading,
            present_us,
            "Reflex: the processor limits the frame rate; low latency mode paused, game ticks go without the driver's sleep"
        ),
        (Change::Ends(why), true) => tracing::info!(
            ?why,
            ?reading,
            present_us,
            gpu_wait_us = load.gpu_wait_us,
            paced_us = load.paced_us,
            next = need,
            "Reflex: low latency mode resumed, the driver's sleep is back before each game tick"
        ),
        _ => tracing::warn!(
            ?change,
            sleeps,
            ?reading,
            present_us,
            "Reflex: the driver refused the low latency mode transition, retrying next tick"
        ),
    }
}

/// The mean of the usable readings: a share can be a true 0 %, and none at all is no 0 %.
struct DriverShare {
    sum: u64,
    usable: u64,
}

impl std::fmt::Display for DriverShare {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.sum.checked_div(self.usable) {
            Some(percent) => write!(f, "{percent}% busy"),
            None => f.write_str("not known"),
        }
    }
}

/// The log's line of what the automatic policy went by since the last.
pub(super) fn auto_line(unslept: u64) {
    if !follows_cpu_bound_now() {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let [pacing, unread, busy, wait, present, cap] = std::mem::take(&mut watch.bound.kept);
    let readings = std::mem::take(&mut watch.readings);
    let usable = std::mem::take(&mut watch.usable);
    let share = DriverShare { sum: std::mem::take(&mut watch.busy_sum), usable };
    let read_us = std::mem::take(&mut watch.read_us) / readings.max(1);
    let longest_us = std::mem::take(&mut watch.read_longest_us);
    tracing::info!(
        last = ?watch.reading,
        next = watch.bound.need,
        "Reflex auto since the last line: the GPU {share} by the driver's reports ({usable} of {readings} readings usable, \
         {read_us} us each, the longest {longest_us} us); ticks without a sleep {unslept}; frames that kept the sleep: frame \
         generation {pacing}, no reading {unread}, a busy GPU {busy}, waits for the GPU {wait}, a blocked present \
         {present}, the frame cap {cap}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_sleep_policy_never_takes_the_sleep_from_generation() {
        for (value, policy) in
            [("", CpuSleep::Auto), (" AUTO ", CpuSleep::Auto), ("0", CpuSleep::Auto), ("Always", CpuSleep::Always), ("never", CpuSleep::Never)]
        {
            assert_eq!(parse_cpu_sleep(value), policy, "{value}");
        }
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            assert!(should_sleep(policy, true, true) && should_sleep(policy, false, true));
        }
        assert!(should_sleep(CpuSleep::Auto, false, false) && !should_sleep(CpuSleep::Auto, true, false));
        assert!(should_sleep(CpuSleep::Always, true, false) && !should_sleep(CpuSleep::Never, false, false));
    }

    #[test]
    fn only_nvapi_in_the_automatic_policy_follows_the_cpu_limit() {
        assert!(follows_cpu_bound(true, false, CpuSleep::Auto));
        for policy in [CpuSleep::Auto, CpuSleep::Always, CpuSleep::Never] {
            assert!(!follows_cpu_bound(true, true, policy));
            assert!(!follows_cpu_bound(false, false, policy));
        }
        assert!(!follows_cpu_bound(true, false, CpuSleep::Always));
        assert!(!follows_cpu_bound(true, false, CpuSleep::Never));
        assert!(!cpu_bound_in(0, 0) && cpu_bound_in(3, 3) && !cpu_bound_in(2, 3));
    }

    #[test]
    fn a_generator_asked_for_holds_the_sleep_before_its_first_present() {
        let none = Pacing::default();
        assert!(!none.holds());
        for pacing in [
            Pacing { dlss: true, ..none },
            Pacing { fsr: true, ..none },
            Pacing { xess: true, ..none },
            Pacing { generating: true, ..none },
        ] {
            assert!(pacing.holds());
            assert!(should_sleep(CpuSleep::Auto, true, pacing.holds()));
            assert!(should_sleep(CpuSleep::Never, true, pacing.holds()));
        }
    }

    /// A frame that waits for nothing.
    const FREE: Load = Load { gpu_wait_us: 0, present_us: 400, paced_us: 0 };
    const REPORTS: usize = 64;

    /// 2026-12-30. The card, a cap and a `Present` that blocks hold a frame; an ordinary one does not.
    #[test]
    fn what_holds_a_frame_back() {
        assert_eq!(held_us_of(FREE), 0);
        assert_eq!(held_us_of(Load { gpu_wait_us: 1_500, paced_us: 700, ..FREE }), 2_200);
        assert_eq!(held_us_of(Load { present_us: 9_000, ..FREE }), 7_000);
    }

    fn until(state: &mut CpuBound, load: Load, busy: u64, most: u32) -> Option<(u32, Change)> {
        (1..=most).find_map(|n| state.frame(load, Some(busy), false).map(|to| (n, to)))
    }

    fn begun() -> CpuBound {
        let mut s = CpuBound::new();
        assert_eq!(until(&mut s, FREE, 50, 40), Some((CALM_FRAMES, Change::Begins)));
        s
    }

    /// Full reports up to frame `newest`, each `active` of 25,000 us.
    fn reports(newest: u64, active: u32) -> Vec<Report> {
        (0..REPORTS)
            .map(|i| {
                let frame = newest + 1 + i as u64 - REPORTS as u64;
                let gpu_end = 1_000_000 + frame * 25_000;
                Report { frame, gpu_start: gpu_end - 24_500, gpu_end, gpu_active_us: active, gpu_frame_us: 25_000 }
            })
            .collect()
    }

    #[test]
    fn the_log_tells_no_reading_from_zero_percent() {
        let share = |sum, usable| DriverShare { sum, usable }.to_string();
        assert_eq!(share(0, 0), "not known");
        assert_eq!(share(0, 1), "0% busy");
        assert_eq!(share(111, 2), "55% busy");
        assert_eq!(share(400, 4), "100% busy");
    }

    #[test]
    fn busy_share_is_active_time_whatever_the_span_of_a_split_frame() {
        assert_eq!(gpu_busy(&reports(200, 8_750), 0, 203, 203), Ok(Reading { busy: 35, newest: 200, behind: 3 }));
        assert_eq!(gpu_busy(&reports(200, 24_250), 0, 200, 200), Ok(Reading { busy: 97, newest: 200, behind: 0 }));
        assert_eq!(gpu_busy(&reports(200, 40_000), 0, 200, 200).map(|r| r.busy), Ok(100));
        let mut mixed = reports(200, 25_000);
        for (r, frame) in mixed[REPORTS - SHARE_FRAMES..].iter_mut().zip([10_000, 10_000, 10_000, 70_000].into_iter().cycle()) {
            (r.gpu_active_us, r.gpu_frame_us) = (5_000, frame);
        }
        assert_eq!(gpu_busy(&mixed, 0, 200, 200).map(|r| r.busy), Ok(20));
    }

    /// RTSS's own marker numbers.
    fn rtss(counter: usize) -> Report {
        Report { frame: 0x5254_5353_0000_0000 | counter as u64, ..Report::default() }
    }

    fn interleaved(newest: u64, active: u32) -> Vec<Report> {
        let own = reports(newest, active);
        let mut mixed = vec![Report::default(); REPORTS];
        for (i, pair) in mixed.chunks_exact_mut(2).rev().enumerate() {
            pair[0] = rtss(REPORTS / 2 - i);
            pair[1] = own[REPORTS - 1 - i];
            pair[1].gpu_frame_us = 1;
        }
        mixed
    }

    #[test]
    fn interleaved_markers_measure_only_our_gpu_intervals() {
        let mut mixed = interleaved(200, 5_000);
        assert_eq!(gpu_busy(&mixed, 0, 203, 203), Ok(Reading { busy: 20, newest: 200, behind: 3 }));
        // With just four reports the oldest end anchors the other three.
        mixed[REPORTS - 7].gpu_active_us = 25_000;
        mixed[REPORTS - 1].gpu_active_us = 20_000;
        mixed[REPORTS - 1].gpu_frame_us = 0;
        assert_eq!(gpu_busy(&mixed, 196, 200, 200).map(|r| r.busy), Ok(40));
    }

    #[test]
    fn gpu_work_split_between_game_and_overlay_counts_toward_the_same_interval() {
        let mut mixed = interleaved(200, 5_000);
        for pair in mixed.chunks_exact_mut(2) {
            pair[0].gpu_end = pair[1].gpu_end - 5_000;
            pair[0].gpu_start = pair[0].gpu_end - 18_000;
            pair[0].gpu_active_us = 18_000;
        }
        assert_eq!(gpu_busy(&mixed, 196, 200, 200).map(|r| r.busy), Ok(92));
        // An overlay that repeats our own ends is not counted twice.
        let mut mixed = interleaved(200, 5_000);
        for pair in mixed.chunks_exact_mut(2) {
            pair[0] = Report { frame: pair[0].frame, ..pair[1] };
        }
        assert_eq!(gpu_busy(&mixed, 0, 200, 200).map(|r| r.busy), Ok(20));
    }

    #[test]
    fn issued_frames_waiting_for_present_are_neither_finished_nor_foreign() {
        let mut pending = reports(202, 5_000);
        for r in &mut pending {
            r.gpu_frame_us = 12_500;
        }
        assert_eq!(gpu_busy(&pending, 0, 200, 202), Ok(Reading { busy: 40, newest: 200, behind: 0 }));
        assert_eq!(gpu_busy(&pending, 197, 200, 202), Err(Unread::Few));
        pending[REPORTS - 1] = rtss(1);
        pending[REPORTS - 2].gpu_end = pending[REPORTS - 3].gpu_end - 1;
        pending[REPORTS - 2].gpu_start = pending[REPORTS - 2].gpu_end - 5_000;
        assert_eq!(gpu_busy(&pending, 196, 200, 202).map(|r| r.busy), Ok(20));
    }

    #[test]
    fn overlay_work_outside_the_measured_span_or_without_times_is_ignored() {
        let mut mixed = interleaved(200, 5_000);
        let anchor = mixed[REPORTS - 7].gpu_end;
        let last = mixed[REPORTS - 1].gpu_end;
        for end in [anchor - 1, anchor, last + 1] {
            mixed[REPORTS - 2] = Report { gpu_end: end, gpu_start: end - 20_000, gpu_active_us: 20_000, ..rtss(32) };
            assert_eq!(gpu_busy(&mixed, 196, 200, 200).map(|r| r.busy), Ok(20));
        }
        mixed[REPORTS - 2].gpu_end = last - 1;
        mixed[REPORTS - 2].gpu_start = 0;
        assert_eq!(gpu_busy(&mixed, 196, 200, 200).map(|r| r.busy), Ok(20));
    }

    #[test]
    fn the_share_goes_back_only_as_far_as_good_reports_do() {
        // The newest four full, the others at a fifth.
        let mut jitter = reports(200, 5_000);
        for r in &mut jitter[REPORTS - WINDOW..] {
            r.gpu_active_us = 25_000;
        }
        let busy = |reports: &[Report], since| gpu_busy(reports, since, 200, 200).map(|r| r.busy);
        assert_eq!(busy(&jitter, 0), Ok(40));
        // Frames from before the mode was given do not count.
        assert_eq!(busy(&jitter, 196), Ok(100));
        assert_eq!(busy(&jitter, 192), Ok(60));
        // Nor anything from a bad report back.
        let spoils: [fn(&mut Report); 3] = [|r| r.gpu_start = 0, |r| r.gpu_frame_us = 0, |r| r.frame = 197];
        for spoil in spoils {
            let mut bad = jitter.clone();
            spoil(&mut bad[REPORTS - WINDOW - 1]);
            assert_eq!(busy(&bad, 0), Ok(100));
        }
    }

    #[test]
    fn reports_that_say_nothing_sure_give_no_busy_share() {
        let good = reports(200, 5_000);
        assert_eq!(gpu_busy(&[Report::default(); REPORTS], 0, 200, 200), Err(Unread::Few));
        assert_eq!(gpu_busy(&[], 0, 200, 200), Err(Unread::Few));
        assert!(gpu_busy(&good, 0, 200 + STALE, 200 + STALE).is_ok());
        assert_eq!(gpu_busy(&good, 0, 201 + STALE, 201 + STALE), Err(Unread::Stale(STALE + 1)));
        assert_eq!(gpu_busy(&good, 197, 201, 201), Err(Unread::Few));
        assert!(gpu_busy(&good, 196, 201, 201).is_ok());
        let spoils: [fn(&mut Report); 5] = [
            |r| r.gpu_start = 0,
            |r| r.gpu_active_us = 0,
            |r| r.gpu_frame_us = 0,
            |r| r.gpu_end = r.gpu_start,
            |r| (r.gpu_active_us, r.gpu_start, r.gpu_end) = (0, 0, 0),
        ];
        for spoil in spoils {
            for at in REPORTS - WINDOW..REPORTS {
                let mut bad = good.clone();
                spoil(&mut bad[at]);
                assert_eq!(gpu_busy(&bad, 0, 200, 200), Err(Unread::Untimed));
            }
        }
    }

    #[test]
    fn only_our_reports_must_be_in_order() {
        let good = reports(200, 5_000);
        let window = |frames: [u64; WINDOW], presented| {
            let mut reports = good.clone();
            for (r, frame) in reports[REPORTS - WINDOW..].iter_mut().zip(frames) {
                r.frame = frame;
            }
            gpu_busy(&reports, 0, presented, presented)
        };
        // A frame that was never presented leaves its number out.
        assert!(window([195, 197, 198, 200], 201).is_ok());
        for frames in [[200, 199, 198, 197], [197, 199, 198, 200], [197, 198, 198, 200], [200; 4], [201, 198, 199, 200]] {
            assert_eq!(window(frames, 201), Err(Unread::Disordered), "{frames:?}");
        }
        // The last presented number is the last one given here: past it, someone else's.
        assert_eq!(window([197, 198, 199, 200], 199).unwrap().newest, 199);
        assert_eq!(window([197, 198, 199, u64::MAX], 200).unwrap().newest, 199);
        assert_eq!(gpu_busy(&good, 0, 100, 100), Err(Unread::Foreign));
        assert_eq!(window([199, rtss(1).frame, 198, 200], 200), Err(Unread::Disordered));
        assert_eq!(window([198, rtss(1).frame, 198, 200], 200), Err(Unread::Disordered));
    }

    #[test]
    fn foreign_tail_leaves_the_newest_game_report_and_its_age_intact() {
        let mut mixed = reports(200, 5_000);
        for (i, r) in mixed[REPORTS - WINDOW..].iter_mut().enumerate() {
            *r = rtss(i + 1);
        }
        assert_eq!(gpu_busy(&mixed, 0, 200, 200), Ok(Reading { busy: 20, newest: 196, behind: 4 }));
        assert_eq!(gpu_busy(&mixed, 0, 197 + STALE, 197 + STALE), Err(Unread::Stale(STALE + 1)));
        assert_eq!(gpu_busy(&mixed, 193, 200, 200), Err(Unread::Foreign));
        let only: Vec<Report> = (0..REPORTS).map(rtss).collect();
        assert_eq!(gpu_busy(&only, 0, 200, 200), Err(Unread::Foreign));
    }

    #[test]
    fn foreign_markers_cannot_hide_missing_or_reversed_game_times() {
        let mut mixed = reports(200, 5_000);
        mixed[REPORTS - 1] = rtss(1);
        let spoils: [fn(&mut Report); 3] = [|r| r.gpu_active_us = 0, |r| r.gpu_end = 0, |r| r.gpu_start = 0];
        for spoil in spoils {
            for at in REPORTS - 1 - WINDOW..REPORTS - 1 {
                let mut bad = mixed.clone();
                spoil(&mut bad[at]);
                assert_eq!(gpu_busy(&bad, 0, 200, 200), Err(Unread::Foreign));
            }
        }
        for back in [0, 1] {
            let mut bad = mixed.clone();
            bad[REPORTS - 3].gpu_end = bad[REPORTS - 2].gpu_end + back;
            assert_eq!(gpu_busy(&bad, 0, 200, 200), Err(Unread::Foreign));
        }
    }

    #[test]
    fn an_unknown_card_keeps_or_returns_the_sleep() {
        let mut s = CpuBound::new();
        assert!((0..2000).all(|_| s.frame(FREE, None, false).is_none()));
        assert_eq!(s.kept[Keeps::Unread as usize], 2000);
        assert_eq!(begun().frame(FREE, None, false), Some(Change::Ends(Keeps::Unread)));
    }

    #[test]
    fn reports_are_read_at_every_fourth_frame_and_at_once_after_a_reset() {
        let mut w = Watch::new();
        let due: Vec<bool> = (0..9).map(|_| w.due()).collect();
        assert_eq!(due, [true, false, false, false, true, false, false, false, true]);
        w.reading = Ok(Reading { busy: 10, newest: 70, behind: 1 });
        w.reset(3, 77);
        assert!(w.due());
        assert_eq!((w.generation, w.reading, w.since), (3, Err(Unread::Not), 77));
    }

    const FIRST: Stamp = Stamp { generation: 1, since: 0, presented: 0 };

    /// Presents frame `n` of `stamp`'s generation, with a driver whose
    /// newest report is `newest`, at a fifth of the card's time.
    fn present(w: &mut Watch, stamp: Stamp, n: u64, newest: u64) -> Option<Change> {
        w.frame(FREE, false, || Stamp { presented: n, ..stamp }, || Ok(reports(newest, 5_000)))
    }

    /// A watch in a stretch without the sleep, at its frame 232.
    fn without_sleep(stamp: Stamp) -> Watch {
        let mut w = Watch::new();
        let begins: Vec<u64> = (201..=232).filter(|&n| present(&mut w, stamp, n, n - 1).is_some()).collect();
        assert_eq!(begins, [232]);
        assert!(w.bound.without.is_some());
        w
    }

    #[test]
    fn with_an_overlay_auto_pauses_sleep_only_while_game_times_are_usable() {
        let mut watch = Watch::new();
        let mut frame = |presented: u64, active| {
            watch.frame(FREE, false, || Stamp { presented, ..FIRST }, || Ok(interleaved(presented - 1, active)))
        };
        let last = 200 + u64::from(CALM_FRAMES);
        assert!((201..last).all(|n| frame(n, 5_000).is_none()));
        assert_eq!(frame(last, 5_000), Some(Change::Begins));
        assert_eq!(frame(last + 1, 0), Some(Change::Ends(Keeps::Unread)));
        assert_eq!(watch.reading, Err(Unread::Foreign));
    }

    #[test]
    fn a_mode_given_again_between_two_presents_starts_the_watch_anew() {
        let mut w = without_sleep(FIRST);
        let again = Stamp { generation: 3, since: 233, presented: 0 };
        // The driver's reports still end with a frame from before.
        assert_eq!(present(&mut w, again, 234, 233), None);
        assert_eq!((w.generation, w.since, w.reading), (3, 233, Err(Unread::Few)));
        assert!(w.bound.without.is_none() && w.bound.calm == 0);
        // Only a whole window of frames from after counts.
        for n in 235..=238 {
            assert_eq!(present(&mut w, again, n, n - 1), None);
        }
        assert_eq!((w.reading, w.bound.calm), (Ok(Reading { busy: 20, newest: 237, behind: 1 }), 1));
        assert_eq!(present(&mut w, Stamp { generation: 4, ..again }, 239, 238), None);
        assert_eq!((w.generation, w.bound.calm), (4, 1));
    }

    #[test]
    fn a_mode_given_during_a_reading_drops_it_and_frozen_reports_begin_nothing() {
        let stamp = std::cell::Cell::new(Stamp { generation: 1, since: 0, presented: 200 });
        let mut w = Watch::new();
        // The generation changes during the driver's call.
        let change = w.frame(
            FREE,
            false,
            || stamp.get(),
            || {
                stamp.set(Stamp { generation: 2, since: 199, presented: 200 });
                Ok(reports(200, 5_000))
            },
        );
        assert_eq!((change, w.generation, w.reading), (None, 2, Err(Unread::Not)));
        // Reports that do not go on: no usable reading the second time.
        let mut w = Watch::new();
        let s = Stamp { generation: 1, since: 0, presented: 200 };
        w.frame(FREE, false, || s, || Ok(reports(200, 5_000)));
        assert!(w.reading.is_ok());
        w.next = 0;
        w.frame(FREE, false, || s, || Ok(reports(200, 5_000)));
        assert_eq!(w.reading, Err(Unread::Frozen(200)));
        // A driver that refuses, or has no such function, gives no reading.
        for why in [Unread::Refused(-3), Unread::NoFunction] {
            let mut w = Watch::new();
            w.frame(FREE, false, || s, || Err(why));
            assert_eq!(w.reading, Err(why));
        }
    }

    #[test]
    fn a_cached_reading_ages_at_every_frame_between_two_calls() {
        let mut w = without_sleep(FIRST);
        // The driver answers with the same frame from here on.
        let newest = w.seen;
        let ends: Vec<_> = (233..=300).filter_map(|n| present(&mut w, FIRST, n, newest).map(|to| (n, to))).collect();
        assert_eq!(ends, [(newest + STALE + 1, Change::Ends(Keeps::Unread))]);
        let mut w = Watch::new();
        present(&mut w, FIRST, 201, 200);
        assert_eq!((w.reading.map(|r| r.behind), w.bound.calm), (Ok(1), 1));
        present(&mut w, FIRST, 201 + STALE, 200);
        assert_eq!((w.next, w.reading, w.bound.calm), (2, Err(Unread::Stale(STALE + 1)), 0));
    }

    #[test]
    fn reports_that_do_not_go_on_never_begin_a_stretch() {
        let mut w = Watch::new();
        for n in 201..=400 {
            assert_eq!(present(&mut w, FIRST, n, 200), None, "{n}");
            assert!(w.bound.calm <= WINDOW as u32, "{n}");
        }
        let mut w = Watch::new();
        for n in 201..=205 {
            present(&mut w, FIRST, n, 200);
        }
        assert_eq!((w.reading, w.bound.calm), (Err(Unread::Frozen(200)), 0));
        // With new reports it begins after the usual count.
        let begins: Vec<u64> = (206..=250).filter(|&n| present(&mut w, FIRST, n, n - 1).is_some()).collect();
        assert_eq!(begins, [208 + u64::from(CALM_FRAMES)]);
    }

    #[test]
    fn cpu_bound_frames_drop_the_sleep_and_a_busy_card_returns_it() {
        let mut s = begun();
        assert_eq!(until(&mut s, FREE, 92, 1000), None);
        assert_eq!(until(&mut s, FREE, 96, 1000), Some((BUSY_FRAMES, Change::Ends(Keeps::GpuBusy))));
        assert_eq!(until(&mut s, FREE, 92, 1000), None);
        assert_eq!(until(&mut CpuBound::new(), FREE, 97, 2000), None);
    }

    #[test]
    fn one_waiting_frame_returns_the_sleep_at_once_and_restarts_the_count() {
        for (waited, why) in
            [(Load { gpu_wait_us: 2_000, ..FREE }, Keeps::GpuWait), (Load { paced_us: 2_000, ..FREE }, Keeps::Cap)]
        {
            let mut s = begun();
            assert_eq!(s.frame(waited, Some(50), false), Some(Change::Ends(why)));
            for _ in 0..200 {
                assert_eq!(until(&mut s, FREE, 50, CALM_FRAMES - 1), None);
                assert_eq!(s.frame(waited, Some(50), false), None);
            }
        }
    }

    #[test]
    fn the_frame_cap_ends_a_stretch_without_a_longer_wait_for_the_next() {
        let capped = Load { paced_us: 2_270, ..FREE };
        let mut s = CpuBound::new();
        for _ in 0..20 {
            assert_eq!(until(&mut s, FREE, 25, 40), Some((CALM_FRAMES, Change::Begins)));
            assert_eq!(s.frame(capped, Some(25), false), Some(Change::Ends(Keeps::Cap)));
            assert_eq!(s.need, CALM_FRAMES);
        }
        let mut s = begun();
        assert_eq!(s.frame(capped, Some(97), false), Some(Change::Ends(Keeps::GpuBusy)));
        assert_eq!(s.need, 2 * CALM_FRAMES);
        let mut s = begun();
        assert!(s.frame(Load { gpu_wait_us: 2_000, ..FREE }, Some(25), false).is_some());
        assert_eq!(s.need, 2 * CALM_FRAMES);
    }

    #[test]
    fn presents_held_by_the_screen_keep_the_sleep() {
        let blocked = Load { present_us: 6_000, ..FREE };
        assert_eq!(until(&mut CpuBound::new(), blocked, 50, 1000), None);
        assert_eq!(until(&mut begun(), blocked, 50, 10).map(|r| r.1), Some(Change::Ends(Keeps::Present)));
    }

    #[test]
    fn generation_returns_the_sleep_without_a_penalty() {
        let mut s = CpuBound::new();
        assert!((0..1000).all(|_| s.frame(FREE, Some(40), true).is_none()));
        assert_eq!(until(&mut s, FREE, 40, 40), Some((CALM_FRAMES, Change::Begins)));
        assert_eq!(s.frame(FREE, Some(40), true), Some(Change::Ends(Keeps::Pacing)));
        assert_eq!(s.need, CALM_FRAMES);
    }

    #[test]
    fn a_scene_at_the_edge_of_both_limits_switches_ever_less() {
        let mut s = CpuBound::new();
        let mut switches = 0;
        for _ in 0..10_000 {
            let busy = if s.without.is_some() { 97 } else { 70 };
            switches += u32::from(s.frame(FREE, Some(busy), false).is_some());
        }
        assert_eq!(s.need, CALM_MOST);
        assert!(switches < 160, "{switches}");
        assert!(until(&mut s, FREE, 50, 2 * CALM_MOST).is_some() || s.without.is_some());
        until(&mut s, FREE, 50, SHORT_STRETCH + 1);
        assert_eq!(s.need, CALM_FRAMES);
    }

    #[test]
    fn a_busy_card_has_to_last_but_a_wait_does_not() {
        let mut s = begun();
        // Busy readings with one between them that is not.
        for _ in 0..50 {
            assert_eq!(until(&mut s, FREE, 99, BUSY_FRAMES - 1), None);
            assert_eq!(until(&mut s, FREE, 95, 1), None);
        }
        assert_eq!(s.need, CALM_FRAMES);
        assert_eq!(until(&mut s, FREE, 99, BUSY_FRAMES), Some((BUSY_FRAMES, Change::Ends(Keeps::GpuBusy))));
        let blocked = Load { present_us: 20_000, ..FREE };
        for (load, busy, held, why) in [
            (Load { gpu_wait_us: 2_000, ..FREE }, Some(99), false, Keeps::GpuBusy),
            (Load { gpu_wait_us: 2_000, ..FREE }, Some(80), false, Keeps::GpuWait),
            (blocked, Some(99), false, Keeps::GpuBusy),
            (blocked, Some(80), false, Keeps::Present),
            (Load { paced_us: 2_000, ..FREE }, Some(80), false, Keeps::Cap),
            (FREE, Some(99), true, Keeps::Pacing),
            (FREE, None, false, Keeps::Unread),
        ] {
            assert_eq!(begun().frame(load, busy, held), Some(Change::Ends(why)));
        }
    }

    #[test]
    fn a_longer_wait_eases_unless_the_card_stays_busy() {
        let most = || CpuBound { need: CALM_MOST, ..CpuBound::new() };
        let mut s = most();
        assert_eq!(until(&mut s, FREE, 98, 5_000), None);
        assert!((0..5_000).all(|_| s.frame(FREE, None, false).is_none()));
        assert_eq!(until(&mut s, Load { gpu_wait_us: 2_000, ..FREE }, 50, 5_000), None);
        assert_eq!(until(&mut s, Load { paced_us: 2_000, ..FREE }, 50, 5_000), None);
        assert_eq!(s.need, CALM_MOST);
        // Shares that never stay low for long enough: eased all the same.
        let mut s = most();
        let begins = (1..=1_000).find(|n| s.frame(FREE, Some(if n % 40 == 0 { 90 } else { 82 }), false).is_some());
        assert!(begins.is_some_and(|n| n <= 2 * EASE_FRAMES + 2 * 40), "{begins:?}");
    }

    #[test]
    fn a_card_the_sleep_holds_under_its_limit_does_not_switch_back_and_forth() {
        // With the sleep some 90 % and now and then less, without it full.
        let mut s = CpuBound::new();
        let mut changes = Vec::new();
        for n in 0..20_000 {
            let busy = match n % 100 {
                _ if s.without.is_some() => 98,
                0..40 => 86,
                _ => 92,
            };
            changes.extend(s.frame(FREE, Some(busy), false));
        }
        assert_eq!(changes, [Change::Begins, Change::Ends(Keeps::GpuBusy)]);
        assert_eq!(s.need, 2 * CALM_FRAMES);
    }

    /// [`Watch`] on a driver that reports each frame by itself, as the card
    /// and the processor made it.
    struct Route {
        w: Watch,
        presented: u64,
        reported: std::collections::VecDeque<Report>,
    }

    impl Route {
        fn new() -> Self {
            Self { w: Watch::new(), presented: 0, reported: std::collections::VecDeque::new() }
        }

        /// `frames` more, each with its length and the card's active time in
        /// microseconds by its place. The newest report is of the frame
        /// before the one presented. The changes these frames made, by place.
        fn drive(&mut self, frames: u64, of: impl Fn(u64) -> (u32, u32)) -> Vec<(u64, Change)> {
            let mut changes = Vec::new();
            for n in 1..=frames {
                self.presented += 1;
                let presented = self.presented;
                let reported = &self.reported;
                let read = || {
                    let mut all = vec![Report::default(); REPORTS - reported.len()];
                    all.extend(reported.iter().copied());
                    Ok(all)
                };
                let change = self.w.frame(FREE, false, || Stamp { presented, ..FIRST }, read);
                changes.extend(change.map(|change| (n, change)));
                let (gpu_frame_us, gpu_active_us) = of(n);
                let gpu_end = 1_000_000 + presented * 25_000;
                if self.reported.len() == REPORTS {
                    self.reported.pop_front();
                }
                self.reported.push_back(Report { frame: presented, gpu_start: gpu_end - 24_500, gpu_end, gpu_active_us, gpu_frame_us });
            }
            changes
        }
    }

    /// Frames of 20 ms the card limits, and of 25 ms at 82 % of its time.
    const CARD: (u32, u32) = (20_000, 19_600);
    const PROCESSOR: (u32, u32) = (25_000, 20_500);

    /// [`PROCESSOR`]'s frames, 6 ms shorter or longer in turn, with four in a
    /// row at 99 % of the card every `every` frames.
    fn jitter(every: u64) -> impl Fn(u64) -> (u32, u32) {
        move |n| match (n % every, n % 2) {
            (0..4, _) => (20_700, 20_500),
            (_, 0) => (22_000, 18_000),
            _ => (28_000, 22_000),
        }
    }

    #[test]
    fn a_cpu_bound_route_with_short_busy_spikes_stays_without_the_sleep() {
        for every in [40, 90, 171] {
            let mut r = Route::new();
            let begins = r.drive(200, jitter(every));
            assert!(matches!(begins[..], [(n, Change::Begins)] if n <= 100), "{begins:?}");
            assert_eq!(r.drive(10_000, jitter(every)), []);
            assert_eq!(r.w.bound.need, CALM_FRAMES);
        }
    }

    #[test]
    fn a_burst_of_under_half_a_second_does_not_return_the_sleep() {
        for every in [97, 98, 99, 100] {
            let mut r = Route::new();
            r.drive(200, |_| PROCESSOR);
            // Long enough to fill the share, not to stay there.
            let mut most = 0;
            for _ in 0..40 {
                assert_eq!(r.drive(18, |_| CARD), []);
                most = most.max(r.w.reading.unwrap().busy);
                assert_eq!(r.drive(every - 18, |_| PROCESSOR), []);
            }
            assert!(most >= BUSY_PERCENT[1], "{most}");
        }
    }

    #[test]
    fn a_card_at_its_limit_has_the_sleep_back_within_a_second_and_keeps_it() {
        let mut r = Route::new();
        // From the start: never without it.
        assert_eq!(r.drive(5_000, |_| CARD), []);
        assert!(matches!(r.drive(400, |_| PROCESSOR)[..], [(_, Change::Begins)]));
        let ends = r.drive(5_000, |_| CARD);
        assert!(matches!(ends[..], [(n, Change::Ends(Keeps::GpuBusy))] if (16..=40).contains(&n)), "{ends:?}");
    }

    #[test]
    fn one_long_frame_never_takes_the_sleep_from_a_card_at_its_limit() {
        for at in 0..4 {
            let hitches = |n: u64| if n % 101 == at { (200_000, 19_600) } else { CARD };
            assert_eq!(Route::new().drive(5_000, hitches), []);
        }
    }

    #[test]
    fn a_route_back_from_the_card_to_the_processor_is_not_held_back() {
        let mut r = Route::new();
        r.drive(400, |_| PROCESSOR);
        // Short stretches, each ended by a busy card: the longest wait.
        for _ in 0..8 {
            r.drive(60, |_| CARD);
            r.drive(CALM_MOST.into(), |_| PROCESSOR);
        }
        r.drive(500, |_| CARD);
        assert!(r.w.bound.without.is_none());
        assert_eq!(r.w.bound.need, CALM_MOST);
        let begins = r.drive(600, jitter(90));
        assert!(matches!(begins[..], [(n, Change::Begins)] if n <= 300), "{begins:?}");
        r.drive(SHORT_STRETCH.into(), jitter(90));
        assert_eq!(r.w.bound.need, CALM_FRAMES);
        // One busy scene of ten seconds costs far less.
        r.drive(500, |_| CARD);
        let begins = r.drive(600, |_| PROCESSOR);
        assert!(matches!(begins[..], [(n, Change::Begins)] if n <= 60), "{begins:?}");
    }
}
