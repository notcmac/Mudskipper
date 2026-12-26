//! sc-barriers-22 (AMD speed plan, cache-async lane): one delay timer for the task queues'
//! delayed submits, instead of a new thread per delay. Only on an AMD card (0x1002) with
//! `CMAC_AMD_XASYNC_TIMER` set (`cmac_gpu::amd_speed::cache_async::xasync_timer`); off by default,
//! and on every other card each delayed submit still gets its own thread, as before.
//!
//! On:
//! - a delayed submit to a manual, serialized or thread-pool port goes into one deadline heap
//!   ([`add`]). One timer thread ("xasync: delay timer", started at the first delay) sleeps to
//!   the earliest deadline, then delivers each task that is due to its port, in deadline order
//!   (submit order between equal deadlines), exactly as the delay's own thread did: a task whose
//!   queue was terminated runs as canceled, a refused delivery runs as canceled.
//! - an immediate port's delayed task still gets its own thread: its callback runs inside the
//!   delivery, so it must not hold up the other delays.
//! - `XTaskQueueTerminate` takes its queue's waiting tasks out of the heap ([`take_for`]) and runs
//!   them as canceled with the rest of the queue's pending work, so a long delay does not hold the
//!   terminate up (wait = true still returns only after they ran).
//! - a queue's monitor callbacks for a delayed task run on the timer thread (before: on the
//!   delay's thread).
//!
//! Off, the heap stays empty and the timer thread never starts: [`take_for`] finds nothing at
//! once.

use std::cmp::Ordering as CmpOrdering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once};
use std::time::Instant;

use super::{Queue, QueueAccounting, ScheduledTask, lock};

/// One waiting delayed task.
struct Entry {
    deadline: Instant,
    seq: u64,
    queue: Arc<Queue>,
    port: u32,
    task: ScheduledTask,
}

impl Entry {
    /// The heap's order: the earliest deadline on top, then the earliest submit.
    fn key(&self) -> std::cmp::Reverse<(Instant, u64)> {
        std::cmp::Reverse((self.deadline, self.seq))
    }
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}
impl Ord for Entry {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.key().cmp(&other.key())
    }
}

struct Timer {
    heap: Mutex<BinaryHeap<Entry>>,
    wake: Condvar,
}

static TIMER: Timer = Timer { heap: Mutex::new(BinaryHeap::new()), wake: Condvar::new() };
static STARTED: Once = Once::new();
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Puts `task` on the timer, to be delivered to `queue`'s `port` at `deadline`. `Ok(true)` when
/// this call started the timer thread. `Err(task)` when the queue was terminated already (the
/// caller runs it as canceled, as the delay's own thread did at once).
pub(super) fn add(queue: Arc<Queue>, port: u32, deadline: Instant, task: ScheduledTask) -> Result<bool, ScheduledTask> {
    {
        let mut heap = lock(&TIMER.heap);
        // Under the heap's lock: a terminate that set the flag after this check finds the entry
        // in `take_for`, one that set it before is seen here.
        if task.is_canceled() {
            return Err(task);
        }
        let first = heap.peek().is_none_or(|e| deadline < e.deadline);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        heap.push(Entry { deadline, seq, queue, port, task });
        if first {
            TIMER.wake.notify_one();
        }
    }
    let mut started = false;
    STARTED.call_once(|| {
        started = true;
        std::thread::spawn(run);
    });
    Ok(started)
}

/// The waiting tasks of the queue behind `accounting`, taken off the timer (at its terminate).
/// Nothing, at once, when the timer never ran.
pub(super) fn take_for(accounting: &Arc<QueueAccounting>) -> Vec<ScheduledTask> {
    if !STARTED.is_completed() {
        return Vec::new();
    }
    let taken: Vec<Entry> = {
        let mut heap = lock(&TIMER.heap);
        let (taken, kept): (Vec<Entry>, Vec<Entry>) =
            std::mem::take(&mut *heap).into_vec().into_iter().partition(|e| e.task.belongs_to(accounting));
        *heap = BinaryHeap::from(kept);
        TIMER.wake.notify_one();
        taken
    };
    // Each entry's queue reference is dropped here, outside the heap's lock.
    taken.into_iter().map(|e| e.task).collect()
}

/// Whether the timer holds a task of the queue behind `accounting`.
#[cfg(test)]
pub(super) fn holds(accounting: &Arc<QueueAccounting>) -> bool {
    lock(&TIMER.heap).iter().any(|e| e.task.belongs_to(accounting))
}

/// The timer thread: sleeps to the earliest deadline and delivers what is due.
fn run() {
    cmac_tracy::thread_name("xasync: delay timer");
    // (It delivers: the title's monitor callbacks.)
    super::super::placement::title_thread();
    let mut heap = lock(&TIMER.heap);
    loop {
        let now = Instant::now();
        let next = heap.peek().map(|e| e.deadline);
        match next {
            None => heap = TIMER.wake.wait(heap).unwrap_or_else(|e| e.into_inner()),
            Some(deadline) if deadline > now => {
                heap = TIMER.wake.wait_timeout(heap, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
            }
            Some(_) => {
                let mut due = Vec::new();
                while heap.peek().is_some_and(|e| e.deadline <= now) {
                    due.extend(heap.pop());
                }
                drop(heap);
                for e in due {
                    fire(e);
                }
                heap = lock(&TIMER.heap);
            }
        }
    }
}

/// One due task, as the delay's own thread ended: canceled if its queue was terminated, else
/// delivered to its port (canceled if the port refuses it).
fn fire(e: Entry) {
    let Entry { queue, port, task, .. } = e;
    if task.is_canceled() {
        task.run(true);
    } else if let Err(task) = queue.deliver(port, task) {
        task.run(true);
    }
}
