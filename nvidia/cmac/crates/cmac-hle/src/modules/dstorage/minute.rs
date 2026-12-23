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
/// A read or a batch that took this long was late: three frames at 60 (the black box's line,
/// `cmac_gpu::blackbox::storage::LATE_US`, the one source).
pub(super) const LATE: Duration = Duration::from_micros(cmac_gpu::blackbox::storage::LATE_US);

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

// ---- the learning plan's Phase 0 (2026-12-23): the minute's work line and the black box's
// events 898, 903 and 480, where the streaming is measured (an AMD card; on another card none
// of this runs). Each reader keeps its own last copies of the monotonic totals.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use mudskipper_blackbox::payload::learning::{InflateCache, LibraryMinute, StreamCostMinute};

use super::inflate_cache::{self, RamSnap};
use super::stats::{self, BUFFER_KINDS, PHASE_NAMES, PHASES, SERVED, Served, Snap};
use super::store::{self, StoreSnap};

/// The storage workers that started (for the busy share).
static WORKERS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_workers(n: usize) {
    WORKERS.store(n, Relaxed);
}

/// Everything one reader diffs: the request totals, the store, the RAM cache, the mip counts.
#[derive(Clone, Copy, Default)]
struct All {
    at: Option<Instant>,
    stats: Snap,
    store: StoreSnap,
    ram: RamSnap,
    mips: [u64; 8],
}

impl All {
    fn now() -> All {
        All {
            at: Some(Instant::now()),
            stats: stats::snap(),
            store: store::snap(),
            ram: inflate_cache::ram_snap(),
            mips: cmac_gpu::mips::release_counts(),
        }
    }
}

/// `now` against the reader's `last` (taken now if none), the seconds between; `last` moves.
fn window(last: &Mutex<Option<All>>) -> (All, All, f64) {
    let now = All::now();
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    let was = last.replace(now).unwrap_or_default();
    let seconds = match (was.at, now.at) {
        (Some(a), Some(b)) => b.saturating_duration_since(a).as_secs_f64(),
        _ => 0.0,
    };
    (now, was, seconds)
}

fn d(a: u64, b: u64) -> u64 {
    if a >= b { a - b } else { a }
}

/// The minute's work line (from the worker beside [`Figures::say`], the lock let go): where
/// the reads' time went, as `tracing` key=value for the scripts.
pub(super) fn work_line(workers: usize) {
    static LAST: Mutex<Option<All>> = Mutex::new(None);
    set_workers(workers);
    let (now, was, seconds) = window(&LAST);
    let s = now.stats.since(&was.stats);
    let w = s.work(seconds, workers);
    let mb = |b: u64| (b as f64 / 1e5).round() / 10.0;
    let per_way: Vec<String> = (0..SERVED)
        .filter(|&k| s.served_n[k] > 0)
        .map(|k| {
            let n = s.served_n[k].max(1) as f64;
            let phases: Vec<String> =
                (0..PHASES).map(|p| format!("{} {:.2}", PHASE_NAMES[p], s.phase_ns[k][p] as f64 / 1e6 / n)).collect();
            format!("{} {} ({} MB): {}", Served::NAMES[k], s.served_n[k], mb(s.served_bytes[k]), phases.join(" "))
        })
        .collect();
    let late_split: Vec<String> = (0..PHASES).map(|p| format!("{} {}", PHASE_NAMES[p], w.late_phase_permille[p])).collect();
    let buffers: Vec<String> = (0..BUFFER_KINDS)
        .map(|k| format!("{} {} ({} MB)", ["plain", "zlib", "bcpack"][k], s.buffer_n[k], mb(s.buffer_bytes[k])))
        .collect();
    let (st, was_st) = (now.store, was.store);
    let (ram, was_ram) = (now.ram, was.ram);
    let mip = |i: usize| d(now.mips[i], was.mips[i]);
    tracing::info!(
        reads = w.reads,
        failed = w.failed,
        served = %per_way.join("; "),
        workers_busy_permille = w.busy_permille,
        workers,
        p50_ms = w.p50_us as f64 / 1e3,
        p90_ms = w.p90_us as f64 / 1e3,
        p99_ms = w.p99_us as f64 / 1e3,
        max_ms = w.max_us as f64 / 1e3,
        late = w.late,
        late_queue_permille = w.late_queue_permille,
        late_phase_permille = %late_split.join(" "),
        store_hit_work_p50_ms = w.store_hit_p50_us as f64 / 1e3,
        store_hit_work_p99_ms = w.store_hit_p99_us as f64 / 1e3,
        cpu_detiled_mb = mb(mip(7)),
        detile_ms = w.detile_ms,
        buffer_reads = %buffers.join(", "),
        mip_read_calls = mip(0),
        mip_read_mb = mb(mip(1)),
        mip_not_detiled = mip(3),
        mip_no_upload = mip(4),
        card_copies = mip(5),
        store_state = st.state,
        store_hits = d(st.hits, was_st.hits),
        store_hit_mb = mb(d(st.hit_bytes, was_st.hit_bytes)),
        store_misses = d(st.misses, was_st.misses),
        store_bad = d(st.bad, was_st.bad),
        store_not_looked_up = d(st.unready, was_st.unready) + d(st.unknown_file, was_st.unknown_file),
        store_stored = d(st.stored, was_st.stored),
        store_stored_mb = mb(d(st.stored_bytes, was_st.stored_bytes)),
        store_dropped = d(st.dropped, was_st.dropped),
        store_over_cap = d(st.over_cap, was_st.over_cap),
        store_entries = st.entries,
        store_gb = (st.data_end as f64 / 1e8).round() / 10.0,
        ram_hits = d(ram.hits, was_ram.hits),
        ram_misses = d(ram.misses, was_ram.misses),
        ram_held_mb = mb(ram.held_bytes),
        "DirectStorage: the last minute's work (late: 50 ms or more from submit to done; ms per read by phase)"
    );
}

/// Event 898's Phase 0 fields from the store's figures over the window. Pure.
fn library_minute(now: &StoreSnap, was: &StoreSnap, amd: bool, library: bool) -> LibraryMinute {
    LibraryMinute {
        amd,
        library,
        at_cap: now.full,
        not_writing: !now.writing,
        state: now.state.min(3),
        hits: d(now.hits, was.hits),
        misses: d(now.misses, was.misses),
        entries: now.entries,
        // (`DATA_END` stands for the live data until A1 counts dead records.)
        mib: now.data_end >> 20,
        ..LibraryMinute::default()
    }
}

/// Event 903 from the window's work. Pure.
fn stream_cost(w: &stats::Work, cpu_detiled_bytes: u64) -> StreamCostMinute {
    StreamCostMinute {
        busy_permille: w.busy_permille,
        reads: w.reads,
        late: w.late,
        queue_permille: w.late_queue_permille,
        read_permille: w.late_read_permille,
        decode_permille: w.late_decode_permille,
        detile_permille: w.late_detile_permille,
        p50_us: w.p50_us,
        p99_us: w.p99_us,
        detile_mib: cpu_detiled_bytes >> 20,
        detile_ms: w.detile_ms,
    }
}

/// Event 480 from the RAM cache's window, with the decoded reads' inflate time a byte over the
/// same window (the ms the cache saved). Pure.
fn inflate_window(now: &RamSnap, was: &RamSnap, s: &Snap) -> InflateCache {
    const DECODED: usize = 2;
    let hit_bytes = d(now.hit_bytes, was.hit_bytes);
    let decoded_bytes = s.served_bytes[DECODED];
    let inflate_ns = s.phase_ns[DECODED][1];
    let saved_ms = if decoded_bytes > 0 { (hit_bytes as u128 * inflate_ns as u128 / decoded_bytes as u128 / 1_000_000) as u64 } else { 0 };
    InflateCache {
        big: false,
        nothing_kept: d(now.kept, was.kept) == 0,
        hits: d(now.hits, was.hits),
        misses: d(now.misses, was.misses),
        mb_served: hit_bytes / 1_000_000,
        mb_held: now.held_bytes / 1_000_000,
        ms_saved: saved_ms,
        ..InflateCache::default()
    }
}

/// On the black box's thread once a minute (`cmac_gpu::blackbox::storage::on_ticks`): events
/// 898 (the store's Phase 0 fields; A1 owns the rest) and 903.
pub(super) fn bb_minute() {
    static LAST: Mutex<Option<All>> = Mutex::new(None);
    let (now, was, seconds) = window(&LAST);
    if was.at.is_none() {
        return;
    }
    use cmac_gpu::new_work::{Part, on};
    let amd = cmac_gpu::hwinfo::amd_card();
    let lib = library_minute(&now.store, &was.store, amd, on(Part::Library));
    let (aux, p) = lib.event();
    mudskipper_blackbox::event_with(LibraryMinute::KIND, aux, mudskipper_blackbox::StrId::NONE, p);
    let w = now.stats.since(&was.stats).work(seconds, WORKERS.load(Relaxed));
    let (aux, p) = stream_cost(&w, d(now.mips[7], was.mips[7])).event();
    mudskipper_blackbox::event_with(StreamCostMinute::KIND, aux, mudskipper_blackbox::StrId::NONE, p);
}

/// On the black box's thread every ten seconds: event 480, the RAM cache's window.
pub(super) fn bb_ten_seconds() {
    static LAST: Mutex<Option<All>> = Mutex::new(None);
    let (now, was, _) = window(&LAST);
    if was.at.is_none() {
        return;
    }
    let (aux, p) = inflate_window(&now.ram, &was.ram, &now.stats.since(&was.stats)).event();
    mudskipper_blackbox::event_with(InflateCache::KIND, aux, mudskipper_blackbox::StrId::NONE, p);
}

#[cfg(test)]
mod phase0_tests {
    use super::*;
    use mudskipper_blackbox::EventRec;

    fn back<T>(kind: mudskipper_blackbox::EventKind, (aux, p): (u16, [u64; 4]), of: fn(&EventRec) -> T) -> T {
        of(&EventRec { kind: kind as u16, aux, p, ..Default::default() })
    }

    #[test]
    fn event_898_takes_the_stores_minute_and_round_trips() {
        let was = StoreSnap { hits: 100, misses: 50, ..StoreSnap::default() };
        let now = StoreSnap {
            hits: 160,
            misses: 70,
            entries: 4_000,
            data_end: 3 << 30,
            state: 2,
            full: true,
            writing: false,
            ..StoreSnap::default()
        };
        let lib = library_minute(&now, &was, true, false);
        let got = back(LibraryMinute::KIND, lib.event(), LibraryMinute::of);
        assert_eq!(got, lib);
        assert_eq!((got.hits, got.misses, got.entries, got.mib, got.state), (60, 20, 4_000, 3 << 10, 2));
        assert!(got.amd && got.at_cap && got.not_writing && !got.library);
        assert_eq!((got.pc_hits, got.run), (0, 0), "A1's and A2's fields stay 0 in Phase 0");
    }

    #[test]
    fn event_903_carries_the_late_split() {
        let w = stats::Work {
            busy_permille: 412,
            reads: 9_000,
            late: 31,
            late_queue_permille: 500,
            late_read_permille: 100,
            late_decode_permille: 250,
            late_detile_permille: 120,
            p50_us: 2_000,
            p99_us: 90_000,
            detile_ms: 800,
            ..stats::Work::default()
        };
        let got = back(StreamCostMinute::KIND, stream_cost(&w, 300 << 20).event(), StreamCostMinute::of);
        assert_eq!((got.reads, got.late, got.p50_us, got.p99_us), (9_000, 31, 2_000, 90_000));
        assert_eq!((got.queue_permille, got.read_permille, got.decode_permille, got.detile_permille), (500, 100, 250, 120));
        assert_eq!((got.detile_mib, got.detile_ms, got.busy_permille), (300, 800, 412));
    }

    #[test]
    fn event_480_counts_the_window_and_what_it_saved() {
        let was = RamSnap { hits: 10, misses: 5, hit_bytes: 0, kept: 3, held_bytes: 0 };
        let now = RamSnap { hits: 110, misses: 25, hit_bytes: 50_000_000, kept: 3, held_bytes: 400_000_000 };
        let mut s = Snap::default();
        // Decoded reads: 100 MB inflated in 200 ms, so 50 MB from RAM saved 100 ms.
        s.served_bytes[2] = 100_000_000;
        s.phase_ns[2][1] = 200_000_000;
        let got = back(InflateCache::KIND, inflate_window(&now, &was, &s).event(), InflateCache::of);
        assert_eq!((got.hits, got.misses, got.mb_served, got.mb_held, got.ms_saved), (100, 20, 50, 400, 100));
        assert!(got.nothing_kept && !got.big);
        assert_eq!(got.ghosts, 0, "the lean Phase 0 keeps no ghosts");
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
