//! One FIFO for every save operation: the synchronous ones (reads,
//! deletions, enumeration, quota, synchronous submits) and the commits the
//! save worker runs (`MUD_SAVE_WORKER`). Each takes a ticket and runs when
//! every earlier ticket is done, so a read or a deletion issued after a
//! submit always sees that submit's files. The mutex guards admission and
//! turn changes only, never disk I/O.
//!
//! Ported 2026-12-13 from vodka (GPL-3.0), crates/larp-hle/src/modules/
//! xgamesave/order.rs (CHANGELOG 0.7.0: "Write saves on a separate worker so
//! the game can keep rendering during disk writes. Save operations stay in
//! order and report success only after the files are committed."), adapted
//! to this engine's XAsync: a drainer thread of our own, and completion
//! routines handed to a delivery step instead of vodka's background tasks.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::HRESULT;

/// Work that may run title code (a completion routine): never run by the
/// drainer itself, which a routine waiting for a later save would stall.
pub(super) type Deliver = Box<dyn FnOnce() + Send>;
/// A commit: runs in its turn, publishes its status, and returns any
/// routine still to run.
type Job = Box<dyn FnOnce(Turn<'_>) -> Option<Deliver> + Send>;

struct Queued {
    ticket: u64,
    run: Job,
}

#[derive(Default)]
struct State {
    /// Tickets handed out, and tickets done.
    issued: u64,
    finished: u64,
    /// The ticket after the last accepted background commit.
    last_save: u64,
    /// Set by the first shutdown: admission to the worker is sealed and
    /// every exit path shares this one deadline.
    deadline: Option<Instant>,
    pending: VecDeque<Queued>,
    /// A drainer runs (or is being started); it retires atomically with
    /// finding `pending` empty.
    draining: bool,
}

/// What [`Order::schedule`] did with a commit.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Scheduled {
    /// Accepted: a ticket is issued, the drainer will run it.
    Queued,
    /// The registration failed with this code; nothing was queued.
    Refused(HRESULT),
    /// Shutdown sealed the worker; nothing was registered or queued, the
    /// caller runs the operation synchronously.
    Sealed,
}

pub(super) struct Order {
    state: Mutex<State>,
    changed: Condvar,
    /// Starts a drainer for the order; false if none could start (the
    /// caller then drains). Tests count or refuse launches.
    launch: fn(Arc<Order>) -> bool,
    /// Hands a completion routine on, off the drainer.
    deliver: fn(Deliver),
}

impl Default for Order {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            launch: launch_thread,
            deliver: deliver_in_order,
        }
    }
}

fn launch_thread(order: Arc<Order>) -> bool {
    std::thread::Builder::new()
        .name("mudskipper save worker".into())
        .spawn(move || order.drain())
        .is_ok()
}

/// Completion routines run one after another, in the order their saves
/// were published, on one thread of their own (started on first use). A
/// routine may wait for a later save: its status is published by the
/// drainer, not here. Without that thread, the routine runs at once.
fn deliver_in_order(work: Deliver) {
    use std::sync::mpsc::{Sender, channel};
    static SEND: Mutex<Option<Sender<Deliver>>> = Mutex::new(None);
    let refused = {
        let mut send = SEND.lock().unwrap_or_else(|e| e.into_inner());
        if send.is_none() {
            let (tx, rx) = channel::<Deliver>();
            let started = std::thread::Builder::new()
                .name("mudskipper save callbacks".into())
                .spawn(move || rx.into_iter().for_each(|work| work()));
            if started.is_ok() {
                *send = Some(tx);
            }
        }
        match send.as_ref() {
            Some(tx) => tx.send(work).err().map(|e| e.0),
            None => Some(work),
        }
    };
    // Outside the lock: the routine may submit again.
    if let Some(work) = refused {
        work();
    }
}

/// The right to touch the saves on disk, until dropped. Turns go in ticket
/// order.
pub(super) struct Turn<'a>(&'a Order);

impl Order {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait(&self, ticket: u64) -> Turn<'_> {
        let _ready = self
            .changed
            .wait_while(self.lock(), |s| s.finished != ticket)
            .unwrap_or_else(|e| e.into_inner());
        Turn(self)
    }

    /// A synchronous operation: behind every save accepted so far.
    pub(super) fn enter(&self) -> Turn<'_> {
        let ticket = {
            let mut state = self.lock();
            state.issued += 1;
            state.issued - 1
        };
        self.wait(ticket)
    }

    /// Accepts a background commit. `register` runs under the ticket lock:
    /// once it has made the title's call pending, a cancellation may run a
    /// routine that reads or deletes the container, and that routine's
    /// ticket must come after this commit's. It must only register the
    /// call, never complete one.
    pub(super) fn schedule(
        self: &Arc<Self>,
        register: impl FnOnce() -> HRESULT,
        job: impl FnOnce(Turn<'_>) -> Option<Deliver> + Send + 'static,
    ) -> Scheduled {
        let launch = {
            let mut state = self.lock();
            if state.deadline.is_some() {
                return Scheduled::Sealed;
            }
            let hr = register();
            if hr < 0 {
                return Scheduled::Refused(hr);
            }
            let ticket = state.issued;
            state.issued += 1;
            state.last_save = state.issued;
            state.pending.push_back(Queued {
                ticket,
                run: Box::new(job),
            });
            !std::mem::replace(&mut state.draining, true)
        };
        if launch && !(self.launch)(self.clone()) {
            // No thread to spare: drain here, as the synchronous path would.
            tracing::warn!(
                "game save: no save worker thread; this update is written on the calling thread"
            );
            self.drain();
        }
        Scheduled::Queued
    }

    fn drain(&self) {
        loop {
            let job = {
                let mut state = self.lock();
                match state.pending.pop_front() {
                    Some(job) => job,
                    None => {
                        // Retire atomically with the empty check: the next
                        // submission starts a new drainer.
                        state.draining = false;
                        return;
                    }
                }
            };
            let turn = self.wait(job.ticket);
            let run = std::panic::AssertUnwindSafe(move || (job.run)(turn));
            match std::panic::catch_unwind(run) {
                Ok(Some(work)) => (self.deliver)(work),
                Ok(None) => {}
                // The turn was dropped on the way out; keep draining.
                Err(_) => tracing::error!("game save: a save worker job panicked"),
            }
        }
    }

    /// Seals admission to the worker and waits, up to `grace` from the
    /// first call (later calls share that deadline), for every commit
    /// accepted so far. True if they all finished.
    pub(super) fn shutdown(&self, grace: Duration) -> bool {
        let mut state = self.lock();
        let deadline = *state.deadline.get_or_insert_with(|| Instant::now() + grace);
        let through = state.last_save;
        let (state, _) = self
            .changed
            .wait_timeout_while(
                state,
                deadline.saturating_duration_since(Instant::now()),
                |s| s.finished < through,
            )
            .unwrap_or_else(|e| e.into_inner());
        state.finished >= through
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.lock().finished += 1;
        self.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;
    use crate::modules::xgameruntime::S_OK;

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn now(work: Deliver) {
        work();
    }

    #[test]
    fn synchronous_operations_take_turns_in_ticket_order() {
        let order = Arc::new(Order::default());
        let first = order.enter();
        let (send, received) = mpsc::channel();
        let mut threads = Vec::new();
        for i in 0..8 {
            // Issue the tickets in order, then let the threads race.
            let ticket = {
                let mut state = order.lock();
                state.issued += 1;
                state.issued - 1
            };
            let order = order.clone();
            let send = send.clone();
            threads.push(std::thread::spawn(move || {
                let _turn = order.wait(ticket);
                send.send(i).unwrap();
            }));
        }
        assert!(received.recv_timeout(Duration::from_millis(50)).is_err());
        drop(first);
        for i in 0..8 {
            assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), i);
        }
        threads.into_iter().for_each(|t| t.join().unwrap());
    }

    #[test]
    fn a_failed_registration_issues_no_ticket() {
        let order = Arc::new(Order::default());
        let hr = order.schedule(|| -1, |_| unreachable!());
        assert_eq!(hr, Scheduled::Refused(-1));
        assert_eq!(order.lock().issued, 0);
        let _reader = order.enter();
        assert!(order.shutdown(Duration::ZERO));
    }

    /// One drainer takes a whole backlog in order, every commit after the
    /// earlier operation's turn, every routine after its commit.
    #[test]
    fn one_drainer_runs_a_backlog_in_order() {
        const COUNT: usize = 256;
        static LAUNCHES: AtomicUsize = AtomicUsize::new(0);
        let order = Arc::new(Order {
            launch: |order| {
                LAUNCHES.fetch_add(1, Ordering::Relaxed);
                launch_thread(order)
            },
            deliver: now,
            ..Order::default()
        });
        let prior = order.enter();
        let (writes, written) = mpsc::channel();
        let (send, received) = mpsc::channel();
        for i in 0..COUNT {
            let writes = writes.clone();
            let send = send.clone();
            let scheduled = order.schedule(
                || S_OK,
                move |_turn| {
                    writes.send(i).unwrap();
                    Some(Box::new(move || send.send(i).unwrap()))
                },
            );
            assert_eq!(scheduled, Scheduled::Queued);
        }
        assert_eq!(LAUNCHES.load(Ordering::Relaxed), 1);
        assert!(written.recv_timeout(Duration::from_millis(50)).is_err());
        drop(prior);
        for i in 0..COUNT {
            assert_eq!(written.recv_timeout(TIMEOUT).unwrap(), i);
            assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), i);
        }
        assert!(order.shutdown(TIMEOUT));
        // The drainer retires once the backlog is empty.
        let deadline = Instant::now() + TIMEOUT;
        while order.lock().draining {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    /// With no thread for the worker, the caller drains: the commit has run
    /// when the submit returns, still behind every earlier ticket.
    #[test]
    fn a_refused_launch_drains_on_the_caller() {
        let order = Arc::new(Order {
            launch: |_| false,
            deliver: now,
            ..Order::default()
        });
        let (send, received) = mpsc::channel();
        let scheduled = order.schedule(
            || S_OK,
            move |_turn| {
                send.send("committed").unwrap();
                None
            },
        );
        assert_eq!(scheduled, Scheduled::Queued);
        assert_eq!(received.try_recv().unwrap(), "committed");
        assert!(!order.lock().draining);
        assert!(order.shutdown(Duration::ZERO));
    }

    /// A panicking commit gives its turn back and the worker goes on.
    #[test]
    fn a_panicking_commit_does_not_stop_the_worker() {
        let order = Arc::new(Order {
            deliver: now,
            ..Order::default()
        });
        let prior = order.enter();
        order.schedule(|| S_OK, |_turn| panic!("test panic in a save job"));
        let (send, received) = mpsc::channel();
        order.schedule(
            || S_OK,
            move |_turn| {
                send.send(()).unwrap();
                None
            },
        );
        drop(prior);
        received.recv_timeout(TIMEOUT).unwrap();
        assert!(order.shutdown(TIMEOUT));
    }

    #[test]
    fn shutdown_waits_for_accepted_commits_then_seals_the_worker() {
        let order = Arc::new(Order::default());
        let prior = order.enter();
        let (send, received) = mpsc::channel();
        order.schedule(
            || S_OK,
            move |_turn| {
                send.send(()).unwrap();
                None
            },
        );
        let closing = order.clone();
        let shutdown = std::thread::spawn(move || closing.shutdown(TIMEOUT));
        let deadline = Instant::now() + TIMEOUT;
        while order.lock().deadline.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        // Sealed: a later commit is neither registered nor queued.
        let scheduled = order.schedule(|| unreachable!(), |_| unreachable!());
        assert_eq!(scheduled, Scheduled::Sealed);
        drop(prior);
        received.recv_timeout(TIMEOUT).unwrap();
        assert!(shutdown.join().unwrap());
        // A later synchronous operation still runs.
        let _reader = order.enter();
        assert!(order.shutdown(Duration::ZERO));
    }

    #[test]
    fn a_stalled_commit_cannot_extend_the_shared_shutdown_deadline() {
        let order = Arc::new(Order::default());
        let (started, running) = mpsc::channel();
        let (release, wait) = mpsc::channel::<()>();
        order.schedule(
            || S_OK,
            move |_turn| {
                started.send(()).unwrap();
                wait.recv_timeout(TIMEOUT).unwrap();
                None
            },
        );
        running.recv_timeout(TIMEOUT).unwrap();
        let first = order.shutdown(Duration::from_millis(20));
        let again = order.shutdown(TIMEOUT);
        assert_eq!((first, again), (false, false));
        release.send(()).unwrap();
        assert!(
            order.shutdown(Duration::ZERO) || {
                // The drainer may still be dropping the turn.
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    let state = order.lock();
                    if state.finished >= state.last_save {
                        break true;
                    }
                    drop(state);
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
            }
        );
    }
}
