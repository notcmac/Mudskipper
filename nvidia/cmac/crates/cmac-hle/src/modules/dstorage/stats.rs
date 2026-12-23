//! Where the storage requests' time goes.
//!
//! **Every build, where streaming is measured** (the learning plan's Phase 0, 2026-12-23:
//! `cmac_gpu::blackbox::storage::active`, an AMD card with `CMAC_LOG_STORAGE` not `0`; on
//! another card nothing new runs): each request's time by phase (exclusive: the phase a
//! stretch is in when it ends is charged it alone), its queue wait and its submit-to-done
//! time, kept in [`TOTALS`], monotonic counters every reader diffs against its own last
//! [`Snap`] (the minute's line, events 903 and the diagnostics report never steal each
//! other's counts). The same figures feed the black box's frame (`read_finished`).
//!
//! **Diagnostics builds** add the report every five seconds (`cmac_gpu::on_report`):
//! requests by kind (zlib, BCPack by BC format, both, plain) with their destination bytes,
//! destination sizes, the sources (file or memory), the waits (in the queue before a worker
//! takes the request; from the title's Submit to the status entry it polls), the queue's
//! depth, the staging refusals and the decoded-result store's counts. A diagnostics build
//! times on every card, as before.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use super::{BCPACK, Request, ZLIB};

/// How a request was served: the one enum (`cmac_gpu::blackbox::storage::Served`).
pub(super) use cmac_gpu::blackbox::storage::{SERVED, Served};

/// Where a worker's time goes while it runs a request.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    /// Reading the source file (or a memory source into a buffer).
    Read,
    Inflate,
    /// BCPack.
    Unpack,
    /// Writing the destination: everything in `into_destination` outside
    /// the decode it runs (page arrays, views, a buffer's copy).
    Write,
    /// Looking up and reading the decoded-result store, and copying a
    /// decoded result for it.
    Store,
    /// Landing a mip read (`cmac_gpu::mips::landed`), less its rearranging.
    Land,
    /// Rearranging (detiling) on the CPU inside the landing.
    Detile,
}

pub(super) const PHASES: usize = 7;
pub(super) const PHASE_NAMES: [&str; PHASES] = ["read", "inflate", "unpack", "write", "store", "land", "detile"];

/// Request kinds of reads into a mip buffer (`Destination::Buffer`): plain, zlib, BCPack (with
/// or without zlib).
pub(super) const BUFFER_KINDS: usize = 3;

/// The buffer kind of `options`.
pub(super) fn buffer_kind(options: u64) -> usize {
    if options & BCPACK != 0 {
        2
    } else {
        usize::from(options & ZLIB != 0)
    }
}

// ---- the log2 histogram ----

pub(super) const BUCKETS: usize = 128;

/// The bucket of `us`: exact below 4, then 4 sub-buckets an octave, to about 2^33 µs.
pub(super) fn bucket(us: u64) -> usize {
    if us < 4 {
        return us as usize;
    }
    let octave = us.ilog2();
    let sub = (us >> (octave - 2)) & 3;
    ((4 * (octave - 1)) as usize + sub as usize).min(BUCKETS - 1)
}

/// The largest µs of bucket `i`.
pub(super) fn upper(i: usize) -> u64 {
    if i < 4 {
        return i as u64;
    }
    let octave = (i / 4 + 1) as u32;
    let sub = (i % 4) as u64;
    ((4 + sub) << (octave - 2)) + (1u64 << (octave - 2)) - 1
}

/// A lock-free log2 histogram of µs, 4 sub-buckets an octave.
pub(super) struct Hist([AtomicU64; BUCKETS]);

impl Hist {
    pub(super) const fn new() -> Self {
        Hist([const { AtomicU64::new(0) }; BUCKETS])
    }

    pub(super) fn add(&self, us: u64) {
        self.0[bucket(us)].fetch_add(1, Relaxed);
    }

    pub(super) fn snapshot(&self) -> [u64; BUCKETS] {
        self.0.each_ref().map(|a| a.load(Relaxed))
    }
}

/// The `q` quantile (0 to 1) of a histogram's counts, µs (the bucket's upper bound); 0 when
/// empty. Pure.
pub(super) fn quantile(counts: &[u64; BUCKETS], q: f64) -> u64 {
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return 0;
    }
    let target = ((q * total as f64).ceil() as u64).clamp(1, total);
    let mut seen = 0;
    for (i, n) in counts.iter().enumerate() {
        seen += n;
        if seen >= target {
            return upper(i);
        }
    }
    upper(BUCKETS - 1)
}

/// The largest bucket with a count, µs; 0 when empty.
pub(super) fn most(counts: &[u64; BUCKETS]) -> u64 {
    counts.iter().rposition(|&n| n > 0).map_or(0, upper)
}

// ---- the totals ----

/// One finished read, as [`Totals::add`] takes it.
#[derive(Clone, Copy, Default)]
pub(super) struct Read {
    /// `Served::index`; `None`: failed.
    pub(super) served: Option<usize>,
    pub(super) bytes: u64,
    /// Submit to done (after the landing), and of it the wait for a worker.
    pub(super) latency_ns: u64,
    pub(super) queue_ns: u64,
    pub(super) spent: [u64; PHASES],
    /// Its [`buffer_kind`] when it read into a mip buffer.
    pub(super) buffer: Option<usize>,
}

/// Totals since the start, monotonic: every reader keeps its own last [`Snap`].
pub(super) struct Totals {
    served_n: [AtomicU64; SERVED],
    served_bytes: [AtomicU64; SERVED],
    failed: AtomicU64,
    phase_ns: [[AtomicU64; PHASES]; SERVED],
    /// Submit to done, every read that did not fail.
    latency: Hist,
    /// The worker's µs on a store hit (A4's question: is the Windows file cache serving them).
    store_hit_work: Hist,
    late_n: AtomicU64,
    late_latency_ns: AtomicU64,
    late_queue_ns: AtomicU64,
    late_phase_ns: [AtomicU64; PHASES],
    buffer_n: [AtomicU64; BUFFER_KINDS],
    buffer_bytes: [AtomicU64; BUFFER_KINDS],
}

const LATE_NS: u64 = cmac_gpu::blackbox::storage::LATE_US * 1000;
const STORED: usize = 3;

impl Totals {
    pub(super) const fn new() -> Self {
        Totals {
            served_n: [const { AtomicU64::new(0) }; SERVED],
            served_bytes: [const { AtomicU64::new(0) }; SERVED],
            failed: AtomicU64::new(0),
            phase_ns: [const { [const { AtomicU64::new(0) }; PHASES] }; SERVED],
            latency: Hist::new(),
            store_hit_work: Hist::new(),
            late_n: AtomicU64::new(0),
            late_latency_ns: AtomicU64::new(0),
            late_queue_ns: AtomicU64::new(0),
            late_phase_ns: [const { AtomicU64::new(0) }; PHASES],
            buffer_n: [const { AtomicU64::new(0) }; BUFFER_KINDS],
            buffer_bytes: [const { AtomicU64::new(0) }; BUFFER_KINDS],
        }
    }

    /// Adds one finished read: relaxed adds, no lock.
    pub(super) fn add(&self, r: &Read) {
        if let Some(k) = r.buffer {
            self.buffer_n[k].fetch_add(1, Relaxed);
            self.buffer_bytes[k].fetch_add(r.bytes, Relaxed);
        }
        let Some(s) = r.served else {
            self.failed.fetch_add(1, Relaxed);
            return;
        };
        self.served_n[s].fetch_add(1, Relaxed);
        self.served_bytes[s].fetch_add(r.bytes, Relaxed);
        for (sum, ns) in self.phase_ns[s].iter().zip(r.spent) {
            sum.fetch_add(ns, Relaxed);
        }
        self.latency.add(r.latency_ns / 1000);
        if s == STORED {
            self.store_hit_work.add(r.spent.iter().sum::<u64>() / 1000);
        }
        if r.latency_ns >= LATE_NS {
            self.late_n.fetch_add(1, Relaxed);
            self.late_latency_ns.fetch_add(r.latency_ns, Relaxed);
            self.late_queue_ns.fetch_add(r.queue_ns, Relaxed);
            for (sum, ns) in self.late_phase_ns.iter().zip(r.spent) {
                sum.fetch_add(ns, Relaxed);
            }
        }
    }

    /// Everything now (relaxed loads).
    pub(super) fn snap(&self) -> Snap {
        let load = |a: &AtomicU64| a.load(Relaxed);
        Snap {
            served_n: self.served_n.each_ref().map(load),
            served_bytes: self.served_bytes.each_ref().map(load),
            failed: load(&self.failed),
            phase_ns: self.phase_ns.each_ref().map(|p| p.each_ref().map(load)),
            latency: self.latency.snapshot(),
            store_hit_work: self.store_hit_work.snapshot(),
            late_n: load(&self.late_n),
            late_latency_ns: load(&self.late_latency_ns),
            late_queue_ns: load(&self.late_queue_ns),
            late_phase_ns: self.late_phase_ns.each_ref().map(load),
            buffer_n: self.buffer_n.each_ref().map(load),
            buffer_bytes: self.buffer_bytes.each_ref().map(load),
        }
    }
}

/// The process's totals.
pub(super) static TOTALS: Totals = Totals::new();

/// [`Totals`] as plain numbers, at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Snap {
    pub(super) served_n: [u64; SERVED],
    pub(super) served_bytes: [u64; SERVED],
    pub(super) failed: u64,
    pub(super) phase_ns: [[u64; PHASES]; SERVED],
    pub(super) latency: [u64; BUCKETS],
    pub(super) store_hit_work: [u64; BUCKETS],
    pub(super) late_n: u64,
    pub(super) late_latency_ns: u64,
    pub(super) late_queue_ns: u64,
    pub(super) late_phase_ns: [u64; PHASES],
    pub(super) buffer_n: [u64; BUFFER_KINDS],
    pub(super) buffer_bytes: [u64; BUFFER_KINDS],
}

impl Default for Snap {
    fn default() -> Self {
        Snap {
            served_n: [0; SERVED],
            served_bytes: [0; SERVED],
            failed: 0,
            phase_ns: [[0; PHASES]; SERVED],
            latency: [0; BUCKETS],
            store_hit_work: [0; BUCKETS],
            late_n: 0,
            late_latency_ns: 0,
            late_queue_ns: 0,
            late_phase_ns: [0; PHASES],
            buffer_n: [0; BUFFER_KINDS],
            buffer_bytes: [0; BUFFER_KINDS],
        }
    }
}

impl Snap {
    /// `self - last`, lane by lane (a lane lower than before counts whole). Pure.
    pub(super) fn since(&self, last: &Snap) -> Snap {
        let d = |a: u64, b: u64| if a >= b { a - b } else { a };
        let arr = |a: &[u64], b: &[u64], out: &mut [u64]| {
            for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
                *o = d(*a, *b);
            }
        };
        let mut s = Snap::default();
        arr(&self.served_n, &last.served_n, &mut s.served_n);
        arr(&self.served_bytes, &last.served_bytes, &mut s.served_bytes);
        s.failed = d(self.failed, last.failed);
        for k in 0..SERVED {
            arr(&self.phase_ns[k], &last.phase_ns[k], &mut s.phase_ns[k]);
        }
        arr(&self.latency, &last.latency, &mut s.latency);
        arr(&self.store_hit_work, &last.store_hit_work, &mut s.store_hit_work);
        s.late_n = d(self.late_n, last.late_n);
        s.late_latency_ns = d(self.late_latency_ns, last.late_latency_ns);
        s.late_queue_ns = d(self.late_queue_ns, last.late_queue_ns);
        arr(&self.late_phase_ns, &last.late_phase_ns, &mut s.late_phase_ns);
        arr(&self.buffer_n, &last.buffer_n, &mut s.buffer_n);
        arr(&self.buffer_bytes, &last.buffer_bytes, &mut s.buffer_bytes);
        s
    }

    /// The window's work (`self` is a delta from [`Snap::since`]), over `seconds` with
    /// `workers` workers. Pure.
    pub(super) fn work(&self, seconds: f64, workers: usize) -> Work {
        let reads: u64 = self.served_n.iter().sum();
        let busy_ns: u64 = self.phase_ns.iter().flatten().sum();
        let permille = |part: u64| part.saturating_mul(1000).checked_div(self.late_latency_ns).map_or(0, |p| p.min(1000));
        let late = |p: Phase| self.late_phase_ns[p as usize];
        let detile_ns: u64 = self.phase_ns.iter().map(|p| p[Phase::Detile as usize]).sum();
        Work {
            reads,
            failed: self.failed,
            busy_permille: if seconds > 0.0 && workers > 0 {
                ((busy_ns as f64 / 1e9 / seconds / workers as f64) * 1000.0).round().min(1000.0) as u64
            } else {
                0
            },
            p50_us: quantile(&self.latency, 0.5),
            p90_us: quantile(&self.latency, 0.9),
            p99_us: quantile(&self.latency, 0.99),
            max_us: most(&self.latency),
            late: self.late_n,
            late_queue_permille: permille(self.late_queue_ns),
            late_phase_permille: self.late_phase_ns.map(permille),
            late_read_permille: permille(late(Phase::Read) + late(Phase::Store)),
            late_decode_permille: permille(late(Phase::Inflate) + late(Phase::Unpack)),
            late_detile_permille: permille(late(Phase::Detile)),
            store_hit_p50_us: quantile(&self.store_hit_work, 0.5),
            store_hit_p99_us: quantile(&self.store_hit_work, 0.99),
            detile_ms: detile_ns / 1_000_000,
        }
    }
}

/// A window's work, for the minute's line and event 903.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Work {
    pub(super) reads: u64,
    pub(super) failed: u64,
    /// The workers' busy share, ‰.
    pub(super) busy_permille: u64,
    pub(super) p50_us: u64,
    pub(super) p90_us: u64,
    pub(super) p99_us: u64,
    pub(super) max_us: u64,
    /// Reads of 50 ms or more from submit to done, and their summed time's split, ‰: in the
    /// queue, by phase, and the four of event 903 (queue, reading (read + store), decoding
    /// (inflate + unpack), rearranging).
    pub(super) late: u64,
    pub(super) late_queue_permille: u64,
    pub(super) late_phase_permille: [u64; PHASES],
    pub(super) late_read_permille: u64,
    pub(super) late_decode_permille: u64,
    pub(super) late_detile_permille: u64,
    pub(super) store_hit_p50_us: u64,
    pub(super) store_hit_p99_us: u64,
    pub(super) detile_ms: u64,
}

// ---- the phase clock, every build where streaming is measured ----

/// Whether requests are timed: where streaming is measured, and in every diagnostics build.
fn on() -> bool {
    cfg!(feature = "diagnostics") || cmac_gpu::blackbox::storage::active()
}

thread_local! {
    /// The phase this worker is in and since when, and the nanoseconds charged to each phase
    /// of its request so far; the request's wait for a worker.
    static NOW: Cell<(Option<Phase>, Option<Instant>)> = const { Cell::new((None, None)) };
    static SPENT: Cell<[u64; PHASES]> = const { Cell::new([0; PHASES]) };
    static QUEUE_NS: Cell<u64> = const { Cell::new(0) };
}

/// Charges the stretch since the last boundary to the phase it was in; `next` is the phase
/// from now.
fn boundary(next: Option<Phase>) -> Option<Phase> {
    let now = Instant::now();
    let (phase, since) = NOW.get();
    if let (Some(phase), Some(since)) = (phase, since) {
        let mut spent = SPENT.get();
        spent[phase as usize] += now.duration_since(since).as_nanos() as u64;
        SPENT.set(spent);
    }
    NOW.set((next, Some(now)));
    phase
}

/// Runs `f` in `phase`; a phase inside it takes its own stretch. Just `f` where requests are
/// not timed.
pub(super) fn timed<T>(phase: Phase, f: impl FnOnce() -> T) -> T {
    timed_if(on(), phase, f)
}

fn timed_if<T>(on: bool, phase: Phase, f: impl FnOnce() -> T) -> T {
    if !on {
        return f();
    }
    let outer = boundary(Some(phase));
    let result = f();
    boundary(outer);
    result
}

/// A worker takes a request submitted at `at` (`queued`: the diagnostics' stamp of it).
pub(super) fn started(queued: Stamp, at: Instant) {
    report::started(queued);
    if on() {
        let waited = at.elapsed();
        QUEUE_NS.set(waited.as_nanos() as u64);
        cmac_gpu::blackbox::storage::read_started(waited);
    }
}

/// The landing just timed as [`Phase::Land`] rearranged on the CPU for `detile_ns`
/// (`cmac_gpu::mips::take_detile_ns`): moved from the landing to [`Phase::Detile`].
pub(super) fn landed_detile(detile_ns: u64) {
    if detile_ns == 0 || !on() {
        return;
    }
    SPENT.set(moved_to_detile(SPENT.get(), detile_ns));
}

/// `spent` with `detile_ns` (at most the landing's time) moved from the landing to the
/// rearranging. Pure.
fn moved_to_detile(mut spent: [u64; PHASES], detile_ns: u64) -> [u64; PHASES] {
    let moved = detile_ns.min(spent[Phase::Land as usize]);
    spent[Phase::Land as usize] -= moved;
    spent[Phase::Detile as usize] += moved;
    spent
}

/// A worker has run `request`, submitted at `at`; `buffer`: it read into a mip buffer.
pub(super) fn finished(request: &Request, served: Served, at: Instant, buffer: bool) {
    report::finished(request);
    if !on() {
        return;
    }
    boundary(None);
    let spent = SPENT.replace([0; PHASES]);
    let read = Read {
        served: served.index(),
        bytes: u64::from(request.destination_size),
        latency_ns: at.elapsed().as_nanos() as u64,
        queue_ns: QUEUE_NS.replace(0),
        spent,
        buffer: buffer.then(|| buffer_kind(request.options)),
    };
    TOTALS.add(&read);
    cmac_gpu::blackbox::storage::read_finished(
        std::time::Duration::from_nanos(read.latency_ns),
        read.bytes,
        served,
        spent[Phase::Inflate as usize] + spent[Phase::Unpack as usize],
        spent[Phase::Detile as usize],
    );
}

/// The totals now.
pub(super) fn snap() -> Snap {
    TOTALS.snap()
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #3056 (vanya890, d05f66c16): the
// DirectStorage wait samples kept for a report are a bounded reservoir with two reused
// buffers, so a long run's diagnostics no longer grow without end (2026-12-12).
#[cfg(any(feature = "diagnostics", test))]
mod samples {
    /// Maximum retained queue/status observations per report interval.
    pub(super) const MAX_WAIT_SAMPLES: usize = 32 * 1024;

    pub(super) struct Samples {
        values: Vec<u32>,
        spare: Vec<u32>,
        seen: u64,
        worst: u32,
        random: u64,
    }

    impl Samples {
        pub(super) const fn new(seed: u64) -> Self {
            Self {
                values: Vec::new(),
                spare: Vec::new(),
                seen: 0,
                worst: 0,
                random: seed,
            }
        }

        pub(super) fn push(&mut self, us: u128) {
            let value = us.min(u128::from(u32::MAX)) as u32;
            self.seen = self.seen.saturating_add(1);
            self.worst = self.worst.max(value);
            if self.values.len() < MAX_WAIT_SAMPLES {
                self.values.push(value);
                return;
            }

            // Algorithm R: every observation has the same chance of being
            // retained in the bounded sample for this report interval.
            self.random ^= self.random >> 12;
            self.random ^= self.random << 25;
            self.random ^= self.random >> 27;
            let slot = self.random.wrapping_mul(0x2545_f491_4f6c_dd1d) % self.seen;
            if slot < MAX_WAIT_SAMPLES as u64 {
                self.values[slot as usize] = value;
            }
        }

        pub(super) fn take(&mut self) -> (Vec<u32>, u64, u32) {
            // Keep two reusable buffers so sorting/reporting happens outside
            // the producer lock without allocating a fresh vector each interval.
            std::mem::swap(&mut self.values, &mut self.spare);
            let values = std::mem::take(&mut self.spare);
            let seen = std::mem::take(&mut self.seen);
            let worst = std::mem::take(&mut self.worst);
            (values, seen, worst)
        }

        pub(super) fn recycle(&mut self, mut values: Vec<u32>) {
            values.clear();
            if values.capacity() > self.spare.capacity() {
                self.spare = values;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{MAX_WAIT_SAMPLES, Samples};

        #[test]
        fn wait_samples_use_a_bounded_reservoir_and_report_total_count() {
            const OBSERVATIONS: u64 = 1_000_000;
            let mut samples = Samples::new(0x1234_5678_9abc_def0);
            for value in 0..OBSERVATIONS {
                samples.push(u128::from(value));
            }

            assert_eq!(samples.values.len(), MAX_WAIT_SAMPLES);
            assert!(samples.values.capacity() <= MAX_WAIT_SAMPLES);
            assert_eq!(samples.seen, OBSERVATIONS);

            let mut unbounded = Vec::new();
            for value in 0..OBSERVATIONS {
                unbounded.push(value as u32);
            }
            assert!(unbounded.capacity() >= OBSERVATIONS as usize);
            assert!(unbounded.capacity() >= samples.values.capacity() * 16);

            let (values, seen, worst) = samples.take();
            assert_eq!(values.len(), MAX_WAIT_SAMPLES);
            assert_eq!(seen, OBSERVATIONS);
            assert_eq!(worst, (OBSERVATIONS - 1) as u32);

            // The producer gets an independent reusable buffer while the
            // report sorts its snapshot outside the mutex.
            samples.push(OBSERVATIONS.into());
            samples.recycle(values);
            let (next, next_seen, next_worst) = samples.take();
            assert_eq!(next.len(), 1);
            assert_eq!(next_seen, 1);
            assert_eq!(next_worst, OBSERVATIONS as u32);
            assert!(samples.values.capacity() >= MAX_WAIT_SAMPLES);
            samples.recycle(next);
            assert!(samples.spare.capacity() <= MAX_WAIT_SAMPLES);
        }
    }
}

#[cfg(feature = "diagnostics")]
pub(super) use report::{Stamp, depth, refused, report, status_written};

#[cfg(not(feature = "diagnostics"))]
pub(super) use report::{Stamp, depth, refused, status_written};

/// A release build: the diagnostics' calls, which do nothing.
#[cfg(not(feature = "diagnostics"))]
mod report {
    /// When a request or status entry was submitted (nothing kept).
    #[derive(Clone, Copy)]
    pub(crate) struct Stamp;

    impl Stamp {
        pub(crate) fn now() -> Stamp {
            Stamp
        }
    }

    pub(super) fn started(_: Stamp) {}
    pub(super) fn finished(_: &super::super::Request) {}
    pub(crate) fn status_written(_: Stamp) {}
    pub(crate) fn depth(_: usize) {}
    pub(crate) fn refused() {}
}

/// A diagnostics build: the five-second report.
#[cfg(feature = "diagnostics")]
mod report {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    use super::super::{BCPACK, MEMORY_SOURCE, Request, ZLIB, store};
    use super::samples::Samples;
    use super::{PHASES, SERVED, Served, Snap};

    /// When a request or status entry was submitted.
    #[derive(Clone, Copy)]
    pub(crate) struct Stamp(Instant);

    impl Stamp {
        pub(crate) fn now() -> Stamp {
            Stamp(Instant::now())
        }
    }

    /// Kinds: plain, zlib, BCPack by BC format (2 + format), zlib then
    /// BCPack (18 + format).
    const KINDS: usize = 34;
    /// Destination sizes: up to 4 KiB, 16, 64, 256 KiB, 1, 4, 16 MiB, more.
    const SIZES: usize = 8;

    static REQUESTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BY_SIZE: [AtomicU64; SIZES] = [const { AtomicU64::new(0) }; SIZES];
    /// File and memory sources.
    static SOURCES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    static DEPTH: AtomicU64 = AtomicU64::new(0);

    static QUEUE_US: Mutex<Samples> = Mutex::new(Samples::new(0x9e37_79b9_7f4a_7c15));
    static STATUS_US: Mutex<Samples> = Mutex::new(Samples::new(0xd1b5_4a32_d192_ed03));
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    /// The totals at the last report: this reader's own copy (the totals never empty).
    static LAST: Mutex<Option<Snap>> = Mutex::new(None);

    /// A worker takes a request submitted at `queued`.
    pub(super) fn started(queued: Stamp) {
        push(&QUEUE_US, queued.0.elapsed().as_micros());
        SINCE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Instant::now);
    }

    fn push(list: &Mutex<Samples>, us: u128) {
        list.lock().unwrap_or_else(|e| e.into_inner()).push(us);
    }

    /// A worker has run `request`: its kind, size and source.
    pub(super) fn finished(request: &Request) {
        let options = request.options;
        let bc = ((options & BCPACK) >> 1) as usize;
        let kind = match (options & ZLIB != 0, bc) {
            (false, 0) => 0,
            (true, 0) => 1,
            (false, bc) => 2 + bc,
            (true, bc) => 18 + bc,
        };
        let bytes = u64::from(request.destination_size);
        REQUESTS[kind].fetch_add(1, Relaxed);
        BYTES[kind].fetch_add(bytes, Relaxed);
        let size = (bytes.saturating_sub(1).max(1).ilog2().saturating_sub(10) as usize / 2).min(SIZES - 1);
        BY_SIZE[size].fetch_add(1, Relaxed);
        SOURCES[usize::from(options & MEMORY_SOURCE != 0)].fetch_add(1, Relaxed);
    }

    pub(crate) fn status_written(submitted: Stamp) {
        push(&STATUS_US, submitted.0.elapsed().as_micros());
    }

    /// Requests waiting for a worker after a submission.
    pub(crate) fn depth(waiting: usize) {
        DEPTH.fetch_max(waiting as u64, Relaxed);
    }

    /// A start waited for staging space.
    pub(crate) fn refused() {
        REFUSED.fetch_add(1, Relaxed);
    }

    fn take(a: &AtomicU64) -> u64 {
        a.swap(0, Relaxed)
    }

    fn mb(bytes: u64) -> f64 {
        bytes as f64 / 1e6
    }

    /// Median, 99th percentile and worst, in ms. Large intervals use a
    /// uniform reservoir, with the retained and total observation counts shown.
    fn spread(list: &Mutex<Samples>) -> String {
        let (mut us, seen, worst) = list.lock().unwrap_or_else(|e| e.into_inner()).take();
        if us.is_empty() {
            list.lock().unwrap_or_else(|e| e.into_inner()).recycle(us);
            return "none".into();
        }
        us.sort_unstable();
        let at = |q: f64| f64::from(us[((us.len() - 1) as f64 * q) as usize]) / 1e3;
        let result = format!(
            "median {:.2} ms, 99% {:.1}, worst {:.1} ({}/{} samples)",
            at(0.5),
            at(0.99),
            f64::from(worst) / 1e3,
            us.len(),
            seen
        );
        list.lock().unwrap_or_else(|e| e.into_inner()).recycle(us);
        result
    }

    /// The lines, every five seconds while requests run. An interval
    /// starts at the first request after an idle one, else at the last
    /// report.
    pub(crate) fn report() {
        let mut interval = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(since) = interval.take() else {
            return;
        };
        let requests: [u64; KINDS] = std::array::from_fn(|k| take(&REQUESTS[k]));
        if requests.iter().sum::<u64>() > 0 {
            *interval = Some(Instant::now());
        }
        drop(interval);
        let now = super::snap();
        let d = {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            let d = now.since(&last.unwrap_or_default());
            *last = Some(now);
            d
        };
        let seconds = since.elapsed().as_secs_f64();
        let bytes: [u64; KINDS] = std::array::from_fn(|k| take(&BYTES[k]));
        let name = |k: usize| match k {
            0 => "plain".to_string(),
            1 => "zlib".to_string(),
            2..18 => format!("BC{}", k - 2),
            _ => format!("zlib+BC{}", k - 18),
        };
        let kinds: Vec<String> = (0..KINDS)
            .filter(|&k| requests[k] > 0)
            .map(|k| format!("{} {} ({:.1} MB)", name(k), requests[k], mb(bytes[k])))
            .collect();
        let sources = SOURCES.each_ref().map(take);
        tracing::debug!(
            "dstorage requests, last {seconds:.1} s: {} ({:.1} MB of destination; file sources {}, memory {}), \
             failed {}; by kind: {}",
            requests.iter().sum::<u64>(),
            mb(bytes.iter().sum()),
            sources[0],
            sources[1],
            d.failed,
            kinds.join(", ")
        );
        let sizes = BY_SIZE.each_ref().map(take);
        tracing::debug!(
            "dstorage destination sizes: to 4 KiB {}, 4-16 KiB {}, 16-64 KiB {}, 64-256 KiB {}, 256 KiB-1 MiB {}, \
             1-4 MiB {}, 4-16 MiB {}, over 16 MiB {}",
            sizes[0],
            sizes[1],
            sizes[2],
            sizes[3],
            sizes[4],
            sizes[5],
            sizes[6],
            sizes[7]
        );
        let mut busy = 0;
        let served: Vec<String> = (0..SERVED)
            .filter(|&s| d.served_n[s] > 0)
            .map(|s| {
                let n = d.served_n[s];
                let ns = d.phase_ns[s];
                busy += ns.iter().sum::<u64>();
                let per = |p: usize| ns[p] as f64 / 1e6 / n.max(1) as f64;
                let phases: Vec<String> = (0..PHASES).map(|p| format!("{} {:.2}", super::PHASE_NAMES[p], per(p))).collect();
                format!(
                    "{} {n} ({:.1} MB): {} ({:.1} s in all)",
                    Served::NAMES[s],
                    mb(d.served_bytes[s]),
                    phases.join(", "),
                    ns.iter().sum::<u64>() as f64 / 1e9
                )
            })
            .collect();
        tracing::debug!(
            "dstorage time per request, ms by phase (workers busy on average {:.2}): {}",
            busy as f64 / 1e9 / seconds,
            served.join("; ")
        );
        let (waiting, running) = super::super::depth_now();
        tracing::debug!(
            "dstorage waits: in the queue {}; Submit to status entry {}; queue now {waiting} waiting, {running} \
             running, most waiting after a Submit {}; staging refusals {}",
            spread(&QUEUE_US),
            spread(&STATUS_US),
            take(&DEPTH),
            take(&REFUSED)
        );
        store::report();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_histogram_buckets_are_contiguous_and_their_bounds_hold_their_values() {
        for us in [0u64, 1, 3, 4, 5, 7, 8, 9, 15, 16, 1_000, 50_000, 1 << 31, u64::MAX] {
            let b = bucket(us);
            assert!(b < BUCKETS);
            if b < BUCKETS - 1 {
                assert!(upper(b) >= us, "{us} in bucket {b} with upper {}", upper(b));
                assert!(b == 0 || upper(b - 1) < us, "{us}");
            }
        }
        for i in 1..BUCKETS {
            assert!(upper(i) > upper(i - 1), "bucket {i}");
        }
        // A quarter octave wide at most: 25% resolution.
        assert_eq!(upper(bucket(1_000)), 1_023);
    }

    #[test]
    fn quantiles_of_known_counts() {
        let h = Hist::new();
        for us in 1..=100 {
            h.add(us * 1_000);
        }
        let c = h.snapshot();
        assert_eq!(c.iter().sum::<u64>(), 100);
        let p50 = quantile(&c, 0.5);
        assert!((50_000..=57_343).contains(&p50), "{p50}");
        let p99 = quantile(&c, 0.99);
        assert!((99_000..=114_687).contains(&p99), "{p99}");
        assert!(most(&c) >= 100_000);
        assert_eq!(quantile(&[0; BUCKETS], 0.5), 0);
        assert_eq!(most(&[0; BUCKETS]), 0);
    }

    fn read(served: Served, latency_ms: u64, queue_ms: u64, phases_ms: [u64; PHASES]) -> Read {
        Read {
            served: served.index(),
            bytes: 1 << 20,
            latency_ns: latency_ms * 1_000_000,
            queue_ns: queue_ms * 1_000_000,
            spent: phases_ms.map(|ms| ms * 1_000_000),
            buffer: Some(2),
        }
    }

    #[test]
    fn two_readers_never_steal_each_others_counts() {
        let t = Totals::new();
        let mut minute_last = t.snap();
        let mut diag_last = t.snap();
        t.add(&read(Served::Decoded, 10, 1, [1, 2, 3, 1, 0, 1, 0]));
        // The diagnostics' reader every five seconds...
        let d1 = t.snap().since(&diag_last);
        diag_last = t.snap();
        assert_eq!(d1.served_n[2], 1);
        t.add(&read(Served::Stored, 5, 1, [0, 0, 0, 1, 2, 0, 0]));
        let d2 = t.snap().since(&diag_last);
        assert_eq!((d2.served_n[2], d2.served_n[3]), (0, 1));
        // ...and the minute's reader sees both.
        let m = t.snap().since(&minute_last);
        minute_last = t.snap();
        assert_eq!((m.served_n[2], m.served_n[3]), (1, 1));
        assert_eq!(m.buffer_n[2], 2);
        assert_eq!(t.snap().since(&minute_last), Snap::default());
        assert_eq!(m.store_hit_work.iter().sum::<u64>(), 1, "one store hit's worker time");
    }

    #[test]
    fn a_late_read_lands_in_the_late_split_with_its_shares() {
        let t = Totals::new();
        let last = t.snap();
        // 80 ms: 50 in the queue, read 10, unpack 15, detile 5.
        t.add(&read(Served::Decoded, 80, 50, [10, 0, 15, 0, 0, 0, 5]));
        t.add(&read(Served::Decoded, 10, 1, [5, 0, 4, 0, 0, 0, 0]));
        t.add(&Read { served: None, ..read(Served::Failed, 1, 0, [0; PHASES]) });
        let d = t.snap().since(&last);
        let w = d.work(60.0, 4);
        assert_eq!((w.reads, w.failed, w.late), (2, 1, 1));
        assert_eq!(w.late_queue_permille, 625);
        assert_eq!(w.late_read_permille, 125);
        assert_eq!(w.late_decode_permille, 187);
        assert_eq!(w.late_detile_permille, 62);
        assert_eq!(w.late_phase_permille[Phase::Unpack as usize], 187);
        assert_eq!(w.detile_ms, 5);
        // 39 ms of work over 4 workers in 60 s.
        assert_eq!(w.busy_permille, 0);
        assert!(w.p99_us >= 80_000 && w.max_us >= 80_000, "{w:?}");
    }

    #[test]
    fn not_measured_a_phase_runs_its_work_once_and_records_nothing() {
        SPENT.set([0; PHASES]);
        NOW.set((None, None));
        let mut runs = 0;
        let v = timed_if(false, Phase::Read, || {
            runs += 1;
            7
        });
        assert_eq!((v, runs), (7, 1));
        assert_eq!(SPENT.get(), [0; PHASES]);
        assert!(NOW.get().1.is_none(), "no clock read");
        timed_if(true, Phase::Land, || std::thread::sleep(std::time::Duration::from_millis(1)));
        boundary(None);
        assert!(SPENT.get()[Phase::Land as usize] > 0);
    }

    #[test]
    fn a_landings_rearranging_moves_from_land_to_detile_on_a_measured_worker() {
        let spent = moved_to_detile([0, 0, 0, 0, 0, 1_000, 0], 400);
        assert_eq!(spent, [0, 0, 0, 0, 0, 600, 400]);
        assert_eq!(moved_to_detile(spent, 5_000), [0, 0, 0, 0, 0, 0, 1_000], "never more than the landing took");
    }

    #[test]
    fn buffer_kinds() {
        assert_eq!(buffer_kind(0), 0);
        assert_eq!(buffer_kind(ZLIB), 1);
        assert_eq!(buffer_kind(1 << 1), 2, "BCPack format 1");
        assert_eq!(buffer_kind(ZLIB | (3 << 1)), 2, "zlib then BCPack");
    }
}
