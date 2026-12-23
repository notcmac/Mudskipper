//! Streaming figures for the black box (the learning plan's Phase 0, 2026-12-23): the frame
//! record's `ds_*` columns and event 897 `stream_at_hitch`, fed by cmac-hle's DirectStorage
//! through functions here (cmac-gpu cannot see cmac-hle).
//!
//! The event layouts are fixed in `mudskipper_blackbox::payload::learning` (`StreamAtHitch`,
//! `StreamCostMinute`, `InflateCache`); the engine packs with them, never with its own shifts.
//!
//! **On an AMD card only** (plan §3.1, Q2): cmac-hle decides once, where its workers start
//! (`dstorage::measure_on`: `CMAC_LOG_STORAGE` not `0`, and an AMD card or the library on by
//! `CMAC_NVIDIA_NEW_WORK`), and tells this module with [`set_active`]. Every call here starts
//! with [`active`], one relaxed load: on another card nothing is counted, nothing taken at the
//! present, no event recorded, and the frame columns stay 0, as in v2.2.1.
//!
//! State: a few relaxed atomics. Instants are µs since this module's epoch ([`stamp`], a
//! subtraction); "longest" values use `fetch_max`. No lock.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Acquire, Ordering::AcqRel, Ordering::Relaxed, Ordering::Release};
use std::time::{Duration, Instant};

use mudskipper_blackbox::payload::learning::StreamAtHitch;
use mudskipper_blackbox::{self as bb, Col, FrameRec, flags};

/// A read that took this long from its submit (or waited this long for a worker) was late:
/// three frames at 60. The one source of the 50 ms line (`dstorage::minute::LATE` is it).
pub const LATE_US: u64 = 50_000;

/// How a read was served: the one enum for everyone (review A P0-3; cmac-hle's
/// `dstorage::stats` uses it). `Warm` (A4's loading ahead) and `Library` (A2's PC-layout
/// copy) stay unused until those parts land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    /// No decoding: read (or copied) into the destination.
    Plain,
    /// The in-memory (zlib) cache's decoded bytes.
    Ram,
    /// Inflated and/or unpacked here.
    Decoded,
    /// The decoded-result store's bytes.
    Stored,
    /// A4's warm set (unused until A4).
    Warm,
    /// A2's PC-layout copy (unused until A2).
    Library,
    /// Failed (counted, not timed).
    Failed,
}

/// The ways of [`Served`] with times (every one but `Failed`), the index of each.
pub const SERVED: usize = 6;

impl Served {
    /// Its index below [`SERVED`]; `None` for `Failed`.
    pub const fn index(self) -> Option<usize> {
        match self {
            Served::Plain => Some(0),
            Served::Ram => Some(1),
            Served::Decoded => Some(2),
            Served::Stored => Some(3),
            Served::Warm => Some(4),
            Served::Library => Some(5),
            Served::Failed => None,
        }
    }

    /// The names by index, for the log.
    pub const NAMES: [&'static str; SERVED] = [
        "plain",
        "from RAM",
        "decoded",
        "from the store",
        "warm",
        "library",
    ];
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static AMD: AtomicBool = AtomicBool::new(false);

/// cmac-hle's DirectStorage decided whether streaming is measured in this run (once, where
/// its workers start), and whether the card is AMD's.
pub fn set_active(on: bool, amd: bool) {
    // (The epoch before any instant is stamped: an instant before it would read as 0 µs.)
    epoch();
    AMD.store(amd, Relaxed);
    ACTIVE.store(on, Relaxed);
}

/// The title's polls are followed (`CMAC_DSTORAGE_BARRIER_PRIO` on, its default); off, no
/// polled wait is ever measured and 897 says so (review of waves 0-2: a 0 read as measured).
static POLLS_FOLLOWED: AtomicBool = AtomicBool::new(true);

/// cmac-hle's DirectStorage: whether it follows the title's polls in this run.
pub fn set_polls_followed(on: bool) {
    POLLS_FOLLOWED.store(on, Relaxed);
}

/// Whether streaming is measured in this run: one relaxed load. False on a card that is not
/// AMD's (unless the library was turned on there), and with `CMAC_LOG_STORAGE=0`.
#[inline]
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// `at` as µs since the epoch, from 1 (0 means none).
fn stamp(at: Instant) -> u64 {
    1 + at.saturating_duration_since(epoch()).as_micros() as u64
}

fn us(d: Duration) -> u64 {
    d.as_micros().min(u128::from(u64::MAX)) as u64
}

// ---- cumulative totals (the frame columns) ----

static SERVED_N: AtomicU64 = AtomicU64::new(0);
static SERVED_BYTES: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);

// ---- gauges (set by `pressure`) ----

static WAITING: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicU64 = AtomicU64::new(0);
/// The oldest waiting read's submit and the oldest batch the title polled that is still
/// pending, as [`stamp`]s (0: none).
static OLDEST_WAITING: AtomicU64 = AtomicU64::new(0);
static OLDEST_POLLED: AtomicU64 = AtomicU64::new(0);

// ---- per frame (swapped out at the present by `take_frame`) ----

/// Indexes into [`FRAME`].
const LATE_DONE: usize = 0;
const LATE_STARTED: usize = 1;
const LONGEST_DONE_US: usize = 2;
const WORK_NS: usize = 3;
const DETILE_NS: usize = 4;
const WARM: usize = 5;
const STORE: usize = 6;
const DECODED: usize = 7;
const RAM: usize = 8;
const POLLED_LONGEST_US: usize = 9;
const TITLE_WAITED: usize = 10;
const FRAME_N: usize = 11;
static FRAME: [AtomicU64; FRAME_N] = [const { AtomicU64::new(0) }; FRAME_N];

/// The title's thread counts as waited in a frame ([`StreamAtHitch::title_waited`]) when it
/// stood at a Submit or for queue room this long: every Submit takes the workers' lock for a
/// moment, which is no wait.
pub const TITLE_WAIT_US: u64 = 1_000;

/// A worker finished a read: `latency` from the title's submit to done (after its landing),
/// `bytes` of destination, how it was served, `work_ns` inflating and unpacking, `detile_ns`
/// rearranging on the CPU.
pub fn read_finished(latency: Duration, bytes: u64, how: Served, work_ns: u64, detile_ns: u64) {
    if !active() {
        return;
    }
    let latency_us = us(latency);
    if how == Served::Failed {
        FAILED.fetch_add(1, Relaxed);
        return;
    }
    SERVED_N.fetch_add(1, Relaxed);
    SERVED_BYTES.fetch_add(bytes, Relaxed);
    if latency_us >= LATE_US {
        FRAME[LATE_DONE].fetch_add(1, Relaxed);
    }
    FRAME[LONGEST_DONE_US].fetch_max(latency_us, Relaxed);
    FRAME[WORK_NS].fetch_add(work_ns, Relaxed);
    FRAME[DETILE_NS].fetch_add(detile_ns, Relaxed);
    let slot = match how {
        Served::Warm => WARM,
        Served::Stored | Served::Library => STORE,
        Served::Decoded => DECODED,
        Served::Ram => RAM,
        Served::Plain | Served::Failed => return,
    };
    FRAME[slot].fetch_add(1, Relaxed);
}

/// A worker took a read that waited `queued` for it.
pub fn read_started(queued: Duration) {
    if active() && us(queued) >= LATE_US {
        FRAME[LATE_STARTED].fetch_add(1, Relaxed);
    }
}

/// A batch's status entry is written; `polled_wait`: the title polled it while it was
/// pending, for this long.
pub fn status_written(polled_wait: Option<Duration>) {
    if let Some(wait) = polled_wait
        && active()
    {
        FRAME[POLLED_LONGEST_US].fetch_max(us(wait), Relaxed);
    }
}

/// The scheduler's queue as it changed (`Lanes::publish_pressure`, under its lock): reads
/// waiting for a worker and running, the oldest waiting read's submit, the oldest batch the
/// title polled that is still pending.
pub fn pressure(
    waiting: usize,
    running: usize,
    oldest_waiting: Option<Instant>,
    oldest_polled: Option<Instant>,
) {
    if !active() {
        return;
    }
    WAITING.store(waiting as u64, Relaxed);
    RUNNING.store(running as u64, Relaxed);
    OLDEST_WAITING.store(oldest_waiting.map_or(0, stamp), Relaxed);
    // (Release: a first poll that reads this sees the status written before it.)
    OLDEST_POLLED.store(oldest_polled.map_or(0, stamp), Release);
}

/// The title polled a pending batch for the first time at `at` (its thread, no lock): the
/// polled-pending gauge takes it now, not only at the queue's next change (review of waves
/// 0-2). The next [`pressure`] sets the gauge again from the queue. `still_pending` is asked
/// after the gauge took the stamp: a batch that finished as it was polled may have had its
/// last [`pressure`] already, so its stamp is taken back (else it would age in every frame
/// until the queue next changes).
pub fn first_polled(at: Instant, still_pending: impl FnOnce() -> bool) {
    if !active() {
        return;
    }
    let at = stamp(at);
    if OLDEST_POLLED.fetch_update(AcqRel, Acquire, |old| (old == 0 || at < old).then_some(at)).is_ok() && !still_pending() {
        let _ = OLDEST_POLLED.compare_exchange(at, 0, Relaxed, Relaxed);
    }
}

/// The title's thread stood `waited` at a Submit or for room in a full queue.
pub fn title_waited(waited: Duration) {
    if active() && us(waited) >= TITLE_WAIT_US {
        FRAME[TITLE_WAITED].store(1, Relaxed);
    }
}

/// The cumulative counts the frame record diffs, and the waiting gauge.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Totals {
    /// Reads waiting for a worker now (a gauge: `ds_queued`).
    pub(crate) queued: u64,
    /// Reads served and their bytes, failed reads (counters).
    pub(crate) served: u64,
    pub(crate) bytes: u64,
    pub(crate) failed: u64,
}

/// [`Totals`] now (all 0 while not [`active`]).
pub(crate) fn totals() -> Totals {
    if !active() {
        return Totals::default();
    }
    Totals {
        queued: WAITING.load(Relaxed),
        served: SERVED_N.load(Relaxed),
        bytes: SERVED_BYTES.load(Relaxed),
        failed: FAILED.load(Relaxed),
    }
}

/// One frame's streaming, as the present took it ([`take_frame`]).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct FrameTake {
    pub(crate) late_done: u64,
    pub(crate) late_started: u64,
    pub(crate) waiting: u64,
    pub(crate) running: u64,
    pub(crate) oldest_waiting_us: u64,
    pub(crate) longest_done_us: u64,
    pub(crate) work_us: u64,
    pub(crate) detile_us: u64,
    pub(crate) warm: u64,
    pub(crate) store: u64,
    pub(crate) decoded: u64,
    pub(crate) ram: u64,
    /// The longest title-polled wait of a batch written in the frame.
    pub(crate) polled_longest_us: u64,
    /// The age of the oldest polled batch still pending at the present.
    pub(crate) polled_pending_us: u64,
    pub(crate) title_waited: bool,
}

impl FrameTake {
    /// The title-polled wait: the longer of a batch written in the frame and the oldest still
    /// pending at the present.
    pub(crate) fn polled_us(&self) -> u64 {
        self.polled_longest_us.max(self.polled_pending_us)
    }
}

/// The frame's streaming, at the present (`host::hitch_line`, before `blackbox::frame()`):
/// the per-frame counts swapped to 0, the gauges read (they survive). Nothing while not
/// [`active`].
pub(crate) fn take_frame(now: Instant) -> FrameTake {
    if !active() {
        return FrameTake::default();
    }
    let f: [u64; FRAME_N] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let now = stamp(now);
    let age = |a: &AtomicU64| match a.load(Relaxed) {
        0 => 0,
        at => now.saturating_sub(at),
    };
    FrameTake {
        late_done: f[LATE_DONE],
        late_started: f[LATE_STARTED],
        waiting: WAITING.load(Relaxed),
        running: RUNNING.load(Relaxed),
        oldest_waiting_us: age(&OLDEST_WAITING),
        longest_done_us: f[LONGEST_DONE_US],
        work_us: f[WORK_NS] / 1000,
        detile_us: f[DETILE_NS] / 1000,
        warm: f[WARM],
        store: f[STORE],
        decoded: f[DECODED],
        ram: f[RAM],
        polled_longest_us: f[POLLED_LONGEST_US],
        polled_pending_us: age(&OLDEST_POLLED),
        title_waited: f[TITLE_WAITED] != 0,
    }
}

/// The last [`take_frame`], noted by the hitch line for `blackbox::frame()` (which runs after
/// it on the same present).
static NOTED: std::sync::Mutex<FrameTake> = std::sync::Mutex::new(FrameTake {
    late_done: 0,
    late_started: 0,
    waiting: 0,
    running: 0,
    oldest_waiting_us: 0,
    longest_done_us: 0,
    work_us: 0,
    detile_us: 0,
    warm: 0,
    store: 0,
    decoded: 0,
    ram: 0,
    polled_longest_us: 0,
    polled_pending_us: 0,
    title_waited: false,
});

/// `host::hitch_line`: the frame's take, for the record that follows.
pub(crate) fn note(t: &FrameTake) {
    *NOTED.lock().unwrap_or_else(|e| e.into_inner()) = *t;
}

/// The take [`note`]d at this present.
pub(crate) fn noted() -> FrameTake {
    *NOTED.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- event 897 ----

/// Which frames get an event 897.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind897 {
    /// The record has `flags::HITCH`.
    Hitch,
    /// Not a hitch, at least [`SLOW_US`] and [`SLOW_TIMES`] the typical frame (at most
    /// [`SLOW_A_SECOND`] a second): the frames of the 0.1% low under the hitch line.
    Slow,
    /// Every [`CONTROL_EVERY`]th game frame that is neither: the base rate.
    Control,
}

pub(crate) const SLOW_US: u64 = 25_000;
pub(crate) const SLOW_TIMES: f64 = 1.5;
pub(crate) const SLOW_A_SECOND: u32 = 10;
pub(crate) const CONTROL_EVERY: u64 = 60;

/// Picks the frames that get an event 897 (kept in `blackbox::State`). Pure but for itself.
#[derive(Default, Debug)]
pub(crate) struct Picker {
    game_frames: u64,
    second: u64,
    slow_in_second: u32,
    /// The frames' lengths summed: the time for a record whose [`Col::TimeUs`] is 0. The
    /// engine's own copy of a record never has it (the black box fills it in its copy
    /// only), so without this every slow frame of a run fell in one second and only the
    /// first ten got an 897 (found at the learning plan's Gate 0, 2026-12-23).
    clock_us: u64,
}

impl Picker {
    /// The kind of event 897 for the frame `rec` (its record, flagged), with the typical
    /// frame `typical_us` before it; `None` for loading screens, our menu's frames, and the
    /// rest.
    pub(crate) fn pick(&mut self, rec: &FrameRec, typical_us: u64) -> Option<Kind897> {
        let f = rec.get(Col::Flags);
        let frame_us = rec.get(Col::FrameUs);
        self.clock_us += frame_us;
        if f & (flags::LOADING | flags::OUR_MENU | flags::GENERATED) != 0 {
            return None;
        }
        self.game_frames += 1;
        if f & flags::HITCH != 0 {
            return Some(Kind897::Hitch);
        }
        let slow_line = SLOW_US.max((typical_us as f64 * SLOW_TIMES) as u64);
        if typical_us > 0 && frame_us >= slow_line {
            let now_us = match rec.time_us() {
                0 => self.clock_us,
                t => t,
            };
            let second = now_us / 1_000_000;
            if second != self.second {
                self.second = second;
                self.slow_in_second = 0;
            }
            if self.slow_in_second < SLOW_A_SECOND {
                self.slow_in_second += 1;
                return Some(Kind897::Slow);
            }
            // Over the cap but still slow: never a control (those are the base rate).
            return None;
        }
        self.game_frames
            .is_multiple_of(CONTROL_EVERY)
            .then_some(Kind897::Control)
    }
}

/// Event 897's `aux` and words for the frame's take. `library`/`prefetch`: the learning
/// library and its loading ahead on. Pure but for [`set_polls_followed`]'s flag.
pub(crate) fn event_897(
    t: &FrameTake,
    kind: Kind897,
    amd: bool,
    library: bool,
    prefetch: bool,
) -> (u16, [u64; 4]) {
    StreamAtHitch {
        amd,
        library,
        prefetch,
        title_waited: t.title_waited,
        control: kind == Kind897::Control,
        slow: kind == Kind897::Slow,
        polls_untracked: !POLLS_FOLLOWED.load(Relaxed),
        polled_wait_4ms: (t.polled_us() / 4_000).min(63) as u8,
        late_finished: t.late_done,
        late_started: t.late_started,
        waiting: t.waiting,
        running: t.running,
        oldest_waiting_us: t.oldest_waiting_us,
        longest_finished_us: t.longest_done_us,
        unpack_us: t.work_us,
        detile_us: t.detile_us,
        warm: t.warm,
        store: t.store,
        decoded: t.decoded,
        memory: t.ram,
    }
    .event()
}

/// `blackbox::frame()`, after the record and its 781/782 events: the frame's event 897, if
/// the frame is one ([`Picker`]). Nothing while not [`active`].
pub(crate) fn at_frame(picker: &mut Picker, rec: &FrameRec, typical_us: u64) {
    if !active() {
        return;
    }
    let Some(kind) = picker.pick(rec, typical_us) else {
        return;
    };
    use crate::new_work::{Part, on};
    let (aux, p) = event_897(
        &noted(),
        kind,
        AMD.load(Relaxed),
        on(Part::Library),
        on(Part::LibraryPrefetch),
    );
    bb::event_with(bb::EventKind::StreamAtHitch, aux, bb::StrId::NONE, p);
}

// ---- the minute's and the ten seconds' events (898, 903, 480), recorded by cmac-hle ----

static ON_MINUTE: OnceLock<fn()> = OnceLock::new();
static ON_TEN_SECONDS: OnceLock<fn()> = OnceLock::new();

/// cmac-hle's DirectStorage: `minute` runs once a minute and `ten_seconds` every ten seconds
/// on `mud-bb` (the black box's thread), while streaming is measured (events 898, 903 and
/// 480). Each keeps its own snapshots.
pub fn on_ticks(minute: fn(), ten_seconds: fn()) {
    let _ = ON_MINUTE.set(minute);
    let _ = ON_TEN_SECONDS.set(ten_seconds);
}

/// Which of the hooks are due at `now_us` (session µs), given the last minute and ten-second
/// marks; the marks move. Pure.
fn due(now_us: u64, marks: &mut [u64; 2]) -> [bool; 2] {
    let at = [now_us / 60_000_000, now_us / 10_000_000];
    let due = [at[0] > marks[0], at[1] > marks[1]];
    *marks = [marks[0].max(at[0]), marks[1].max(at[1])];
    due
}

/// The black box's tick (`blackbox::tick`, on `mud-bb`).
pub(crate) fn tick(now_us: u64) {
    if !active() {
        return;
    }
    static MARKS: std::sync::Mutex<[u64; 2]> = std::sync::Mutex::new([0, 0]);
    let [minute, ten] = due(now_us, &mut MARKS.lock().unwrap_or_else(|e| e.into_inner()));
    if ten && let Some(f) = ON_TEN_SECONDS.get() {
        f();
    }
    if minute && let Some(f) = ON_MINUTE.get() {
        f();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::EventRec;

    fn rec(frame_us: u64, time_us: u64, f: u64) -> FrameRec {
        let mut r = FrameRec::ZERO;
        r.set(Col::FrameUs, frame_us);
        r.set(Col::TimeUs, time_us);
        r.set(Col::Flags, f);
        r
    }

    #[test]
    fn the_served_enum_has_one_index_each_and_failed_none() {
        let all = [
            Served::Plain,
            Served::Ram,
            Served::Decoded,
            Served::Stored,
            Served::Warm,
            Served::Library,
        ];
        for (i, s) in all.iter().enumerate() {
            assert_eq!(s.index(), Some(i));
        }
        assert_eq!(Served::Failed.index(), None);
        assert_eq!(Served::NAMES.len(), SERVED);
    }

    /// Kept to one test: the module's state is global, and only this test turns it on.
    #[test]
    fn nothing_is_counted_while_off_and_a_take_empties_the_frame_but_keeps_the_gauges() {
        set_active(false, false);
        read_finished(Duration::from_millis(80), 4096, Served::Decoded, 1_000, 0);
        read_started(Duration::from_millis(60));
        pressure(3, 2, Some(Instant::now()), None);
        title_waited(Duration::from_millis(5));
        status_written(Some(Duration::from_millis(30)));
        assert_eq!(
            totals(),
            Totals::default(),
            "a card that is not AMD's counts nothing"
        );
        assert_eq!(take_frame(Instant::now()), FrameTake::default());
        assert!(
            FRAME.iter().all(|a| a.load(Relaxed) == 0),
            "nothing recorded while off"
        );
        assert_eq!(WAITING.load(Relaxed), 0);

        set_active(true, true);
        let start = Instant::now();
        read_finished(
            Duration::from_millis(80),
            4096,
            Served::Decoded,
            3_000_000,
            1_000_000,
        );
        read_finished(Duration::from_millis(10), 100, Served::Ram, 0, 0);
        read_finished(Duration::from_millis(10), 100, Served::Failed, 0, 0);
        read_started(Duration::from_millis(60));
        read_started(Duration::from_millis(1));
        pressure(3, 2, Some(start), Some(start));
        title_waited(Duration::from_millis(5));
        status_written(Some(Duration::from_millis(30)));
        let t = take_frame(start + Duration::from_millis(70));
        assert_eq!(
            (t.late_done, t.late_started, t.waiting, t.running),
            (1, 1, 3, 2)
        );
        assert_eq!(
            (t.longest_done_us, t.work_us, t.detile_us),
            (80_000, 3_000, 1_000)
        );
        assert_eq!((t.decoded, t.ram, t.store, t.warm), (1, 1, 0, 0));
        assert!(t.title_waited);
        assert_eq!(t.polled_longest_us, 30_000);
        assert!(
            t.oldest_waiting_us >= 70_000 && t.polled_pending_us >= 70_000,
            "{t:?}"
        );
        assert_eq!(t.polled_us(), t.polled_pending_us);
        assert_eq!(
            totals(),
            Totals {
                queued: 3,
                served: 2,
                bytes: 4196,
                failed: 1
            }
        );
        let again = take_frame(start + Duration::from_millis(90));
        assert_eq!(
            (
                again.late_done,
                again.longest_done_us,
                again.decoded,
                again.title_waited
            ),
            (0, 0, 0, false)
        );
        assert_eq!(
            (again.waiting, again.running),
            (3, 2),
            "gauges survive a take"
        );
        // A first poll after the queue's last change shows at once (review of waves 0-2).
        pressure(3, 2, Some(start), None);
        assert_eq!(take_frame(start + Duration::from_millis(90)).polled_pending_us, 0);
        first_polled(start + Duration::from_millis(20), || true);
        first_polled(start + Duration::from_millis(40), || true);
        assert_eq!(take_frame(start + Duration::from_millis(90)).polled_pending_us, 70_000, "the oldest poll");
        // A batch that finished as it was first polled (its last pressure already ran) leaves
        // no stamp to age frame after frame.
        pressure(3, 2, Some(start), None);
        first_polled(start + Duration::from_millis(30), || false);
        assert_eq!(take_frame(start + Duration::from_millis(90)).polled_pending_us, 0, "taken back");
        first_polled(start + Duration::from_millis(20), || true);
        first_polled(start + Duration::from_millis(30), || false);
        assert_eq!(take_frame(start + Duration::from_millis(90)).polled_pending_us, 70_000, "an older poll stays");
        set_active(false, false);
        first_polled(start, || true);
        assert_eq!(OLDEST_POLLED.load(Relaxed), stamp(start + Duration::from_millis(20)), "nothing while off");
        assert_eq!(take_frame(Instant::now()), FrameTake::default());
    }

    #[test]
    fn event_897_round_trips_through_the_shared_layout_for_each_kind() {
        let t = FrameTake {
            late_done: 2,
            late_started: 1,
            waiting: 9,
            running: 16,
            oldest_waiting_us: 120_000,
            longest_done_us: 95_000,
            work_us: 4_000,
            detile_us: 1_500,
            warm: 0,
            store: 3,
            decoded: 7,
            ram: 11,
            polled_longest_us: 20_000,
            polled_pending_us: 300_000,
            title_waited: true,
        };
        for kind in [Kind897::Hitch, Kind897::Slow, Kind897::Control] {
            let (aux, p) = event_897(&t, kind, true, false, false);
            let e = EventRec {
                kind: StreamAtHitch::KIND as u16,
                aux,
                p,
                ..Default::default()
            };
            let back = StreamAtHitch::of(&e);
            assert_eq!(back.control, kind == Kind897::Control);
            assert_eq!(back.slow, kind == Kind897::Slow);
            assert!(back.amd && back.title_waited && !back.library);
            assert_eq!(back.polled_wait_4ms, 63, "300 ms saturates at 63 steps");
            assert_eq!(
                (
                    back.late_finished,
                    back.late_started,
                    back.waiting,
                    back.running
                ),
                (2, 1, 9, 16)
            );
            assert_eq!(
                (back.oldest_waiting_us, back.longest_finished_us),
                (120_000, 95_000)
            );
            assert_eq!((back.unpack_us, back.detile_us), (4_000, 1_500));
            assert_eq!(
                (back.warm, back.store, back.decoded, back.memory),
                (0, 3, 7, 11)
            );
            assert_eq!(aux & bb::AUX_NOTE, 0);
        }
        let short = FrameTake {
            polled_longest_us: 17_000,
            ..t
        };
        let short = FrameTake {
            polled_pending_us: 0,
            ..short
        };
        let (aux, p) = event_897(&short, Kind897::Hitch, true, false, false);
        let e = EventRec {
            aux,
            p,
            ..Default::default()
        };
        assert_eq!(StreamAtHitch::of(&e).polled_wait_4ms, 4);
    }

    /// Review of waves 0-2: with the title's polls not followed, 897 says so (its polled wait
    /// is then no measurement).
    #[test]
    fn event_897_says_when_the_polls_are_not_followed() {
        let back = |t: &FrameTake| StreamAtHitch::of(&EventRec { aux: event_897(t, Kind897::Hitch, true, false, false).0, ..Default::default() });
        let t = FrameTake::default();
        assert!(!back(&t).polls_untracked, "followed by default");
        set_polls_followed(false);
        let untracked = back(&t);
        set_polls_followed(true);
        assert!(untracked.polls_untracked && untracked.polled_wait_4ms == 0);
        assert!(!back(&t).polls_untracked);
    }

    #[test]
    fn the_picker_takes_hitches_slow_frames_at_most_ten_a_second_and_every_60th_game_frame() {
        let mut p = Picker::default();
        assert_eq!(
            p.pick(&rec(80_000, 1_000, flags::HITCH | flags::LOADING), 16_000),
            None
        );
        assert_eq!(
            p.pick(&rec(80_000, 1_000, flags::HITCH | flags::OUR_MENU), 16_000),
            None
        );
        assert_eq!(
            p.pick(&rec(80_000, 1_000, flags::HITCH), 16_000),
            Some(Kind897::Hitch)
        );
        // Slow: 25 ms or more and 1.5 times the typical; ten in one second, the eleventh not.
        let slow: Vec<_> = (0..11)
            .map(|i| p.pick(&rec(30_000, 2_000_000 + i * 30_000, 0), 16_000))
            .collect();
        assert_eq!(
            slow.iter().filter(|k| **k == Some(Kind897::Slow)).count(),
            10
        );
        assert_ne!(slow[10], Some(Kind897::Slow));
        assert_eq!(
            p.pick(&rec(30_000, 3_100_000, 0), 16_000),
            Some(Kind897::Slow),
            "a new second"
        );
        // 1.5 times a slow typical frame is the line.
        assert_ne!(
            p.pick(&rec(30_000, 3_200_000, 0), 25_000),
            Some(Kind897::Slow)
        );
        // Controls: every 60th game frame.
        let mut c = Picker::default();
        let kinds: Vec<_> = (0..180)
            .map(|i| c.pick(&rec(16_000, i * 16_000, 0), 16_000))
            .collect();
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == Some(Kind897::Control))
                .count(),
            3
        );
        assert_eq!(kinds[59], Some(Kind897::Control));
    }

    #[test]
    fn the_picker_counts_seconds_from_frame_lengths_when_a_record_has_no_time() {
        // The engine's records carry no time: 40 slow frames of 100 ms are 4 seconds, so
        // all 40 are picked (10 a second at most), not only the first 10 of the run.
        let mut p = Picker::default();
        let slow = (0..40)
            .filter(|_| p.pick(&rec(100_000, 0, 0), 16_000) == Some(Kind897::Slow))
            .count();
        assert_eq!(slow, 40);
        // 30 ms slow frames: 33 a second, so 10 of each second's are picked.
        let mut q = Picker::default();
        let picked = (0..100)
            .filter(|_| q.pick(&rec(30_000, 0, 0), 16_000) == Some(Kind897::Slow))
            .count();
        // Frame i ends at 30 ms * i: seconds 0, 1 and 2 hold 33 frames each (10 picked
        // each), and the 100th ends at 3.0 s, the first of second 3.
        assert_eq!(picked, 10 + 10 + 10 + 1);
    }

    #[test]
    fn a_slow_frame_over_the_cap_is_never_a_control() {
        // 30 ms frames, 33 a second: the 60th game frame is a slow one over the cap of
        // ten; it is slow, so it is not a control frame (review waves 0-2, storage.rs:393).
        let mut p = Picker::default();
        let kinds: Vec<_> = (0..120)
            .map(|_| p.pick(&rec(30_000, 0, 0), 16_000))
            .collect();
        assert_eq!(kinds[59], None);
        assert!(kinds.iter().all(|k| *k != Some(Kind897::Control)));
    }

    #[test]
    fn the_minute_and_ten_second_hooks_fall_due_once_each() {
        let mut marks = [0, 0];
        assert_eq!(due(5_000_000, &mut marks), [false, false]);
        assert_eq!(due(10_000_000, &mut marks), [false, true]);
        assert_eq!(due(15_000_000, &mut marks), [false, false]);
        assert_eq!(due(60_000_000, &mut marks), [true, true]);
        assert_eq!(due(60_000_001, &mut marks), [false, false]);
    }

    #[test]
    fn the_record_takes_the_streaming_columns_and_leaves_storage_faults_0() {
        let mut filler = super::super::Filler::default();
        let mut out = FrameRec::ZERO;
        let mut raw = super::super::Raw::default();
        raw.ds = Totals {
            queued: 4,
            served: 10,
            bytes: 1000,
            failed: 1,
        };
        filler.fill(&raw, 16_000, &mut out);
        assert_eq!(out.get(Col::DsQueued), 4);
        assert_eq!(out.get(Col::DsServed), 0, "the first frame's changes are 0");
        raw.ds = Totals {
            queued: 2,
            served: 15,
            bytes: 1800,
            failed: 3,
        };
        filler.fill(&raw, 16_000, &mut out);
        assert_eq!(
            (
                out.get(Col::DsQueued),
                out.get(Col::DsServed),
                out.get(Col::DsBytes)
            ),
            (2, 5, 800)
        );
        assert_eq!(
            out.get(Col::StorageFaults),
            0,
            "a failed read is no page fault (hitch.rs weighs those 5 ms)"
        );
    }
}
