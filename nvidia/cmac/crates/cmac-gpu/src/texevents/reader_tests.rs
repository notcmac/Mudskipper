//! The order of the texture threads' and the drains' reads, and the bytes
//! they count: the tests of vodka (skuza-oss/vodka, v0.9.0,
//! crates/larp-gpu/src/texevents.rs `registry_tests`, GPL-3.0-or-later)
//! 949b759, ab92a48, 9606f07, 3245c5d and 0c08d94, 2026-12-22.
use super::*;

/// A texture described and never made: no card is asked.
fn for_test(_: usize) -> Arc<Hosted> {
    let key = [3, 0, 0, 0, 64, 0, 64, 0x10001, 28, 1, 0, 1, 0, 0];
    Arc::new(Hosted::described(&make_shape(&key, 0, true).unwrap(), 0).expect("a texture's description"))
}

/// The queue and the registry are the process's.
fn run_isolated(test: &str) -> bool {
    crate::pager::alone::run(test, &[])
}
/// `CMAC_LATE_READ_UNDO` is on in these tests, as in a player's run.
#[test]
fn a_dropped_read_cuts_no_upload_memory() {
    let q = Queue::default();
    let full = Queue { bytes: BOUND, ..Queue::default() };
    let late = queued_texture(&for_test(0), 1, 0, ReadBy::Either);
    for state in [Bytes::Cancelled, Bytes::Dropped] {
        *late.state() = state;
        assert!(!q.may_upload(&late, false, 1) && !q.may_upload(&late, true, 1));
    }
    *late.state() = Bytes::Reading;
    assert!(q.may_upload(&late, false, BOUND + 1), "one over the bound goes when nothing waits");
    assert!(!full.may_upload(&late, false, 1) && full.may_upload(&late, true, 1));
}
#[test]
fn texture_shards_read_in_address_order_even_with_collisions() {
    let key = [3, 0, 0, 0, 64, 0, 64, 0x10001, 28, 1, 0, 1, 0, 0];
    let shape = Arc::new(make_shape(&key, 0, true).unwrap());
    let hosted = for_test(0);
    let shards = [Arc::new(Shard::default()), Arc::new(Shard::default())];
    let (a, b, c) = (0x1000_0000, 0x1001_0000, 0x1006_0000);
    let events = [a, b, c, a, b, a]
        .map(|address| Late::new(hosted.clone(), shape.clone(), address, ReadBy::Either));
    let mut queue = Queue::default();
    for late in &events {
        queue.enqueue(late.clone(), 0, &shards);
    }
    assert_eq!(queue.uploads.len(), events.len());
    for (pending, event) in queue.uploads.iter().zip(&events) {
        assert!(Arc::ptr_eq(&pending.late, event));
    }
    // Drain the second shard first. Same-address events and collisions
    // both retain their original order, independently of the first.
    for (index, expected) in [(1, &[0, 2, 3, 5][..]), (0, &[1, 4][..])] {
        assert_eq!(lock(&shards[index].waiting).len(), expected.len());
        for &i in expected {
            assert!(Arc::ptr_eq(&shards[index].pop(), &events[i]));
        }
    }
}

#[test]
fn texture_queue_keeps_drain_fallback_for_empty_and_partial_pools() {
    let key = [3, 0, 0, 0, 64, 0, 64, 0x10001, 28, 1, 0, 1, 0, 0];
    let shape = Arc::new(make_shape(&key, 0, true).unwrap());
    for count in [0, 3] {
        let shards: Vec<_> = (0..count).map(|_| Arc::new(Shard::default())).collect();
        let mut queue = Queue::default();
        let hosted = for_test(0);
        for i in 0..16 {
            let address = 0x1000_0000 + i * 0x1_0000;
            let late = Late::new(hosted.clone(), shape.clone(), address, ReadBy::Either);
            queue.enqueue(late, 0, &shards);
        }
        assert_eq!(hosted.queued.load(Relaxed), 16);
        assert_eq!(queue.uploads.len(), 16);
        for pending in queue.uploads {
            let late = pending.late;
            if count != 0 {
                let shard = &shards[shard_index(late.address, count)];
                assert!(!lock(&shard.waiting).is_empty());
                assert!(Arc::ptr_eq(&shard.pop(), &late));
            }
            late.read_with(true, |_| Bytes::Read(None, 0));
            assert!(matches!(*late.state(), Bytes::Read(..)));
        }
        assert!(shards.iter().all(|s| lock(&s.waiting).is_empty()));
    }
}

#[test]
fn texture_worker_panic_hands_back_to_drain_and_cancelled_read_is_discarded() {
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(5);
    let key = [3, 0, 0, 0, 64, 0, 64, 0x10001, 28, 1, 0, 1, 0, 0];
    let shape = Arc::new(make_shape(&key, 0, true).unwrap());
    for cancel in [false, true] {
        let hosted = for_test(0);
        let late = Late::new(hosted, shape.clone(), 0x1000, ReadBy::Either);
        let event = late.clone();
        let (started, reading) = sync_channel(1);
        let (resume, go) = sync_channel(1);
        let (done, finished) = sync_channel(1);
        let worker = std::thread::spawn(move || {
            event.read_with(false, |_| {
                started.send(()).unwrap();
                go.recv_timeout(LIMIT).unwrap();
                if !cancel {
                    panic!("simulated reader failure");
                }
                Bytes::Read(None, 0)
            });
            done.send(()).unwrap();
        });
        reading.recv_timeout(LIMIT).unwrap();
        assert!(matches!(*late.state(), Bytes::Reading));
        if cancel {
            *late.state() = Bytes::Cancelled;
        }
        resume.send(()).unwrap();
        if !cancel {
            let (state, _) = late
                .settled
                .wait_timeout_while(late.state(), LIMIT, |s| matches!(s, Bytes::Reading))
                .unwrap();
            assert!(matches!(*state, Bytes::Waiting));
            drop(state);
            late.read_with(true, |_| Bytes::Read(None, 0));
        }
        finished.recv_timeout(LIMIT).unwrap();
        worker.join().unwrap();
        assert!(matches!(
            (cancel, &*late.state()),
            (true, Bytes::Dropped) | (false, Bytes::Read(..))
        ));
    }
}

#[test]
fn ours_blocks_same_address_placed_until_the_drain_publishes() {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(5);
    let key = [3, 0, 0, 0, 64, 0, 64, 0x70001, 28, 1, 0, 1, 0, 0];
    let hosted = for_test(0);
    let event = |level, read_by| {
        Late::new(hosted.clone(), Arc::new(make_shape(&key, level, true).unwrap()), 0x1000, read_by)
    };
    let mut queue = Queue::default();
    let shards = [Arc::new(Shard::default())];
    queue.enqueue(event(2, ReadBy::DrainOnly), 0, &shards); // ours
    queue.enqueue(event(1, ReadBy::Either), 0, &shards); // placed
    let ours = &queue.uploads[0].late;
    let placed = &queue.uploads[1].late;
    assert_eq!(lock(&shards[0].waiting).len(), 2);

    let (arrived, started) = mpsc::sync_channel(0);
    let (published, result) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        for i in 0..2 {
            let late = shards[0].pop();
            if i == 0 {
                arrived.send(()).unwrap();
            }
            late.read_with(false, |_| {
                published.send(late.hosted.read_for_copy(late.address, &late.shape, 0)).unwrap();
                Bytes::Read(None, 0)
            });
        }
    });
    started.recv_timeout(LIMIT).unwrap();
    assert_eq!(result.recv_timeout(Duration::from_millis(50)), Err(RecvTimeoutError::Timeout));
    assert!(matches!(*ours.state(), Bytes::Waiting));
    ours.read_with(true, |_| {
        assert!(matches!(*placed.state(), Bytes::Waiting));
        assert_eq!(hosted.read_for_copy(ours.address, &ours.shape, 0), NEVER_READ);
        Bytes::Read(None, 0)
    });
    assert_eq!(result.recv_timeout(LIMIT).unwrap(), 2);
    worker.join().unwrap();
    assert_eq!(hosted.present.load(Relaxed), 1);
}

fn queued_texture(hosted: &Arc<Hosted>, address: u64, level: u32, read_by: ReadBy) -> Arc<Late> {
    let key = [3, 0, 0, 0, 64, 0, 64, 0x70001, 28, 1, 0, 1, 0, 0];
    let shape = Arc::new(make_shape(&key, level, true).unwrap());
    Late::new(hosted.clone(), shape, address, read_by)
}

fn budget_event(address: u64) -> Arc<Late> {
    let late = queued_texture(&for_test(0), address, 0, ReadBy::Either);
    with_queue(|q| q.enqueue(late.clone(), 0, &[]));
    late
}

#[test]
fn cancelled_worker_refunds_once_before_or_during_publication() {
    if run_isolated(
        "texevents::reader_tests::cancelled_worker_refunds_once_before_or_during_publication",
    ) {
        return;
    }
    // A published read remains charged until its own release. Its bytes
    // also make a second refund of a cancelled read observable.
    let kept = budget_event(1);
    kept.read_with(false, |charge| {
        *charge = Some(with_queue(|q| q.charge(128)));
        Bytes::Read(None, 0)
    });
    assert!(matches!(*kept.state(), Bytes::Read(None, 128)));
    for (address, result) in [(2, Bytes::Dropped), (3, Bytes::Read(None, 0))] {
        let late = budget_event(address);
        late.read_with(false, |charge| {
            *charge = Some(with_queue(|q| {
                assert!(q.may_upload(&late, false, BOUND - 128));
                assert!(!q.may_upload(&late, false, BOUND - 127));
                q.charge(64)
            }));
            release(address, 1, RELEASES);
            assert!(matches!(*late.state(), Bytes::Cancelled));
            with_queue(|q| {
                assert_eq!(q.bytes, 192);
                assert!(!q.may_upload(&late, false, 1));
                assert!(!q.may_upload(&late, true, 1));
            });
            result
        });
        assert!(matches!(*late.state(), Bytes::Dropped));
        release(address, 1, RELEASES);
        assert_eq!(with_queue(|q| q.bytes), 128);
    }
    release(1, 1, RELEASES);
    assert_eq!(with_queue(|q| q.bytes), 0);
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "upload refund exceeds the queued bytes"))]
fn excessive_refund_asserts_in_debug_and_saturates_in_release() {
    let mut queue = Queue::default();
    let charge = queue.charge(64);
    queue.bytes = 32;
    queue.refund(charge);
    assert_eq!(queue.bytes, 0);
}

#[test]
fn worker_refund_cannot_debit_the_next_drain_generation() {
    if run_isolated(
        "texevents::reader_tests::worker_refund_cannot_debit_the_next_drain_generation",
    ) {
        return;
    }
    let late = budget_event(1);
    late.read_with(false, |charge| {
        *charge = Some(with_queue(|q| q.charge(64)));
        release(1, 1, RELEASES);
        // take normally waits for Cancelled. Force the budget rollover
        // here to exercise the epoch guard even if that ordering changes.
        with_queue(|q| q.taken());
        budget_event(2).read_with(false, |next| {
            *next = Some(with_queue(|q| q.charge(128)));
            Bytes::Read(None, 0)
        });
        Bytes::Dropped
    });
    assert_eq!(with_queue(|q| q.bytes), 128);
    let epoch = with_queue(|q| q.epoch);
    assert_eq!(take().unwrap().uploads.len(), 2);
    assert_eq!(with_queue(|q| (q.bytes, q.epoch)), (0, epoch + 1));
}

#[test]
fn panicking_deferred_worker_refunds_before_retry_or_cancellation() {
    if run_isolated(
        "texevents::reader_tests::panicking_deferred_worker_refunds_before_retry_or_cancellation",
    ) {
        return;
    }
    let shard = Arc::new(Shard::default());
    for cancel in [false, true] {
        let late = budget_event(1);
        let done = late.read_turn(ReadTurn::Defer(&shard), |charge| {
            *charge = Some(with_queue(|q| q.charge(BOUND)));
            if cancel {
                release(1, 1, RELEASES);
            }
            panic!("failure after cutting the upload");
        });
        assert_eq!(done, cancel);
        assert_eq!(with_queue(|q| q.bytes), 0);
        if cancel {
            assert!(matches!(*late.state(), Bytes::Dropped));
        } else {
            assert!(matches!(*late.state(), Bytes::Waiting));
            late.read_with(true, |_| Bytes::Read(None, 0));
            assert!(matches!(*late.state(), Bytes::Read(None, 0)));
        }
    }
}

#[test]
fn drain_timeout_reports_once_off_lock_and_still_requires_reader_completion() {
    use std::sync::mpsc;
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(5);
    for cancelled in [false, true] {
        let late = queued_texture(&for_test(0), 1, 0, ReadBy::Either);
        *late.state() = if cancelled { Bytes::Cancelled } else { Bytes::Reading };
        let worker = late.clone();
        let (tx, rx) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let state = worker.wait_for_worker(worker.state(), Duration::ZERO, |flag| {
                assert!(worker.state.try_lock().is_ok());
                tx.send(flag).unwrap();
            });
            done.send(matches!(*state, Bytes::Dropped)).unwrap();
        });
        assert_eq!(rx.recv_timeout(LIMIT).unwrap(), cancelled);
        assert!(finished.try_recv().is_err());
        let mut state = late.state();
        assert!(matches!(*state, Bytes::Reading | Bytes::Cancelled));
        *state = Bytes::Dropped;
        drop(state);
        late.settled.notify_all();
        assert!(finished.recv_timeout(LIMIT).unwrap());
        waiter.join().unwrap();
        assert!(rx.try_recv().is_err());
        let state = late.wait_for_worker(late.state(), Duration::ZERO, |_| unreachable!());
        assert!(matches!(*state, Bytes::Dropped));
    }
}

#[test]
fn drain_observes_completion_during_wait_reporting_without_another_wake() {
    let late = queued_texture(&for_test(0), 1, 0, ReadBy::Either);
    *late.state() = Bytes::Reading;
    let state = late.wait_for_worker(late.state(), std::time::Duration::ZERO, |_| {
        *late.state() = Bytes::Read(None, 0);
        late.settled.notify_all();
    });
    assert!(matches!(*state, Bytes::Read(..)));
}

#[test]
fn deferred_reads_keep_address_order_and_drain_in_submission_order() {
    use std::sync::mpsc;
    use std::time::Duration;

    if run_isolated(
        "texevents::reader_tests::deferred_reads_keep_address_order_and_drain_in_submission_order",
    ) {
        return;
    }
    const LIMIT: Duration = Duration::from_secs(5);
    let shard = Arc::new(Shard::default());
    let [a, b, c] = [0, 1, 2].map(for_test);
    let events = [
        queued_texture(&a, 0x1000, 2, ReadBy::DrainOnly),
        queued_texture(&a, 0x1000, 1, ReadBy::Either),
        queued_texture(&a, 0x1000, 0, ReadBy::Either),
        queued_texture(&b, 0x2000, 2, ReadBy::Either),
        queued_texture(&b, 0x2000, 1, ReadBy::Either),
        queued_texture(&c, 0x3000, 0, ReadBy::Either),
    ];
    with_queue(|q| {
        for event in &events {
            q.enqueue(event.clone(), 0, std::slice::from_ref(&shard));
        }
    });
    let (tx, rx) = mpsc::channel();
    let (go, resume) = mpsc::channel();
    let reader = shard.clone();
    let worker = std::thread::spawn(move || {
        reader.run_deferred(|late, _| {
            if (late.address, late.shape.base) == (0x2000, 2) {
                return Bytes::Waiting; // Over BOUND, must wait for the drain.
            }
            let prev = late.hosted.read_for_copy(late.address, &late.shape, 0);
            tx.send((late.address, late.shape.base, prev)).unwrap();
            if (late.address, late.shape.base) == (0x1000, 1) {
                resume.recv_timeout(LIMIT).unwrap();
            }
            Bytes::Read(None, 0)
        });
    });
    // The sentinel proves both blocked heads and their followers were
    // encountered, with no timing assumption about worker scheduling.
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), (0x3000, 0, NEVER_READ));
    for event in &events[..5] {
        assert!(matches!(*event.state(), Bytes::Waiting));
    }
    events[0].read_with(true, |_| {
        assert_eq!(a.read_for_copy(0x1000, &events[0].shape, 0), NEVER_READ);
        Bytes::Read(None, 0)
    });
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), (0x1000, 1, 2));
    // A second external wake while the first address is resuming
    // must survive even if no further reads arrive.
    events[3].read_with(true, |_| {
        assert_eq!(b.read_for_copy(0x2000, &events[3].shape, 0), NEVER_READ);
        Bytes::Read(None, 0)
    });
    go.send(()).unwrap();
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), (0x1000, 0, 1));
    assert_eq!(rx.recv_timeout(LIMIT).unwrap(), (0x2000, 1, 2));
    lock(&shard.waiting).push_back(ShardWork::Stop);
    shard.ready.notify_one();
    worker.join().unwrap();
    assert!(events.iter().all(|event| matches!(*event.state(), Bytes::Read(..))));
    assert_eq!(a.queued.load(Relaxed), 3);
    let drained = take().unwrap();
    assert_eq!(drained.uploads.len(), events.len());
    for (upload, event) in drained.uploads.iter().zip(&events) {
        assert!(Arc::ptr_eq(&upload.hosted, &event.hosted));
        assert_eq!(upload.hosted.queued.load(Relaxed), 0);
        assert_eq!(upload.hosted.sent.load(Relaxed), 0);
        assert!(!upload.hosted.ready.load(Relaxed));
        assert!(matches!(*event.state(), Bytes::Dropped));
    }
    assert!(take().is_none());
    assert!(lock(&shard.waiting).is_empty());
}

#[test]
fn only_external_settlement_wakes_a_blocked_head_once() {
    let shard = Arc::new(Shard::default());
    let hosted = for_test(0);
    let event = |address| queued_texture(&hosted, address, 0, ReadBy::Either);
    let head = event(1);
    assert!(!head.read_turn(ReadTurn::Defer(&shard), |_| Bytes::Waiting));
    for address in 2..=257 {
        let other = event(address);
        assert!(other.read_turn(ReadTurn::Defer(&shard), |_| Bytes::Read(None, 0)));
        assert!(other.deferred.get().is_none());
        assert_eq!(other.discard(), Some(0));
    }
    assert!(lock(&shard.waiting).is_empty());
    head.read_with(true, |_| Bytes::Read(None, 0));
    assert_eq!(head.discard(), Some(0));
    assert_eq!(head.discard(), None);
    assert!(matches!(lock(&shard.waiting).pop_front(), Some(ShardWork::Resume(1))));
    assert!(lock(&shard.waiting).is_empty());

    let cancelled = event(2);
    cancelled.read_with(true, |_| {
        assert!(!cancelled.read_turn(ReadTurn::Defer(&shard), |_| unreachable!()));
        assert_eq!(cancelled.discard(), Some(0));
        assert!(matches!(*cancelled.state(), Bytes::Cancelled));
        assert!(lock(&shard.waiting).is_empty());
        Bytes::Read(None, 0)
    });
    assert!(matches!(*cancelled.state(), Bytes::Dropped));
    assert!(matches!(lock(&shard.waiting).pop_front(), Some(ShardWork::Resume(2))));
    assert!(lock(&shard.waiting).is_empty());
}

#[test]
fn release_resumes_followers_only_until_the_next_blocker() {
    let shard = Arc::new(Shard::default());
    let hosted = for_test(0);
    let head = queued_texture(&hosted, 1, 2, ReadBy::DrainOnly);
    let next = queued_texture(&hosted, 1, 1, ReadBy::DrainOnly);
    let follower = queued_texture(&hosted, 1, 0, ReadBy::Either);
    for item in [&head, &next, &follower] {
        shard.push(item.clone());
    }
    for address in [2, 3] {
        shard.push(queued_texture(&hosted, address, 0, ReadBy::Either));
    }
    lock(&shard.waiting).push_back(ShardWork::Stop);
    let mut reads = Vec::new();
    shard.run_deferred(|late, _| {
        reads.push(late.address);
        match late.address {
            2 => {
                head.discard().unwrap();
            }
            3 => {
                next.discard().unwrap();
            }
            _ => {}
        }
        Bytes::Read(None, 0)
    });
    assert_eq!(reads, [2, 3, 1]);
    assert!(matches!(*head.state(), Bytes::Dropped));
    assert!(matches!(*next.state(), Bytes::Dropped));
    assert!(matches!(*follower.state(), Bytes::Read(..)));
    assert!(lock(&shard.waiting).is_empty());
}

#[test]
fn deferred_shutdown_releases_followers_and_leaves_the_drain_in_charge() {
    let shard = Arc::new(Shard::default());
    let weak = Arc::downgrade(&shard);
    let hosted = for_test(0);
    let head = queued_texture(&hosted, 1, 1, ReadBy::DrainOnly);
    let follower = queued_texture(&hosted, 1, 0, ReadBy::Either);
    shard.push(head.clone());
    shard.push(follower.clone());
    lock(&shard.waiting).push_back(ShardWork::Stop);
    shard.run_deferred(|_, _| unreachable!());
    assert!(head.deferred.get().is_some());
    assert_eq!(Arc::strong_count(&follower), 1);
    drop(shard);
    assert!(weak.upgrade().is_none());
    assert_eq!(head.discard(), Some(0));
    follower.read_with(true, |_| Bytes::Read(None, 0));
    assert!(matches!(*follower.state(), Bytes::Read(..)));
}

#[test]
fn drain_and_shard_publish_same_address_reads_in_fifo_order() {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(5);
    let key = [3, 0, 0, 0, 64, 0, 64, 0x70001, 28, 1, 0, 1, 0, 0];
    for deferred in [false, true] {
        let hosted = for_test(0);
        let event = |level| {
            Late::new(hosted.clone(), Arc::new(make_shape(&key, level, true).unwrap()), 0x1000, ReadBy::Either)
        };
        let (first, second) = (event(2), event(1));
        let shard = Shard::default();
        shard.push(first.clone());
        shard.push(second.clone());
        let (go, ready) = mpsc::channel();
        let (arrived, started) = mpsc::sync_channel(0);
        let (published, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let older = shard.pop();
            if deferred {
                older.read_with(false, |_| {
                    arrived.send(()).unwrap();
                    Bytes::Waiting
                });
            } else {
                ready.recv_timeout(LIMIT).unwrap();
                arrived.send(()).unwrap();
                read_late(&older, false);
            }
            let newer = shard.pop();
            let mut before = None;
            newer.read_with(false, |_| {
                before = Some(newer.hosted.read_for_copy(newer.address, &newer.shape, 0));
                Bytes::Read(None, 0)
            });
            published.send(before).unwrap();
        });
        // Either the drain claimed the read first, or the worker had
        // to hand it back because the upload bound was reached.
        if deferred {
            started.recv_timeout(LIMIT).unwrap();
        }
        first.read_with(true, |_| {
            if !deferred {
                go.send(()).unwrap();
                started.recv_timeout(LIMIT).unwrap();
            }
            assert_eq!(result.recv_timeout(Duration::from_millis(50)), Err(RecvTimeoutError::Timeout));
            assert!(matches!(*first.state(), Bytes::Reading));
            assert_eq!(hosted.read_for_copy(first.address, &first.shape, 0), NEVER_READ);
            Bytes::Read(None, 0)
        });
        assert_eq!(result.recv_timeout(LIMIT).unwrap(), Some(2));
        assert!(matches!(*first.state(), Bytes::Read(..)));
        assert!(matches!(*second.state(), Bytes::Read(..)));
        assert_eq!(hosted.present.load(Relaxed), 1);
        worker.join().unwrap();
    }
}
