//! 2026-12-20. Reflex's driver sleep while the processor limits the frame
//! rate, `CMAC_REFLEX_CPU_SLEEP` (auto by default): ported from vodka 0.8.1
//! (skuza-oss/vodka, GPL-3.0-or-later), its CPU-bound sleep chain b19a887,
//! 7186ecb, 3a56f63, 6dfbe0a, fd6dff4, e81d5d4 and 1d39bf6, as its v0.8.1
//! `reflex.rs` has it. With the card idle enough (the driver's own reports
//! of its busy share) and no waits for it, the ticks go without the driver's
//! sleep and its low latency mode is paused; the first sign of a busy card
//! brings both back. Through NVAPI only: Streamline keeps its sleep.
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

/// What needs the sleep for its own pacing. (We give the driver no frame
/// limit, so vodka's `limit` is always false here.)
#[derive(Clone, Copy, Default)]
struct Pacing {
    limit: bool,
    /// Frames are generated now.
    generating: bool,
    /// The generator is asked for, also before the present that starts it.
    dlss: bool,
    xess: bool,
}

impl Pacing {
    const fn holds(self) -> bool {
        self.limit || self.generating || self.dlss || self.xess
    }
}

fn sleep_held() -> bool {
    Pacing {
        limit: false,
        generating: crate::dlssfg::running().is_some(),
        dlss: crate::dlssfg::dlss_wanted(),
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

/// The card's busy share by the driver's reports of its last [`WINDOW`]
/// finished frames.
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
    /// Reports out of order, twice for one frame, or of a frame that was not
    /// presented yet.
    Disordered,
    /// A report without the card's times.
    Untimed,
}

/// How far the newest report may be behind the last frame presented.
const STALE: u64 = 32;

/// The card's busy share from the driver's reports: how long it ran each
/// frame's work, without the gaps inside the frame, against the time from
/// frame to frame. `since` is the last frame number from before the mode
/// was given, and `presented` the last frame presented.
fn gpu_busy(reports: &[Report], since: u64, presented: u64) -> Result<Reading, Unread> {
    let Some(newest) = reports.len().checked_sub(WINDOW).map(|at| &reports[at..]) else {
        return Err(Unread::Few);
    };
    if newest.iter().any(|r| r.frame <= since) {
        return Err(Unread::Few);
    }
    // Numbers may be left out (a frame that was never presented), not more.
    if newest.windows(2).any(|pair| pair[0].frame >= pair[1].frame) || newest.iter().any(|r| r.frame > presented) {
        return Err(Unread::Disordered);
    }
    let untimed =
        |r: &Report| r.gpu_start == 0 || r.gpu_end <= r.gpu_start || r.gpu_active_us == 0 || r.gpu_frame_us == 0;
    if newest.iter().any(untimed) {
        return Err(Unread::Untimed);
    }
    let sum = |of: fn(&Report) -> u32| newest.iter().map(|r| u64::from(of(r))).sum::<u64>();
    let busy = sum(|r| r.gpu_active_us) * 100 / sum(|r| r.gpu_frame_us);
    Reading { busy: busy.min(100), newest: newest[WINDOW - 1].frame, behind: 0 }.at(presented)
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
/// sleep is back at the first frame that waits, or with the first reading
/// of a busy card.
struct CpuBound {
    presents: [u64; WINDOW],
    at: usize,
    /// Frames in a row that let a stretch begin, and how many it takes.
    calm: u32,
    need: u32,
    /// Frames of the stretch under way, `None` while the tick sleeps.
    without: Option<u32>,
    /// Frames per [`Keeps`] since the last line.
    kept: [u32; 6],
}

const WINDOW: usize = 4;
const CALM_FRAMES: u32 = 16;
/// A stretch the card ends before this many frames doubles what the next
/// one takes, up to [`CALM_MOST`]. The frame cap says nothing of the card,
/// so a stretch it ends costs the next one nothing.
const SHORT_STRETCH: u32 = 240;
const CALM_MOST: u32 = 512;
/// The card's busy share in percent, and a wait in microseconds: below the
/// first a stretch may begin, from the second on it ends.
const BUSY_PERCENT: [u64; 2] = [88, 96];
const WAIT_US: [u64; 2] = [500, 2_000];
const PRESENT_US: [u64; 2] = [2_000, 5_000];

impl CpuBound {
    const fn new() -> Self {
        Self { presents: [0; WINDOW], at: 0, calm: 0, need: CALM_FRAMES, without: None, kept: [0; 6] }
    }

    /// The mean `Present` of the last [`WINDOW`] frames.
    fn present_us(&self) -> u64 {
        self.presents.iter().sum::<u64>() / WINDOW as u64
    }

    /// What speaks for the sleep at this frame. The cap comes last: with a
    /// busy card too, the card is the reason.
    fn keeps(&self, load: Load, busy: Option<u64>, held: bool) -> Option<Keeps> {
        let level = usize::from(self.without.is_some());
        if held {
            return Some(Keeps::Pacing);
        }
        let Some(busy) = busy else { return Some(Keeps::Unread) };
        [
            (busy >= BUSY_PERCENT[level], Keeps::GpuBusy),
            (load.gpu_wait_us >= WAIT_US[level], Keeps::GpuWait),
            (self.present_us() >= PRESENT_US[level], Keeps::Present),
            (load.paced_us >= WAIT_US[level], Keeps::Cap),
        ]
        .into_iter()
        .find_map(|(over, why)| over.then_some(why))
    }

    /// A frame was presented, with the card's busy share as last read
    /// (`None`: not known). Whether a stretch began or ended with it.
    fn frame(&mut self, load: Load, busy: Option<u64>, held: bool) -> Option<Change> {
        self.presents[self.at] = load.present_us;
        self.at = (self.at + 1) % WINDOW;
        let keeps = self.keeps(load, busy, held);
        if let Some(why) = keeps {
            self.kept[why as usize] += 1;
        }
        let Some(frames) = self.without else {
            self.calm = if keeps.is_none() { self.calm + 1 } else { 0 };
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
        self.reading = reports.and_then(|r| gpu_busy(&r, self.since, presented));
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
        if super::give_mode(api, sleeps, sleeps && boost) == 0 {
            p.paused = !sleeps;
        } else {
            REFUSED.fetch_add(1, Relaxed);
        }
    }
    !p.paused
}

/// A frame of the title's was presented.
pub(crate) fn frame_load(load: Load) {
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

/// The log's line of what the automatic policy went by since the last.
pub(super) fn auto_line(unslept: u64) {
    if !follows_cpu_bound_now() {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let [pacing, unread, busy, wait, present, cap] = std::mem::take(&mut watch.bound.kept);
    let readings = std::mem::take(&mut watch.readings);
    let usable = std::mem::take(&mut watch.usable);
    let gpu_busy = std::mem::take(&mut watch.busy_sum) / usable.max(1);
    let read_us = std::mem::take(&mut watch.read_us) / readings.max(1);
    let longest_us = std::mem::take(&mut watch.read_longest_us);
    tracing::info!(
        last = ?watch.reading,
        next = watch.bound.need,
        "Reflex auto since the last line: the GPU {gpu_busy}% busy by the driver's reports ({usable} of {readings} readings usable, \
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
        for pacing in [Pacing { dlss: true, ..none }, Pacing { xess: true, ..none }, Pacing { generating: true, ..none }] {
            assert!(pacing.holds());
            assert!(should_sleep(CpuSleep::Auto, true, pacing.holds()));
            assert!(should_sleep(CpuSleep::Never, true, pacing.holds()));
        }
    }

    /// A frame that waits for nothing.
    const FREE: Load = Load { gpu_wait_us: 0, present_us: 400, paced_us: 0 };
    const REPORTS: usize = 64;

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
    fn busy_share_is_active_time_whatever_the_span_of_a_split_frame() {
        assert_eq!(gpu_busy(&reports(200, 8_750), 0, 203), Ok(Reading { busy: 35, newest: 200, behind: 3 }));
        assert_eq!(gpu_busy(&reports(200, 24_250), 0, 200), Ok(Reading { busy: 97, newest: 200, behind: 0 }));
        assert_eq!(gpu_busy(&reports(200, 40_000), 0, 200).map(|r| r.busy), Ok(100));
        let mut mixed = reports(200, 25_000);
        for (r, frame) in mixed[REPORTS - WINDOW..].iter_mut().zip([10_000, 10_000, 10_000, 70_000]) {
            (r.gpu_active_us, r.gpu_frame_us) = (5_000, frame);
        }
        assert_eq!(gpu_busy(&mixed, 0, 200).map(|r| r.busy), Ok(20));
    }

    #[test]
    fn reports_that_say_nothing_sure_give_no_busy_share() {
        let good = reports(200, 5_000);
        assert_eq!(gpu_busy(&[Report::default(); REPORTS], 0, 200), Err(Unread::Few));
        assert_eq!(gpu_busy(&[], 0, 200), Err(Unread::Few));
        assert!(gpu_busy(&good, 0, 200 + STALE).is_ok());
        assert_eq!(gpu_busy(&good, 0, 201 + STALE), Err(Unread::Stale(STALE + 1)));
        assert_eq!(gpu_busy(&good, 197, 201), Err(Unread::Few));
        assert!(gpu_busy(&good, 196, 201).is_ok());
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
                assert_eq!(gpu_busy(&bad, 0, 200), Err(Unread::Untimed));
            }
        }
    }

    #[test]
    fn reports_out_of_order_twice_or_of_the_future_give_no_busy_share() {
        let good = reports(200, 5_000);
        let window = |frames: [u64; WINDOW], presented| {
            let mut reports = good.clone();
            for (r, frame) in reports[REPORTS - WINDOW..].iter_mut().zip(frames) {
                r.frame = frame;
            }
            gpu_busy(&reports, 0, presented)
        };
        assert!(window([195, 197, 198, 200], 201).is_ok());
        for frames in [[200, 199, 198, 197], [197, 199, 198, 200], [197, 198, 198, 200], [200; 4], [201, 198, 199, 200]] {
            assert_eq!(window(frames, 201), Err(Unread::Disordered), "{frames:?}");
        }
        assert_eq!(window([197, 198, 199, 200], 199), Err(Unread::Disordered));
        assert_eq!(gpu_busy(&good, 0, 100), Err(Unread::Disordered));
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
        // A driver that refuses gives no reading.
        let mut w = Watch::new();
        w.frame(FREE, false, || s, || Err(Unread::Refused(-3)));
        assert_eq!(w.reading, Err(Unread::Refused(-3)));
    }

    #[test]
    fn cpu_bound_frames_drop_the_sleep_and_a_busy_card_returns_it() {
        let mut s = begun();
        assert_eq!(until(&mut s, FREE, 92, 1000), None);
        assert_eq!(until(&mut s, FREE, 96, 1000), Some((1, Change::Ends(Keeps::GpuBusy))));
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
        assert!(switches < 60, "{switches}");
        assert!(until(&mut s, FREE, 50, 2 * CALM_MOST).is_some() || s.without.is_some());
        until(&mut s, FREE, 50, SHORT_STRETCH + 1);
        assert_eq!(s.need, CALM_FRAMES);
    }
}
