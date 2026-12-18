//! 2026-12-17. Separate long preparation calls from translator stalls in
//! the diagnostic profile. One local accumulator per submission, no heap
//! allocation, driver call or lock per list. Present only copies the last
//! completed records, so an unfinished submission cannot stall diagnostics.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const KEEP: usize = 16;
const STAGES: [&str; 10] = [
    "setup",
    "watch",
    "steps",
    "preludes",
    "flush",
    "snapshots_settle",
    "pieces",
    "textures",
    "small_heap",
    "card",
];

#[derive(Default, Debug, Clone, Copy)]
struct Record {
    submission: u64,
    frame: u64,
    lists: usize,
    us: [u64; 10],
}

impl Record {
    fn total(&self) -> u64 {
        self.us.iter().sum()
    }
    fn peak(&self) -> usize {
        self.us
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| *v)
            .map_or(0, |(i, _)| i)
    }
}

/// 2026-12-17. A fixed circular buffer discards the oldest slow work.
#[derive(Default)]
struct History {
    records: [Record; KEEP],
    next: usize,
    count: usize,
}

impl History {
    fn add(&mut self, r: Record) {
        self.records[self.next] = r;
        self.next = (self.next + 1) % KEEP;
        self.count = (self.count + 1).min(KEEP);
    }
    fn recent(&self) -> impl Iterator<Item = &Record> {
        (0..self.count).map(|i| &self.records[(self.next + KEEP - 1 - i) % KEEP])
    }
}
static HISTORY: Mutex<History> = Mutex::new(History {
    records: [Record {
        submission: 0,
        frame: 0,
        lists: 0,
        us: [0; 10],
    }; KEEP],
    next: 0,
    count: 0,
});
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_PREP_TIMELINE").as_deref() == Ok("1"))
}

/// 2026-12-17. Accumulate repeated Steps and Preludes on the same thread.
pub(crate) struct Clock {
    stamp: Option<Instant>,
    record: Record,
    stage: usize,
    /// For the split by frame ([`Clock::extras`], [`Clock::also`]):
    /// microseconds the submission settled flights for, microseconds and
    /// bytes of its copies of title memory, then [`STEPS`] and on.
    extra: [u64; EXTRA],
}

impl Clock {
    #[inline]
    pub(crate) fn new(start: Instant, submission: u64, lists: usize) -> Self {
        Self {
            stamp: (enabled() || by_frame()).then_some(start),
            record: Record {
                submission,
                lists,
                ..Record::default()
            },
            stage: 0,
            extra: [0; EXTRA],
        }
    }
    /// Whether anything is timed (2026-12-18).
    #[inline]
    pub(crate) fn on(&self) -> bool {
        self.stamp.is_some()
    }
    /// For the split by frame (2026-12-18): what the submission's preparing
    /// held besides its stages.
    #[inline]
    pub(crate) fn extras(&mut self, settled_us: u64, copy_us: u64, copy_bytes: u64) {
        self.extra[..3].copy_from_slice(&[settled_us, copy_us, copy_bytes]);
    }
    /// And one of [`STEPS`], [`SIGNAL_US`], [`SPARSE_US`]: `n` more.
    #[inline]
    pub(crate) fn also(&mut self, which: usize, n: u64) {
        self.extra[which] += n;
    }
    #[inline]
    pub(crate) fn enter(&mut self, stage: usize) {
        if self.stamp.is_some() {
            self.advance(Instant::now(), stage);
        }
    }
    fn advance(&mut self, now: Instant, stage: usize) {
        if let Some(last) = self.stamp.replace(now) {
            self.record.us[self.stage] += now.saturating_duration_since(last).as_micros() as u64;
        }
        self.stage = stage;
    }
    pub(crate) fn finish(mut self, end: Instant) {
        if self.stamp.is_none() {
            return;
        }
        self.advance(end, 0);
        if by_frame() {
            frame_add(&self.record, &self.extra);
        }
        if enabled() && self.record.total() >= 2_000 {
            self.record.frame = crate::rev5::frame();
            HISTORY
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .add(self.record);
        }
    }
}

// 2026-12-18: the split by frame. `CMAC_PREP_SPLIT_MS=<ms>` says every frame
// whose submissions took that long to prepare, by stage; the frame trace
// (`CMAC_FRAME_TRACE`, `crate::frametrace`) gets the same sums as columns.
// Measurements only: with neither set no clock is read here.

/// A frame's sums: the ten stages, then these.
const SUBMISSIONS: usize = 10;
const LISTS: usize = 11;
const SETTLED: usize = 12;
const COPY_US: usize = 13;
const COPY_BYTES: usize = 14;
const LONGEST: usize = 15;
const MORE: usize = 16;
pub(crate) const FRAME: usize = 19;
/// A submission's extras: the three of [`Clock::extras`], then these, for
/// [`Clock::also`]: the steps its lists held, microseconds signalling the
/// copy queue's fence, microseconds sending reserved buffers' tile mappings.
const EXTRA: usize = 6;
pub(crate) const STEPS: usize = 3;
pub(crate) const SIGNAL_US: usize = 4;
pub(crate) const SPARSE_US: usize = 5;
/// The frame trace's names of them, in order.
pub(crate) const FRAME_COLUMNS: &str = "ps_setup_us,ps_watch_us,ps_steps_us,ps_preludes_us,ps_flush_us,ps_snapshots_settle_us,\
                                        ps_pieces_us,ps_textures_us,ps_small_heap_us,ps_card_us,prep_subs,prep_lists,\
                                        prep_settled_us,prep_copy_us,prep_copy_bytes,prep_longest_us,prep_steps,\
                                        prep_signal_us,prep_sparse_us";

/// Since the last present, and the frame before's as taken at its present.
static SUMS: [AtomicU64; FRAME] = [const { AtomicU64::new(0) }; FRAME];
static LAST: [AtomicU64; FRAME] = [const { AtomicU64::new(0) }; FRAME];
static SAID: AtomicU64 = AtomicU64::new(0);
/// Frames said, at most.
const SAY: u64 = 600;

/// `CMAC_PREP_SPLIT_MS=<ms>` in microseconds (0, nothing said: unset or not
/// a number; read once).
fn split_us() -> u64 {
    static AT: OnceLock<u64> = OnceLock::new();
    *AT.get_or_init(|| {
        let us = split_us_of(std::env::var("CMAC_PREP_SPLIT_MS").ok().as_deref());
        if us != 0 {
            tracing::info!(
                "prep split (CMAC_PREP_SPLIT_MS): every frame whose submissions took {} ms or more to prepare is said by \
                 stage, the first {SAY} of them; a measurement, nothing else changes",
                us / 1000
            );
        }
        us
    })
}

/// [`split_us`]'s reading of a value.
fn split_us_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).saturating_mul(1000)
}

/// Whether the stages are summed by frame (read once).
fn by_frame() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| split_us() != 0 || crate::frametrace::on())
}

/// A submission's preparing ended: into the frame's sums.
fn frame_add(record: &Record, extra: &[u64; EXTRA]) {
    for (sum, us) in SUMS.iter().zip(record.us) {
        sum.fetch_add(us, Relaxed);
    }
    SUMS[SUBMISSIONS].fetch_add(1, Relaxed);
    SUMS[LISTS].fetch_add(record.lists as u64, Relaxed);
    SUMS[SETTLED].fetch_add(extra[0], Relaxed);
    SUMS[COPY_US].fetch_add(extra[1], Relaxed);
    SUMS[COPY_BYTES].fetch_add(extra[2], Relaxed);
    SUMS[LONGEST].fetch_max(record.total(), Relaxed);
    for (sum, n) in SUMS[MORE..].iter().zip(&extra[STEPS..]) {
        sum.fetch_add(*n, Relaxed);
    }
}

/// The sums of the frame that ended at the last present ([`FRAME_COLUMNS`]).
pub(crate) fn last() -> [u64; FRAME] {
    std::array::from_fn(|i| LAST[i].load(Relaxed))
}

/// Microseconds as milliseconds with two places.
fn ms(us: u64) -> String {
    format!("{}.{:02}", us / 1000, us % 1000 / 10)
}

/// At a present `interval` microseconds after the one before: the frame's
/// sums are taken (for [`last`]), and said if its preparing reached
/// `CMAC_PREP_SPLIT_MS`, outside the start's preparation. The stages are wall
/// time and hold the settling of flights, which the hitch line's `prep_ms`
/// leaves out: the threshold is on the time without it, as there.
pub(crate) fn frame_present(interval: u64) {
    if !by_frame() {
        return;
    }
    let now: [u64; FRAME] = std::array::from_fn(|i| {
        let v = SUMS[i].swap(0, Relaxed);
        LAST[i].store(v, Relaxed);
        v
    });
    let at = split_us();
    let total: u64 = now[..10].iter().sum();
    let prep = total.saturating_sub(now[SETTLED]);
    if at == 0 || prep < at || crate::pipeline::startup_active() || SAID.fetch_add(1, Relaxed) >= SAY {
        return;
    }
    tracing::warn!(
        "prep split (CMAC_PREP_SPLIT_MS): a frame of {} ms whose submissions took {} ms to prepare ({} of them with {} lists, \
         the longest {} ms; settling flights {} ms more, inside the stages): setup {}, write-watch asking {}, lists' steps {}, \
         preludes {}, refreshes flushed {}, snapshots and settling {}, pieces sent {}, textures sent {}, small and heap sends \
         (of it the copy fence's signal {}, tile mappings {}) {}, card copies {}; the lists held {} steps; copies, fills and \
         host steps of title memory {} ms of it, {} KB",
        ms(interval),
        ms(prep),
        now[SUBMISSIONS],
        now[LISTS],
        ms(now[LONGEST]),
        ms(now[SETTLED]),
        ms(now[0]),
        ms(now[1]),
        ms(now[2]),
        ms(now[3]),
        ms(now[4]),
        ms(now[5]),
        ms(now[6]),
        ms(now[7]),
        ms(now[MORE + SIGNAL_US - STEPS]),
        ms(now[MORE + SPARSE_US - STEPS]),
        ms(now[8]),
        ms(now[9]),
        now[MORE],
        ms(now[COPY_US]),
        now[COPY_BYTES] / 1024
    );
}

/// 2026-12-17. Attribute slow work from the current present interval. The
/// total is wall time, including settle, and overlaps the existing timers.
pub(crate) fn present(interval: u64, frame: u64) {
    if !enabled() || interval < 35_000 || crate::pipeline::startup_active() {
        return;
    }
    let history = std::mem::take(&mut *HISTORY.lock().unwrap_or_else(|e| e.into_inner()));
    for r in history
        .recent()
        .filter(|r| r.frame.abs_diff(frame) <= 1)
        .take(4)
    {
        tracing::info!(frame, interval_us=interval, recorded_frame=r.frame, submission=r.submission,
            lists=r.lists, total_us=r.total(), peak=STAGES[r.peak()], stage_us=?r.us,
            "1.6 slow submission (setup watch steps preludes flush snapshots_settle pieces textures small_heap card)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_retains_the_latest_completed_calls() {
        let mut h = History::default();
        for submission in 0..21 {
            h.add(Record {
                submission,
                ..Record::default()
            });
        }
        assert_eq!(
            h.recent().map(|r| r.submission).collect::<Vec<_>>(),
            (5..21).rev().collect::<Vec<_>>()
        );
    }
    #[test]
    fn the_split_is_off_unless_a_number_is_given() {
        assert_eq!(split_us_of(None), 0);
        assert_eq!(split_us_of(Some("")), 0);
        assert_eq!(split_us_of(Some("on")), 0);
        assert_eq!(split_us_of(Some("0")), 0);
        assert_eq!(split_us_of(Some(" 8 ")), 8_000);
        assert_eq!(ms(12_345), "12.34");
        assert_eq!(ms(9), "0.00");
    }
    /// (The only test that touches the frame's sums.)
    #[test]
    fn a_frame_sums_its_submissions_and_keeps_the_longest() {
        let mut a = Record { lists: 3, ..Record::default() };
        a.us[2] = 700;
        a.us[4] = 50;
        let mut b = Record { lists: 5, ..Record::default() };
        b.us[2] = 100;
        frame_add(&a, &[40, 7, 4096, 900, 3, 0]);
        frame_add(&b, &[0, 1, 1024, 100, 0, 60]);
        let sums: [u64; FRAME] = std::array::from_fn(|i| SUMS[i].swap(0, Relaxed));
        assert_eq!(sums[2], 800);
        assert_eq!(sums[4], 50);
        assert_eq!(
            [sums[SUBMISSIONS], sums[LISTS], sums[SETTLED], sums[COPY_US], sums[COPY_BYTES], sums[LONGEST]],
            [2, 8, 40, 8, 5120, 750]
        );
        assert_eq!(sums[MORE..], [1000, 3, 60]);
    }
    #[test]
    fn alternating_recording_stages_are_accumulated() {
        let start = Instant::now();
        let mut c = Clock {
            stamp: Some(start),
            record: Record::default(),
            stage: 2,
            extra: [0; EXTRA],
        };
        for (us, next) in [(25, 3), (60, 2), (78, 4)] {
            c.advance(start + std::time::Duration::from_micros(us), next);
        }
        assert_eq!(c.record.us[2..4], [43, 35]);
        assert_eq!(STAGES[c.record.peak()], "steps");
        assert_eq!(c.record.total(), 78);
    }
}
