//! The source's tests of its `mod worker_events`, line for line: LARP More Better v0.8.1 (commit
//! 82a3657, GPL-3.0-or-later), `apps/larp/src/hooks.rs`. Changed: the switches' names; the stand-in
//! pool's path; the two names a child run of the test is told by (no switch of the layer's, so
//! they do not start with its prefix); where the source's tests call its `sysdep_worker_wait` or
//! `profiled_sysdep_wait` these call `worker_sleep`, which is that function (ours puts the count
//! of time limits around it); and the test of the start reads the default through `wanted_mode`.
//! Ported 2026-12-22.

use super::*;
use super::super::policy::sysdep_fake::Worker;

#[test]
fn event_requires_verified_futex_and_linked_recheck() {
    for raw in [
        Some("0"),
        Some("off"),
        Some("OFF"),
        Some("false"),
        Some("no"),
        Some("address"),
        Some("ADDRESS"),
        Some("futex"),
        Some(" futex "),
        Some("default"),
        Some("DEFAULT"),
        Some("unknown"),
    ] {
        assert_eq!(requested(raw, true, true, true), WaitMode::Address, "{raw:?}");
    }
    for raw in [None, Some(""), Some("  "), Some("event"), Some(" EVENT "), Some("1"), Some("on")] {
        for flags in 0..8 {
            let expect = if flags == 7 { WaitMode::Event } else { WaitMode::Address };
            assert_eq!(
                requested(raw, flags & 1 != 0, flags & 2 != 0, flags & 4 != 0),
                expect,
                "{raw:?} flags={flags}"
            );
        }
    }
    for raw in [Some("hybrid"), Some(" HYBRID ")] {
        for flags in 0..8 {
            let expect = if flags == 7 { WaitMode::Hybrid } else { WaitMode::Address };
            assert_eq!(
                requested(raw, flags & 1 != 0, flags & 2 != 0, flags & 4 != 0),
                expect,
                "{raw:?} flags={flags}"
            );
        }
    }
}

#[test]
fn parse_hybrid_spin_iters_defaults_clamps_and_rejects_invalid() {
    assert_eq!(parse_spin_iters(None), DEFAULT_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("")), DEFAULT_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("   ")), DEFAULT_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("0")), 0);
    assert_eq!(parse_spin_iters(Some(" 64 ")), 64);
    assert_eq!(parse_spin_iters(Some("256")), 256);
    assert_eq!(parse_spin_iters(Some("65536")), MAX_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("999999")), MAX_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("-1")), DEFAULT_HYBRID_SPIN_ITERS);
    assert_eq!(parse_spin_iters(Some("abc")), DEFAULT_HYBRID_SPIN_ITERS);
}

#[test]
fn collision_wrap_reuse_and_capacity() {
    let table = [const { Record::new() }; 2];
    assert!(lookup(&table, 0, true).is_none());
    assert!(lookup(&table, 64, false).is_none());
    for (slot, index) in [(64, 1), (192, 0), (64, 1)] {
        assert!(std::ptr::eq(
            lookup(&table, slot, true).unwrap(),
            &table[index]
        ));
        assert!(std::ptr::eq(
            lookup(&table, slot, false).unwrap(),
            &table[index]
        ));
    }
    assert!(lookup(&table, 320, true).is_none());
    assert!(lookup(&table, 320, false).is_none());
    table[1].generation.store(u64::MAX, Relaxed);
    assert_eq!(table[1].next_nonzero(), 1);
}

#[test]
fn failed_creation_only_closes_unpublished_handles() {
    let table = [const { Record::new() }; 4];
    let mut n = 0;
    let closed = std::cell::RefCell::new(vec![]);
    assert!(!prepare(
        &table,
        || {
            n += 1;
            if n == 3 {
                std::ptr::null_mut()
            } else {
                n as HANDLE
            }
        },
        |h| closed.borrow_mut().push(h as usize)
    ));
    assert_eq!(*closed.borrow(), [1, 2]);
    assert!(table.iter().all(|r| r.handle().is_null()));
}

#[test]
fn stale_token_rearms_and_timeout_preserves_concurrent_claim() {
    let worker = Worker::of(None);
    let r = Record::new();
    let a = AtomicU32::new(0);
    let mut first = 0;
    let mut calls = 0;
    unsafe {
        event_park(worker.at(), &a, &r, 0, |_, ms| {
            calls += 1;
            assert!((1..=50).contains(&ms));
            let t = r.ticket.load(SeqCst);
            assert_ne!(t, 0);
            if calls == 1 {
                first = t;
                return WAIT_OBJECT_0;
            }
            assert_ne!(first, t);
            a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
            WAIT_TIMEOUT
        });
    }
    assert_eq!(calls, 2);
    assert_eq!(a.load(SeqCst), 1);
    assert_eq!(r.ticket.load(SeqCst), 0);
    unsafe { event_park(worker.at(), &a, &r, 0, |_, _| unreachable!()) };
    assert!(!signal(&r, &a, |_| unreachable!()));
}

#[test]
fn failed_calls_disarm_without_fabricating_claims() {
    let r = Record::new();
    let a = AtomicU32::new(0);
    let worker = Worker::of(None);
    let before = WAIT_ERRORS.load(Relaxed);
    unsafe { event_park(worker.at(), &a, &r, 0, |_, _| u32::MAX) };
    assert!(WAIT_ERRORS.load(Relaxed) > before);
    assert_eq!(a.load(SeqCst), 0);
    assert_eq!(r.ticket.load(SeqCst), 0);
    r.ticket.store(42, SeqCst);
    a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
    let before = SIGNAL_ERRORS.load(Relaxed);
    assert!(!signal(&r, &a, |_| 0));
    assert!(SIGNAL_ERRORS.load(Relaxed) > before);
    assert_eq!(r.ticket.load(SeqCst), 0);
    assert_eq!(a.load(SeqCst), 1);
}

#[test]
fn real_auto_reset_token_and_single_deadline() {
    let r = Record::new();
    let a = AtomicU32::new(0);
    let worker = Worker::of(None);
    let handle = create_event();
    assert!(!handle.is_null());
    r.handle.store(handle as usize, Relaxed);
    let mut calls = 0;
    let start = Instant::now();
    unsafe {
        assert_ne!(SetEvent(handle), 0);
        event_park(worker.at(), &a, &r, 0, |h, ms| {
            calls += 1;
            WaitForSingleObject(h, ms)
        });
        assert_eq!(calls, 2);
        assert!(start.elapsed() >= Duration::from_millis(u64::from(super::super::SYSDEP_WAIT_TIMEOUT_MS) * 7 / 10));
        assert_eq!(a.load(SeqCst), 0);
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (r, a) = (&r, &a);
            scope.spawn(move || {
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
                a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                assert!(signal(r, a, |h| SetEvent(h)));
                assert!(!signal(r, a, |_| unreachable!()));
            });
            event_park(worker.at(), a, r, 0, |h, ms| {
                tx.send(()).unwrap();
                let rc = WaitForSingleObject(h, ms);
                assert_eq!(rc, WAIT_OBJECT_0);
                rc
            });
        });
        assert_eq!(a.load(SeqCst), 1);
        assert_eq!(WaitForSingleObject(handle, 0), WAIT_TIMEOUT);
        CloseHandle(handle);
    }
}

#[test]
fn hybrid_single_waiter_wakes_during_spin_without_kernel_calls() {
    // Mid-spin wake AND final-iteration boundary wake must both avoid
    // SetEvent and WaitForSingleObject completely.
    for (budget, wake_at) in [(128u32, 17u32), (32u32, 32u32)] {
        let worker = Worker::of(None);
        let r = Record::new();
        let a = AtomicU32::new(0);
        let mut spins = 0u32;
        unsafe {
            event_park_with_pause(
                worker.at(),
                &a,
                &r,
                budget,
                || {
                    spins += 1;
                    if spins == wake_at {
                        assert_eq!(r.ticket.load(SeqCst), 0);
                        a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                        assert!(
                            !signal(&r, &a, |_| panic!("SetEvent must be skipped while spinning")),
                            "waker must skip SetEvent when ticket == 0"
                        );
                    }
                },
                |_, _| panic!("WaitForSingleObject must not be called on spin hit"),
            );
        }
        assert_eq!(spins, wake_at);
        assert_eq!(a.load(SeqCst), 1);
        assert_eq!(r.ticket.load(SeqCst), 0);
        assert_eq!(r.generation.load(Relaxed), 0);
    }
}

#[test]
fn hybrid_single_waiter_parks_on_event_after_spin_exhausts() {
    let worker = Worker::of(None);
    let r = Record::new();
    let a = AtomicU32::new(0);
    let handle = create_event();
    assert!(!handle.is_null());
    r.handle.store(handle as usize, Relaxed);
    let spins = AtomicU32::new(0);
    unsafe {
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (r_ref, a_ref, spins_ref) = (&r, &a, &spins);
            let producer = scope.spawn(move || {
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_ne!(r_ref.ticket.load(SeqCst), 0);
                assert_eq!(spins_ref.load(Acquire), 32);
                a_ref.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                assert!(signal(r_ref, a_ref, |h| SetEvent(h)));
            });
            event_park_with_pause(
                worker.at(),
                &a,
                &r,
                32,
                || {
                    spins.fetch_add(1, Release);
                    core::hint::spin_loop();
                },
                |h, ms| {
                    assert!((1..=50).contains(&ms));
                    tx.send(()).unwrap();
                    let rc = WaitForSingleObject(h, 2_000);
                    assert_eq!(rc, WAIT_OBJECT_0);
                    rc
                },
            );
            producer.join().unwrap();
        });
        assert_eq!(spins.load(Acquire), 32);
        assert_eq!(a.load(SeqCst), 1);
        assert_eq!(r.ticket.load(SeqCst), 0);
        assert_eq!(WaitForSingleObject(handle, 0), WAIT_TIMEOUT);
        CloseHandle(handle);
    }
}

#[test]
fn hybrid_timeout_expiry_after_spin_preserves_awake_zero() {
    let worker = Worker::of(None);
    let r = Record::new();
    let a = AtomicU32::new(0);
    let handle = create_event();
    assert!(!handle.is_null());
    r.handle.store(handle as usize, Relaxed);
    let mut spins = 0u32;
    let mut wait_calls = 0u32;
    let start = Instant::now();
    unsafe {
        event_park_with_pause(
            worker.at(),
            &a,
            &r,
            16,
            || {
                spins += 1;
                core::hint::spin_loop();
            },
            |h, ms| {
                wait_calls += 1;
                assert!((1..=50).contains(&ms));
                WaitForSingleObject(h, ms)
            },
        );
        CloseHandle(handle);
    }
    assert_eq!(spins, 16);
    assert_eq!(wait_calls, 1);
    assert!(start.elapsed() >= Duration::from_millis(u64::from(super::super::SYSDEP_WAIT_TIMEOUT_MS) * 7 / 10));
    assert_eq!(a.load(SeqCst), 0);
    assert_eq!(r.ticket.load(SeqCst), 0);
}

#[test]
fn hybrid_multi_waiter_wake_one_wake_all_and_mixed_spin_park() {
    use super::super::policy::{QueueWake, wake_exact_with_stats};
    use std::sync::atomic::AtomicBool;

    // Part 1: Wake-one vs wake-all across 4 parked workers.
    let workers: Vec<Worker> = (0..4).map(|_| Worker::of(None)).collect();
    let records = [const { Record::new() }; 4];
    let handles: Vec<HANDLE> = (0..4)
        .map(|i| {
            let h = create_event();
            assert!(!h.is_null());
            records[i].handle.store(h as usize, Relaxed);
            h
        })
        .collect();
    let slots: Vec<usize> = workers.iter().map(Worker::at).collect();
    let woke_count = AtomicU32::new(0);

    std::thread::scope(|scope| {
        for i in 0..4 {
            let slot = slots[i];
            let r = &records[i];
            let woke = &woke_count;
            scope.spawn(move || {
                let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
                unsafe {
                    event_park(slot, a, r, 16, |h, ms| {
                        assert!((1..=50).contains(&ms));
                        let rc = WaitForSingleObject(h, 5_000);
                        assert_eq!(rc, WAIT_OBJECT_0);
                        rc
                    });
                }
                assert_eq!(a.load(SeqCst), 1);
                woke.fetch_add(1, Release);
            });
        }

        let end = Instant::now() + Duration::from_secs(2);
        while records.iter().any(|r| r.ticket.load(SeqCst) == 0) {
            assert!(Instant::now() < end, "all 4 workers must park");
            std::thread::yield_now();
        }

        let word = |i: usize| unsafe { &*((slots[i] + 0x10) as *const AtomicU32) };
        let mut set_events = 0u32;
        let stats1 = wake_exact_with_stats(
            4,
            1,
            QueueWake::Off,
            false,
            word,
            |i| {
                if signal(&records[i], word(i), |h| unsafe { SetEvent(h) }) {
                    set_events += 1;
                }
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(stats1.woken, 1);
        assert_eq!(set_events, 1);

        let end = Instant::now() + Duration::from_secs(2);
        while woke_count.load(Acquire) < 1 {
            assert!(Instant::now() < end, "wake-one worker did not wake");
            std::thread::yield_now();
        }
        // Give the other 3 threads a brief beat; they must remain parked.
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(woke_count.load(Acquire), 1);
        assert_eq!(records.iter().filter(|r| r.ticket.load(SeqCst) != 0).count(), 3);

        // Wake-all wakes the remaining 3 parked workers.
        let mut set_events_rest = 0u32;
        let stats_all = wake_exact_with_stats(
            4,
            4,
            QueueWake::Off,
            false,
            word,
            |i| {
                if signal(&records[i], word(i), |h| unsafe { SetEvent(h) }) {
                    set_events_rest += 1;
                }
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(stats_all.woken, 3);
        assert_eq!(set_events_rest, 3);
    });
    assert_eq!(woke_count.load(Acquire), 4);

    // Part 2: Mixed wake-all (2 parked + 2 spinning) must emit exactly 2 SetEvents.
    for w in &workers {
        w.set_awake(0);
    }
    struct ReleaseOnDrop<'a>(&'a AtomicBool);
    impl Drop for ReleaseOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Release);
        }
    }
    let spinning_ready = AtomicU32::new(0);
    let release_spin = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let _release_guard = ReleaseOnDrop(&release_spin);
        for i in 0..4 {
            let slot = slots[i];
            let r = &records[i];
            let spinning_ready = &spinning_ready;
            let release_spin = &release_spin;
            scope.spawn(move || {
                let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
                if i < 2 {
                    unsafe {
                        event_park(slot, a, r, 0, |h, ms| {
                            assert!((1..=50).contains(&ms));
                            let rc = WaitForSingleObject(h, 5_000);
                            assert_eq!(rc, WAIT_OBJECT_0);
                            rc
                        });
                    }
                } else {
                    let mut announced = false;
                    unsafe {
                        event_park_with_pause(
                            slot,
                            a,
                            r,
                            16,
                            || {
                                if !announced {
                                    announced = true;
                                    spinning_ready.fetch_add(1, Release);
                                    while !release_spin.load(Acquire) && a.load(Acquire) == 0
                                    {
                                        std::thread::yield_now();
                                    }
                                }
                            },
                            |_, _| panic!("spinning worker {i} must not park"),
                        );
                    }
                }
                assert_eq!(a.load(SeqCst), 1);
            });
        }

        let end = Instant::now() + Duration::from_secs(2);
        while records[0].ticket.load(SeqCst) == 0
            || records[1].ticket.load(SeqCst) == 0
            || spinning_ready.load(Acquire) < 2
        {
            assert!(Instant::now() < end, "mixed pool did not reach ready state");
            std::thread::yield_now();
        }

        let word = |i: usize| unsafe { &*((slots[i] + 0x10) as *const AtomicU32) };
        let mut set_events = 0u32;
        let stats = wake_exact_with_stats(
            4,
            4,
            QueueWake::Off,
            false,
            word,
            |i| {
                if signal(&records[i], word(i), |h| unsafe { SetEvent(h) }) {
                    set_events += 1;
                }
            },
            |_| unreachable!(),
        )
        .unwrap();
        release_spin.store(true, Release);
        assert_eq!(stats.woken, 4);
        assert_eq!(
            set_events, 2,
            "only the 2 parked workers should incur SetEvent; 2 spinning workers skip it"
        );
    });

    for h in handles {
        unsafe { CloseHandle(h) };
    }
}

#[test]
fn hybrid_rapid_ping_pong_stress_zero_lost_wakeups() {
    use super::super::policy::{QueueWake, wake_exact_with_stats};
    use std::sync::atomic::AtomicBool;

    struct AbortOnDrop<'a>(&'a AtomicBool);
    impl Drop for AbortOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    // Single-worker ping-pong across 0, 16, 128, and 512 spin budgets.
    let worker = Worker::of(None);
    let slot = worker.at();
    let r = Record::new();
    let handle = create_event();
    assert!(!handle.is_null());
    r.handle.store(handle as usize, Relaxed);

    let budgets = [0u32, 16, 128, 512];
    let rounds_per_budget = 400u32;
    let total_rounds = budgets.len() as u32 * rounds_per_budget;
    let waiter_round = AtomicU32::new(0);
    let prod_round = AtomicU32::new(0);
    let aborted = AtomicBool::new(false);
    let set_events = AtomicU32::new(0);
    let kernel_waits = AtomicU32::new(0);

    std::thread::scope(|scope| {
        let (r_ref, wr_ref, pr_ref, ab_ref, set_ref, waits_ref) = (
            &r,
            &waiter_round,
            &prod_round,
            &aborted,
            &set_events,
            &kernel_waits,
        );
        let producer = scope.spawn(move || {
            let _guard = AbortOnDrop(ab_ref);
            let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
            for round in 0..total_rounds {
                let expect = round + 1;
                while wr_ref.load(Acquire) < expect {
                    if ab_ref.load(Acquire) {
                        return;
                    }
                    core::hint::spin_loop();
                }
                match round % 4 {
                    0 => {}
                    1 => {
                        for _ in 0..24 {
                            core::hint::spin_loop();
                        }
                    }
                    2 => std::thread::yield_now(),
                    _ => {
                        let end = Instant::now() + Duration::from_secs(2);
                        while r_ref.ticket.load(SeqCst) == 0 {
                            if ab_ref.load(Acquire) {
                                return;
                            }
                            assert!(
                                Instant::now() < end,
                                "waiter failed to park on round {round}"
                            );
                            std::thread::yield_now();
                        }
                    }
                }
                a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                if signal(r_ref, a, |h| unsafe { SetEvent(h) }) {
                    set_ref.fetch_add(1, Relaxed);
                }
                pr_ref.store(expect, Release);
            }
        });

        {
            let _guard = AbortOnDrop(ab_ref);
            let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
            for round in 0..total_rounds {
                let spin_iters = budgets[(round / rounds_per_budget) as usize];
                let expect = round + 1;
                a.store(0, SeqCst);
                waiter_round.store(expect, Release);
                unsafe {
                    event_park(slot, a, &r, spin_iters, |h, ms| {
                        assert!((1..=50).contains(&ms));
                        waits_ref.fetch_add(1, Relaxed);
                        let rc = WaitForSingleObject(h, 5_000);
                        assert_eq!(rc, WAIT_OBJECT_0, "lost wakeup on round {round}");
                        rc
                    });
                }
                assert_eq!(a.load(SeqCst), 1, "round {round} returned without claim");
                while prod_round.load(Acquire) < expect {
                    if ab_ref.load(Acquire) {
                        break;
                    }
                    core::hint::spin_loop();
                }
            }
        }
        producer.join().unwrap();
    });
    assert!(set_events.load(Relaxed) > 0, "stress test must exercise kernel SetEvent wakes");
    assert!(
        set_events.load(Relaxed) < total_rounds,
        "stress test must also exercise zero-syscall spin wakes"
    );
    assert!(kernel_waits.load(Relaxed) > 0);
    unsafe { CloseHandle(handle) };

    // 4-worker pool ping-pong exercising alternating wake-one and wake-all.
    const N: usize = 4;
    const POOL_ROUNDS: u32 = 150;
    let workers: Vec<Worker> = (0..N).map(|_| Worker::of(None)).collect();
    let slots: Vec<usize> = workers.iter().map(Worker::at).collect();
    let records = [const { Record::new() }; N];
    let handles: Vec<HANDLE> = (0..N)
        .map(|i| {
            let h = create_event();
            assert!(!h.is_null());
            records[i].handle.store(h as usize, Relaxed);
            h
        })
        .collect();
    let completed = [const { AtomicU32::new(0) }; N];
    let stop = AtomicBool::new(false);

    std::thread::scope(|scope| {
        for i in 0..N {
            let slot = slots[i];
            let r = &records[i];
            let done = &completed[i];
            let stop = &stop;
            scope.spawn(move || {
                let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
                loop {
                    a.store(0, SeqCst);
                    if stop.load(SeqCst) {
                        break;
                    }
                    unsafe {
                        event_park(slot, a, r, 128, |h, ms| {
                            assert!((1..=50).contains(&ms));
                            let rc = WaitForSingleObject(h, 5_000);
                            assert_eq!(rc, WAIT_OBJECT_0, "pool worker {i} lost wakeup");
                            rc
                        });
                    }
                    if stop.load(SeqCst) {
                        break;
                    }
                    assert_eq!(a.load(SeqCst), 1);
                    done.fetch_add(1, Release);
                }
            });
        }

        let word = |i: usize| unsafe { &*((slots[i] + 0x10) as *const AtomicU32) };
        let mut step = 0u32;
        let deadline = Instant::now() + Duration::from_secs(10);
        while completed.iter().any(|c| c.load(Acquire) < POOL_ROUNDS) {
            assert!(Instant::now() < deadline, "pool stress timed out");
            let ask = if step % 3 == 0 { 4 } else { 1 };
            step = step.wrapping_add(1);
            let _ = wake_exact_with_stats(
                N,
                ask,
                QueueWake::Off,
                false,
                word,
                |i| {
                    signal(&records[i], word(i), |h| unsafe { SetEvent(h) });
                },
                |_| unreachable!(),
            );
            if step % 8 == 0 {
                std::thread::yield_now();
            }
        }
        stop.store(true, SeqCst);
        for i in 0..N {
            let a = word(i);
            if a.compare_exchange(0, 1, SeqCst, Relaxed).is_ok() {
                signal(&records[i], a, |h| unsafe { SetEvent(h) });
            }
        }
    });

    for h in handles {
        unsafe { CloseHandle(h) };
    }
}

#[test]
fn startup_wait_mode_uses_environment_and_real_pair() {
    init(true);
    let expected = wanted_mode(
        std::env::var("CMAC_SYSDEP_WAIT_MODE").ok().as_deref(),
        true,
        true,
        super::super::policy::linked_recheck_enabled(),
    );
    let event = expected != WaitMode::Address;
    assert_eq!(mode(), expected);
    assert_eq!(active(), event);
    if event {
        assert!(RECORDS.iter().all(|r| !r.handle().is_null()));
    }
    let worker = Worker::of(None);
    let slot = worker.at();
    unsafe { super::super::worker_sleep(slot) };
    assert_eq!(worker.awake(), 0);
    assert_eq!(lookup(&RECORDS, slot, false).is_some(), event);
    if event {
        let r = lookup(&RECORDS, slot, false).unwrap();
        let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
        std::thread::scope(|scope| {
            let sender = scope.spawn(|| {
                let end = Instant::now() + Duration::from_secs(2);
                while r.ticket.load(SeqCst) == 0 {
                    assert!(Instant::now() < end);
                    std::thread::yield_now();
                }
                a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                notify_claim(slot, a);
            });
            // (Ours: again after a time limit, which is shorter here than in the source.)
            while unsafe { super::super::worker_sleep(slot) } != Park::Claimed {}
            sender.join().unwrap();
        });
        assert_eq!(worker.awake(), 1);
        assert_eq!(r.ticket.load(SeqCst), 0);
    }
}

#[test]
fn startup_wait_mode_defaults_to_event_and_honors_opt_out() {
    const CHILD: &str = "JOBSLEEP_TEST_WAIT_MODE_CHILD";
    const EXPECT_SPIN: &str = "JOBSLEEP_TEST_EXPECT_SPIN";
    if let Ok(expect) = std::env::var(CHILD) {
        init(true);
        let expected_mode = match expect.as_str() {
            "event" => WaitMode::Event,
            "hybrid" => WaitMode::Hybrid,
            _ => WaitMode::Address,
        };
        assert_eq!(
            mode(),
            expected_mode,
            "CMAC_SYSDEP_WAIT_MODE={:?}",
            std::env::var("CMAC_SYSDEP_WAIT_MODE").ok()
        );
        assert_eq!(active(), expected_mode != WaitMode::Address);
        if let Ok(spin) = std::env::var(EXPECT_SPIN) {
            assert_eq!(hybrid_spin_iters(), spin.parse::<u32>().unwrap());
        }
        if expected_mode == WaitMode::Hybrid {
            let worker = Worker::of(None);
            let slot = worker.at();
            let a = unsafe { &*((slot + 0x10) as *const AtomicU32) };
            // Pre-register slot by waking immediately when awake == 1.
            worker.set_awake(1);
            unsafe { super::super::worker_sleep(slot) };
            let r = lookup(&RECORDS, slot, false)
                .expect("hybrid wait must register slot even on instant wake");
            assert_eq!(r.ticket.load(SeqCst), 0);
            // Now test a real park + wake through sysdep_worker_wait + notify_claim.
            worker.set_awake(0);
            std::thread::scope(|scope| {
                let sender = scope.spawn(|| {
                    let end = Instant::now() + Duration::from_secs(2);
                    while r.ticket.load(SeqCst) == 0 {
                        assert!(Instant::now() < end);
                        std::thread::yield_now();
                    }
                    a.compare_exchange(0, 1, SeqCst, Relaxed).unwrap();
                    notify_claim(slot, a);
                });
                // (Ours: again after a time limit, which is shorter here than in the source.)
                while unsafe { super::super::worker_sleep(slot) } != Park::Claimed {}
                sender.join().unwrap();
            });
            assert_eq!(worker.awake(), 1);
            assert_eq!(r.ticket.load(SeqCst), 0);
        }
        return;
    }
    let cases: &[(Option<&str>, Option<&str>, &str, Option<&str>)] = &[
        (None, None, "event", None),
        (Some("event"), None, "event", None),
        (Some("hybrid"), None, "hybrid", Some("128")),
        (Some("HYBRID"), Some("256"), "hybrid", Some("256")),
        (Some("hybrid"), Some("0"), "hybrid", Some("0")),
        (Some("futex"), None, "address", None),
        (Some("default"), None, "address", None),
        (Some("address"), None, "address", None),
        (Some("0"), None, "address", None),
        (Some("off"), None, "address", None),
    ];
    for &(mode_env, spin_env, expect, expect_spin) in cases {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, expect)
            .env_remove(EXPECT_SPIN)
            .env_remove("CMAC_SYSDEP_WAIT_MODE")
            .env_remove("CMAC_SYSDEP_SPIN_ITERS")
            .env_remove("CMAC_JOB_FUTEX")
            .env_remove("CMAC_SYSDEP_LINKED_RECHECK");
        if let Some(m) = mode_env {
            cmd.env("CMAC_SYSDEP_WAIT_MODE", m);
        }
        if let Some(s) = spin_env {
            cmd.env("CMAC_SYSDEP_SPIN_ITERS", s);
        }
        if let Some(es) = expect_spin {
            cmd.env(EXPECT_SPIN, es);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "mode={mode_env:?} spin={spin_env:?} out={out:?}"
        );
    }
}

#[test]
fn fallback_handles_large_pools_and_minimum_ask() {
    for event in [true, false] {
        let words = [const { AtomicU32::new(0) }; 65];
        words[0].store(1, SeqCst);
        let mut calls = vec![];
        for ask in [i32::MIN, 3] {
            super::super::fallback_wake(65, ask, event, |i| &words[i], |i| calls.push(i));
        }
        assert_eq!(calls, [1, 2]);
    }
}
