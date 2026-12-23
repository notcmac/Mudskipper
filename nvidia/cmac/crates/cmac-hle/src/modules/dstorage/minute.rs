//! One line a minute about the streaming, in every build: how many reads
//! the title asked for, how long they waited for a worker, how long its
//! batches took from its Submit to the entry it polls, and how long its own
//! thread stood in a queue call. A play log says with it whether new streets
//! were late when a hitch happened; the diagnostics build's report
//! ([`super::stats`]) says where the time went. Ours, 2026-12-22
//! (`CMAC_LOG_STORAGE=0`: no line). The figures are kept under the
//! scheduler's lock, a clock read for each read, batch and Submit.

use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);
/// A read or a batch that took this long was late: three frames at 60.
const LATE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Figures {
    reads: u64,
    bytes: u64,
    /// The most reads that waited for a worker at one Submit.
    most_waiting: usize,
    longest_read_wait: Duration,
    late_reads: u64,
    batches: u64,
    longest_batch: Duration,
    late_batches: u64,
    /// The longest the title's thread stood for the workers' lock at a
    /// Submit, or for room in a full queue.
    longest_title_wait: Duration,
    /// Workers that found a read and no staging space for it.
    no_staging: u64,
    /// Reads started ahead of their turn for a batch the title waited for.
    waited_for_first: u64,
}

pub(super) struct Minute {
    on: bool,
    /// The first read since the last line.
    began: Option<Instant>,
    figures: Figures,
}

impl Minute {
    pub(super) fn new(on: bool) -> Self {
        Self { on, began: None, figures: Figures::default() }
    }

    /// A read submitted at `submitted` starts now.
    pub(super) fn read_started(&mut self, submitted: Instant, bytes: u64) {
        if self.on {
            self.read_started_at(submitted, bytes, Instant::now());
        }
    }

    fn read_started_at(&mut self, submitted: Instant, bytes: u64, now: Instant) {
        self.began.get_or_insert(now);
        let waited = now.saturating_duration_since(submitted);
        let f = &mut self.figures;
        f.reads += 1;
        f.bytes += bytes;
        f.longest_read_wait = f.longest_read_wait.max(waited);
        f.late_reads += u64::from(waited >= LATE);
    }

    /// A status entry submitted at `submitted` is written now.
    pub(super) fn batch_done(&mut self, submitted: Instant) {
        if self.on {
            self.batch_took(submitted.elapsed());
        }
    }

    fn batch_took(&mut self, took: Duration) {
        let f = &mut self.figures;
        f.batches += 1;
        f.longest_batch = f.longest_batch.max(took);
        f.late_batches += u64::from(took >= LATE);
    }

    /// The title's thread asked at `asked` and has what it asked for now.
    pub(super) fn title_waited(&mut self, asked: Instant) {
        if self.on {
            self.figures.longest_title_wait = self.figures.longest_title_wait.max(asked.elapsed());
        }
    }

    pub(super) fn waiting(&mut self, reads: usize) {
        self.figures.most_waiting = self.figures.most_waiting.max(reads);
    }

    pub(super) fn refused(&mut self) {
        self.figures.no_staging += 1;
    }

    pub(super) fn waited_for_first(&mut self) {
        self.figures.waited_for_first += 1;
    }

    /// The figures, once the minute is over; the next one begins with the
    /// next read.
    pub(super) fn due(&mut self) -> Option<Figures> {
        self.due_at(self.began?, Instant::now())
    }

    fn due_at(&mut self, began: Instant, now: Instant) -> Option<Figures> {
        if now.saturating_duration_since(began) < EVERY {
            return None;
        }
        self.began = None;
        Some(std::mem::take(&mut self.figures))
    }
}

impl Figures {
    pub(super) fn say(&self) {
        let ms = |d: Duration| (d.as_secs_f64() * 10_000.0).round() / 10.0;
        tracing::info!(
            reads = self.reads,
            mb = self.bytes >> 20,
            most_waiting = self.most_waiting,
            longest_read_wait_ms = ms(self.longest_read_wait),
            late_reads = self.late_reads,
            batches = self.batches,
            longest_batch_ms = ms(self.longest_batch),
            late_batches = self.late_batches,
            longest_title_wait_ms = ms(self.longest_title_wait),
            no_staging = self.no_staging,
            waited_for_first = self.waited_for_first,
            "DirectStorage: the last minute's streaming (late: 50 ms or more)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_is_said_once_and_the_next_begins_with_its_first_read() {
        let mut minute = Minute::new(true);
        assert_eq!(minute.due(), None);
        let start = Instant::now();
        let ms = Duration::from_millis;
        minute.read_started_at(start, 1 << 20, start + ms(49));
        minute.read_started_at(start, 1 << 20, start + ms(50));
        minute.batch_took(ms(12));
        minute.batch_took(ms(90));
        minute.waiting(7);
        minute.waiting(3);
        minute.refused();
        minute.waited_for_first();
        let began = minute.began.unwrap();
        assert_eq!(began, start + ms(49));
        assert_eq!(minute.due_at(began, began + EVERY - ms(1)), None);
        let said = minute.due_at(began, began + EVERY).unwrap();
        assert_eq!(
            said,
            Figures {
                reads: 2,
                bytes: 2 << 20,
                most_waiting: 7,
                longest_read_wait: ms(50),
                late_reads: 1,
                batches: 2,
                longest_batch: ms(90),
                late_batches: 1,
                longest_title_wait: Duration::ZERO,
                no_staging: 1,
                waited_for_first: 1,
            }
        );
        assert_eq!(minute.figures, Figures::default());
        assert_eq!(minute.due(), None);
    }

    #[test]
    fn switched_off_no_line_is_ever_due() {
        let mut minute = Minute::new(false);
        let long_ago = Instant::now() - Duration::from_millis(200);
        minute.read_started(long_ago, 1);
        minute.batch_done(long_ago);
        minute.title_waited(long_ago);
        assert_eq!(minute.figures, Figures::default());
        assert_eq!(minute.due(), None);
    }
}
