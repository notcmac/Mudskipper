//! 2026-12-17. Separate long preparation calls from translator stalls in
//! the diagnostic profile. One local accumulator per submission, no heap
//! allocation, driver call or lock per list. Present only copies the last
//! completed records, so an unfinished submission cannot stall diagnostics.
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
}

impl Clock {
    #[inline]
    pub(crate) fn new(start: Instant, submission: u64, lists: usize) -> Self {
        Self {
            stamp: enabled().then_some(start),
            record: Record {
                submission,
                lists,
                ..Record::default()
            },
            stage: 0,
        }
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
        if self.record.total() >= 2_000 {
            self.record.frame = crate::rev5::frame();
            HISTORY
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .add(self.record);
        }
    }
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
    fn alternating_recording_stages_are_accumulated() {
        let start = Instant::now();
        let mut c = Clock {
            stamp: Some(start),
            record: Record::default(),
            stage: 2,
        };
        for (us, next) in [(25, 3), (60, 2), (78, 4)] {
            c.advance(start + std::time::Duration::from_micros(us), next);
        }
        assert_eq!(c.record.us[2..4], [43, 35]);
        assert_eq!(STAGES[c.record.peak()], "steps");
        assert_eq!(c.record.total(), 78);
    }
}
