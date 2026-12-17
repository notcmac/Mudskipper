//! 2026-12-15: find what a blocked submission actually finished waiting for.
//! Use CPU time on the same clock as the pipeline trace. The recording
//! publishes this data before its usual release of done. No driver object,
//! resource, title pointer or command payload is kept in the history.
use crate::{rev3, rev5};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

/// 2026-12-15: learn only from closed lists delaying submission at least a
/// quarter millisecond. Exclude loading pauses and driver outliers above 100 ms.
const MIN_DELAY: u64 = 250;
const MAX_DELAY: u64 = 100_000;
const AGE: u64 = 90;
const FRAME_MASK: u64 = (1 << 31) - 1;
const REPEATED: u64 = 1 << 31;
static RECENT: [AtomicU64; 1024] = [const { AtomicU64::new(0) }; 1024];

/// Hash a bounded prefix of opcodes and lengths only, skipping the arguments.
/// A collision affects at most which independent recording a worker takes.
fn shape(kind: u32, mut words: &[u64]) -> u32 {
    let mut tag = kind.wrapping_add(1).rotate_left(16) ^ words.len() as u32;
    for _ in 0..16 {
        let Some(&head) = words.first() else { break };
        tag = (tag ^ head as u32).wrapping_mul(0x0100_0193);
        words = words.get(1 + (head >> 16) as usize..).unwrap_or_default();
    }
    (tag ^ (tag >> 16)).max(1)
}

/// 2026-12-15: the whole observation is atomic. Concurrent queues may evict
/// one another's hints, which are advisory and expire after 90 frames.
fn recent(entry: u64, tag: u32, frame: u64) -> bool {
    tag != 0 && (entry >> 32) as u32 == tag && (frame.wrapping_sub(entry) & FRAME_MASK) <= AGE
}

/// Repeated delay must span two frames. Duplicate reports in one frame,
/// unrelated tags sharing a slot and old entries grant no new preference.
fn trained(entry: u64, tag: u32, frame: u64) -> u64 {
    // 2026-12-15: two submission threads may finish in reverse order.
    // Compare modulo the stored frame width and keep the newer observation.
    if entry != 0 && (frame.wrapping_sub(entry) & FRAME_MASK) > FRAME_MASK / 2 {
        return entry;
    }
    let twice = recent(entry, tag, frame)
        && (entry & REPEATED != 0 || (frame & FRAME_MASK) != (entry & FRAME_MASK));
    (u64::from(tag) << 32) | (frame & FRAME_MASK) | if twice { REPEATED } else { 0 }
}

/// Index the fixed table without putting a lock in the queue.
fn entry(tag: u32) -> &'static AtomicU64 {
    &RECENT[tag as usize % RECENT.len()]
}

/// 2026-12-15: a tiny scheduling hint independent of the optional full trace.
/// One writer owns a run until it releases the recording under the chunk lock.
pub(super) struct Watch {
    tag: AtomicU32,
    done: AtomicU64,
    detail: Option<Box<Detail>>,
}

/// Capture per-run and caller costs only during diagnostics.
#[derive(Default)]
struct Detail {
    id: u64,
    nominated: AtomicBool,
    queued: AtomicU64,
    first_queue: AtomicU64,
    first_start: AtomicU64,
    last_start: AtomicU64,
    queue_us: AtomicU64,
    run_us: AtomicU64,
    // 2026-12-15: wall time includes preemption. Record processor time
    // for the original worker of each contiguous turn in trace mode only.
    thread_us: AtomicU64,
    samples: AtomicU64,
    worker: AtomicU64,
    pso: AtomicU64,
    key: AtomicU64,
    longest: AtomicU64,
    descriptor: AtomicU64,
}

impl Watch {
    /// 2026-12-15: keep the detailed per-recording allocation off in scored runs.
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let detail = (rev5::trace() || rev5::predict()).then(|| {
            Box::new(Detail {
                id: NEXT.fetch_add(1, Relaxed),
                ..Detail::default()
            })
        });
        Self {
            tag: AtomicU32::new(0),
            done: AtomicU64::new(0),
            detail,
        }
    }

    /// The first complete chunk is available before a worker can take it.
    pub(super) fn identify(&self, kind: u32, words: &[u64]) {
        if self.detail.is_some() || rev5::priority() {
            self.tag.store(shape(kind, words), Relaxed);
        }
    }

    /// Check learned urgency, never a dependency or readiness decision.
    pub(super) fn predicted(&self, frame: u64) -> bool {
        let tag = self.tag.load(Relaxed);
        let value = entry(tag).load(Relaxed);
        value & REPEATED != 0 && recent(value, tag, frame)
    }

    /// 2026-12-15: count distinct jobs that could actually move forward,
    /// including the shadow run where the worker still takes the oldest.
    pub(super) fn nominated(&self) {
        if let Some(detail) = &self.detail
            && !detail.nominated.swap(true, Relaxed)
        {
            NOMINATED.fetch_add(1, Relaxed);
        }
    }

    /// One timestamp per actual enqueue, even if a recording was resumed.
    pub(super) fn queued(&self) {
        if let Some(detail) = &self.detail {
            let at = rev3::micros();
            detail.queued.store(at, Relaxed);
            if detail.first_queue.load(Relaxed) == 0 {
                detail.first_queue.store(at, Relaxed);
            }
        }
    }

    /// Enter one contiguous turn of translation, including inline steals.
    pub(super) fn start(&self, worker: usize) -> Option<Run<'_>> {
        let detail = self.detail.as_deref()?;
        let start = rev3::micros();
        let queued = detail.queued.swap(0, Relaxed);
        if queued != 0 {
            detail
                .queue_us
                .fetch_add(start.saturating_sub(queued), Relaxed);
        }
        if detail.first_start.load(Relaxed) == 0 {
            detail.first_start.store(start, Relaxed);
        }
        detail.last_start.store(start, Relaxed);
        detail.worker.store(worker as u64, Relaxed);
        Some(Run {
            detail,
            start,
            processor: if rev5::trace() && crate::rev7::cpu() { processor() } else { None },
            previous: WAITS.replace(Waits::default()),
        })
    }

    /// 2026-12-15: sampled before done's release, excluding COM cleanup.
    pub(super) fn publish(&self) {
        if self.tag.load(Relaxed) != 0 {
            self.done.store(rev3::micros(), Relaxed);
        }
    }
}

/// 2026-12-15: this thread can be nested in inline translation. Restore
/// its prior counters when the nested turn ends, even on unwind.
#[derive(Default, Copy, Clone)]
struct Waits {
    pso: u64,
    longest: u64,
    key: u64,
    descriptor: u64,
}

thread_local! {
    static WAITS: Cell<Waits> = const {
        Cell::new(Waits { pso: 0, longest: 0, key: 0, descriptor: 0 })
    };
}

/// Driver creation or waiting by the current translator. Retain the key
/// prefix of the longest event, avoiding a log line for every draw.
pub(crate) fn pipeline_wait(key: u64, us: u64) {
    let mut waits = WAITS.get();
    waits.pso = waits.pso.saturating_add(us);
    if us > waits.longest {
        waits.longest = us;
        waits.key = key;
    }
    WAITS.set(waits);
}

/// Time stalled on descriptors while translating this recording.
pub(crate) fn descriptor_wait(us: u64) {
    let mut waits = WAITS.get();
    waits.descriptor = waits.descriptor.saturating_add(us);
    WAITS.set(waits);
}

/// 2026-12-15: a run can finish before the recording if the producer is
/// still appending chunks. End the timer before releasing its scheduled bit.
pub(super) struct Run<'a> {
    processor: Option<u64>,
    detail: &'a Detail,
    start: u64,
    previous: Waits,
}

/// 2026-12-15: Windows charges CPU time in coarse steps, so aggregate
/// over turns. Missing samples and legitimate zero readings are distinct.
fn processor() -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut birth, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: pseudo-handle for this thread and four separate output slots.
    let ok = unsafe { GetThreadTimes(GetCurrentThread(), &mut birth, &mut end, &mut kernel, &mut user) };
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    (ok != 0).then(|| (ticks(kernel) + ticks(user)) / 10)
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        let waits = WAITS.replace(self.previous);
        let d = self.detail;
        if let Some(start) = self.processor && let Some(stop) = processor() {
            d.thread_us.fetch_add(stop.saturating_sub(start), Relaxed);
            d.samples.fetch_add(1, Relaxed);
        }
        d.run_us
            .fetch_add(rev3::micros().saturating_sub(self.start), Relaxed);
        d.pso.fetch_add(waits.pso, Relaxed);
        d.descriptor.fetch_add(waits.descriptor, Relaxed);
        if waits.longest > d.longest.load(Relaxed) {
            d.longest.store(waits.longest, Relaxed);
            d.key.store(waits.key, Relaxed);
        }
    }
}

/// 2026-12-15: per-submission summary. IDs are local trace numbers only.
/// The duration includes time preempted by the OS, not just active CPU time.
#[derive(Copy, Clone, Default)]
struct Event {
    frame: u64,
    id: u64,
    tag: u32,
    worker: usize,
    nominated: bool,
    chunks: u64,
    first_queue: u64,
    first_start: u64,
    last_start: u64,
    demand: u64,
    done: u64,
    ready: u64,
    queue_us: u64,
    run_us: u64,
    thread_us: u64,
    samples: u64,
    sleep_us: u64,
    pso: u64,
    key: u64,
    descriptor: u64,
    predicted: u64,
    largest: u64,
}

/// Only jobs initially observed unfinished in this exact batch are eligible.
/// First use of the closed list by the submission is the demand boundary.
#[derive(Default)]
pub(super) struct Batch {
    event: Event,
    max_score: (bool, u64),
    max_chunks: u64,
    contenders: u32,
    tie: bool,
}

impl Batch {
    /// 2026-12-15: shadow prediction leaves both the pending and ready order intact.
    pub(super) fn begin() -> Option<Self> {
        (rev5::trace() || rev5::predict() || rev5::priority()).then(|| Self {
            event: Event {
                frame: rev5::frame(),
                demand: rev3::micros(),
                ..Event::default()
            },
            ..Self::default()
        })
    }

    /// Predict the last finisher using repeated stalls, then count. Keep the
    /// simple largest-first guess for the same cohort as the counterfactual.
    pub(super) fn consider(&mut self, watch: &Watch, chunks: u64) {
        let Some(detail) = &watch.detail else { return };
        let done = watch.done.load(Relaxed);
        if done != 0 && done < self.event.demand {
            return;
        }
        let score = (watch.predicted(self.event.frame), chunks);
        if self.event.predicted == 0 || score > self.max_score {
            self.max_score = score;
            self.event.predicted = detail.id;
        }
        if self.event.largest == 0 || chunks > self.max_chunks {
            self.max_chunks = chunks;
            self.event.largest = detail.id;
        }
    }

    /// Receive actual completion timestamps in arbitrary retirement order.
    /// A tie at one microsecond resolution cannot establish a unique last job.
    pub(super) fn completed(&mut self, watch: &Watch, chunks: u64) {
        let done = watch.done.load(Relaxed);
        let e = &mut self.event;
        if done < e.demand {
            return;
        }
        self.contenders += 1;
        if done <= e.done {
            self.tie |= done == e.done;
            return;
        }
        self.tie = false;
        e.tag = watch.tag.load(Relaxed);
        e.done = done;
        e.chunks = chunks;
        if let Some(d) = &watch.detail {
            e.id = d.id;
            e.nominated = d.nominated.load(Relaxed);
            e.worker = d.worker.load(Relaxed) as usize;
            e.first_queue = d.first_queue.load(Relaxed);
            e.first_start = d.first_start.load(Relaxed);
            e.last_start = d.last_start.load(Relaxed);
            e.queue_us = d.queue_us.load(Relaxed);
            e.run_us = d.run_us.load(Relaxed);
            e.thread_us = d.thread_us.load(Relaxed);
            e.samples = d.samples.load(Relaxed);
            e.pso = d.pso.load(Relaxed);
            e.key = d.key.load(Relaxed);
            e.descriptor = d.descriptor.load(Relaxed);
        }
    }

    /// Sum only the submitter's actual condition-variable waits for this batch.
    pub(super) fn slept(&mut self, us: u64) {
        self.event.sleep_us = self.event.sleep_us.saturating_add(us);
    }

    /// Publish a numeric record only. All formatting and logs happen at present.
    pub(super) fn finish(self) {
        let mut e = self.event;
        if e.done == 0 || self.tie {
            return;
        }
        let delay = e.done.saturating_sub(e.demand);
        if e.tag != 0 && (MIN_DELAY..=MAX_DELAY).contains(&delay) {
            let slot = entry(e.tag);
            // 2026-12-15: train on the newest value if another queue won the race.
            let _ = slot.fetch_update(Relaxed, Relaxed, |old| Some(trained(old, e.tag, e.frame)));
        }
        if e.id == 0 {
            return;
        }
        e.ready = rev3::micros();
        if self.contenders > 1 {
            CHOICES.fetch_add(1, Relaxed);
            CORRECT.fetch_add(u64::from(e.id == e.predicted), Relaxed);
            LARGEST.fetch_add(u64::from(e.id == e.largest), Relaxed);
        }
        if delay >= MIN_DELAY {
            DELAYED.fetch_add(1, Relaxed);
            STARTED.fetch_add(u64::from(e.last_start < e.demand), Relaxed);
            PICKED_LATE.fetch_add(u64::from(e.nominated), Relaxed);
        }
        if let Ok(mut ring) = LANES[e.worker].try_lock() {
            ring.push(e);
        } else {
            MISSED.fetch_add(1, Relaxed);
        }
    }
}

/// 2026-12-15: keep the worst blocking submission per frame on each closing
/// worker, plus the inline lane. A late small job cannot erase a large stall.
struct Ring([Option<Event>; 4]);

impl Ring {
    /// Replace the previous frame at this slot or a shorter delay.
    fn push(&mut self, e: Event) {
        let i = e.frame as usize % self.0.len();
        if self.0[i].is_none_or(|old| {
            old.frame < e.frame
                || (old.frame == e.frame && old.done - old.demand < e.done - e.demand)
        }) {
            self.0[i] = Some(e);
        }
    }
}

const LANE_COUNT: usize = super::thin::MOST_THREADS + 1;
static LANES: [Mutex<Ring>; LANE_COUNT] = [const { Mutex::new(Ring([None; 4])) }; LANE_COUNT];
static CHOICES: AtomicU64 = AtomicU64::new(0);
static CORRECT: AtomicU64 = AtomicU64::new(0);
static LARGEST: AtomicU64 = AtomicU64::new(0);
static DELAYED: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
static NOMINATED: AtomicU64 = AtomicU64::new(0);
static PICKED_LATE: AtomicU64 = AtomicU64::new(0);
pub(super) static PROMOTED: AtomicU64 = AtomicU64::new(0);

/// 2026-12-15: dump a lead-in and a slow present, outside the queue lock.
/// The ready timestamp is the CPU handoff, before queue cutting or GPU work.
pub(crate) fn finishers(frame: u64, interval_us: u64, capture: bool) {
    if frame != 0 && frame.is_multiple_of(300) {
        // 2026-12-15: optional pin reuse measurements share the existing cadence.
        super::thin::report_pins(frame);
        tracing::info!(
            frame,
            choices = CHOICES.swap(0, Relaxed),
            predicted_last = CORRECT.swap(0, Relaxed),
            largest_last = LARGEST.swap(0, Relaxed),
            delayed = DELAYED.swap(0, Relaxed),
            running_at_demand = STARTED.swap(0, Relaxed),
            promoted = PROMOTED.swap(0, Relaxed),
            nominated = NOMINATED.swap(0, Relaxed),
            delayed_nominated = PICKED_LATE.swap(0, Relaxed),
            missed = MISSED.swap(0, Relaxed),
            "NVIDIA last translator in last 300 presents"
        );
    }
    if !capture {
        return;
    }
    for id in frame.saturating_sub(1)..=frame {
        let event = LANES
            .iter()
            .filter_map(|lane| {
                let ring = lane.try_lock().ok()?;
                ring.0[id as usize % ring.0.len()].filter(|e| e.frame == id)
            })
            .max_by_key(|e| e.done - e.demand);
        if let Some(e) = event {
            tracing::info!(
                frame,
                interval_us,
                job_frame = e.frame,
                job = e.id,
                worker = e.worker,
                shape = e.tag,
                chunks = e.chunks,
                queued = e.first_queue,
                started = e.first_start,
                resumed = e.last_start,
                demanded = e.demand,
                completed = e.done,
                ready = e.ready,
                running = e.last_start < e.demand,
                nominated = e.nominated,
                queue_us = e.queue_us,
                run_us = e.run_us,
                worker_cpu_us = e.thread_us,
                worker_cpu_samples = e.samples,
                sleep_us = e.sleep_us,
                pipeline_us = e.pso,
                pipeline = format_args!("{:016x}", e.key),
                descriptor_us = e.descriptor,
                expected = e.predicted,
                largest = e.largest,
                "NVIDIA last blocking translator (CPU us)"
            );
        }
    }
}

// 2026-12-15: synthetic completion times avoid timing- and hardware-dependent assertions.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_ignore_arguments_and_expire_even_after_a_slot_collision() {
        let tag = shape(1, &[(2 << 16) | 3, 10, 11, 5]);
        assert_eq!(tag, shape(1, &[(2 << 16) | 3, 17, 18, 5]));
        assert_ne!(tag, shape(1, &[(2 << 16) | 3, 10, 11, 4]));
        let once = trained(0, tag, 21);
        assert_eq!(once & REPEATED, 0);
        assert_eq!(trained(once, tag, 21), once);
        let twice = trained(once, tag, 22);
        assert_ne!(twice & REPEATED, 0);
        assert_eq!(trained(twice, tag, 21), twice);
        assert_eq!(trained(twice, tag ^ 1024, 20), twice);
        assert!(recent(twice, tag, 22 + AGE));
        assert!(!recent(twice, tag, 23 + AGE));
        assert_eq!(trained(twice, tag, 23 + AGE) & REPEATED, 0);
        assert_eq!(trained(twice, tag ^ 1024, 23) & REPEATED, 0);
        let wrapped = trained(0, tag, FRAME_MASK);
        assert_ne!(trained(wrapped, tag, FRAME_MASK + 1) & REPEATED, 0);
    }

    #[test]
    fn completion_uses_publication_time_and_excludes_already_finished_lists() {
        let watch = |id, done| Watch {
            done: AtomicU64::new(done),
            tag: AtomicU32::new(0),
            detail: Some(Box::new(Detail {
                id,
                ..Detail::default()
            })),
        };
        let older = watch(1, 49);
        let last = watch(2, 120);
        let largest = watch(3, 115);
        let mut batch = Batch::default();
        batch.event.demand = 50;
        for (r, chunks) in [(&older, 45), (&last, 2), (&largest, 3)] {
            batch.consider(r, chunks);
        }
        for (r, chunks) in [(&last, 2), (&older, 45), (&largest, 3)] {
            batch.completed(r, chunks);
        }
        assert_eq!(batch.contenders, 2);
        assert_eq!((batch.event.id, batch.event.done), (2, 120));
        assert_eq!((batch.event.predicted, batch.event.largest), (3, 3));
        assert!(!batch.tie);
        batch.completed(&watch(4, 120), 4);
        assert!(batch.tie);
        batch.completed(&watch(5, 121), 5);
        assert!(!batch.tie);
        assert_eq!(batch.event.id, 5);
    }

    #[test]
    fn resumed_translation_keeps_its_longest_pipeline_wait_and_excludes_nested_work() {
        let watch = || Watch {
            tag: AtomicU32::new(0),
            done: AtomicU64::new(0),
            detail: Some(Box::default()),
        };
        let outer = watch();
        let inner = watch();
        {
            let _run = outer.start(2);
            pipeline_wait(71, 65);
            {
                let _nested = inner.start(1);
                pipeline_wait(82, 1000);
                descriptor_wait(70);
            }
            descriptor_wait(21);
        }
        {
            let _resumed = outer.start(3);
            pipeline_wait(94, 18);
        }
        let stats = outer.detail.unwrap();
        assert_eq!(stats.key.load(Relaxed), 71);
        assert_eq!(stats.pso.load(Relaxed), 83);
        assert_eq!(stats.descriptor.load(Relaxed), 21);
        assert_eq!(stats.worker.load(Relaxed), 3);
        assert_eq!(inner.detail.unwrap().pso.load(Relaxed), 1000);
    }

    #[test]
    fn a_late_short_submission_cannot_erase_the_frame_stall() {
        let mut ring = Ring([None; 4]);
        let event = |frame, demand, done| Event {
            frame,
            demand,
            done,
            ..Event::default()
        };
        ring.push(event(1, 80, 110));
        ring.push(event(1, 150, 158));
        assert_eq!(ring.0[1].unwrap().done, 110);
        ring.push(event(5, 190, 195));
        ring.push(event(1, 200, 300));
        assert_eq!(ring.0[1].unwrap().done, 195);
    }
}
